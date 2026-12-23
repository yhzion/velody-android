# /// script
# requires-python = "==3.12.*"
# dependencies = ["onnxruntime-gpu[cuda,cudnn]==1.32.0", "opencv-python-headless", "numpy"]
# ///
"""Velody's eye for dancers: follows one of them through a video and reads the body, 133 points a picture.

One process per song: it reads JSON requests line by line on stdin, answers in rows of JSON on stdout, and gives the graphics memory back
by ending with its input. {"video", "windows": [[from, to], ...], "out": folder} -> {"window", "file", "people", "dancer", "seen", "took"}
for every window, in the order asked, so that what matters most is read first; then {"done"}. {"pictures": [file, ...]} is answered by
{"boxes": [[[x0, y0, x1, y1] of everybody, in shares of the picture], ...]}. A file has t, xy (pixels), z (metres, coarse), score, box; beside it lie
small pictures of the dancer, named by their hundredths of a second, and of each hand that is seen: <hundredths>-<112 for the right hand of the
dancer, 91 for the left>.png.

It lives in ~/.local/share/velody/dance, installed (and repaired) by
  uv venv --allow-existing --python 3.12 ~/.local/share/velody/dance/venv
  uv pip install --python ~/.local/share/velody/dance/venv/bin/python -r backend/stage/dance_watch.py
  ~/.local/share/velody/dance/venv/bin/python backend/stage/dance_watch.py --install
Models: YOLOX-m (HumanArt) and RTMW3D-x of OpenMMLab's MMPose, both Apache License 2.0."""
from __future__ import annotations

import io
import json
import os
import sys
import threading
import time
import urllib.request
import zipfile
from collections import deque
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import cv2
import numpy as np

HOME = Path(os.environ.get("VELODY_DANCE", Path.home() / ".local/share/velody/dance"))
MODELS = {
    "people.onnx": "https://download.openmmlab.com/mmpose/v1/projects/rtmposev1/onnx_sdk/yolox_m_8xb8-300e_humanart-c2c7a14a.zip",
    "body.onnx": "https://huggingface.co/Soykaf/RTMW3D-x/resolve/main/onnx/rtmw3d-x_8xb64_cocktail14-384x288-b0a0eab7_20240626.onnx"}
FPS = 30  # of the body
LOOK = 6  # people are looked for in every sixth picture; between two of them they move on straight lines
CARD = 3 << 30  # bytes that a model may take of the graphics card
THREADS = 4
KEPT_S = 30.0  # a window as long as that is kept in memory, 2.6 GB of pictures; a longer one is read from the video twice
VOICE = int(os.environ.get("VELODY_DANCE_VOICE", "18765"))  # the port of the server that speaks, on the same card
PAINTER = "http://127.0.0.1:8188/queue"  # and of the one that paints the pictures of the stage
unspoken, unpainted = threading.Event(), threading.Event()  # set while nothing is
unspoken.set()
unpainted.set()
MEAN, STD = np.array([123.675, 116.28, 103.53], np.float32), np.array([58.395, 57.12, 57.375], np.float32)
W, H = 288, 384  # of the picture that the body is read from
Z_RANGE = 2.1744869


def install() -> None:
    (HOME / "models").mkdir(parents=True, exist_ok=True)
    for name, url in MODELS.items():
        target = HOME / "models" / name
        if target.is_file():
            continue
        data = urllib.request.urlopen(url, timeout=600).read()
        if url.endswith(".zip"):
            with zipfile.ZipFile(io.BytesIO(data)) as z:
                data = z.read(next(n for n in z.namelist() if n.endswith(".onnx")))
        part = target.with_suffix(".part")
        part.write_bytes(data)
        part.rename(target)
        print(target, len(data) >> 20, "MB")


def network(name: str):
    import onnxruntime as ort
    ort.preload_dlls()
    options = ort.SessionOptions()
    options.log_severity_level = 3
    options.intra_op_num_threads = 2
    net = ort.InferenceSession(str(HOME / "models" / name), options, providers=[
        ("CUDAExecutionProvider", {"gpu_mem_limit": CARD, "arena_extend_strategy": "kSameAsRequested", "cudnn_conv_algo_search": "HEURISTIC"}), "CPUExecutionProvider"])
    entry = net.get_inputs()[0].name
    return lambda x: net.run(None, {entry: x})


# ------------------------------------------------------------------ who is there

def spoken(port: int, table: str = "/proc/net/tcp") -> bool:
    """Whether somebody is connected to the server that speaks. It says a sentence at a time and closes, so that is while it speaks."""
    with open(table) as f:
        return any(row[1].endswith(f":{port:04X}") and row[3] == "01" for row in map(str.split, f))


def painted() -> bool:
    with urllib.request.urlopen(PAINTER, timeout=2) as r:
        return bool(json.load(r)["queue_running"])


def give_way(ask, pause: float, still: threading.Event, most: float = 8.0) -> None:
    """The voice and the pictures come first: beside this work she began to speak a quarter of a second later, and a picture took a
    quarter longer. What is busy for longer than `most` hangs, or is no sentence and no picture, and is not waited for."""
    since = None
    while True:
        try:
            busy = ask()
        except (OSError, ValueError, KeyError):
            busy = False
        since = (since or time.monotonic()) if busy else None
        (still.clear if busy and time.monotonic() - since < most else still.set)()
        time.sleep(pause)


def quiet() -> None:
    unspoken.wait()
    unpainted.wait()


def boxes_in(picture: np.ndarray, people) -> np.ndarray:
    """x0 y0 x1 y1 of everybody in it, clear ones only."""
    k = min(640 / picture.shape[0], 640 / picture.shape[1])
    small = cv2.resize(picture, None, fx=k, fy=k)
    padded = np.full((640, 640, 3), 114, np.uint8)
    padded[:small.shape[0], :small.shape[1]] = small
    quiet()
    found, kind = people(padded.transpose(2, 0, 1)[None].astype(np.float32))
    found = found[0][(kind[0] == 0) & (found[0][:, 4] > 0.35)] if len(found[0]) else np.zeros((0, 5))
    return found[:, :4] / k


def overlap(a: np.ndarray, b: np.ndarray) -> float:
    w, h = min(a[2], b[2]) - max(a[0], b[0]), min(a[3], b[3]) - max(a[1], b[1])
    if w <= 0 or h <= 0:
        return 0.0
    return w * h / min((a[2] - a[0]) * (a[3] - a[1]), (b[2] - b[0]) * (b[3] - b[1]))


def colours(picture: np.ndarray, box: np.ndarray) -> np.ndarray:
    """What somebody wears: hue and brightness of the middle of the box."""
    x0, y0, x1, y1 = box
    part = picture[int(max(0, y0 + 0.15 * (y1 - y0))): int(y0 + 0.75 * (y1 - y0)), int(max(0, x0 + 0.25 * (x1 - x0))): int(x0 + 0.75 * (x1 - x0))]
    if part.size < 100:
        return np.zeros(192, np.float32)
    h = cv2.calcHist([cv2.cvtColor(part, cv2.COLOR_BGR2HSV)], [0, 1, 2], None, [8, 4, 6], [0, 180, 0, 256, 0, 256]).ravel()
    return np.sqrt(h / max(1.0, h.sum()))


class Track:
    def __init__(self, i: int, box: np.ndarray, worn: np.ndarray):
        self.at, self.boxes, self.worn, self.free = [i], [box], worn, []

    def cost(self, i: int, box: np.ndarray, worn: np.ndarray) -> float:
        last = self.boxes[-1]
        if len(self.boxes) > 1 and i - self.at[-1] <= 2:
            last = last + (last - self.boxes[-2]) * 0.6
        size = max(last[3] - last[1], 1.0)
        way = np.hypot(*((box[:2] + box[2:] - last[:2] - last[2:]) / 2)) / size
        return way / (1 + 0.5 * (i - self.at[-1] - 1)) + 0.9 * (1 - float(self.worn @ worn)) + abs(np.log((box[3] - box[1]) / size)) * 0.5

    def add(self, i: int, box: np.ndarray, worn: np.ndarray, alone: bool) -> None:
        self.at.append(i)
        self.boxes.append(box)
        if alone:  # two in one box wear the colours of both
            self.worn = self.worn * 0.9 + worn * 0.1


def follow(looks: list[tuple[np.ndarray, list[np.ndarray]]], shape: tuple[int, int]) -> tuple[list[Track], Track | None]:
    """Everybody's way through the window, and the one who is seen best: whole, large, in the middle, with nobody before them."""
    tracks: list[Track] = []
    for i, (boxes, worn) in enumerate(looks):
        open_ = [t for t in tracks if i - t.at[-1] <= 12]
        pairs = sorted((t.cost(i, b, worn[n]), k, n) for k, t in enumerate(open_) for n, b in enumerate(boxes))
        taken_t, taken_b = set(), set()
        for cost, k, n in pairs:
            if cost > 0.75 or k in taken_t or n in taken_b:
                continue
            alone = all(overlap(boxes[n], b) < 0.2 for m, b in enumerate(boxes) if m != n)
            open_[k].add(i, boxes[n], worn[n], alone)
            open_[k].free.append(alone)
            taken_t.add(k)
            taken_b.add(n)
        tracks += [Track(i, b, worn[n]) for n, b in enumerate(boxes) if n not in taken_b]
    h, w = shape

    def seen(t: Track) -> float:
        total = 0.0
        for box, alone in zip(t.boxes, [True, *t.free]):
            tall = (box[3] - box[1]) / h
            whole = box[3] < h * 0.995 and box[1] > h * 0.005
            middle = 1 - abs((box[0] + box[2]) / 2 / w - 0.5)
            total += min(tall, 0.7) * (1.0 if whole else 0.35) * middle * (1.0 if alone else 0.55)
        return total / max(1, len(looks))
    return tracks, max(tracks, key=seen, default=None) if tracks else None


# ------------------------------------------------------------------ the body

def cut_out(picture: np.ndarray, box: np.ndarray) -> tuple[np.ndarray, np.ndarray, float]:
    cx, cy = (box[0] + box[2]) / 2, (box[1] + box[3]) / 2
    w, h = (box[2] - box[0]) * 1.25, (box[3] - box[1]) * 1.25
    k = max(w / W, h / H)  # pixels of the video per pixel of the cut
    m = np.array([[1 / k, 0, W / 2 - cx / k], [0, 1 / k, H / 2 - cy / k]])
    return cv2.warpAffine(picture, m, (W, H), flags=cv2.INTER_LINEAR), np.array([cx - k * W / 2, cy - k * H / 2]), k


def read_body(answer: list[np.ndarray], corner: np.ndarray, k: float) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    def peak(heat: np.ndarray) -> np.ndarray:
        """The place of the maximum, finer than a step."""
        i = heat.argmax(1)
        j = np.clip(i, 1, heat.shape[1] - 2)
        r = np.arange(len(heat))
        a, b, c = heat[r, j - 1], heat[r, j], heat[r, j + 1]
        return j + np.clip((a - c) / (2 * (a - 2 * b + c) - 1e-6), -0.5, 0.5)
    x, y, z = (v[0] for v in answer)
    xy = np.stack([peak(x), peak(y)], 1) / 2 * k + corner
    return xy, (z.argmax(1) / 2 / (H / 2 if z.shape[1] == 2 * H else W / 2) - 1) * Z_RANGE, np.minimum(x.max(1), y.max(1))


def pictures(cap: cv2.VideoCapture, first: int, count: int, step: int):
    """Every `step`th picture of a window, 720 lines tall at most."""
    cap.set(cv2.CAP_PROP_POS_FRAMES, first)
    for n in range(count):
        if not cap.grab():
            return
        if n % step:
            continue
        ok, picture = cap.retrieve()
        if not ok:
            return
        if picture.shape[0] > 720:
            picture = cv2.resize(picture, None, fx=720 / picture.shape[0], fy=720 / picture.shape[0], interpolation=cv2.INTER_AREA)
        yield picture


def watch(video: str, windows: list, out: Path, people, body, pool: ThreadPoolExecutor) -> None:
    cap = cv2.VideoCapture(video)
    rate = cap.get(cv2.CAP_PROP_FPS) or 30
    step = max(1, round(rate / FPS))
    out.mkdir(parents=True, exist_ok=True)
    for a, b in windows:
        t0 = time.monotonic()
        cap.set(cv2.CAP_PROP_POS_FRAMES, max(0, round(a * rate)))
        begin = cap.get(cv2.CAP_PROP_POS_FRAMES) / rate
        pace = rate / step
        window = max(0, round(a * rate)), int((b - a) * rate), step
        # Who the dancer is shows only at the end of a window. A short one is kept until then; two minutes would be 12 GB, so a long one is read twice.
        kept, looks, n, size = [] if b - a <= KEPT_S else None, [], 0, (0, 0)
        for picture in pictures(cap, *window):
            if n % LOOK == 0:
                boxes = boxes_in(picture, people)
                looks.append((boxes, [colours(picture, box) for box in boxes]))
            if kept is not None:
                kept.append(picture)
            n, size = n + 1, picture.shape[:2]
        if not n:
            print(json.dumps({"window": [a, b], "file": None}), flush=True)
            continue
        tracks, who = follow(looks, size)
        if who is None:
            print(json.dumps({"window": [a, b], "file": None}), flush=True)
            continue
        at = np.array(who.at) * LOOK
        steps = np.arange(n)
        box = np.stack([np.interp(steps, at, [q[c] for q in who.boxes]) for c in range(4)], 1)
        there = np.interp(steps, at, np.ones(len(at)), 0, 0) > 0
        gaps = [(x, y) for x, y in zip(at, at[1:]) if y - x > 3 * LOOK]
        for x, y in gaps:
            there[x + 1: y] = False
        xy, z, score = np.zeros((n, 133, 2)), np.zeros((n, 133)), np.zeros((n, 133))

        def prepare(i: int, picture: np.ndarray):
            cut, corner, k = cut_out(picture, box[i])
            x = ((cut[..., ::-1].astype(np.float32) - MEAN) / STD).transpose(2, 0, 1)[None]
            if i % 3 == 0:
                cv2.imwrite(str(out / f"{round((begin + i / pace) * 100):06d}.jpg"), cv2.resize(cut, (192, 256)), [cv2.IMWRITE_JPEG_QUALITY, 80])
            return i, picture, x, corner, k
        ahead: deque = deque()
        todo = ((i, picture) for i, picture in zip(range(n), pictures(cap, *window) if kept is None else kept) if there[i])
        while True:
            while len(ahead) < 12 and (one := next(todo, None)) is not None:
                ahead.append(pool.submit(prepare, *one))
            if not ahead:
                break
            i, picture, x, corner, k = ahead.popleft().result()
            quiet()
            xy[i], z[i], score[i] = read_body(body(x), corner, k)
            if i % 3 == 0:
                for first in (91, 112):
                    if np.median(score[i, first: first + 21]) > 0.45:
                        hand = xy[i, first: first + 21]
                        middle, half = (hand.max(0) + hand.min(0)) / 2, max(16.0, float(np.ptp(hand, axis=0).max()) * 0.85)
                        part = cv2.warpAffine(picture, np.array([[56 / half, 0, 56 - middle[0] * 56 / half], [0, 56 / half, 56 - middle[1] * 56 / half]]), (112, 112), flags=cv2.INTER_CUBIC)
                        cv2.imwrite(str(out / f"{round((begin + i / pace) * 100):06d}-{first}.png"), part)
        file = out / f"{round(begin * 100):06d}.npz"
        np.savez(file, t=begin + steps / pace, xy=xy.astype(np.float32), z=z.astype(np.float32), score=score.astype(np.float32), box=box.astype(np.float32), size=size)
        crowd = [len(l[0]) for l in looks]
        print(json.dumps({"window": [a, b], "file": str(file), "people": float(np.median(crowd)), "dancer": [round(float(v)) for v in np.median(box, 0)],
                          "seen": round(float(there.mean() * np.median(score[there][:, :23])), 3) if there.any() else 0.0,
                          "whole": round(float((score[:, 15:17].min(1) > 0.4).mean()), 3),
                          "back": round(float((xy[there][:, 5, 0] < xy[there][:, 6, 0]).mean()), 3) if there.any() else 0.0,  # how long the left shoulder is on the left
                          "took": round(time.monotonic() - t0, 1)}), flush=True)


if __name__ == "__main__":
    if "--install" in sys.argv:
        install()
    else:
        t = time.monotonic()
        threading.Thread(target=give_way, args=(lambda: spoken(VOICE), 0.03, unspoken), daemon=True).start()
        threading.Thread(target=give_way, args=(painted, 0.06, unpainted), daemon=True).start()
        with ThreadPoolExecutor(THREADS) as threads:
            nets = list(threads.map(network, MODELS))
            print(json.dumps({"loaded": round(time.monotonic() - t, 1)}), flush=True)
            for line in sys.stdin:
                ask = json.loads(line)
                if "pictures" in ask:
                    out = []
                    for name in ask["pictures"]:
                        picture = cv2.imread(name)
                        out.append([] if picture is None else np.round(boxes_in(picture, nets[0]) / np.tile(picture.shape[1::-1], 2), 3).tolist())
                    print(json.dumps({"boxes": out}), flush=True)
                    continue
                try:
                    watch(ask["video"], ask["windows"], Path(ask["out"]), *nets, threads)
                    print(json.dumps({"done": ask["video"]}), flush=True)
                except Exception as why:  # noqa: BLE001  another video may do
                    print(json.dumps({"done": ask["video"], "error": repr(why)[:300]}), flush=True)
