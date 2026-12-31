"""Velody's eyes on a way (#349): what stands on the road before the phone's camera, how far, the lane lines, and the colour of a
traffic light. One small service on this machine alone (http://127.0.0.1:8132); the stage places what it finds (backend/stage/eyes.py).

    POST /see   a JPEG, X-Turn: degrees it is turned clockwise to stand upright -> {"size": [w, h], "objects": [{"kind", "score", "box", "depth",
                "light"}], "lanes": [[[u, v, depth], ...]], "thumb": base64 JPEG, 320 px wide}
    GET  /health

The models were chosen on 2026-12-27 on 60 frames of KITTI with their ground truth (docs/navigation.md has the numbers):
- ustc-community/dfine-medium-obj2coco (Apache 2.0) found 93 % of the vehicles and people, 82 % of what it found was one.
- depth-anything/Depth-Anything-V2-Metric-Outdoor-Small-hf (Apache 2.0) placed them with a median error of 12 %; the ground under them,
  reckoned from the camera's height, was as good only with the camera's pitch known to a fraction of a degree.
- YOLOP (MIT), its ONNX file, draws the lane lines, on the processor.

Nothing that it is given is kept. Everything goes on without this service: the map alone is shown then."""

from __future__ import annotations

import base64
import io
import json
import logging
import os
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import numpy as np
import onnxruntime
import torch
from PIL import Image
from transformers import AutoImageProcessor, AutoModelForDepthEstimation, AutoModelForObjectDetection

import reading

log = logging.getLogger("eyes")
PORT = int(os.environ.get("VELODY_EYES_PORT", "8132"))
DEVICES = os.environ.get("VELODY_EYES_DEVICE", "cuda:0,cpu").split(",")  # the first that has room
THINGS, THINGS_AT = "ustc-community/dfine-medium-obj2coco", "e82849660b18b6eab3fbcc88c9560d844d919ab4"
DEPTH, DEPTH_AT = "depth-anything/Depth-Anything-V2-Metric-Outdoor-Small-hf", "fd2c22027eaf20374204f14099b8341e1925ad39"
LANES = Path(os.environ.get("VELODY_EYES_LANES", Path.home() / ".local/share/velody/eyes/yolop-640-640.onnx"))  # install.sh brings it
SURE = 0.55
KINDS = {"car": "car", "truck": "truck", "bus": "bus", "motorbike": "motorcycle", "motorcycle": "motorcycle", "bicycle": "bicycle", "person": "person",
         "traffic light": "traffic_light", "stop sign": "stop_sign", "dog": "dog"}  # this detector says motorbike
LARGEST = 2_000_000  # bytes of a picture


class Eyes:
    def __init__(self, device: str):
        self.device = device
        self.lock = threading.Lock()  # one picture at a time
        began = time.monotonic()
        self.reads = AutoImageProcessor.from_pretrained(THINGS, revision=THINGS_AT)
        self.finds = AutoModelForObjectDetection.from_pretrained(THINGS, revision=THINGS_AT).to(device).eval()
        self.depth_reads = AutoImageProcessor.from_pretrained(DEPTH, revision=DEPTH_AT)
        self.measures = AutoModelForDepthEstimation.from_pretrained(DEPTH, revision=DEPTH_AT).to(device).eval()
        options = onnxruntime.SessionOptions()
        options.intra_op_num_threads = 4
        self.lanes = onnxruntime.InferenceSession(str(LANES), options, providers=["CPUExecutionProvider"])
        self.lines: list = []  # the last that were drawn; drawing them takes several pictures' time and they move slowly
        self.drawing = threading.Lock()
        log.info("ready on %s after %.0f s", device, time.monotonic() - began)

    def see(self, jpeg: bytes, turn: int) -> dict:
        picture = Image.open(io.BytesIO(jpeg)).convert("RGB")
        if turn % 360:
            picture = picture.rotate(-turn, expand=True)
        with self.lock, torch.inference_mode():
            found = self.finds(**self.reads(images=picture, return_tensors="pt").to(self.device))
            found = self.reads.post_process_object_detection(found, threshold=SURE, target_sizes=torch.tensor([picture.size[::-1]]))[0]
            depth = self.measures(**self.depth_reads(images=picture, return_tensors="pt").to(self.device)).predicted_depth
            depth = torch.nn.functional.interpolate(depth[None], size=picture.size[::-1], mode="bilinear")[0, 0].float().cpu().numpy()
        if self.drawing.acquire(blocking=False):
            threading.Thread(target=self._draw, args=(picture,), daemon=True).start()
        objects = []
        for score, label, box in zip(found["scores"].tolist(), found["labels"].tolist(), found["boxes"].tolist()):
            if not (kind := KINDS.get(self.finds.config.id2label[label])):
                continue
            x0, y0, x1, y1 = (round(v) for v in box)
            core = depth[y0 + (y1 - y0) // 4: y1 - (y1 - y0) // 4 + 1, x0 + (x1 - x0) // 4: x1 - (x1 - x0) // 4 + 1]
            if not core.size:
                continue
            thing = {"kind": kind, "score": round(score, 2), "box": [x0, y0, x1, y1], "depth": round(float(np.median(core)), 1)}
            if kind == "traffic_light" and (light := reading.light_colour(np.asarray(picture.crop((x0, y0, x1, y1))))):
                thing["light"] = light
            objects.append(thing)
        lanes = [[[u, v, round(float(depth[v, u]), 1)] for u, v in line] for line in self.lines if all(u < picture.width and v < picture.height for u, v in line)]
        small = picture.copy()
        small.thumbnail((320, 320))
        out = io.BytesIO()
        small.save(out, "JPEG", quality=60)
        return {"size": list(picture.size), "objects": objects, "lanes": lanes, "thumb": base64.b64encode(out.getvalue()).decode()}

    def _draw(self, picture: Image.Image) -> None:
        try:
            scale = 640 / max(picture.size)
            wide, high = round(picture.width * scale), round(picture.height * scale)
            board = Image.new("RGB", (640, 640), (114, 114, 114))
            left, top = (640 - wide) // 2, (640 - high) // 2
            board.paste(picture.resize((wide, high), Image.Resampling.BILINEAR), (left, top))
            pixels = (np.asarray(board, np.float32) / 255 - [0.485, 0.456, 0.406]) / [0.229, 0.224, 0.225]
            marked = self.lanes.run(["lane_line_seg"], {"images": pixels.transpose(2, 0, 1)[None].astype(np.float32)})[0][0]
            mask = Image.fromarray((marked[1] > marked[0])[top:top + high, left:left + wide])
            self.lines = reading.lane_lines(np.asarray(mask.resize(picture.size, Image.Resampling.NEAREST), bool))
        except Exception:  # noqa: BLE001 - the things on the road matter more than the lines
            log.exception("no lane lines")
        finally:
            self.drawing.release()


class Handler(BaseHTTPRequestHandler):
    eyes: Eyes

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
        if self.path != "/see" or not 0 < length <= LARGEST:
            return self._answer(404, {"error": "no such thing"})
        try:
            self._answer(200, self.eyes.see(self.rfile.read(length), int(self.headers.get("X-Turn") or 0)))
        except Exception as exc:  # noqa: BLE001 - one bad picture is not the end
            log.warning("not seen: %r", exc)
            self._answer(500, {"error": "not seen"})

    def log_message(self, *args):
        pass  # several pictures a second


def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(levelname)s %(message)s")
    for device in DEVICES:
        try:
            Handler.eyes = Eyes(device)
            break
        except torch.OutOfMemoryError:
            log.warning("no room on %s", device)
    else:
        raise SystemExit("no room on any of " + ", ".join(DEVICES))
    ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()


if __name__ == "__main__":
    main()
