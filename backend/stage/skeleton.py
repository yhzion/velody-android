"""The body of a dancer: joints in a tree, a rotation for each of them and the way of the pelvis, in the time of a song.

What was seen in a video (dance_watch.py) becomes such a body here, and it is kept so, one file of JSON lines a song. Velody's own
movement is reckoned from it (point_dance.py), so that a better reckoning needs no video again.

Beside <id>.jsonl lies <id>.keypoints.npz, what the body was reckoned from, for whoever reckons more from it (points() reads it back):
  t       int32 (n)          milliseconds in the song, one row a picture, rising; what nobody saw is missing
  xyz     int16 (n, 133, 3)  x and y in quarters of a pixel, y down, z in millimetres (coarse, away from us, against the hips)
  score   uint8 (n, 133)     how sure each point is, 0 to 100; below 30 it was not seen
  box     int16 (n, 4)       x0 y0 x1 y1 of the dancer, pixels
  video   uint8 (n)          which of the videos of the head ("videos") this picture is from
  who     int16 (n)          another number is another dancer: the centre of a group changes hands
  size    int16 (videos, 2)  lines and columns of the pictures of every video
The points are those of COCO-WholeBody: 0-16 body, 17-22 feet, 23-90 face, 91-111 the dancer's left hand, 112-132 the right one, each hand from
the wrist through thumb, index, middle, ring and little finger, four points each. Videos that show a mirror have been turned back.

Space: x to the right of the picture, y up, z towards us, metres of somebody 1.65 m tall. L and R are the sides of the picture while the
dancer faces us, as in web/body.js: his right arm is L. At rest he faces us, arms stretched out to the sides, legs straight down."""
from __future__ import annotations

import json
import os
from pathlib import Path

import numpy as np

VERSION = 1
FPS = 30
TALL = 1.65
# joint: parent, and where it is from there at rest. The lengths are those of an average body; those of the dancer are in the file.
TREE = {
    "pelvis": (None, (0, 0, 0)), "spine": ("pelvis", (0, 0.16, 0)), "chest": ("spine", (0, 0.16, 0)), "neck": ("chest", (0, 0.16, 0)), "head": ("neck", (0, 0.19, 0)),
    **{f"{j}{s}": v for s, o in (("L", -1), ("R", 1)) for j, v in {
        "shoulder": ("chest", (o * 0.17, 0.16, 0)), "elbow": (f"shoulder{s}", (o * 0.28, 0, 0)), "wrist": (f"elbow{s}", (o * 0.24, 0, 0)),
        "hip": ("pelvis", (o * 0.09, 0, 0)), "knee": (f"hip{s}", (0, -0.40, 0)), "ankle": (f"knee{s}", (0, -0.39, 0))}.items()}}
JOINTS = list(TREE)
ENDS = {"crown": ("head", (0, 0.14, 0)), "nose": ("head", (0, 0, 0.10)), **{f"tip{s}": (f"wrist{s}", (o * 0.12, 0, 0)) for s, o in (("L", -1), ("R", 1))},
        **{f"toe{s}": (f"ankle{s}", (0, -0.05, 0.16)) for s in "LR"}}
FINGERS = ["thumb", "index", "middle", "ring", "little", "closed"]  # how straight each is, and how near thumb and index are, 0 to 9
ROW = 2 + 3 + 3 * len(JOINTS) + 2 * len(FINGERS)

# points of COCO-WholeBody
P = {"nose": 0, "earL": 4, "earR": 3, "shoulderL": 6, "shoulderR": 5, "elbowL": 8, "elbowR": 7, "wristL": 10, "wristR": 9, "hipL": 12, "hipR": 11,
     "kneeL": 14, "kneeR": 13, "ankleL": 16, "ankleR": 15, "toeL": 20, "toeR": 17, "handL": 112, "handR": 91}


def unit(v: np.ndarray) -> np.ndarray:
    return v / np.maximum(np.linalg.norm(v, axis=-1, keepdims=True), 1e-9)


def matrices(r: np.ndarray) -> np.ndarray:
    """Axis times angle -> matrices."""
    t = np.linalg.norm(r, axis=-1, keepdims=True)
    k, t = r / np.maximum(t, 1e-9), t[..., None]
    m = np.zeros(r.shape[:-1] + (3, 3))
    m[..., 0, 1], m[..., 0, 2], m[..., 1, 2] = -k[..., 2], k[..., 1], -k[..., 0]
    m -= np.swapaxes(m, -1, -2)
    return np.eye(3) + np.sin(t) * m + (1 - np.cos(t)) * (m @ m)


def vectors(m: np.ndarray) -> np.ndarray:
    """Matrices -> axis times angle, by way of quaternions, which know half a turn as well."""
    w = np.sqrt(np.maximum(0, 1 + m[..., 0, 0] + m[..., 1, 1] + m[..., 2, 2])) / 2
    x = np.sqrt(np.maximum(0, 1 + m[..., 0, 0] - m[..., 1, 1] - m[..., 2, 2])) / 2
    y = np.sqrt(np.maximum(0, 1 - m[..., 0, 0] + m[..., 1, 1] - m[..., 2, 2])) / 2
    z = np.sqrt(np.maximum(0, 1 - m[..., 0, 0] - m[..., 1, 1] + m[..., 2, 2])) / 2
    q = np.stack([x, y, z], -1)
    big = q.argmax(-1)[..., None]
    skew = np.stack([m[..., 2, 1] - m[..., 1, 2], m[..., 0, 2] - m[..., 2, 0], m[..., 1, 0] - m[..., 0, 1]], -1)
    pair = np.zeros(m.shape[:-2] + (3, 3))
    for a, b in ((0, 1), (0, 2), (1, 2)):
        pair[..., a, b] = pair[..., b, a] = np.where(m[..., a, b] + m[..., b, a] < 0, -1, 1)
    pair[..., [0, 1, 2], [0, 1, 2]] = 1
    sign = np.where(w[..., None] > 1e-3, np.where(skew < 0, -1, 1), np.take_along_axis(pair, big[..., None], -2)[..., 0, :])
    v = q * sign
    n = np.linalg.norm(v, axis=-1, keepdims=True)
    return v / np.maximum(n, 1e-9) * 2 * np.arctan2(n, w[..., None])


def between(a: np.ndarray, b: np.ndarray) -> np.ndarray:
    """The smallest rotations that take directions a to b."""
    a, b = np.broadcast_arrays(unit(a), unit(b))
    axis = np.cross(a, b)
    s, c = np.linalg.norm(axis, axis=-1, keepdims=True), (a * b).sum(-1, keepdims=True)
    other = np.cross(a, np.where(np.abs(a[..., :1]) < 0.8, [1.0, 0, 0], [0, 1.0, 0]))
    axis = np.where(s > 1e-6, axis, other)
    return matrices(unit(axis) * np.arctan2(s, c))


def frame(right: np.ndarray, up: np.ndarray) -> np.ndarray:
    """An upright body that has this to its right and that above it."""
    y = unit(up)
    x = unit(right - (right * y).sum(-1, keepdims=True) * y)
    return np.stack([x, y, np.cross(x, y)], -1)


# ------------------------------------------------------------------ from what was seen

def _filled(v: np.ndarray, good: np.ndarray) -> np.ndarray:
    """What was not seen well lies between what was."""
    i = np.arange(len(v))
    out = v.copy()
    for k in range(v.shape[1]):
        g = good[:, k]
        if g.any() and not g.all():
            for c in range(v.shape[2]):
                out[:, k, c] = np.interp(i, i[g], v[g, k, c])
    return out


def soft(v: np.ndarray, frames: float) -> np.ndarray:
    """Without the shiver of a measurement; one wrong picture leaves no trace."""
    q = np.pad(v, [(1, 1)] + [(0, 0)] * (v.ndim - 1), mode="edge")
    v = np.median(np.stack([q[:-2], q[1:-1], q[2:]]), 0)
    if frames <= 0:
        return v
    r = int(np.ceil(frames * 3))
    w = np.exp(-0.5 * (np.arange(-r, r + 1) / frames) ** 2)
    q = np.pad(v, [(r, r)] + [(0, 0)] * (v.ndim - 1), mode="edge")
    return np.apply_along_axis(np.convolve, 0, q, w / w.sum(), "valid")


def _sides(size: np.ndarray, told: np.ndarray) -> np.ndarray:
    """Towards us or away: what the reader says, but nobody's arm flips to and fro while it is stretched into the depth."""
    n = len(size)
    cost = np.stack([told, -told], 1) * 6  # of -1 and of +1
    best, way = cost[0].copy(), np.zeros((n, 2), int)
    for i in range(1, n):
        turn = 0.02 + 14 * min(size[i], size[i - 1])
        stay, change = best, best[::-1] + turn
        way[i] = np.where(change < stay, [1, 0], [0, 1])
        best = np.minimum(stay, change) + cost[i]
    out, k = np.zeros(n), int(best.argmin())
    for i in range(n - 1, -1, -1):
        out[i] = -1 if k == 0 else 1
        k = way[i][k]
    return out


SWAP = np.arange(133)  # the same point on the other side of the body
for _a, _b in [(1, 2), (3, 4), (5, 6), (7, 8), (9, 10), (11, 12), (13, 14), (15, 16), (17, 20), (18, 21), (19, 22), *((91 + i, 112 + i) for i in range(21))]:
    SWAP[_a], SWAP[_b] = _b, _a


def turned(seen: dict) -> dict:
    """What a mirror showed, as it was."""
    xy, box = seen["xy"][:, SWAP].copy(), seen["box"].copy()
    wide = float(seen["size"][1])
    xy[..., 0], box[:, [0, 2]] = wide - xy[..., 0], wide - box[:, [2, 0]]
    return {**seen, "xy": xy, "z": seen["z"][:, SWAP], "score": seen["score"][:, SWAP], "box": box}


BONES = [("thigh", "hip", "knee", 0.40), ("shin", "knee", "ankle", 0.39), ("upper", "shoulder", "elbow", 0.28), ("fore", "elbow", "wrist", 0.24)]


def body(seen: dict) -> dict:
    """{"way", "turns", "hands", "sure", "lengths"} of one dancer in one window of the watcher's."""
    xy, z, score, box = (np.array(seen[k], float) for k in ("xy", "z", "score", "box"))
    good = score > 0.3
    q = _filled(np.concatenate([xy, z[..., None]], 2), good)
    q[..., :2], q[..., 2] = soft(q[..., :2], 0.7), soft(q[..., 2], 2.0)
    at = {n: q[:, i, :2] * [1, -1] for n, i in P.items()}
    deep = {n: -q[:, i, 2] for n, i in P.items()}  # towards us
    for d in (at, deep):
        d["hips"], d["neck"], d["ears"] = ((d[f"{j}L"] + d[f"{j}R"]) / 2 for j in ("hip", "shoulder", "ear"))
    # pixels per metre: a bone is never seen longer than it is, so the longest of them tell
    pairs = [(f"{a}{s}", f"{b}{s}", l) for _, a, b, l in BONES for s in "LR"] + [("hips", "neck", 0.48)]
    flat = np.stack([np.linalg.norm(at[a] - at[b], axis=1) for a, b, _ in pairs], 1)
    lengths = np.array([l for *_, l in pairs])
    near = np.ones(len(flat))
    for _ in range(3):
        ratio = np.sort(flat / lengths, 1)[:, -4:-1].mean(1)
        r = int(0.8 * FPS)
        w = np.lib.stride_tricks.sliding_window_view(np.pad(ratio, r, mode="edge"), 2 * r + 1)
        near = soft(np.percentile(w, 80, axis=1), 8)
        own = np.percentile(flat / near[:, None], 93, axis=0)
        for i in range(0, 8, 2):
            own[i] = own[i + 1] = own[i: i + 2].mean()
        lengths = np.clip(own, lengths * 0.75, lengths * 1.3)
    k = TALL / (2 * (lengths[0] + lengths[2]) + 0.05) * 0.99
    k = float(np.clip(k, 0.8, 1.25)) if np.isfinite(k) else 1.0

    def bone(a: str, b: str, long: float, loose: float = 1.03) -> np.ndarray:
        d = (at[b] - at[a]) / near[:, None] / long
        l = np.linalg.norm(d, axis=1)
        d = d / np.maximum(1, l)[:, None]
        depth = np.sqrt(np.maximum(0, 1 - np.minimum(1, l * loose) ** 2))
        return unit(np.column_stack([d, depth * _sides(depth, np.clip((deep[b] - deep[a]) / 0.25, -1, 1))]))

    d = {f"{name}{s}": bone(f"{a}{s}", f"{b}{s}", lengths[2 * i]) for i, (name, a, b, _) in enumerate(BONES) for s in "LR"}
    trunk = bone("hips", "neck", lengths[8], 1.10)  # a spine that seems a little short is only a little short
    width = {j: float(np.percentile(np.linalg.norm(at[f"{j}R"] - at[f"{j}L"], axis=1) / near, 93)) for j in ("shoulder", "hip")}
    lines = {j: soft(bone(f"{j}L", f"{j}R", max(width[j], 0.05), 1.02), 1.5) for j in width}
    # the face: how far the nose stands from between the ears
    ears = np.linalg.norm(at["earR"] - at["earL"], axis=1)
    head = max(float(np.percentile(ears / near, 90)) * 0.62, 0.05)
    f = (at["nose"] - at["ears"]) / near[:, None] / (head * 1.45)
    f[:, 1] += 0.28
    f /= np.maximum(1, np.linalg.norm(f, axis=1) / 0.98)[:, None]
    ahead = _sides(np.full(len(f), 0.5), np.clip((deep["nose"] - deep["ears"]) / 0.05, -1, 1))
    face = soft(np.column_stack([f, np.sqrt(np.maximum(0.02, 1 - (f ** 2).sum(1))) * ahead]), 1.2)
    neck = (at["ears"] - at["neck"]) / near[:, None] / 0.19
    neck = unit(np.column_stack([neck, 0.25 * np.clip((deep["ears"] - deep["neck"]) / 0.19, -1, 1)]))
    tilt = at["earR"] - at["earL"]
    tilt = np.where((ears / near > head * 0.7)[:, None], tilt, [1.0, 0.0])
    crown = unit(np.column_stack([-tilt[:, 1], np.abs(tilt[:, 0]), np.zeros(len(tilt))]))

    world: dict[str, np.ndarray] = {"pelvis": frame(lines["hip"], trunk), "chest": frame(lines["shoulder"], trunk)}
    world["spine"] = world["pelvis"] @ matrices(vectors(np.swapaxes(world["pelvis"], -1, -2) @ world["chest"]) / 2)
    world["neck"] = between(world["chest"][..., 1], neck) @ world["chest"]
    side = np.cross(crown, face)
    world["head"] = frame(np.where(np.linalg.norm(side, axis=1, keepdims=True) > 0.05, side, world["chest"][..., 0]), np.cross(unit(face), unit(side)))
    for s in "LR":
        out = np.array(TREE[f"elbow{s}"][1])
        for joint, direction, parent in ((f"shoulder{s}", d[f"upper{s}"], "chest"), (f"elbow{s}", d[f"fore{s}"], f"shoulder{s}")):
            world[joint] = between(world[parent] @ unit(out), direction) @ world[parent]
        palm = (q[:, [P[f"hand{s}"] + n for n in (5, 9, 13, 17)], :2].mean(1) - q[:, P[f"hand{s}"], :2]) * [1, -1]
        hand_seen = np.median(score[:, P[f"hand{s}"]: P[f"hand{s}"] + 21], 1) > 0.35
        fore2 = d[f"fore{s}"].copy()
        l = np.linalg.norm(palm, axis=1) / near / 0.09
        hand = np.column_stack([palm / near[:, None] / 0.09 / np.maximum(1, l)[:, None], fore2[:, 2] * 0.6])
        world[f"wrist{s}"] = between(fore2, np.where(hand_seen[:, None], unit(soft(hand, 1.0)), fore2)) @ world[f"elbow{s}"]
        for joint, direction, parent in ((f"hip{s}", d[f"thigh{s}"], "pelvis"), (f"knee{s}", d[f"shin{s}"], f"hip{s}")):
            world[joint] = between(world[parent] @ np.array([0, -1.0, 0]), direction) @ world[parent]
        toe = (at[f"toe{s}"] - at[f"ankle{s}"]) / near[:, None] / 0.17
        l = np.linalg.norm(toe, axis=1)
        toe = np.column_stack([toe / np.maximum(1, l)[:, None], np.sqrt(np.maximum(0.05, 1 - np.minimum(1, l) ** 2)) * np.where(deep[f"toe{s}"] >= deep[f"ankle{s}"] - 0.03, 1, -1)])
        world[f"ankle{s}"] = between(world[f"knee{s}"] @ unit(np.array(ENDS[f"toe{s}"][1])), soft(unit(toe), 1.0)) @ world[f"knee{s}"]
    turns = np.stack([vectors(world[j] if TREE[j][0] is None else np.swapaxes(world[TREE[j][0]], -1, -2) @ world[j]) for j in JOINTS], 1)
    way = np.column_stack([at["hips"] / near[:, None], np.log(near / np.median(near)) * 2.2])
    way[:, 0] -= np.median(way[:, 0])
    feet = np.minimum(at["ankleL"][:, 1], at["ankleR"][:, 1]) / near
    way[:, 1] -= np.percentile(feet, 25)
    hands = np.concatenate([_fingers(q[:, P[f"hand{s}"]: P[f"hand{s}"] + 21, :2]) for s in "LR"], 1)
    sure = np.median(score[:, :17], 1) * (box[:, 3] > 0)
    return {"way": way * k, "turns": turns, "hands": hands, "sure": sure, "lengths": {
        **{name: round(float(lengths[2 * i]) * k, 3) for i, (name, *_) in enumerate(BONES)}, "trunk": round(float(lengths[8]) * k, 3),
        "shoulders": round(width["shoulder"] * k, 3), "hips": round(width["hip"] * k, 3)}}


def _fingers(hand: np.ndarray) -> np.ndarray:
    """For every picture five fingers from bent to straight, and thumb and index from apart to closed."""
    out = []
    for f in range(5):
        a, b, c, d = (hand[:, 1 + 4 * f + n] for n in range(4))
        way = sum(np.linalg.norm(x - y, axis=1) for x, y in ((a, b), (b, c), (c, d)))
        out.append(np.linalg.norm(a - d, axis=1) / np.maximum(way, 1e-6) * np.clip(way / np.maximum(np.linalg.norm(hand[:, 9] - hand[:, 0], axis=1) * 0.8, 1e-6), 0, 1))
    size = np.maximum(np.linalg.norm(hand[:, 9] - hand[:, 0], axis=1), 1e-6)
    out.append(1 - np.clip(np.linalg.norm(hand[:, 4] - hand[:, 8], axis=1) / size, 0, 1))
    return soft(np.stack(out, 1), 1.5)


SHORT = 20  # pictures; a shorter piece of a dance tells nothing
SEAM_S = 1.5  # the way from where one dancer stood to where the next one stands


def pieces(seen: dict, short: int = SHORT) -> list[dict]:
    """A window of the watcher's, one piece of at least `short` pictures for every dancer who was followed, without the pictures in which nobody was."""
    who, t = np.asarray(seen["who"]), seen["t"]
    ends = np.flatnonzero((np.diff(who) != 0) | (np.diff(t) > 0.2)) + 1
    out = []
    for a, b in zip(np.r_[0, ends], np.r_[ends, len(t)]):
        if b - a >= short and who[a] >= 0:
            out.append({k: v if k == "size" else v[a: b] for k, v in seen.items()})
    return out


def joined(parts: list[tuple[np.ndarray, dict]]) -> dict:
    """One body from (seconds in the song, body) of every piece. Where one piece follows on another she does not leap to the place of the
    next dancer: she goes on from where she is, and is there after a moment. Two pictures at both sides of a seam are left out, so that the
    limbs find their way, too."""
    parts, out, end = sorted(parts, key=lambda p: p[0][0]), [], None
    for t, b in parts:
        if end is not None and t[0] <= end[0]:  # seen twice
            later = t > end[0]
            if later.sum() < SHORT:
                continue
            t, b = t[later], {k: v if k == "lengths" else v[later] for k, v in b.items()}
        way = b["way"].copy()
        if end is not None and t[0] - end[0] < SEAM_S:
            keep = np.arange(len(t)) >= 2
            last = out[-1]
            out[-1] = {k: v[:-2] for k, v in last.items()}
            s = np.clip((t - t[0]) / min(SEAM_S, t[-1] - t[0]), 0, 1)
            way += (end[1] - way[:3].mean(0)) * (1 - s * s * (3 - 2 * s))[:, None]
        else:
            keep = np.ones(len(t), bool)
        end = t[-1], way[-3:].mean(0)
        out.append({"t": t[keep], "way": way[keep], **{k: b[k][keep] for k in ("turns", "hands", "sure")}})
    return {**{k: np.concatenate([p[k] for p in out]) for k in out[0]}, "lengths": max(parts, key=lambda p: len(p[0]))[1]["lengths"]}


# ------------------------------------------------------------------ and back to places

def places(turns: np.ndarray, way: np.ndarray, lengths: dict | None = None) -> dict[str, np.ndarray]:
    """Where every joint is, in metres, with the names that motion.poses() knows."""
    l = lengths or {}
    own = {"elbow": l.get("upper", 0.28), "wrist": l.get("fore", 0.24), "knee": l.get("thigh", 0.40), "ankle": l.get("shin", 0.39)}
    world, at = {}, {}
    m = matrices(turns)
    for i, joint in enumerate(JOINTS):
        parent, off = TREE[joint]
        off = np.array(off, float)
        if (name := joint.rstrip("LR")) in own:
            off = unit(off) * own[name]
        elif name in ("spine", "chest", "neck") and "trunk" in l:
            off = off * l["trunk"] / 0.48
        elif name in ("shoulder", "hip"):
            off = np.array([np.sign(off[0]) * l.get("shoulders" if name == "shoulder" else "hips", 2 * abs(off[0])) / 2, off[1] * l.get("trunk", 0.48) / 0.48, 0])
        world[joint] = m[:, i] if parent is None else world[parent] @ m[:, i]
        at[joint] = way.copy() if parent is None else at[parent] + world[parent] @ off
    for end, (parent, off) in ENDS.items():
        at[end] = at[parent] + world[parent] @ np.array(off, float)
    at["hips"], at["waist"] = at["pelvis"], at["spine"] * 0.25 + at["chest"] * 0.75
    at["face"], at["up"] = world["head"][..., 2], world["head"][..., 1]
    return at


# ------------------------------------------------------------------ kept

def write(file: Path, head: dict, sound: str, t: np.ndarray, way: np.ndarray, turns: np.ndarray, hands: np.ndarray, sure: np.ndarray) -> None:
    """The whole file or none. First line: the song, where this comes from, the joints; second: how the recording sounds, to lay another one over it;
    then a row of whole numbers a picture."""
    head = {"version": VERSION, **head, "fps": FPS, "joints": {j: {"parent": p, "rest": list(o)} for j, (p, o) in TREE.items()}, "ends": {j: {"parent": p, "rest": list(o)} for j, (p, o) in ENDS.items()},
            "row": ["ms in the song", "certainty, %", "pelvis x y z, mm", "rotation of every joint against its parent, axis times angle, mrad x y z", f"L then R hand: {' '.join(FINGERS)}, 0 to 9"]}
    rows = np.column_stack([t * 1000, sure * 100, way * 1000, turns.reshape(len(t), -1) * 1000, np.clip(hands, 0, 1) * 9]).round().astype(int)
    file.parent.mkdir(parents=True, exist_ok=True)
    part = file.with_name(f".{file.name}.{os.getpid()}")
    with part.open("w") as f:
        f.write(json.dumps(head, ensure_ascii=False) + "\n" + json.dumps({"sound": sound}) + "\n")
        f.writelines(json.dumps(row, separators=(",", ":")) + "\n" for row in rows.tolist())
    part.replace(file)


def head_of(file: Path) -> dict | None:
    """The first line alone; None for what is no such file, or one of another version."""
    try:
        with file.open() as f:
            head = json.loads(f.readline())
    except (OSError, ValueError):
        return None
    return head if isinstance(head, dict) and head.get("version") == VERSION else None


def read(file: Path) -> tuple[dict, dict] | None:
    if (head := head_of(file)) is None:
        return None
    lines = file.read_text().splitlines()
    head = {**head, **json.loads(lines[1])}
    rows = np.array([json.loads(l) for l in lines[2:]], float)
    if rows.ndim != 2 or rows.shape[1] != ROW:
        return None
    n = 5 + 3 * len(JOINTS)
    return head, {"t": rows[:, 0] / 1000, "sure": rows[:, 1] / 100, "way": rows[:, 2:5] / 1000, "turns": rows[:, 5:n].reshape(len(rows), -1, 3) / 1000, "hands": rows[:, n:] / 9}


def keypoints(file: Path) -> Path:
    return file.with_name(file.stem + ".keypoints.npz")


def write_points(file: Path, windows: list[tuple[int, float, dict]]) -> None:
    """The points themselves beside a dance `file`, from (number of the video, its second at which the song begins, window of the watcher's, turned back)."""
    windows = sorted(windows, key=lambda w: w[2]["t"][0] - w[1])
    size = np.zeros((max(v for v, *_ in windows) + 1, 2), np.int16)
    rows = {k: [] for k in ("t", "xyz", "score", "box", "video", "who")}
    for video, offset, seen in windows:
        there, size[video] = seen["who"] >= 0, seen["size"]
        rows["t"].append(np.round((seen["t"][there] - offset) * 1000).astype(np.int32))
        xyz = np.concatenate([seen["xy"][there] * 4, seen["z"][there][..., None] * 1000], 2)
        rows["xyz"].append(np.clip(np.round(xyz), -32768, 32767).astype(np.int16))
        rows["score"].append(np.clip(np.round(seen["score"][there] * 100), 0, 100).astype(np.uint8))
        rows["box"].append(np.clip(np.round(seen["box"][there]), -32768, 32767).astype(np.int16))
        rows["video"].append(np.full(there.sum(), video, np.uint8))
        rows["who"].append(seen["who"][there].astype(np.int16))
    all_ = {k: np.concatenate(v) for k, v in rows.items()}
    order = np.unique(all_["t"], return_index=True)[1]
    part = file.with_name(f".{file.name}.{os.getpid()}.npz")
    np.savez_compressed(part, size=size, **{k: v[order] for k, v in all_.items()})
    part.replace(keypoints(file))


def points(file: Path) -> dict | None:
    """What write_points() kept beside a dance, in seconds, pixels, metres and shares; None when it has none."""
    try:
        with np.load(keypoints(file)) as f:
            kept = dict(f)
    except (OSError, ValueError):
        return None
    return {**kept, "t": kept["t"] / 1000, "xyz": kept["xyz"] * [0.25, 0.25, 0.001], "score": kept["score"] / 100}
