"""Turns recordings of real dancers into poses of Velody (backend/stage/web/body.js) and writes them as small tables.

A pose is a row of SIZE numbers in the order of body.js: x, lift, z, roll, then a direction for every bone. Her left is the
left of the screen, so a dancer who faces us has his right arm there. x and z are in her units; her legs are 69 of them."""
from __future__ import annotations

import base64
import json
from pathlib import Path

import numpy as np

BONES = ["face", "pelvis", "chest", "neck", "shoulders", "hips", "upperL", "foreL", "handL", "upperR", "foreR", "handR",
         "thighL", "shinL", "footL", "thighR", "shinR", "footR"]
SIZE = 4 + 3 * len(BONES)
KEYS = 4  # per count
STEP = np.array([0.75, 0.75, 0.75, 0.02] + [1 / 127] * (SIZE - 4))  # what one step of a stored byte means
LEGS = 69.0


def unit(v: np.ndarray) -> np.ndarray:
    return v / np.maximum(np.linalg.norm(v, axis=-1, keepdims=True), 1e-9)


def rotations(a: np.ndarray) -> np.ndarray:
    """Axis times angle -> matrices."""
    t = np.linalg.norm(a, axis=-1, keepdims=True)
    k, t = a / np.maximum(t, 1e-8), t[..., None]
    m = np.zeros(a.shape[:-1] + (3, 3))
    m[..., 0, 1], m[..., 0, 2], m[..., 1, 2] = -k[..., 2], k[..., 1], -k[..., 0]
    m -= np.swapaxes(m, -1, -2)
    return np.eye(3) + np.sin(t) * m + (1 - np.cos(t)) * (m @ m)


def poses(joint: dict[str, np.ndarray], face: np.ndarray, crown: np.ndarray, feet: dict[str, np.ndarray], floor: float | None = None) -> np.ndarray:
    """From joints in metres, y up, z towards us, to rows of poses. `face` and `crown` are where the head looks and where its top is."""
    flip = np.array([1.0, -1.0, 1.0])
    j = joint
    d = {
        "face": face, "pelvis": j["waist"] - j["hips"], "chest": j["neck"] - j["waist"], "neck": unit(j["head"] - j["neck"]) + crown,
        "shoulders": j["shoulderR"] - j["shoulderL"], "hips": j["hipR"] - j["hipL"],
        **{f"{bone}{s}": j[f"{b}{s}"] - j[f"{a}{s}"] for s in "LR" for bone, a, b in (
            ("upper", "shoulder", "elbow"), ("fore", "elbow", "wrist"), ("thigh", "hip", "knee"), ("shin", "knee", "ankle"))},
        **{f"hand{s}": j[f"tip{s}"] - j[f"wrist{s}"] for s in "LR"}, **{f"foot{s}": feet[s] for s in "LR"}}
    n = len(face)
    out = np.zeros((n, SIZE))
    for i, bone in enumerate(BONES):
        out[:, 4 + 3 * i: 7 + 3 * i] = unit(d[bone]) * flip
    leg = np.median(np.linalg.norm(j["hipL"] - j["kneeL"], axis=1) + np.linalg.norm(j["kneeL"] - j["ankleL"], axis=1))
    k = LEGS / leg
    out[:, 0], out[:, 2] = j["hips"][:, 0] * k, j["hips"][:, 2] * k
    low = np.min([j[name][:, 1] for name in ("ankleL", "ankleR", "kneeL", "kneeR", "wristL", "wristR", "hips", "head")], axis=0)
    floor = np.percentile(low, 8) if floor is None else floor
    out[:, 1] = np.maximum(0, (low - floor) * k - 3.0)
    # the tilt of the head as we see it
    side = np.cross(crown, face)
    out[:, 3] = np.arctan2(-side[:, 1], np.hypot(side[:, 0], side[:, 2]))
    return out


def smooth(rows: np.ndarray, frames: float) -> np.ndarray:
    """Without the shiver of a measurement."""
    if frames <= 0:
        return rows
    r = int(np.ceil(frames * 3))
    w = np.exp(-0.5 * (np.arange(-r, r + 1) / frames) ** 2)
    w /= w.sum()
    padded = np.pad(rows, ((r, r), (0, 0)), mode="edge")
    return np.stack([np.convolve(padded[:, c], w, "valid") for c in range(rows.shape[1])], 1)


def cut(rows: np.ndarray, fps: float, start: float, counts: int, seconds: float) -> np.ndarray:
    """`counts` counts of `seconds` each from second `start` on, with the pose they arrive at; she stays around the middle."""
    at = np.clip((start + np.arange(counts * KEYS + 1) / KEYS * seconds) * fps, 0, len(rows) - 1)
    i = np.minimum(at.astype(int), len(rows) - 2)
    f = (at - i)[:, None]
    out = rows[i] * (1 - f) + rows[i + 1] * f
    for c in (0, 2):
        out[:, c] -= (out[:, c].max() + out[:, c].min()) / 2
        out[:, c] *= min(1.0, 60 / max(1.0, np.abs(out[:, c]).max()))  # the stage is small
    for i in range(4, SIZE, 3):
        out[:, i: i + 3] = unit(out[:, i: i + 3])
    return out


def pack(rows: np.ndarray) -> str:
    return base64.b64encode(np.clip(np.round(rows / STEP), -127, 127).astype(np.int8).tobytes()).decode()


def unpack(text: str) -> np.ndarray:
    return np.frombuffer(base64.b64decode(text), np.int8).reshape(-1, SIZE) * STEP


def write(folder: Path, style: str, moves: dict[str, dict]) -> int:
    """One file per style. A move: {counts, energy 1-5, says, source, rows}."""
    folder.mkdir(parents=True, exist_ok=True)
    table = {name: {**{k: v for k, v in m.items() if k != "rows"}, "data": pack(m["rows"])} for name, m in moves.items()}
    text = json.dumps({"style": style, "moves": table}, ensure_ascii=False, separators=(",", ":"))
    (folder / f"{style}.json").write_text(text + "\n")
    return len(text)
