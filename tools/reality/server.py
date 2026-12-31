"""Velody's reality view (#480): the surroundings in 3D, made of what the phone's camera sees on a way. One small service on this
machine alone (http://127.0.0.1:8133); the stage asks it (backend/stage/eyes.py) and the page builds the surface (web/surface.js).

    POST /surface  a JPEG, X-Turn: degrees it is turned clockwise to stand upright, X-Focal: the focal length of the upright picture
                   in pixels (without it the model guesses) -> {"columns", "rows", "focal": of the grid, "down", "height",
                   "depth": base64 of 16-bit centimetres, line by line, "picture": base64 JPEG, the upright picture}
    GET  /health

The model was chosen on 2026-12-31 on 30 frames of a Tokyo drive with their LiDAR (docs/navigation.md has the numbers):
MoGe-2 ViT-S (MIT at the pinned revision) puts each pixel in metres, with the true focal length 5.5 % off at the median.

Nothing that it is given is kept. Everything goes on without this service: the map with the simple figures stands then."""

from __future__ import annotations

import base64
import io
import json
import logging
import math
import os
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import torch
from moge.model.v2 import MoGeModel
from PIL import Image

import geometry

log = logging.getLogger("reality")
PORT = int(os.environ.get("VELODY_REALITY_PORT", "8133"))
DEVICES = os.environ.get("VELODY_REALITY_DEVICE", "cuda:0,cpu").split(",")  # the first that has room
MODEL, MODEL_AT = "Ruicheng/moge-2-vits-normal", "679230677b4d282c6f304189a93e98e14f085902"
SIDE = 640  # pixels of the longer side of the picture that is looked at
SENT = 480  # and of the one that is sent on to be laid over the surface
DETAIL = 5  # MoGe's resolution level, 0 to 9
LARGEST = 2_000_000  # bytes of a picture


class Reality:
    def __init__(self, device: str):
        self.device = device
        self.lock = threading.Lock()  # one picture at a time
        began = time.monotonic()
        self.model = MoGeModel.from_pretrained(MODEL, revision=MODEL_AT).to(device).eval()
        log.info("ready on %s after %.0f s", device, time.monotonic() - began)

    def surface(self, jpeg: bytes, turn: int, focal: float | None) -> dict:
        picture = Image.open(io.BytesIO(jpeg)).convert("RGB")
        if turn % 360:
            picture = picture.rotate(-turn, expand=True)
        if (scale := SIDE / max(picture.size)) < 1:
            picture = picture.resize((round(picture.width * scale), round(picture.height * scale)), Image.Resampling.BILINEAR)
            focal = focal and focal * scale
        columns, rows = geometry.grid(*picture.size)
        with self.lock, torch.inference_mode():
            pixels = torch.frombuffer(bytearray(picture.tobytes()), dtype=torch.uint8).view(picture.height, picture.width, 3)
            found = self.model.infer(
                pixels.permute(2, 0, 1).to(self.device).float() / 255,
                resolution_level=DETAIL,
                fov_x=math.degrees(2 * math.atan(picture.width / 2 / focal)) if focal else None,
                use_fp16=self.device != "cpu",
            )
            depth = torch.nn.functional.interpolate(found["depth"][None, None].float(), size=(rows, columns), mode="nearest-exact")[0, 0].cpu().numpy()
        focal_grid = columns * (focal / picture.width if focal else float(found["intrinsics"][0, 0]))
        down, height = geometry.ground(depth, focal_grid)
        picture.thumbnail((SENT, SENT), Image.Resampling.BILINEAR)
        out = io.BytesIO()
        picture.save(out, "JPEG", quality=65)
        return {"columns": columns, "rows": rows, "focal": round(focal_grid, 2), "down": down, "height": height, "depth": geometry.packed(depth), "picture": base64.b64encode(out.getvalue()).decode()}


class Handler(BaseHTTPRequestHandler):
    reality: Reality

    def _answer(self, status: int, body: dict) -> None:
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self._answer(200, {"ok": True}) if self.path == "/health" else self._answer(404, {"error": "no such thing"})

    def do_POST(self):
        length = int(self.headers.get("Content-Length") or 0)
        if self.path != "/surface" or not 0 < length <= LARGEST:
            return self._answer(404, {"error": "no such thing"})
        try:
            focal = float(self.headers.get("X-Focal") or 0)
            self._answer(200, self.reality.surface(self.rfile.read(length), int(self.headers.get("X-Turn") or 0), focal if focal > 0 else None))
        except Exception as exc:  # noqa: BLE001 - one bad picture is not the end
            log.warning("not seen: %r", exc)
            self._answer(500, {"error": "not seen"})

    def log_message(self, *args):
        pass  # several pictures a second


def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(levelname)s %(message)s")
    for device in DEVICES:
        try:
            Handler.reality = Reality(device)
            break
        except torch.OutOfMemoryError:
            log.warning("no room on %s", device)
    else:
        raise SystemExit("no room on any of " + ", ".join(DEVICES))
    ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()


if __name__ == "__main__":
    main()
