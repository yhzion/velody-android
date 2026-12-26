# /// script
# requires-python = "==3.12.*"
# dependencies = ["onnxruntime-gpu[cuda,cudnn]==1.32.0", "opencv-python-headless", "numpy"]
# ///
"""Velody's eye for dancers: follows the one in the centre through a video and reads the body, 133 points a picture.

One process per song: it reads JSON requests line by line on stdin, answers in rows of JSON on stdout, and gives the graphics memory back
by ending with its input. All seconds are those of the pictures' own time stamps, counted from the first picture.
{"video", "windows": [[from, to], ...], "out": folder} -> {"window", "file", "people", "dancer", "seen", "whole", "back", "changes", "took"} for every
window, in the order asked, so that what matters most is read first; then {"done"}. Such a file has t, xy (pixels), z (metres, coarse), score, box, who
(the number of the dancer who is followed; another number is another dancer) and size; beside it lie small pictures of the dancer, named by their
hundredths of a second, and of each hand that is seen: <hundredths>-<112 for the right hand of the dancer, 91 for the left>.png.
{"surveys": [{"video", "spans": [[from, to], ...], "sheet": file}, ...]} -> {"surveys": [{"cuts", "shake", "sharp", "people", "seen", "whole", "back", "tall",
"size"} or null, ...]}: how well somebody can be read from each, by a look every other second, and a sheet of twelve pictures for whoever judges it.
{"pictures": [file, ...]} -> {"boxes": [[[x0, y0, x1, y1] of everybody, in shares of the picture], ...]}.
{"group": {"video", "out": file.npz, "span": [from, to] or nothing for all of it}} -> {"group": {"file", "frames", "shots", "tracks", "rows", "camera",
"crowded", "took"}} or {"group": {"file": null, "error"}}: everybody in a video that lies on this machine, and what its camera did (group_watch.py).

It lives in ~/.local/share/velody/dance, installed (and repaired) by
  uv venv --allow-existing --python 3.12 ~/.local/share/velody/dance/venv
  uv pip install --python ~/.local/share/velody/dance/venv/bin/python -r backend/stage/dance_watch.py
  ~/.local/share/velody/dance/venv/bin/python backend/stage/dance_watch.py --install
Models: YOLOX-m (HumanArt), RTMW3D-x and RTMPose-m (hand5) of OpenMMLab's MMPose, all Apache License 2.0. Who is who is told the way of
OC-SORT (Cao et al., CVPR 2023): by where somebody was last seen, not by where a guess has drifted to."""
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
MMPOSE = "https://download.openmmlab.com/mmpose/v1/projects/rtmposev1/onnx_sdk/"
MODELS = {  # another one of the same kind of answer needs a line here and nothing else: the size of its picture is read from it
    "people.onnx": MMPOSE + "yolox_m_8xb8-300e_humanart-c2c7a14a.zip",
    "body.onnx": "https://huggingface.co/Soykaf/RTMW3D-x/resolve/main/onnx/rtmw3d-x_8xb64_cocktail14-384x288-b0a0eab7_20240626.onnx",
    "hand.onnx": MMPOSE + "rtmpose-m_simcc-hand5_pt-aic-coco_210e-256x256-74fb594_20230320.zip"}
FPS = 30  # of the body
LOOK = 3  # people are looked for in every third picture; between two of them they move on straight lines
CARD = 3 << 30  # bytes that a model may take of the graphics card
THREADS = 4
PLENTY = 720  # lines of a picture that people and bodies are read from; hands are tiny, and read from all there are
VOICE = int(os.environ.get("VELODY_DANCE_VOICE", "18765"))  # the port of the server that speaks, on the same card
PAINTER = "http://127.0.0.1:8188/queue"  # and of the one that paints the pictures of the stage
unspoken, unpainted = threading.Event(), threading.Event()  # set while nothing is
unspoken.set()
unpainted.set()
MEAN, STD = np.array([123.675, 116.28, 103.53], np.float32), np.array([58.395, 57.12, 57.375], np.float32)
Z_RANGE = 2.1744869
HANDS = {91: (9, 7), 112: (10, 8)}  # first point of a hand: its wrist and elbow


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
        print(target, len(data) >> 20, "MB", file=sys.stderr)


class Network:
    def __init__(self, name: str):
        import onnxruntime as ort
        ort.preload_dlls()
        options = ort.SessionOptions()
        options.log_severity_level = 3
        options.intra_op_num_threads = 2
        self.net = ort.InferenceSession(str(HOME / "models" / name), options, providers=[
            ("CUDAExecutionProvider", {"gpu_mem_limit": CARD, "arena_extend_strategy": "kSameAsRequested", "cudnn_conv_algo_search": "HEURISTIC", "cudnn_conv_use_max_workspace": "0"}), "CPUExecutionProvider"])
        entry = self.net.get_inputs()[0]
        self.entry, (self.tall, self.wide) = entry.name, entry.shape[-2:]
        self.turn = threading.Lock()  # one at a time: two at once take twice the memory, and are no faster

    def __call__(self, x: np.ndarray) -> list[np.ndarray]:
        with self.turn:
            quiet()
            return self.net.run(None, {self.entry: x})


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


def boxes_in(picture: np.ndarray, people: Network) -> np.ndarray:
    """x0 y0 x1 y1 of everybody in it, clear ones only."""
    k = min(people.tall / picture.shape[0], people.wide / picture.shape[1])
    small = cv2.resize(picture, None, fx=k, fy=k)
    padded = np.full((people.tall, people.wide, 3), 114, np.uint8)
    padded[:small.shape[0], :small.shape[1]] = small
    found, kind = people(padded.transpose(2, 0, 1)[None].astype(np.float32))
    found = found[0][(kind[0] == 0) & (found[0][:, 4] > 0.35)] if len(found[0]) else np.zeros((0, 5))
    return found[:, :4] / k


def shared(a: np.ndarray, b: np.ndarray) -> float:
    return float(max(0.0, min(a[2], b[2]) - max(a[0], b[0])) * max(0.0, min(a[3], b[3]) - max(a[1], b[1])))


def area(a: np.ndarray) -> float:
    return float((a[2] - a[0]) * (a[3] - a[1]))


def overlap(a: np.ndarray, b: np.ndarray) -> float:
    """What share of the smaller one lies in the other."""
    return shared(a, b) / max(1e-6, min(area(a), area(b)))


def near(a: np.ndarray, b: np.ndarray) -> float:
    """How much two boxes are the same, each a third larger all around, so that somebody who jumps aside is still near."""
    a, b = (np.r_[q[:2] - (q[2:] - q[:2]) * 0.3, q[2:] + (q[2:] - q[:2]) * 0.3] for q in (a, b))
    both = shared(a, b)
    return both / max(1e-6, area(a) + area(b) - both)


def colours(picture: np.ndarray, box: np.ndarray) -> np.ndarray:
    """What somebody wears: hue and brightness of the middle of the box."""
    x0, y0, x1, y1 = box
    part = picture[int(max(0, y0 + 0.15 * (y1 - y0))): int(y0 + 0.75 * (y1 - y0)), int(max(0, x0 + 0.25 * (x1 - x0))): int(x0 + 0.75 * (x1 - x0))]
    if part.size < 100:
        return np.zeros(192, np.float32)
    h = cv2.calcHist([cv2.cvtColor(part, cv2.COLOR_BGR2HSV)], [0, 1, 2], None, [8, 4, 6], [0, 180, 0, 256, 0, 256]).ravel()
    return np.sqrt(h / max(1.0, h.sum()))


def pairs(worth: np.ndarray) -> list[tuple[int, int]]:
    """Who of the rows goes with whom of the columns so that they are worth most together (the Hungarian way); nobody for nothing."""
    if not worth.size:
        return []
    if worth.shape[0] > worth.shape[1]:
        return [(r, c) for c, r in pairs(worth.T)]
    n, m = worth.shape
    u, v, of, way = np.zeros(n + 1), np.zeros(m + 1), np.zeros(m + 1, int), np.zeros(m + 1, int)
    for i in range(1, n + 1):
        of[0], j = i, 0
        least, done = np.full(m + 1, np.inf), np.zeros(m + 1, bool)
        while of[j]:
            done[j] = True
            cost = np.r_[np.inf, -worth[of[j] - 1] - u[of[j]] - v[1:]]
            better = ~done & (cost < least)
            least[better], way[better] = cost[better], j
            next_ = int(np.where(done, np.inf, least).argmin())
            step = least[next_]
            u[of[done]] += step
            v[done] -= step
            least[~done] -= step
            j = next_
        while j:
            of[j] = of[way[j]]
            j = way[j]
    return [(of[j] - 1, j - 1) for j in range(1, m + 1) if of[j] and worth[of[j] - 1, j - 1] > 0]


LOST = 15  # looks after which somebody who comes back is somebody new


class Track:
    """One person's way through the looks. A small Kalman filter guesses the next box; who was hidden for a while is guessed anew from where
    they were seen before and after, not from where the filter had drifted to."""

    def __init__(self, i: int, box: np.ndarray, worn: np.ndarray):
        self.at, self.boxes, self.worn, self.free = [i], [box], worn, [True]
        self.x, self.v, self.p = box.astype(float), np.zeros(4), np.array([1.0, 0.0, 1.0])  # place, speed; how unsure both are: xx, xv, vv

    def _on(self) -> None:
        a, b, c = self.p
        self.x, self.p = self.x + self.v, np.array([a + 2 * b + c + 0.05, b + c, c + 0.05])

    def _seen(self, box: np.ndarray) -> None:
        a, b, c = self.p
        k, l = a / (a + 0.2), b / (a + 0.2)
        off = box - self.x
        self.x, self.v, self.p = self.x + k * off, self.v + l * off, np.array([(1 - k) * a, (1 - k) * b, c - l * b])

    def guess(self, i: int) -> np.ndarray:
        return self.x + self.v * (i - self.at[-1])

    def way(self, box: np.ndarray) -> float:
        """Whether this lies where they were going, -1 to 1."""
        back = self.boxes[-min(4, len(self.boxes))]
        went, goes = ((q[:2] + q[2:]) / 2 for q in (self.boxes[-1] - back, box - self.boxes[-1]))
        far = np.linalg.norm(went) * np.linalg.norm(goes)
        return float(went @ goes / far) if far > (0.05 * (box[3] - box[1])) ** 2 else 0.0

    def worth(self, i: int, box: np.ndarray, worn: np.ndarray, where: np.ndarray) -> float:
        close = near(where, box)
        ratio = (box[3] - box[1]) / max(1.0, self.boxes[-1][3] - self.boxes[-1][1])
        if close < 0.12 or not 0.55 < ratio < 1.8:
            return 0.0
        return max(0.0, close + 0.2 * self.way(box) + 0.8 * float(self.worn @ worn) - 0.6)

    def add(self, i: int, box: np.ndarray, worn: np.ndarray, alone: bool) -> None:
        last, gap = self.boxes[-1], i - self.at[-1]
        for n in range(1, gap + 1):
            self._on()
            self._seen(last + (box - last) * n / gap)
        self.at.append(i)
        self.boxes.append(box)
        self.free.append(alone)
        if alone:  # two in one box wear the colours of both
            self.worn = self.worn * 0.9 + worn * 0.1


def follow(looks: list[tuple[np.ndarray, list[np.ndarray]]]) -> list[Track]:
    """Everybody's way through the window: first by where they should be by now, then by where they were last seen."""
    tracks: list[Track] = []
    for i, (boxes, worn) in enumerate(looks):
        left, open_ = list(range(len(boxes))), [t for t in tracks if i - t.at[-1] <= LOST]
        for where in (lambda t: t.guess(i), lambda t: t.boxes[-1]):
            worth = np.array([[t.worth(i, boxes[n], worn[n], where(t)) for n in left] for t in open_]).reshape(len(open_), len(left))
            taken = [(open_[k], left[c]) for k, c in pairs(worth)]
            for t, n in taken:
                t.add(i, boxes[n], worn[n], all(overlap(boxes[n], b) < 0.2 for m, b in enumerate(boxes) if m != n))
            open_, left = [t for t in open_ if t not in [t for t, _ in taken]], [n for n in left if n not in [n for _, n in taken]]
        tracks += [Track(i, boxes[n], worn[n]) for n in left]
    return tracks


HANDOVER = 6.0  # what another dancer has to be better in the centre, summed over looks, before she is followed: 0.2 better for 3 s
GONE = 6  # looks for which somebody who is not seen is taken to be where they were


def central(box: np.ndarray, others: np.ndarray, shape: tuple[int, int]) -> float:
    """How much somebody is the one in the centre, 0 to 1: in the middle of the picture and of the group, in front, whole, with nobody before them."""
    h, w = shape
    middles = (others[:, 0] + others[:, 2]) / 2
    middle = (w / 2 + middles.mean()) / 2 if len(others) > 2 else w / 2
    reach = max(w * 0.25, float(np.ptp(middles)) / 2) if len(others) > 1 else w / 2
    central_ = max(0.0, 1 - abs((box[0] + box[2]) / 2 - middle) / reach)
    front = (box[3] - box[1]) / max(1e-6, float((others[:, 3] - others[:, 1]).max()))
    hidden = max((shared(box, o) / area(box) for o in others if o[3] > box[3] + 0.01 * h), default=0.0)
    whole = box[3] < h * 0.995 and box[1] > h * 0.005
    return (0.6 * central_ + 0.4 * front) * (1.0 if whole else 0.6) * (1 - 0.6 * hidden) * min(1.0, (box[3] - box[1]) / h / 0.25)


def centre(tracks: list[Track], looks: list[tuple[np.ndarray, list[np.ndarray]]], shape: tuple[int, int]) -> tuple[np.ndarray, np.ndarray]:
    """Whom to follow at every look, -1 for nobody, and the box. The best way through all looks: it changes from one dancer to another
    only for somebody who stays in the centre."""
    n, ways = len(looks), [t for t in tracks if len(t.at) >= 5] or tracks
    where, worth = np.zeros((len(ways) + 1, n, 4)), np.full((len(ways) + 1, n), -np.inf)
    worth[-1] = 0  # nobody
    for k, t in enumerate(ways):
        at = np.array(t.at)
        steps = np.arange(at[0], at[-1] + 1)
        where[k, steps] = np.stack([np.interp(steps, at, [q[c] for q in t.boxes]) for c in range(4)], 1)
        for i in at:
            worth[k, i] = central(where[k, i], looks[i][0], shape)
        for a, b in zip(at, at[1:]):
            if 1 < b - a <= GONE:
                worth[k, a + 1: b] = min(worth[k, a], worth[k, b]) * 0.8
    best, came = worth[:, 0].copy(), np.zeros((len(ways) + 1, n), int)
    for i in range(1, n):
        top = int(best.argmax())
        change = best[top] - HANDOVER
        came[:, i] = np.where(best >= change, np.arange(len(best)), top)
        best = np.maximum(best, change) + worth[:, i]
    who, k = np.zeros(n, int), int(best.argmax())
    for i in range(n - 1, -1, -1):
        who[i] = k
        k = came[k, i]
    boxes = where[who, np.arange(n)]
    return np.where(who == len(ways), -1, who), boxes


# ------------------------------------------------------------------ the body

def cut_out(picture: np.ndarray, box: np.ndarray, body: Network) -> tuple[np.ndarray, np.ndarray, float]:
    cx, cy = (box[0] + box[2]) / 2, (box[1] + box[3]) / 2
    w, h = (box[2] - box[0]) * 1.25, (box[3] - box[1]) * 1.25
    k = max(w / body.wide, h / body.tall)  # pixels of the video per pixel of the cut
    m = np.array([[1 / k, 0, body.wide / 2 - cx / k], [0, 1 / k, body.tall / 2 - cy / k]])
    return cv2.warpAffine(picture, m, (body.wide, body.tall), flags=cv2.INTER_LINEAR), np.array([cx - k * body.wide / 2, cy - k * body.tall / 2]), k


def fed(cut: np.ndarray) -> np.ndarray:
    return ((cut[..., ::-1].astype(np.float32) - MEAN) / STD).transpose(2, 0, 1)


def peak(heat: np.ndarray) -> np.ndarray:
    """The place of the maximum of every row, finer than a step."""
    i = heat.argmax(1)
    j = np.clip(i, 1, heat.shape[1] - 2)
    r = np.arange(len(heat))
    a, b, c = heat[r, j - 1], heat[r, j], heat[r, j + 1]
    return j + np.clip((a - c) / (2 * (a - 2 * b + c) - 1e-6), -0.5, 0.5)


def read_body(answer: list[np.ndarray], corner: np.ndarray, k: float, body: Network) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    x, y, z = (v[0] for v in answer)
    xy = np.stack([peak(x), peak(y)], 1) / 2 * k + corner
    return xy, (z.argmax(1) / 2 / (body.tall / 2 if z.shape[1] == 2 * body.tall else body.wide / 2) - 1) * Z_RANGE, np.minimum(x.max(1), y.max(1))


def read_hands(picture: np.ndarray, xy: np.ndarray, score: np.ndarray, hand: Network) -> None:
    """Both hands once more, each from a cut of its own, into the points of the body: where their hands are clear, two dancers of one song agree
    more in what every single finger does (0.31 instead of 0.21; 0.27 instead of 0.23 with 720 lines). A hidden or blurred hand keeps the points of the body."""
    trunk = np.linalg.norm((xy[5] + xy[6] - xy[11] - xy[12]) / 2)
    cuts, places = [], []
    for first, (wrist, elbow) in HANDS.items():
        there = xy[first: first + 21][score[first: first + 21] > 0.3]
        fore = xy[wrist] - xy[elbow]
        middle, half = xy[wrist] + fore / max(1.0, np.linalg.norm(fore)) * trunk * 0.18, trunk * 0.24
        if len(there) > 8:
            middle, half = (there.max(0) + there.min(0)) / 2, max(half, np.ptp(there, axis=0).max() * 0.62)
        half = max(8.0, min(half, trunk * 0.42))
        k = hand.wide / 2 / half
        cuts.append(cv2.warpAffine(picture, np.array([[k, 0, hand.wide / 2 - middle[0] * k], [0, k, hand.tall / 2 - middle[1] * k]]), (hand.wide, hand.tall), flags=cv2.INTER_LINEAR))
        places.append((middle - half, 1 / k))
    x, y = hand(np.stack([fed(c) for c in cuts]))
    for first, (corner, k), x, y in zip(HANDS, places, x, y):
        clear = float(np.median(np.minimum(x.max(1), y.max(1))))
        part = slice(first, first + 21)
        xy[part] += (np.stack([peak(x), peak(y)], 1) / 2 * k + corner - xy[part]) * np.clip((clear - 0.12) / 0.15, 0, 1)
        score[part] = np.minimum(score[part], 0.1 + 2 * clear)  # the reader of bodies is as sure of a hand behind the back


# ------------------------------------------------------------------ videos

def pictures(cap: cv2.VideoCapture, a: float, b: float, step: int, wanted=lambda n: True):
    """(number, second, picture) of every `step`th picture between two seconds, by its own time stamp; only the wanted ones are unpacked."""
    cap.set(cv2.CAP_PROP_POS_MSEC, max(0.0, a) * 1000)
    n = -1
    while cap.grab():
        t = cap.get(cv2.CAP_PROP_POS_MSEC) / 1000
        if t < a - 1e-3:
            continue
        if t > b:
            return
        n += 1
        if n % step or not wanted(n // step):
            continue
        ok, picture = cap.retrieve()
        if not ok:
            return
        yield n // step, t, picture


def lower(picture: np.ndarray) -> tuple[np.ndarray, float]:
    k = PLENTY / min(picture.shape[:2])
    return (cv2.resize(picture, None, fx=k, fy=k, interpolation=cv2.INTER_AREA), k) if k < 1 else (picture, 1.0)


def pace(cap: cv2.VideoCapture) -> int:
    return max(1, round((cap.get(cv2.CAP_PROP_FPS) or 30) / FPS))


def watch(video: str, windows: list, out: Path, people: Network, body: Network, hand: Network, pool: ThreadPoolExecutor) -> None:
    cap = cv2.VideoCapture(video)
    step = pace(cap)
    out.mkdir(parents=True, exist_ok=True)
    for a, b in windows:
        t0 = time.monotonic()
        looks, at, size = [], [], (0, 0)  # who the dancer is shows only at the end of a window, so it is read twice; that costs a tenth of a second
        for n, _, picture in pictures(cap, a, b, step, lambda n: n % LOOK == 0):
            size, (small, k) = picture.shape[:2], lower(picture)
            boxes = boxes_in(small, people)
            looks.append((boxes / k, [colours(small, box) for box in boxes]))
            at.append(n)
        tracks = follow(looks)
        if not tracks:
            print(json.dumps({"window": [a, b], "file": None}), flush=True)
            continue
        whom, boxes = centre(tracks, looks, size)
        count = at[-1] + LOOK
        who, box = np.full(count, -1), np.zeros((count, 4))
        for i, n in enumerate(at):
            for d in range(-(LOOK // 2), LOOK - LOOK // 2):
                if 0 <= n + d:
                    j = i + (1 if d > 0 else -1)
                    on = 0 <= j < len(at) and whom[j] == whom[i]  # else nobody knows where to
                    who[n + d], box[n + d] = whom[i], boxes[i] + (boxes[j] - boxes[i]) * abs(d) / LOOK if on else boxes[i]
        t, xy, z, score = np.zeros(count), np.zeros((count, 133, 2)), np.zeros((count, 133)), np.zeros((count, 133))

        def prepare(n: int, second: float, picture: np.ndarray):
            t[n] = second
            if who[n] < 0:
                return None
            small, k = lower(picture)
            cut, corner, scale = cut_out(small, box[n] * k, body)
            if n % 3 == 0:
                cv2.imwrite(str(out / f"{round(second * 100):06d}.jpg"), cv2.resize(cut, (192, 256)), [cv2.IMWRITE_JPEG_QUALITY, 80])
            return n, second, picture, fed(cut)[None], corner / k, scale / k

        def look_at_hands(n: int, second: float, picture: np.ndarray) -> None:
            read_hands(picture, xy[n], score[n], hand)
            if n % 3 == 0:
                for first in HANDS:
                    if np.median(score[n, first: first + 21]) > 0.45:
                        seen = xy[n, first: first + 21]
                        middle, half = (seen.max(0) + seen.min(0)) / 2, max(16.0, float(np.ptp(seen, axis=0).max()) * 0.85)
                        part = cv2.warpAffine(picture, np.array([[56 / half, 0, 56 - middle[0] * 56 / half], [0, 56 / half, 56 - middle[1] * 56 / half]]), (112, 112), flags=cv2.INTER_CUBIC)
                        cv2.imwrite(str(out / f"{round(second * 100):06d}-{first}.png"), part)
        ahead: deque = deque()
        hands: deque = deque()
        todo = pictures(cap, a, b, step)
        while True:
            while len(ahead) < 12 and (one := next(todo, None)) is not None:
                if one[0] < count:
                    ahead.append(pool.submit(prepare, *one))
            if not ahead:
                break
            if (ready := ahead.popleft().result()) is None:
                continue
            n, second, picture, x, corner, scale = ready
            xy[n], z[n], score[n] = read_body(body(x), corner, scale, body)
            hands.append(pool.submit(look_at_hands, n, second, picture))
            if len(hands) > 12:
                hands.popleft().result()
        for one in hands:
            one.result()
        last = int((t > 0).nonzero()[0].max(initial=0)) + 1
        there = who[:last] >= 0
        file = out / f"{round(a * 100):06d}.npz"
        np.savez(file, t=t[:last], xy=xy[:last].astype(np.float32), z=z[:last].astype(np.float32), score=score[:last].astype(np.float32), box=box[:last].astype(np.float32), who=who[:last], size=size)
        changes = [x for x, y in zip(who[:last][there], who[:last][there][1:]) if x != y]
        print(json.dumps({"window": [a, b], "file": str(file), "people": float(np.median([len(l[0]) for l in looks])), "dancer": [round(float(v)) for v in np.median(box[:last][there], 0)] if there.any() else None,
                          **told(xy[:last][there], score[:last][there], float(there.mean())), "changes": len(changes), "took": round(time.monotonic() - t0, 1)}), flush=True)


def told(xy: np.ndarray, score: np.ndarray, there: float) -> dict:
    if not len(xy):
        return {"seen": 0.0, "whole": 0.0, "back": 0.0}
    return {"seen": round(there * float(np.median(score[:, :23])), 3), "whole": round(float((score[:, 15:17].min(1) > 0.4).mean()), 3),
            "back": round(float((xy[:, 5, 0] < xy[:, 6, 0]).mean()), 3)}  # how long the left shoulder is on the left


def moved(one: np.ndarray, other: np.ndarray, boxes: np.ndarray) -> float:
    """By how many pixels what stands behind the dancers has moved between two pictures; nothing where a bare wall tells nothing."""
    still = np.full(one.shape, 255, np.uint8)
    for x0, y0, x1, y1 in boxes.astype(int):
        still[max(0, y0 - 10): max(0, y1 + 10), max(0, x0 - 10): max(0, x1 + 10)] = 0
    points = cv2.goodFeaturesToTrack(one, 120, 0.02, 8, mask=still)
    if points is None or len(points) < 8:
        return 0.0
    there, found, _ = cv2.calcOpticalFlowPyrLK(one, other, points, None)
    found = found.ravel() == 1
    return float(np.median(np.linalg.norm((there - points).reshape(-1, 2)[found], axis=1))) if found.sum() >= 8 else 0.0


SHEET = 12  # pictures for the judge


def survey(video: str, spans: list, sheet: str, people: Network, body: Network) -> dict:
    """How well somebody can be read from a video: a look every other second, and every fifth of a second for cuts."""
    cap = cv2.VideoCapture(video)
    step = max(1, round((cap.get(cv2.CAP_PROP_FPS) or 30) / 5))
    before, gray, boxes = None, None, np.zeros((0, 4))
    cuts, shake, sharp, many, tall, rows, shown, size = 0, [], [], [], [], [], [], (0, 0)
    for a, b in spans:
        before = None
        for n, second, picture in pictures(cap, a, b, step):
            size, (small, _) = picture.shape[:2], lower(picture)
            now = cv2.resize(small, (32, 18), interpolation=cv2.INTER_AREA).astype(np.float32)
            plain = cv2.cvtColor(small, cv2.COLOR_BGR2GRAY)
            if before is not None:
                light = np.abs((now - now.mean((0, 1))) - (before - before.mean((0, 1)))).mean() / (now.std() + before.std() + 8)
                cut = light > 0.45
                cuts += cut
                if n % 10 == 1 and not cut:
                    shake.append(moved(gray, plain, boxes) / 6)  # a picture has 1/30 s
            before, gray = now, plain
            if n % 10:
                continue
            boxes = boxes_in(small, people)
            many.append(len(boxes))
            if not len(boxes):
                rows.append(None)
                continue
            box = max(boxes, key=lambda q: central(q, boxes, small.shape[:2]))
            cut_, corner, k = cut_out(small, box, body)
            sharp.append(float(cv2.Laplacian(cv2.cvtColor(cut_, cv2.COLOR_BGR2GRAY), cv2.CV_32F).std()))
            xy, _, score = read_body(body(fed(cut_)[None]), corner, k, body)
            rows.append((xy, score))
            tall.append((box[3] - box[1]) / small.shape[0])
            shown.append((second, small, box))
    seen = [r for r in rows if r]
    if not seen:
        raise ValueError("nobody is there")
    out = np.zeros((3 * 270, 4 * 480, 3), np.uint8)
    for i, k in enumerate(np.linspace(0, len(shown) - 1, SHEET).astype(int)):
        second, small, box = shown[k]
        small = small.copy()
        cv2.rectangle(small, tuple(int(v) for v in box[:2]), tuple(int(v) for v in box[2:]), (0, 255, 0), 3)
        s = min(480 / small.shape[1], 270 / small.shape[0])
        small = cv2.resize(small, None, fx=s, fy=s, interpolation=cv2.INTER_AREA)
        cv2.putText(small, f"{second:.0f}s", (6, 24), cv2.FONT_HERSHEY_SIMPLEX, 0.7, (0, 255, 255), 2)
        y, x = i // 4 * 270, i % 4 * 480
        out[y: y + small.shape[0], x: x + small.shape[1]] = small
    cv2.imwrite(sheet, out, [cv2.IMWRITE_JPEG_QUALITY, 85])
    return {"cuts": int(cuts), "shake": round(float(np.mean(shake)), 2) if shake else 0.0, "sharp": round(float(np.median(sharp)), 1), "people": float(np.median(many)),
            **told(np.array([r[0] for r in seen]), np.array([r[1] for r in seen]), len(seen) / len(rows)), "tall": round(float(np.median(tall)), 2), "size": [int(size[1]), int(size[0])]}


def surveyed(one: dict, people: Network, body: Network) -> dict | None:
    try:
        return survey(one["video"], one["spans"], one["sheet"], people, body)
    except Exception as why:  # noqa: BLE001  the others may do
        print(one["video"], repr(why)[:300], file=sys.stderr)
        return None


if __name__ == "__main__":
    install()
    if "--install" not in sys.argv:
        t = time.monotonic()
        threading.Thread(target=give_way, args=(lambda: spoken(VOICE), 0.03, unspoken), daemon=True).start()
        threading.Thread(target=give_way, args=(painted, 0.06, unpainted), daemon=True).start()
        with ThreadPoolExecutor(THREADS) as threads:
            people_, body_, hand_ = threads.map(Network, MODELS)
            print(json.dumps({"loaded": round(time.monotonic() - t, 1)}), flush=True)
            for line in sys.stdin:
                ask = json.loads(line)
                if "pictures" in ask:
                    out_ = []
                    for name in ask["pictures"]:
                        picture_ = cv2.imread(name)
                        out_.append([] if picture_ is None else np.round(boxes_in(picture_, people_) / np.tile(picture_.shape[1::-1], 2), 3).tolist())
                    print(json.dumps({"boxes": out_}), flush=True)
                    continue
                if "group" in ask:
                    import group_watch  # beside this file; the other questions do not need it
                    try:
                        told_ = group_watch.watch_group(sys.modules[__name__], ask["group"]["video"], ask["group"]["out"], people_, body_, hand_, threads, ask["group"].get("span"))
                    except Exception as why:  # noqa: BLE001  another video may do
                        told_ = {"file": None, "error": repr(why)[:300]}
                    print(json.dumps({"group": told_}), flush=True)
                    continue
                if "surveys" in ask:
                    print(json.dumps({"surveys": list(threads.map(lambda one: surveyed(one, people_, body_), ask["surveys"]))}), flush=True)
                    continue
                try:
                    watch(ask["video"], ask["windows"], Path(ask["out"]), people_, body_, hand_, threads)
                    print(json.dumps({"done": ask["video"]}), flush=True)
                except Exception as why:  # noqa: BLE001  another video may do
                    print(json.dumps({"done": ask["video"], "error": repr(why)[:300]}), flush=True)
