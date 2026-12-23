"""Moves from the CMU Graphics Lab Motion Capture Database (mocap.cs.cmu.edu; free to use, copy and pass on), in the BVH
conversion of Bruce Hahne. Nobody wrote down the beat of these recordings: it is found from the steps.

  python3 tools/dance/cmu.py            writes web/dance/recorded.json from TAKES
  python3 tools/dance/cmu.py beat 60_01 what is known about one take

Of a take those eight counts are used in which feet and hands stop on the beat most clearly."""
from __future__ import annotations

import json
import sys
import urllib.request
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).parent))
from motion import cut, pack, poses, smooth, unit  # noqa: E402

URL = "https://raw.githubusercontent.com/una-dinosauria/cmu-mocap/master/data/{s}/{n}.bvh"
CACHE = Path.home() / ".cache/velody-dance/cmu"
OUT = Path(__file__).parents[2] / "backend/stage/web/dance/recorded.json"
CLEAR = 0.3  # least clearness of the beat, 0..1; below that nobody knows where its counts are
# style -> take: name of the move, what it is by the index of the database
TAKES = {
    "salsa": {"60_01": ("salsa-pair-one", "a dancer's salsa, recorded"), "60_08": ("salsa-pair-two", "a dancer's salsa, recorded"), "61_03": ("salsa-pair-three", "a dancer's salsa, recorded"),
              "60_12": ("salsa-pair-four", "a dancer's salsa, recorded")},
    "swing": {"93_03": ("charleston-real", "a dancer's Charleston, recorded"), "93_04": ("charleston-beside", "Charleston side by side, recorded"), "93_08": ("charleston-fancy", "a fancy Charleston, recorded")},
    "folk": {"90_30": ("russian-one", "a Russian dance, recorded"), "90_31": ("russian-two", "another Russian dance, recorded")},
    "moonwalk": {"90_32": ("moonwalk-real", "a dancer's moonwalk, recorded")},
    "breaking": {"90_28": ("break-real", "a breakdance, recorded"), "85_14": ("break-flips", "a break sequence with flips, recorded")},
    "silly": {"143_34": ("chicken-dance-real", "the chicken dance, recorded"), "143_35": ("macarena", "the Macarena, recorded")},
    "bollywood": {"94_01": ("indian-one", "an Indian dance, recorded"), "94_05": ("indian-two", "an Indian dance, recorded"), "94_08": ("indian-three", "an Indian dance, recorded")},
    "contemporary": {"05_02": ("modern-arms", "expressive arms and a pirouette, recorded"), "49_10": ("modern-curl", "folds in and curls up, recorded"), "49_12": ("modern-arch", "leans forward, arches her arms, recorded")},
    "ballet": {"05_06": ("pirouettes-jete", "pirouettes and a jete, recorded"), "05_17": ("jete-en-tournant", "a leap with a turn, recorded"), "49_09": ("arabesque-side", "arms high, a side arabesque, recorded")},
}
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


def clearest(r: np.ndarray, fps: float, counts: int = 8) -> tuple[float, float, float]:
    """Where the eight counts begin whose arrivals lie most clearly on the beat, seconds of a count, and how clearly (0..1)."""
    period, first = beat(r, fps)
    p = pulse(r, fps)
    best = (0.0, first, -1.0)
    for n in range(max(1, int((len(p) / fps - first) / period - counts) + 1)):
        start = first + n * period
        q = p[int(start * fps): int((start + counts * period) * fps)]
        t = np.arange(len(q)) / fps
        clear = max(0.0, float((q * np.exp(-2j * np.pi * t / period)).sum().real / (q.sum() + 1e-9)))
        best = max(best, (clear, start, period))
    return best[1], best[2], best[0]


if __name__ == "__main__":
    if sys.argv[1:2] == ["beat"]:
        for name in sys.argv[2:]:
            r, fps = rows(name)
            start, period, clear = clearest(r, fps)
            print(name, f"{len(r) / fps:.1f} s, a count {period:.3f} s ({60 / period:.0f} a minute), best from {start:.2f} s, beat {clear:.2f}")
    else:
        out: dict = {}
        for style, takes in TAKES.items():
            for take, (name, says) in takes.items():
                r, fps = rows(take)
                start, period, clear = clearest(r, fps)
                counts = 8 if period > 0 and start + 8 * period <= len(r) / fps + 0.2 else 4
                if period < 0 or start + counts * period > len(r) / fps + 0.2:
                    print(take, "is too short")
                    continue
                if clear < CLEAR:
                    print(take, f"has no beat that one could rely on ({clear:.2f})")
                    continue
                table = cut(r, fps, start, counts, period)
                fast = np.abs(np.diff(table[:, 4:], axis=0)).mean() / period
                energy = int(np.clip(1 + fast * 14, 1, 5))
                out.setdefault(style, {"moves": {}})["moves"][name] = {"counts": counts, "energy": energy, "says": says, "source": f"CMU {take}", "table": pack(table)}
                print(style, name, take, f"{counts} counts of {period:.2f} s from {start:.2f} s, beat {clear:.2f}, energy {energy}")
        OUT.write_text(json.dumps(out, separators=(",", ":")) + "\n")
        print(OUT, OUT.stat().st_size, "bytes")
