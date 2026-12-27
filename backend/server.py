#!/usr/bin/env python3
"""velody bridge server.

Small HTTP bridge on 0.0.0.0:8120 beside the Rex server. The full-duplex
conversation runs in voice_gateway.py on :8121; this bridge serves:

- GET /health   dependency health (rex, llm, tts, haru, voice, gateway)
- GET /media/<id> cached music tracks (range-enabled)
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import time
import urllib.request
from http.client import HTTPException
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import media_route
import model_choice

REX = shutil.which("rex") or "/home/feel_so_good/.local/bin/rex"
LLM_HEALTH = os.environ.get("VELODY_LLM_HEALTH", "http://127.0.0.1:10100/healthz")
VOICE_HEALTH_URL = os.environ.get("VELODY_VOICE_HEALTH", "http://127.0.0.1:8130/health")
TTS_BASE = os.environ.get("VELODY_TTS_URL", "http://127.0.0.1:18765").rstrip("/")
HARU_HEALTH = os.environ.get("VELODY_HARU_HEALTH", "http://127.0.0.1:8110/health")
GATEWAY_HEALTH = os.environ.get("VELODY_GATEWAY_HEALTH", "http://127.0.0.1:8121/health")
DEFAULT_HOST = os.environ.get("VELODY_HOST", "0.0.0.0")
DEFAULT_PORT = int(os.environ.get("VELODY_PORT", "8120"))


class RexError(RuntimeError):
    pass


# ---------------------------------------------------------------------------
# small helpers


def run_rex(args: list[str], timeout: float = 20.0):
    env = dict(os.environ)
    env["NO_COLOR"] = "1"
    try:
        p = subprocess.run([REX, *args], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=timeout, env=env)
    except subprocess.TimeoutExpired as e:
        raise RexError(f"rex {' '.join(args[:3])} timed out after {timeout:.0f}s") from e
    if p.returncode != 0:
        msg = (p.stderr or p.stdout or "").strip()
        raise RexError(msg[:800] or f"rex exited {p.returncode}")
    out = p.stdout.strip()
    if not out:
        return None
    try:
        return json.loads(out)
    except json.JSONDecodeError:
        return out


def http_ok(url: str, timeout: float = 2.0) -> bool:
    try:
        with urllib.request.urlopen(url, timeout=timeout) as r:
            return 200 <= r.status < 300
    except (OSError, HTTPException):
        return False


def voice_ok() -> bool:
    try:
        with urllib.request.urlopen(VOICE_HEALTH_URL, timeout=2.0) as r:
            data = json.loads(r.read().decode("utf-8"))
        return bool(data.get("ok"))
    except (OSError, HTTPException, ValueError):
        return False


# ---------------------------------------------------------------------------
# HTTP server


class Handler(BaseHTTPRequestHandler):
    server_version = "velody-bridge/0.2"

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

    def do_GET(self):
        if self.path == "/health":
            rex_ok = True
            try:
                run_rex(["ls", "--json"], timeout=8)
            except Exception:  # noqa: BLE001  whatever it is, rex does not answer: that is what is told
                rex_ok = False
            self._send(
                200,
                {
                    "ok": True,
                    "rex": rex_ok,
                    "llm": http_ok(LLM_HEALTH),
                    "llm_model": model_choice.chosen("mind"),
                    "voice": voice_ok(),
                    "tts": http_ok(TTS_BASE + "/health"),
                    "haru": http_ok(HARU_HEALTH),
                    "gateway": http_ok(GATEWAY_HEALTH),
                },
            )
            return
        if media_route.handle(self, self.path):
            return
        self._send(404, {"ok": False, "error": "not found"})

    def do_POST(self):
        try:
            length = int(self.headers.get("Content-Length") or "0")
            if 0 < length <= 1024 * 1024:
                self.rfile.read(length)
        except (OSError, ValueError):
            pass
        self._send(404, {"ok": False, "error": "not found"})


def main():
    host = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_HOST
    port = int(sys.argv[2]) if len(sys.argv) > 2 else DEFAULT_PORT
    srv = ThreadingHTTPServer((host, port), Handler)
    print(f"velody bridge listening on http://{host}:{port}", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
