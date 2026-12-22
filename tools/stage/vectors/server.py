"""Turns pictures into drawings on GPU 0: POST /trace {"path", "parts": [names], "tag"} -> svg.

The models only say what is where (SAM 3.1: the named things; Depth Anything V2: what lies behind what); the drawing itself is
made by tracer.py. Loopback only.
"""
from __future__ import annotations

import json
import logging
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import numpy as np
import torch
from PIL import Image
from transformers import AutoImageProcessor, AutoModelForDepthEstimation, Sam3Model, Sam3Processor

import tracer

log = logging.getLogger("vectors")
SEER, DEPTH = "unsloth/sam3.1", "depth-anything/Depth-Anything-V2-Small-hf"
SIZE = 1280  # px of the longer side: what a phone screen can show of a picture
MOST = 40  # parts in all: beyond that the most numerous kind (raindrops, leaves) stays one part together


class Eyes:
    def __init__(self) -> None:
        self.seer = Sam3Model.from_pretrained(SEER, dtype=torch.bfloat16).to("cuda").eval()
        self.reader = Sam3Processor.from_pretrained(SEER)
        self.gauge = AutoModelForDepthEstimation.from_pretrained(DEPTH, dtype=torch.float32).to("cuda").eval()
        self.scaler = AutoImageProcessor.from_pretrained(DEPTH)
        self.one = threading.Lock()

    @torch.inference_mode()
    def look(self, picture: Image.Image, names: list[str]) -> tuple[list[tracer.Part], np.ndarray]:
        with self.one:
            size = picture.size[::-1]
            kinds = []
            if names:
                view = self.reader(images=picture, return_tensors="pt").to("cuda", torch.bfloat16)
                seen = self.seer.get_vision_features(pixel_values=view.pixel_values)
            for name in names:
                found = self.seer(vision_embeds=seen, **self.reader(text=name, return_tensors="pt").to("cuda"))
                found = self.reader.post_process_instance_segmentation(found, threshold=0.5, mask_threshold=0.5, target_sizes=[size])
                kinds.append(found[0]["masks"].bool())
            while sum(map(len, kinds)) > MOST:
                k = max(range(len(kinds)), key=lambda k: len(kinds[k]))
                kinds[k] = kinds[k].any(0, keepdim=True)
            parts = [tracer.Part(name, mask) for name, masks in zip(names, kinds, strict=True) for mask in masks.cpu().numpy()]
            depth = self.gauge(**self.scaler(images=picture, return_tensors="pt").to("cuda")).predicted_depth
            depth = torch.nn.functional.interpolate(depth[None], size=size, mode="bilinear")[0, 0]
            depth = (depth - depth.min()) / (depth.max() - depth.min()).clamp(min=1e-6)
            return parts, depth.cpu().numpy()


def drawing(eyes: Eyes, path: Path, names: list[str], tag: str) -> str:
    t0 = time.monotonic()
    picture = Image.open(path)
    picture.thumbnail((SIZE, SIZE), Image.Resampling.LANCZOS)
    alpha = np.array(picture.convert("RGBA").getchannel("A")) if picture.has_transparency_data else None
    picture = picture.convert("RGB")
    if alpha is not None and alpha.max() < 128:
        raise ValueError(f"{path.name} is empty")
    parts, near = eyes.look(picture, names)
    t1 = time.monotonic()
    svg = tracer.trace(np.array(picture), alpha, parts, near, tag)
    log.info("%s: seen in %.2fs, drawn in %.2fs, %d shapes, %d bytes", path.name, t1 - t0, time.monotonic() - t1,
             svg.count("<path") + svg.count("<circle"), len(svg))
    return svg


class Handler(BaseHTTPRequestHandler):
    eyes: Eyes
    drawers = ThreadPoolExecutor(3)

    def do_POST(self) -> None:
        try:
            ask = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            body, status = self.drawers.submit(drawing, self.eyes, Path(ask["path"]), ask["parts"], ask["tag"]).result().encode(), 200
        except Exception:
            log.exception("no drawing")
            body, status = b"", 500
        self.send_response(status)
        self.send_header("Content-Type", "image/svg+xml")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_) -> None:
        pass


def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(message)s")
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8192
    Handler.eyes = Eyes()
    warm = np.zeros((96, 96, 3), np.uint8)  # compiles the loops and wakes the models before the first request
    warm[20:60, 20:60] = 200
    parts, near = Handler.eyes.look(Image.fromarray(warm), ["square"])
    tracer.trace(warm, np.full((96, 96), 255, np.uint8), parts, near, "w")
    torch.cuda.empty_cache()
    log.info("ready on %d", port)
    ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()


if __name__ == "__main__":
    main()
