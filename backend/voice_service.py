#!/usr/bin/env python3
"""velody voice service (workstation side).

Whisper STT for the voice gateway and bridge:
  POST /transcribe  {audio_wav_b64}  -> faster-whisper STT with ko/en auto-detect
  GET  /health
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

STT_MODEL_NAME = "faster-whisper-large-v3-turbo"

_whisper_lock = threading.Lock()
_whisper = None
_whisper_runtime = ""
_loaded_at = 0.0


def load_models() -> None:
    global _whisper, _whisper_runtime, _loaded_at
    from faster_whisper import WhisperModel

    t0 = time.time()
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
    # One spoken request is cut at 30 s, the gateway's longest utterance (and Whisper's window).
    if duration > 30.0:
        data = data[: 16000 * 30]
        duration = 30.0
    return data, duration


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
    server_version = "velody-voice/0.2"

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
                    "ok": _whisper is not None,
                    "stt_model": STT_MODEL_NAME,
                    "whisper_runtime": _whisper_runtime,
                    "loaded_at": _loaded_at,
                },
            )
            return
        self._send(404, {"ok": False, "error": "not found"})

    def do_POST(self):
        if self.path != "/transcribe":
            self._send(404, {"ok": False, "error": "not found"})
            return
        try:
            body = self._body()
            data, duration = decode_wav_b64(str(body.get("audio_wav_b64") or ""))
            res = transcribe_audio(data)
            res["ok"] = True
            res["duration_s"] = round(duration, 3)
            res["model"] = STT_MODEL_NAME
            self._send(200, res)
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
