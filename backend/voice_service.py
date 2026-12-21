#!/usr/bin/env python3
"""velody voice service (workstation side).

Heavy voice/face computation for the Fold8 velody app:
  POST /embed       {audio_wav_b64}                    -> ECAPA-TDNN speaker embedding
  POST /face_embed  {face_jpeg_b64, rotation}          -> YuNet+SFace face embedding
  POST /transcribe  {audio_wav_b64}                    -> faster-whisper STT with ko/en auto-detect
  GET  /health

The phone only records audio and captures a front-camera frame; all model
inference and biometric comparison happen here or in the bridge.
"""

from __future__ import annotations

import base64
import io
import json
import os
import sys
import threading
import time
import traceback
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import numpy as np

HOME = Path.home()
MODEL_DIR = Path(os.environ.get("VELODY_VOICE_MODEL_DIR", HOME / "yhzion/velody-voiceprint/models"))
ECAPA_DIR = MODEL_DIR / "spkrec-ecapa-voxceleb"
FACE_DIR = MODEL_DIR / "face"
WHISPER_DIR = Path(
    os.environ.get(
        "VELODY_WHISPER_DIR",
        HOME / ".cache/hf-whisper/hub/models--mobiuslabsgmbh--faster-whisper-large-v3-turbo/snapshots/0a363e9161cbc7ed1431c9597a8ceaf0c4f78fcf",
    )
)
WHISPER_DEVICE = os.environ.get("VELODY_WHISPER_DEVICE", "cuda")
WHISPER_COMPUTE = os.environ.get("VELODY_WHISPER_COMPUTE", "float16")
DEFAULT_HOST = os.environ.get("VELODY_VOICE_HOST", "127.0.0.1")
DEFAULT_PORT = int(os.environ.get("VELODY_VOICE_PORT", "8130"))

EMBED_MODEL_NAME = "speechbrain/spkrec-ecapa-voxceleb"
FACE_MODEL_NAME = "opencv/yunet-2023mar+sface-2021dec"
STT_MODEL_NAME = "faster-whisper-large-v3-turbo"

_ecapa_lock = threading.Lock()
_whisper_lock = threading.Lock()
_face_lock = threading.Lock()
_ecapa = None
_whisper = None
_face_detector = None
_face_recognizer = None
_whisper_runtime = ""
_loaded_at = 0.0


def load_models() -> None:
    global _ecapa, _whisper, _face_detector, _face_recognizer, _whisper_runtime, _loaded_at
    import cv2
    import torch
    from faster_whisper import WhisperModel
    from speechbrain.inference.speaker import EncoderClassifier

    t0 = time.time()
    print(f"loading ECAPA from {ECAPA_DIR}", flush=True)
    _ecapa = EncoderClassifier.from_hparams(
        source=str(ECAPA_DIR),
        savedir=str(ECAPA_DIR),
        run_opts={"device": "cpu"},
    )

    yunet = FACE_DIR / "face_detection_yunet_2023mar.onnx"
    sface = FACE_DIR / "face_recognition_sface_2021dec.onnx"
    print(f"loading face models from {FACE_DIR}", flush=True)
    _face_detector = cv2.FaceDetectorYN.create(str(yunet), "", (320, 320), 0.6, 0.3, 5000)
    _face_recognizer = cv2.FaceRecognizerSF.create(str(sface), "")

    print(f"loading Whisper {WHISPER_DIR} device={WHISPER_DEVICE} compute={WHISPER_COMPUTE}", flush=True)
    try:
        _whisper = WhisperModel(
            str(WHISPER_DIR),
            device=WHISPER_DEVICE,
            compute_type=WHISPER_COMPUTE,
            cpu_threads=8,
        )
        _whisper_runtime = f"{WHISPER_DEVICE}:{WHISPER_COMPUTE}"
    except Exception as e:
        print(f"GPU Whisper unavailable ({e}); falling back to CPU int8", flush=True)
        _whisper = WhisperModel(str(WHISPER_DIR), device="cpu", compute_type="int8", cpu_threads=16)
        _whisper_runtime = "cpu:int8"

    # Warm up the Whisper CUDA kernels so the first user request is fast.
    try:
        with _whisper_lock:
            segs, _ = _whisper.transcribe(
                np.zeros(16000, dtype=np.float32),
                language="ko",
                beam_size=1,
                vad_filter=False,
                condition_on_previous_text=False,
                without_timestamps=True,
            )
            list(segs)
    except Exception as e:
        print(f"Whisper warmup warning: {e}", flush=True)

    _loaded_at = time.time()
    print(f"voice service models loaded in {_loaded_at - t0:.2f}s (stt={_whisper_runtime})", flush=True)


def decode_wav_b64(b64: str) -> tuple[np.ndarray, float]:
    raw = base64.b64decode(b64 or "")
    with wave.open(io.BytesIO(raw), "rb") as w:
        sr = w.getframerate()
        ch = w.getnchannels()
        sw = w.getsampwidth()
        n = w.getnframes()
        if sw != 2:
            raise ValueError("expected 16-bit PCM WAV")
        data = np.frombuffer(w.readframes(n), dtype="<i2").astype(np.float32) / 32768.0
        if ch > 1:
            data = data.reshape(-1, ch).mean(axis=1)
    if sr != 16000:
        from scipy.signal import resample_poly

        g = np.gcd(sr, 16000)
        data = resample_poly(data, 16000 // g, sr // g).astype(np.float32)
    duration = float(len(data)) / 16000.0
    if duration < 0.25:
        raise ValueError("audio too short")
    if duration > 20.0:
        data = data[: 16000 * 20]
        duration = 20.0
    return data, duration


def embed_audio(data: np.ndarray) -> list[float]:
    import torch

    x = data.astype(np.float32)
    x = x - float(x.mean())
    tensor = torch.from_numpy(x).unsqueeze(0)
    with _ecapa_lock:
        with torch.no_grad():
            emb = _ecapa.encode_batch(tensor).squeeze().cpu().numpy().astype(np.float32)
    norm = float(np.linalg.norm(emb))
    if norm <= 0:
        raise ValueError("zero embedding")
    return (emb / norm).tolist()


def rotate_image(img, rotation: int):
    import cv2

    deg = int(rotation or 0) % 360
    if deg == 90:
        return cv2.rotate(img, cv2.ROTATE_90_CLOCKWISE)
    if deg == 180:
        return cv2.rotate(img, cv2.ROTATE_180)
    if deg == 270:
        return cv2.rotate(img, cv2.ROTATE_90_COUNTERCLOCKWISE)
    return img


def face_embed(jpeg_b64: str, rotation: int) -> dict:
    import cv2

    raw = base64.b64decode(jpeg_b64 or "")
    arr = np.frombuffer(raw, dtype=np.uint8)
    img = cv2.imdecode(arr, cv2.IMREAD_COLOR)
    if img is None:
        return {"ok": False, "face_count": 0, "error": "invalid_image"}
    img = rotate_image(img, rotation)
    h, w = img.shape[:2]
    with _face_lock:
        _face_detector.setInputSize((w, h))
        _, faces = _face_detector.detect(img)
        count = 0 if faces is None else int(len(faces))
        if count == 0:
            return {"ok": False, "face_count": 0, "error": "no_face"}
        if count != 1:
            return {"ok": False, "face_count": count, "error": "multiple_faces"}
        face = faces[0]
        aligned = _face_recognizer.alignCrop(img, face)
        feat = _face_recognizer.feature(aligned).flatten().astype(np.float32)
    norm = float(np.linalg.norm(feat))
    if norm <= 0:
        return {"ok": False, "face_count": 1, "error": "zero_embedding"}
    feat = feat / norm
    return {
        "ok": True,
        "face_count": 1,
        "embedding": feat.tolist(),
        "score": float(face[14]),
        "bbox": [float(v) for v in face[:4]],
    }


def transcribe_audio(data: np.ndarray) -> dict:
    t0 = time.time()
    with _whisper_lock:
        segs, info = _whisper.transcribe(
            data,
            language=None,
            beam_size=1,
            vad_filter=False,
            condition_on_previous_text=False,
            without_timestamps=True,
        )
        text = " ".join(s.text.strip() for s in segs if s.text).strip()
        detected = str(getattr(info, "language", "") or "")
        prob = float(getattr(info, "language_probability", 0.0) or 0.0)
        final_lang = detected
        fallback = False
        if detected not in ("ko", "en") or prob < 0.5 or not text:
            fallback = True
            final_lang = "ko"
            segs2, _ = _whisper.transcribe(
                data,
                language="ko",
                beam_size=1,
                vad_filter=False,
                condition_on_previous_text=False,
                without_timestamps=True,
            )
            text = " ".join(s.text.strip() for s in segs2 if s.text).strip()
    tag = "ko-KR" if final_lang == "ko" else "en-US"
    return {
        "text": text,
        "language": final_lang,
        "language_tag": tag,
        "language_probability": prob,
        "detected_language": detected,
        "fallback_language": fallback,
        "latency_ms": int((time.time() - t0) * 1000),
    }


class Handler(BaseHTTPRequestHandler):
    server_version = "velody-voice/0.1"

    def log_message(self, fmt, *args):
        sys.stderr.write("%s %s\n" % (time.strftime("%H:%M:%S"), fmt % args))

    def _send(self, code: int, obj: dict):
        data = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)

    def _body(self) -> dict:
        length = int(self.headers.get("Content-Length") or "0")
        if length <= 0 or length > 32 * 1024 * 1024:
            raise ValueError("invalid body size")
        return json.loads(self.rfile.read(length).decode("utf-8"))

    def do_GET(self):
        if self.path == "/health":
            self._send(
                200,
                {
                    "ok": _whisper is not None and _ecapa is not None and _face_detector is not None,
                    "embed_model": EMBED_MODEL_NAME,
                    "face_model": FACE_MODEL_NAME,
                    "stt_model": STT_MODEL_NAME,
                    "whisper_runtime": _whisper_runtime,
                    "loaded_at": _loaded_at,
                },
            )
            return
        self._send(404, {"ok": False, "error": "not found"})

    def do_POST(self):
        try:
            body = self._body()
            if self.path == "/embed":
                data, duration = decode_wav_b64(str(body.get("audio_wav_b64") or ""))
                t0 = time.time()
                emb = embed_audio(data)
                self._send(
                    200,
                    {
                        "ok": True,
                        "embedding": emb,
                        "dim": len(emb),
                        "duration_s": round(duration, 3),
                        "rms": round(float(np.sqrt(np.mean(data.astype(np.float64) ** 2))), 5),
                        "latency_ms": int((time.time() - t0) * 1000),
                        "model": EMBED_MODEL_NAME,
                    },
                )
                return
            if self.path == "/face_embed":
                t0 = time.time()
                res = face_embed(str(body.get("face_jpeg_b64") or ""), int(body.get("rotation") or 0))
                res["latency_ms"] = int((time.time() - t0) * 1000)
                res["model"] = FACE_MODEL_NAME
                self._send(200 if res.get("ok") else 200, res)
                return
            if self.path == "/transcribe":
                data, duration = decode_wav_b64(str(body.get("audio_wav_b64") or ""))
                res = transcribe_audio(data)
                res["ok"] = True
                res["duration_s"] = round(duration, 3)
                res["model"] = STT_MODEL_NAME
                self._send(200, res)
                return
            self._send(404, {"ok": False, "error": "not found"})
        except Exception as e:
            traceback.print_exc()
            self._send(500, {"ok": False, "error": str(e)[:400]})


def main():
    host = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_HOST
    port = int(sys.argv[2]) if len(sys.argv) > 2 else DEFAULT_PORT
    load_models()
    srv = ThreadingHTTPServer((host, port), Handler)
    print(f"velody voice service listening on http://{host}:{port}", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
