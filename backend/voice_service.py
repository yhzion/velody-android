#!/usr/bin/env python3
"""velody voice service (workstation side).

Whisper STT for the voice gateway and bridge:
  POST /transcribe  {audio_wav_b64, words?, private?}  -> faster-whisper STT with ko/en auto-detect; words: names and terms that may occur;
                    private: what is understood does not go into the log
  GET  /health
One log line per transcription: audio seconds, wait for the model, inference time, passes.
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
WHISPER_DEVICE = os.environ.get("VELODY_WHISPER_DEVICE", "cuda")  # "cuda", "cuda:N" or "cpu"
WHISPER_COMPUTE = os.environ.get("VELODY_WHISPER_COMPUTE", "float16")
WHISPER_THREADS = int(os.environ.get("VELODY_WHISPER_THREADS", "16"))  # CPU only
DEFAULT_HOST = os.environ.get("VELODY_VOICE_HOST", "127.0.0.1")
DEFAULT_PORT = int(os.environ.get("VELODY_VOICE_PORT", "8130"))

STT_MODEL_NAME = "faster-whisper-large-v3-turbo"

_whisper_lock = threading.Lock()
_whisper = None
_whisper_runtime = ""
_loaded_at = 0.0


def _places(device: str, compute: str) -> list[tuple[dict, str, str]]:
    """Where to try the model, in order: (WhisperModel arguments, compute type, name)."""
    if not device.startswith("cuda"):
        return [({"device": "cpu"}, "int8", "the CPU")]
    index = int(device.split(":")[1]) if ":" in device else 0
    return [
        ({"device": "cuda", "device_index": index}, compute, f"GPU {index}"),
        ({"device": "cuda", "device_index": 1 - index}, compute, f"GPU {1 - index}"),
        ({"device": "cpu"}, "int8", "the CPU"),
    ]


def load_models() -> None:
    global _whisper, _whisper_runtime, _loaded_at
    from faster_whisper import WhisperModel

    t0 = time.time()
    # The wanted GPU first (recognition has it to itself beside Haru, #89); the other GPU when that
    # one is full or fails; the CPU last (measured 2026-12-23: 5 s per utterance, int8, 16 threads).
    for kwargs, compute, label in _places(WHISPER_DEVICE, WHISPER_COMPUTE):
        whisper = None
        try:
            print(f"loading Whisper {WHISPER_DIR} {kwargs} compute={compute}", flush=True)
            whisper = WhisperModel(str(WHISPER_DIR), **kwargs, compute_type=compute, cpu_threads=WHISPER_THREADS)
            # Warm up here, inside the fallback: loading fits and the first inference may not.
            segs, _ = whisper.transcribe(
                np.zeros(16000, dtype=np.float32),
                language="ko",
                beam_size=1,
                vad_filter=False,
                condition_on_previous_text=False,
                without_timestamps=True,
            )
            list(segs)
            _whisper, _whisper_runtime = whisper, f"{kwargs['device']}:{kwargs.get('device_index', '')}:{compute}".replace("::", ":")
            break
        except Exception as e:
            print(f"Whisper on {label} unavailable ({e})", flush=True)
            del whisper
    if _whisper is None:
        raise RuntimeError("no device left for Whisper")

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


def _run(data: np.ndarray, language: str | None, words: str = ""):
    segs, info = _whisper.transcribe(
        data,
        language=language,
        hotwords=words or None,
        beam_size=1,
        vad_filter=False,
        condition_on_previous_text=False,
        without_timestamps=True,
        temperature=0.0,  # one try: by itself it tries five times more on whatever is no clear speech, up to 4 s in which his next words wait (#89)
    )
    text = " ".join(s.text.strip() for s in segs if s.text).strip()
    detected = str(getattr(info, "language", "") or "")
    prob = float(getattr(info, "language_probability", 0.0) or 0.0)
    return text, detected, prob


def transcribe_audio(data: np.ndarray, words: str = "") -> dict:
    """One Whisper pass when the detected language stands; a second, Korean, pass only when the
    first was not Korean with enough confidence (a short clip is often taken for another language)."""
    t0 = time.time()
    with _whisper_lock:
        waited = time.time() - t0
        text, detected, prob = _run(data, None, words)
        final_lang = detected
        fallback = False
        passes = 1
        if not (detected == "ko" and prob >= 0.5) and (detected not in ("ko", "en") or prob < 0.5 or not text):
            fallback = True
            final_lang = "ko"
            text, _, _ = _run(data, "ko", words)
            passes = 2
        infer = time.time() - t0 - waited
    tag = "ko-KR" if final_lang == "ko" else "en-US"
    return {
        "text": text,
        "language": final_lang,
        "language_tag": tag,
        "language_probability": prob,
        "detected_language": detected,
        "fallback_language": fallback,
        "passes": passes,
        "wait_ms": int(waited * 1000),
        "infer_ms": int(infer * 1000),
        "latency_ms": int((time.time() - t0) * 1000),
    }


class Handler(BaseHTTPRequestHandler):
    server_version = "velody-voice/0.3"

    def log_message(self, fmt, *args):
        if "200" not in (fmt % args) or self.path != "/transcribe":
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
            res = transcribe_audio(data, str(body.get("words") or "")[:300])
            res["ok"] = True
            res["duration_s"] = round(duration, 3)
            res["model"] = STT_MODEL_NAME
            print(
                f"stt dur={duration:.2f}s wait={res['wait_ms']}ms infer={res['infer_ms']}ms "
                f"passes={res['passes']} lang={res['language']} fb={int(res['fallback_language'])} "
                + (f"{len(res['text'])} characters" if body.get("private") else f"text={res['text'][:80]!r}"),
                flush=True,
            )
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
