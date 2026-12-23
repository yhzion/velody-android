# /// script
# requires-python = ">=3.12"
# dependencies = ["onnxruntime==1.32.0", "numpy"]
# ///
"""Velody's palate: hears what kind of music a recording is. Beside the ear and not in it, because it needs no graphics card.

A resident process like align.py. One JSON request per line on stdin ({"id", "audio", "part": [from which second, how many] | null for all of it}),
answered on stdout by {"id", "genre": {key: how likely}, "styles": {"Family---Style": how likely}, "steps": what changes every STEP seconds,
"words": moods, "every": STEP}. taste.py makes of it what the stage uses.

The networks are those of the Music Technology Group, Universitat Pompeu Fabra, CC BY-NC-SA 4.0 (not for sale; see its models page,
https://essentia.upf.edu/models.html): MAEST tells 519 styles of Discogs, the small Discogs-EffNet and MusiCNN tell mood, voice and dance. Those styles know no trot and no
gugak; the genres of the stage are read from what MAEST has understood by palate_genres.npz, learnt by tools/stage/palate/lesson.py.
It lives in ~/.local/share/velody/palate, installed (and repaired) by
  uv venv --allow-existing --python 3.12 ~/.local/share/velody/palate/venv
  uv pip install --python ~/.local/share/velody/palate/venv/bin/python -r backend/stage/palate.py
  uv run tools/stage/palate/weights.py"""
from __future__ import annotations

import json
import os
import select
import subprocess
import sys
import time
import traceback
from pathlib import Path

import numpy as np

HOME = Path(os.environ.get("VELODY_PALATE", Path.home() / ".local/share/velody/palate/weights"))
RATE, HOP, BANDS = 16000, 256, 96
FPS = RATE / HOP  # rows of the spectrogram per second
LOOK = 938  # rows, 15 s, that MAEST gets at a time: half of what it could take, for a quarter of the work
PATCH, WIDE = 128, 187  # rows that the small networks see: 2 and 3 s
STEP = PATCH / FPS
BATCH = 16  # patches at a time: more need more memory and no less time
THREADS = 8  # a quarter of the machine, for a third of a second
IDLE = 1800  # seconds without a song after which it ends, as the ear does
LOOKS = 6  # so many of these stand for a whole song


def bank() -> np.ndarray:
    """Slaney's mel filters, each of the same area."""
    def hz(mel): return np.where(mel < 15, 200 * mel / 3, 1000 * np.exp((mel - 15) * np.log(6.4) / 27))
    edge, f = hz(np.linspace(0, 15 + 27 * np.log(8) / np.log(6.4), BANDS + 2)), np.linspace(0, RATE / 2, 257)[:, None]
    lo, mid, hi = edge[:-2], edge[1:-1], edge[2:]
    return (np.maximum(0, np.minimum((f - lo) / (mid - lo), (hi - f) / (hi - mid))) * 2 / (hi - lo)).astype(np.float32)


def spectrogram(sound: np.ndarray) -> np.ndarray:
    """What all of these networks look at, one row every 16 ms."""
    rows = np.lib.stride_tricks.sliding_window_view(np.pad(sound, 256), 512)[::HOP] * np.hanning(513)[:-1].astype(np.float32)
    return np.log10(1 + 1e4 * ((np.abs(np.fft.rfft(rows)) ** 2).astype(np.float32) @ bank()))


def decode(source: str, part: list[float] | None) -> np.ndarray:
    raw = subprocess.run(["ffmpeg", "-loglevel", "error", *(["-ss", str(part[0]), "-t", str(part[1])] if part else []), "-i", source, "-ac", "1", "-ar", str(RATE), "-f", "f32le", "-"],
                         capture_output=True, check=True).stdout
    return np.frombuffer(raw, np.float32)


def patches(rows: np.ndarray, size: int) -> np.ndarray:
    """One look every STEP; the last ones, which reach over the end, look at what is before it."""
    last = max(0, len(rows) - size)
    if len(rows) < size:
        rows = np.pad(rows, ((0, size - len(rows)), (0, 0)))
    return np.stack([rows[(a := min(k, last)): a + size] for k in range(0, max(1, len(rows) - PATCH + 1), PATCH)])


def network(name: str, threads: int = THREADS):
    import onnxruntime  # here, so that the rest can be read without it
    options = onnxruntime.SessionOptions()
    options.intra_op_num_threads = threads
    options.enable_cpu_mem_arena = False  # else it keeps gigabytes for the longest song it has heard
    options.add_session_config_entry("session.intra_op.allow_spinning", "0")  # its threads sleep when there is nothing to hear
    return onnxruntime.InferenceSession(str(HOME / f"{name}.onnx"), options, providers=["CPUExecutionProvider"])


class Palate:
    def __init__(self):
        self.nets = {f.stem: network(f.stem, THREADS if f.stat().st_size > 1e7 else 1) for f in HOME.glob("*.onnx")}
        self.labels = json.loads((HOME / "labels.json").read_text())
        self.genres = dict(np.load(Path(__file__).with_name("palate_genres.npz")))

    def ask(self, name: str, x: np.ndarray, out: int = 0) -> np.ndarray:
        net = self.nets[name]
        return np.concatenate([net.run([net.get_outputs()[out].name], {net.get_inputs()[0].name: x[a: a + BATCH]})[0] for a in range(0, len(x), BATCH)])

    def understand(self, rows: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
        """How likely every style is, and every genre, on the average of a few looks from all over the recording."""
        starts = np.linspace(0, len(rows) - LOOK, min(LOOKS, -(-len(rows) // LOOK))).astype(int) if len(rows) > LOOK else [0]
        styles, sense = map(np.concatenate, zip(*(self.nets["maest"].run(None, {"mel": rows[None, a: a + LOOK]}) for a in starts)))
        genres = np.exp(sense @ self.genres["weight"] + self.genres["bias"])
        return (1 / (1 + np.exp(-styles))).mean(0), (genres / genres.sum(1, keepdims=True)).mean(0)

    def hear(self, request: dict) -> dict:
        rows = spectrogram(decode(request["audio"], request.get("part")))
        if len(rows) < 5 * FPS:
            raise ValueError("too short to be judged")
        styles, genres = self.understand(rows)
        sound = self.ask("effnet", patches(rows, PATCH), 1)
        feeling = self.ask("musicnn", patches(rows, WIDE), 1)
        words = self.ask("words", sound).mean(0)
        steps = {name: self.ask(name, sound)[:, at] for name, at in
                 (("dance", 0), ("female", 0), ("voice", 1), ("acoustic", 0), ("electronic", 0))}
        # deam-msd-musicnn-2.json has the names of its two outputs the wrong way round: Slayer would be calm and glad
        steps |= {"arousal": (self.ask("deam", feeling)[:, 0] - 3.5) / 4.5, "valence": (self.ask("emomusic", feeling)[:, 0] - 2.5) / 4}
        return {"genre": {str(key): round(float(p), 3) for key, p in zip(self.genres["keys"], genres)},
                "styles": {self.labels["styles"][i]: round(float(styles[i]), 3) for i in np.flatnonzero(styles > 0.02)},
                "steps": {k: [round(float(p), 2) for p in np.clip(v, 0, 1)] for k, v in steps.items()},
                "words": {self.labels["words"][i]: round(float(words[i]), 3) for i in np.argsort(-words)[:20]},
                "every": STEP}


def main():
    say = sys.stdout
    sys.stdout = sys.stderr
    palate = Palate()
    print(json.dumps({"ready": True}), file=say, flush=True)
    while select.select([sys.stdin], [], [], IDLE)[0] and (row := sys.stdin.readline()):
        request = json.loads(row)
        t0 = time.monotonic()
        try:
            answer = palate.hear(request)
        except Exception as exc:  # noqa: BLE001
            traceback.print_exc()
            answer = {"error": str(exc)[:300]}
        print(json.dumps({"id": request["id"], "took": round(time.monotonic() - t0, 2), **answer}), file=say, flush=True)


if __name__ == "__main__":
    main()
