"""Moves from the CMU Graphics Lab Motion Capture Database (mocap.cs.cmu.edu; free to use, copy and pass on), in the BVH
conversion of Bruce Hahne. Nobody wrote down the beat of these recordings: it is found from the steps.

  python3 tools/dance/cmu.py            writes the tables into the repository
  python3 tools/dance/cmu.py beat 60_01 what is known about one take"""
from __future__ import annotations

import sys
import urllib.request
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).parent))
from motion import cut, poses, smooth, unit  # noqa: E402

URL = "https://raw.githubusercontent.com/una-dinosauria/cmu-mocap/master/data/{s}/{n}.bvh"
CACHE = Path.home() / ".cache/velody-dance/cmu"
AT = {"hips": "Hips", "waist": "Spine", "neck": "Neck", "head": "Head", **{f"{a}{s}": f"{side}{b}" for s, side in (("R", "Left"), ("L", "Right")) for a, b in (
    ("hip", "UpLeg"), ("knee", "Leg"), ("ankle", "Foot"), ("shoulder", "Arm"), ("elbow", "ForeArm"), ("wrist", "Hand"), ("tip", "HandIndex1"))}}


def bvh(name: str) -> tuple[dict[str, np.ndarray], dict[str, np.ndarray], float]:
    """Joint places and their rotations over time, and frames per second."""
    file = CACHE / f"{name}.bvh"
    if not file.exists():
        CACHE.mkdir(parents=True, exist_ok=True)
        urllib.request.urlretrieve(URL.format(s=name.split("_")[0].zfill(3), n=name), file)
    head, _, tail = file.read_text().partition("MOTION")
    joints, stack, ends = [], [], 0
    for line in head.splitlines():
        w = line.split()
        if not w:
            continue
        if w[0] in ("ROOT", "JOINT"):
            joints.append({"name": w[1], "parent": stack[-1] if stack else -1, "channels": []})
            stack.append(len(joints) - 1)
        elif w[0] == "End":
            stack.append(-9)
        elif w[0] == "OFFSET" and stack[-1] >= 0:
            joints[stack[-1]]["offset"] = np.array(w[1:], float)
        elif w[0] == "CHANNELS":
            joints[stack[-1]]["channels"] = w[2:]
        elif w[0] == "}":
            stack.pop()
    lines = tail.strip().splitlines()
    fps = 1 / float(lines[1].split()[-1])
    data = np.array([l.split() for l in lines[3:]], float)  # the first frame is the standing figure
    place, turn, c = {}, {}, 0
    world_p, world_r = [], []
    for j in joints:
        r, t = np.broadcast_to(np.eye(3), (len(data), 3, 3)), np.broadcast_to(j["offset"], (len(data), 3)).copy()
        for ch in j["channels"]:
            v = data[:, c]
            c += 1
            axis = "XYZ".index(ch[0])
            if ch.endswith("position"):
                t[:, axis] = v
                continue
            a, m = np.radians(v), np.zeros((len(data), 3, 3))
            p, q = (axis + 1) % 3, (axis + 2) % 3
            m[:, axis, axis] = 1
            m[:, p, p] = m[:, q, q] = np.cos(a)
            m[:, q, p], m[:, p, q] = np.sin(a), -np.sin(a)
            r = r @ m
        if j["parent"] < 0:
            world_p.append(t)
            world_r.append(r)
        else:
            up = j["parent"]
            world_p.append(world_p[up] + np.einsum("nij,nj->ni", world_r[up], t))
            world_r.append(world_r[up] @ r)
        place[j["name"]], turn[j["name"]] = world_p[-1], world_r[-1]
    return place, turn, fps


def rows(name: str, front: float | None = None) -> tuple[np.ndarray, float]:
    """`front`: degrees by which he is turned before we look; by itself he faces us on average."""
    place, turn, fps = bvh(name)
    j = {k: place[v] for k, v in AT.items()}
    across = unit((j["shoulderR"] - j["shoulderL"] + j["hipR"] - j["hipL"]).mean(0) * [1, 0, 1])
    a = -np.arctan2(-across[2], across[0]) if front is None else np.radians(front)
    spin = np.array([[np.cos(a), 0, np.sin(a)], [0, 1, 0], [-np.sin(a), 0, np.cos(a)]])
    j = {k: v @ spin.T for k, v in j.items()}
    way = lambda bone, v: np.einsum("nij,j->ni", turn[bone], np.array(v, float)) @ spin.T
    feet = {"R": (place["LeftToeBase"] - place["LeftFoot"]) @ spin.T, "L": (place["RightToeBase"] - place["RightFoot"]) @ spin.T}
    return smooth(poses(j, way("Head", [0, 0, 1]), way("Head", [0, 1, 0]), feet), fps / 40), fps


def pulse(r: np.ndarray, fps: float) -> np.ndarray:
    """How strongly she arrives somewhere: feet and hands stopping."""
    v = np.abs(np.diff(r[:, [4 + 3 * i + k for i in (7, 10, 13, 16) for k in range(3)] + [0, 1, 2]] / ([1.0] * 12 + [20.0] * 3), axis=0)).sum(1) * fps
    w = np.hanning(int(fps * 0.12) | 1)
    v = np.convolve(v, w / w.sum(), "same")
    return np.maximum(0, -np.diff(v, append=v[-1])) * fps


def beat(r: np.ndarray, fps: float, lo: float = 0.34, hi: float = 0.95) -> tuple[float, float]:
    """Seconds of a count and where the first one is."""
    p = pulse(r, fps)
    p = p - p.mean()
    best = (-1e9, 0.5, 0.0)
    t = np.arange(len(p)) / fps
    for period in np.arange(lo, hi, 0.004):
        z = (p * np.exp(-2j * np.pi * t / period)).sum()
        score = abs(z) * (1 + 0.15 * np.exp(-np.log(period / 0.5) ** 2 / 0.2))
        if score > best[0]:
            best = (score, period, (-np.angle(z) / (2 * np.pi) * period) % period)
    return best[1], best[2]


if __name__ == "__main__":
    if sys.argv[1:2] == ["beat"]:
        for name in sys.argv[2:]:
            r, fps = rows(name)
            b, first = beat(r, fps)
            print(name, f"{len(r) / fps:.1f} s, a count {b:.3f} s ({60 / b:.0f} a minute), first at {first:.2f} s, {int((len(r) / fps - first) / b)} counts")
    else:
        from picks import CMU
        from motion import write
        folder = Path(__file__).parents[2] / "backend/stage/web/dance"
        for style, moves in CMU.items():
            table = {}
            for name, (take, start, counts, seconds, energy, says, *front) in moves.items():
                r, fps = rows(take, *front)
                table[name] = {"counts": counts, "energy": energy, "says": says, "source": f"CMU {take}", "rows": cut(r, fps, start, counts, seconds)}
            print(style, len(table), "moves,", write(folder, style, table), "bytes")
