"""Photo to 3D, resident on GPU 0 at 127.0.0.1:8189. Started with the Python of ~/llms/flito (see pack.py).

POST /solid   a photograph as the body; the answer is a stream of parts, each a length (uint32, little endian) and bytes:
              first the cut-out poster (transparent PNG), then the thing itself (GLB: Y up, facing +Z;
              asset.extras.pose = [yaw, pitch] in radians turns it as the photograph saw it).
              422 when the photo has no single subject. A stream that ends before the second part means the 3D failed.
GET  /health  200 when everything is loaded.
"""
from __future__ import annotations

import logging
import os
import struct
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HOME = Path.home() / "llms/flito"
os.environ.setdefault("CUDA_VISIBLE_DEVICES", "0")
os.environ.setdefault("PYTORCH_ALLOC_CONF", "expandable_segments:True")
os.environ["HF_HUB_OFFLINE"] = "1"
os.environ["TORCH_HOME"] = str(HOME / "torch")

import numpy as np
import torch

import mesh
import skin
from cutout import Cutter, NothingThere, framed, open_photo, poster
from maker import SIDE, Maker

log = logging.getLogger("solidmaker")
PORT = int(os.environ.get("SOLIDS_PORT", "8189"))
IDEAS = 3  # the unseen side is a guess; the best of a few guesses is much better than one


class Workshop:
    def __init__(self) -> None:
        self.cutter, self.maker = Cutter(), Maker()
        self.cutting, self.making = threading.Lock(), threading.Lock()  # a new poster does not wait for an older thing

    def cut(self, photo: bytes) -> np.ndarray:
        img = open_photo(photo)
        with self.cutting:
            return self.cutter.cut(img)

    def make(self, cut: np.ndarray) -> tuple[bytes, str]:
        with self.making:
            try:
                t = [time.monotonic()]

                def lap() -> None:
                    torch.cuda.synchronize()
                    t.append(time.monotonic())

                small = torch.from_numpy(framed(cut, SIDE)).cuda()
                ideas = self.maker.imagine(small, IDEAS)
                lap()
                shape = self.maker.best(ideas)
                lap()
                shape = mesh.lighten(shape)
                lap()
                small[..., :3] *= small[..., 3:]
                shape, normals, texture, uv, seen, pose, off = skin.dress(shape, framed(cut, skin.TEXTURE), small)
                lap()
                data = mesh.glb(shape, normals, texture, uv, seen, pose)
                lap()
                return data, "imagine %.2f shape %.2f lighten %.2f dress %.2f pack %.2f" % tuple(b - a for a, b in zip(t, t[1:])) + f", {len(shape.faces)} faces, off {off:.3f}"
            finally:
                torch.cuda.empty_cache()  # the neighbours on this GPU need the room between two photos


class Handler(BaseHTTPRequestHandler):
    shop: Workshop

    def answer(self, status: int, body: bytes = b"") -> None:
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self) -> None:
        self.answer(200 if self.path == "/health" else 404)

    def do_POST(self) -> None:
        if self.path != "/solid":
            return self.answer(404)
        photo = self.rfile.read(int(self.headers["Content-Length"]))
        t0 = time.monotonic()
        try:
            cut = self.shop.cut(photo)
        except NothingThere as exc:
            return self.answer(422, str(exc).encode())
        except OSError as exc:  # PIL: not a picture
            return self.answer(400, str(exc).encode())
        self.send_response(200)
        self.end_headers()
        self.part(poster(cut))
        t1 = time.monotonic()
        try:
            data, how = self.shop.make(cut)
        except Exception:
            log.exception("no 3D from this photo")
            return
        self.part(data)
        log.info("poster %.2fs, thing %.2fs, %.1f MB (%s)", t1 - t0, time.monotonic() - t0, len(data) / 1e6, how)

    def part(self, data: bytes) -> None:
        self.wfile.write(struct.pack("<I", len(data)) + data)
        self.wfile.flush()

    def log_message(self, *_: object) -> None:
        pass


def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(levelname)s %(message)s", stream=sys.stdout)
    t0 = time.monotonic()
    Handler.shop = shop = Workshop()
    y, x = np.mgrid[-1:1:512j, -1:1:512j]
    ball = np.dstack([np.clip(np.stack([0.9 - x / 3, 0.5 - y / 3, 0.4 + x / 3], -1), 0, 1), (x * x + y * y < 0.6)]).astype(np.float32)
    try:
        shop.make(ball)  # the first run compiles kernels
    except ValueError:
        log.warning("the warm-up ball did not take shape")
    log.info("ready after %.0fs on :%d, %.1f GB on the GPU", time.monotonic() - t0, PORT, torch.cuda.memory_allocated() / 1e9)
    ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()


if __name__ == "__main__":
    main()
