"""Turns recordings of real dancers into poses of Velody (backend/stage/web/body.js) and packs them as small tables.

A pose is a row of SIZE numbers in the order of body.js: x, lift, z, roll, then a direction for every bone. Her left is the
left of the screen, so a dancer who faces us has his right arm there. x and z are in her units; her legs are 69 of them."""
from __future__ import annotations

import base64

import numpy as np

import skeleton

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


# ------------------------------------------------------------------ a dancer's movement on her body

FINE = 8  # keys per count of a move that was learned: hits are sharper than what is written by counts
UPPER, FORE = 46.4, 44.1  # her arms when they are bold, and where they grow (LIMB, ARMY in body.js)
ROOT = np.array([50.0, -4.0])
REACH = UPPER + FORE
PHRASES = 32  # counts; what is longer is no phrase any more but a dance
METRES = 1.65  # the dancer's measures below are those of a body this tall


def _arm(hand: np.ndarray, shoulder: np.ndarray, elbow: np.ndarray, o: int, wide: float, long: float) -> tuple[np.ndarray, np.ndarray]:
    """Directions of her upper arm and forearm so that the hand is where the dancer has it on the body: on the head, the hip, the heart.
    Everything in the frame of the chest, x to her side, y up, z ahead; the dancer in metres, she in units. A stretched arm stays one."""
    u, v, w = hand[:, 0] / wide, hand[:, 1], hand[:, 2]
    x = np.sign(u) * (np.minimum(np.abs(u), 1) * ROOT[0] + np.maximum(np.abs(u) - 1, 0) * wide * 156)
    y = -ROOT[1] + np.where(v > 0, np.minimum(v, 0.33) * 176 + np.maximum(v - 0.33, 0) * 156, np.maximum(v, -0.46) * 109 + np.minimum(v + 0.46, 0) * 130)
    on_her = np.stack([x, y, np.clip(w * 170, -50, 62)], 1)
    root = np.array([o * ROOT[0], -ROOT[1], 0.0])
    way = hand - shoulder
    far = np.linalg.norm(way, axis=1, keepdims=True) / long
    free = root + unit(way) * REACH * np.minimum(far, 1)
    k = np.clip((far - 0.62) / 0.26, 0, 1)
    target = on_her + (free - on_her) * (k * k * (3 - 2 * k)) - root
    l = np.linalg.norm(target, axis=1, keepdims=True)
    to = target / np.maximum(l, 1e-6)
    l = np.clip(l, 9, REACH * 0.995)
    pole = elbow - shoulder - to * ((elbow - shoulder) * to).sum(1, keepdims=True)
    pole = unit(pole + np.array([o * 0.02, -0.02, -0.01]))
    c = (UPPER ** 2 + l ** 2 - FORE ** 2) / (2 * UPPER * l)
    upper = to * c + pole * np.sqrt(np.maximum(0, 1 - c ** 2))
    return upper, unit(to * l - upper * UPPER)


MOST = 1.15  # radians that she turns away from us and stays


def _facing(ahead: np.ndarray, keys: int) -> tuple[np.ndarray, np.ndarray]:
    """How far the dancer is turned, and how far she is. Her arms have their places on her outline, so from behind she tells nothing: she
    turns as he does up to MOST; when he goes on around she whips through her back within a count, and is there again with her face."""
    turn = np.unwrap(np.arctan2(ahead[:, 0], ahead[:, 2]))
    round_, k = np.zeros(len(turn)), round(turn[0] / (2 * np.pi))
    for i, v in enumerate(turn):
        if abs(v - 2 * np.pi * k) > np.pi + 0.4:  # only somebody who really goes around has gone around
            k = round(v / (2 * np.pi))
        round_[i] = k
    hers = 2 * np.pi * round_ + MOST * np.tanh((turn - 2 * np.pi * round_) / MOST)
    r = max(1, keys // 3)
    w = np.hanning(2 * r + 3)[1:-1]
    return turn, np.convolve(np.pad(hers, r, mode="edge"), w / w.sum(), "valid")


def _louder(v: np.ndarray, by: float, keys: int) -> np.ndarray:
    """Directions that go further from where they are on average around that moment."""
    calm = smooth(v, keys * 1.6)
    return unit(calm + (v - calm) * by)


def _hits(rows: np.ndarray, arms: np.ndarray, turning: np.ndarray, keys: int, hold: float = 0.3) -> np.ndarray:
    """The same way through the same poses at the same moments, but she arrives early in a pose where the dancer comes to rest, holds it and leaves it late
    and fast: that is what tells a hit from a wave on a body as soft as hers. What flows goes on flowing, and a turn (`turning`, radians per key) is never held up."""
    n = len(rows)
    speed = np.r_[0, np.linalg.norm(np.diff(arms, axis=0), axis=1)]
    speed = np.convolve(np.pad(speed, 1, mode="edge"), [0.25, 0.5, 0.25], "valid")
    typical = np.percentile(speed, 75) + 1e-6
    rest = [0] + [i for i in range(1, n - 1) if speed[i] <= speed[i - 1] and speed[i] < speed[i + 1] and speed[i] < 0.6 * typical] + [n - 1]
    rest = [i for k, i in enumerate(rest) if k == 0 or i - rest[k - 1] >= keys // 4 or i == n - 1]
    when = np.arange(n, dtype=float)
    for a, b in zip(rest, rest[1:]):
        if b - a < 3:
            continue
        still = hold * float(np.clip(1.25 - speed[a] / typical * 1.6, 0, 1)) * float(np.clip(1.6 - turning[a: b + 1].max() * keys / 1.2, 0, 1))
        x = (np.arange(a, b + 1) - a) / (b - a)
        when[a: b + 1] = a + (b - a) * np.clip((x - still / 2) / (1 - still), 0, 1)  # as much early there as late away: on the whole she is with him
    i = np.minimum(when.astype(int), n - 2)
    f = (when - i)[:, None]
    return rows[i] * (1 - f) + rows[i + 1] * f


def her(body: dict, lengths: dict | None, at: np.ndarray, one: int, counts: int) -> np.ndarray:
    """Poses of Velody, FINE per count and the one she arrives at, from a skeleton in the time of a song whose counts are at seconds `at`."""
    pad = 2  # counts before and after, for what looks around
    grid = np.arange(-pad * FINE, (counts + pad) * FINE + 1) / FINE + one
    t = np.interp(grid, np.arange(len(at)), at)
    p = skeleton.places(body["turns"], body["way"], lengths)
    on = lambda v: np.stack([np.interp(t, body["t"], v[:, c]) for c in range(v.shape[1])], 1)  # noqa: E731
    j = {k: on(v) for k, v in p.items()}
    middle = (j["shoulderL"] + j["shoulderR"]) / 2
    chest = skeleton.frame(j["shoulderR"] - j["shoulderL"], middle - j["hips"])
    l = lengths or {}
    wide, long = l.get("shoulders", 0.34) / 2, l.get("upper", 0.28) + l.get("fore", 0.24)
    inside = lambda v: np.einsum("nij,ni->nj", chest, v - middle)  # noqa: E731
    outside = lambda v: np.einsum("nij,nj->ni", chest, v)  # noqa: E731
    turn, back = _facing(chest[:, :, 2], FINE)
    c, z = np.cos(back - turn), np.sin(back - turn)
    faced = lambda v: np.column_stack([v[:, 0] * c + v[:, 2] * z, v[:, 1], v[:, 2] * c - v[:, 0] * z])  # noqa: E731  turned as far as she turns
    d = {}
    for s, o in (("L", -1), ("R", 1)):
        shoulder, elbow, wrist = (inside(j[f"{n}{s}"]) for n in ("shoulder", "elbow", "wrist"))
        upper, fore = _arm(wrist, shoulder, elbow, o, wide, long)
        away = np.clip((o * unit(elbow - shoulder)[:, 0] - 0.1) / 0.35, 0, 1)  # an elbow that leaves the body is seen beside it
        for v in (upper, fore):
            v[:, 2] = np.where(v[:, 2] < 0, v[:, 2] * 0.35, v[:, 2] * (1 - 0.4 * away))  # nothing is told behind her
        upper[:, 0] += o * 0.35 * away
        d[f"upper{s}"], d[f"fore{s}"] = faced(outside(unit(upper))), faced(outside(unit(fore)))
        palm = faced(unit(j[f"tip{s}"] - j[f"wrist{s}"]))
        d[f"hand{s}"] = unit(palm + d[f"fore{s}"] * 0.6)
        for name, a, b in (("thigh", "hip", "knee"), ("shin", "knee", "ankle")):
            v = faced(unit(j[f"{b}{s}"] - j[f"{a}{s}"]))
            v[:, 0] *= 1.35 + 0.9 * np.clip((np.abs(v[:, 0]) - 0.1) / 0.25, 0, 1)  # a wide stance is wide, a kick is a kick
            d[f"{name}{s}"] = unit(v)
        d[f"foot{s}"] = unit(faced(unit(j[f"toe{s}"] - j[f"ankle{s}"])) + [o * 0.35, -0.1, 0.1])
    d["pelvis"], d["chest"] = _louder(faced(unit(j["waist"] - j["hips"])), 1.9, FINE), _louder(faced(unit(j["neck"] - j["waist"])), 1.9, FINE)
    d["neck"] = _louder(faced(unit(unit(j["head"] - j["neck"]) + j["up"])), 1.7, FINE)
    d["face"] = unit(faced(unit(j["face"])) + [0, 0, 0.6])  # she looks at him more than dancers do
    d["shoulders"], d["hips"] = _louder(faced(unit(j["shoulderR"] - j["shoulderL"])), 1.5, FINE), _louder(faced(unit(j["hipR"] - j["hipL"])), 1.7, FINE)
    leg = l.get("thigh", 0.4) + l.get("shin", 0.39)
    k = LEGS / leg
    rows = np.zeros((len(grid), SIZE))
    for i, bone in enumerate(BONES):
        rows[:, 4 + 3 * i: 7 + 3 * i] = d[bone] * [1, -1, 1]
    way = j["hips"] * k
    long = counts > PHRASES
    calm = smooth(way, 8 * FINE) if long else np.median(way, 0)[None]  # in a whole song the dancer wanders, or the camera does
    rows[:, 0], rows[:, 2] = (way[:, 0] - calm[:, 0]) * 1.15, (way[:, 2] - calm[:, 2]) * 0.6
    low = np.minimum(j["ankleL"][:, 1], j["ankleR"][:, 1])
    floor = np.array([np.percentile(low[max(0, i - 2 * FINE): i + 2 * FINE + 1], 20) for i in range(len(low))])
    rows[:, 1] = np.maximum(0, (low - floor) * k - 2.0) * 1.5
    side = np.cross(j["up"], j["face"])
    rows[:, 3] = np.arctan2(-side[:, 1], np.hypot(side[:, 0], side[:, 2])) * 1.4
    for c in (0, 2):
        rows[:, c] = np.clip(rows[:, c] * min(1.0, 58 / max(1.0, np.percentile(np.abs(rows[:, c]), 98 if long else 100))), -58, 58)
    arms = np.concatenate([d[f"{b}{s}"] * w for b, w in (("upper", UPPER), ("fore", FORE)) for s in "LR"], 1)
    line = d["shoulders"]
    turning = np.abs(np.gradient(np.unwrap(np.arctan2(line[:, 2], line[:, 0]))))
    rows = _hits(rows, arms, turning, FINE)
    for i in range(4, SIZE, 3):
        rows[:, i: i + 3] = unit(rows[:, i: i + 3])
    return rows[pad * FINE: (pad + counts) * FINE + 1]


SEEN = 0.4  # certainty from which on a picture shows the dancer
BLINK, LEAST = 2, 4  # counts: a shorter gap lies between what was seen before and after it, and a shorter dance is none


def whole(body: dict, lengths: dict | None, at: np.ndarray) -> tuple[int, np.ndarray, list[list[int]]]:
    """All that was seen of a dance: the count at which it begins, its poses as her() makes them, and from which count to which the
    dancer was really seen. Between those the poses only lead from one to the other."""
    good = body["sure"] >= SEEN
    t = body["t"][good]
    first = int(np.searchsorted(at, t[0])) if len(t) else 0
    counts = int(np.searchsorted(at, t[-1], "right")) - 1 - first if len(t) else 0
    if counts < LEAST:
        return first, np.zeros((1, SIZE)), []
    edges = at[first: first + counts + 1]
    seen = np.histogram(t, edges)[0] >= 0.6 * np.diff(edges) * skeleton.FPS
    change = np.flatnonzero(np.diff(np.r_[False, seen, False]))
    spans: list[list[int]] = []
    for a, z in change.reshape(-1, 2).tolist():
        if spans and a - spans[-1][1] <= BLINK:
            spans[-1][1] = z
        else:
            spans.append([a, z])
    clear = {**body, **{k: body[k][good] for k in ("t", "way", "turns")}}  # what was guessed in between pulls at nothing
    return first, her(clear, lengths, at, first, counts), [s for s in spans if s[1] - s[0] >= LEAST]


def moments(at: np.ndarray, one: int, counts: int) -> np.ndarray:
    """The seconds of the keys of `counts` counts from count `one` on, and of the one they arrive at."""
    return np.interp(np.arange(counts * FINE + 1) / FINE + one, np.arange(len(at)), at)


def fingers(body: dict, at: np.ndarray, one: int, counts: int) -> np.ndarray:
    """What her hands do on the same keys as the rows of her(), her left one first: how straight every finger is, thumb first, and how near
    thumb and index are, 0 to 9."""
    t = moments(at, one, counts)
    good = body["sure"] >= SEEN
    if not good.any():
        good[:] = True
    hands = body["hands"][good]
    keys = np.stack([np.interp(t, body["t"][good], hands[:, c]) for c in range(12)], 1)
    return np.clip(np.round(keys * 9), 0, 9).astype(np.uint8).reshape(-1, 2, 6)


def pack_fingers(a: np.ndarray) -> str:
    return base64.b64encode(a.astype(np.uint8).tobytes()).decode()


# ------------------------------------------------------------------ every joint of every finger

UNSEEN = 255  # of a joint: there the page goes by fingers()
SURE = 0.3  # a point below it was not seen (skeleton.py)
GAP_S = 0.2  # what lies further apart does not belong together, as in skeleton.pieces()
EXACT_S = 0.0005  # half of what the times of the points are rounded to
SLACK = 0.15  # radians; the bones of a stretched finger are never quite in one line, and those of a shaky one even less
FOLDED = np.array([[0.9, 1.0, 1.4], *[[1.3, 1.75, 1.05]] * 4])  # radians from which on a joint is wholly bent, thumb first; the fingers as PHALANX in web/body.js
CHAINS = np.array([[0, *range(1 + 4 * f, 5 + 4 * f)] for f in range(5)])  # points of a hand along every finger, from the wrist to the tip
SHORT_PX, SHORT = 2.0, 0.12  # a bone that is seen shorter, in pixels or of the palm, points at us or is a guess: it has no direction


def _joints(xy: np.ndarray, sure: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """How far every joint of the fingers is turned in every picture, 0 to 1, (n, 2, 5, 3), and whether that can be told. A joint needs its own
    three points only: one finger that is hidden takes nothing from the others."""
    starts = [skeleton.P[f"hand{s}"] for s in "LR"]
    points = np.stack([xy[:, a: a + 21] for a in starts], 1)[:, :, CHAINS]
    told = np.stack([sure[:, a: a + 21] for a in starts], 1)[:, :, CHAINS] >= SURE
    told &= np.isfinite(points).all(-1)
    bone = np.diff(np.where(told[..., None], points, 0), axis=3)
    long, whole_ = np.hypot(bone[..., 0], bone[..., 1]), told[..., :-1] & told[..., 1:]
    palm = np.where(whole_[:, :, 1:, 0], long[:, :, 1:, 0], 0).max(2)
    clear = whole_ & (long >= np.maximum(SHORT_PX, SHORT * palm)[..., None, None])
    a, b = bone[..., :-1, :], bone[..., 1:, :]
    turn = np.abs(np.arctan2(a[..., 0] * b[..., 1] - a[..., 1] * b[..., 0], (a * b).sum(-1)))
    return np.clip((turn - SLACK) / (FOLDED - SLACK), 0, 1), clear[..., :-1] & clear[..., 1:]


def bends(points: dict | None, times: np.ndarray) -> np.ndarray:
    """How far every joint of her fingers is bent at `times`: uint8 (times, 2, 5, 3), her left hand first, thumb to little finger, from the root to
    the tip; 0 is straight, 254 wholly bent, UNSEEN what nobody can tell. `points` are those of one dancer as skeleton.points() gives them ("t",
    "xyz", "score", "who", "video"), in the same seconds as `times`. Nothing is made up between two dancers, two videos or over a gap; when
    there are no points, or broken ones, nothing can be told at all."""
    times = np.asarray(times, float)
    out = np.full((len(times), 2, 5, 3), UNSEEN, np.uint8)
    try:
        t, xyz, score, who, video = (np.asarray(points[k], float) for k in ("t", "xyz", "score", "who", "video"))
    except (KeyError, TypeError, ValueError):
        return out
    n = t.size
    if not n or t.shape != (n,) or xyz.shape != (n, 133, 3) or score.shape != (n, 133) or who.shape != (n,) or video.shape != (n,):
        return out
    if not np.isfinite(t).all() or (np.diff(t) <= 0).any():
        return out
    value, good = (v.reshape(n, -1) for v in _joints(xyz[..., :2], score))
    good &= (who >= 0)[:, None]
    run = np.cumsum(np.r_[False, (np.diff(who) != 0) | (np.diff(video) != 0)])
    # without the shiver of a measurement, wherever a picture has neighbours of its own kind; one wrong picture leaves no trace
    amid = good[:-2] & good[1:-1] & good[2:] & ((run[:-2] == run[2:]) & (t[2:] - t[:-2] <= GAP_S + EXACT_S))[:, None]
    for calm in (lambda v: np.median(v, 0), lambda v: (v[0] + 2 * v[1] + v[2]) / 4):
        value[1:-1] = np.where(amid, calm(np.stack([value[:-2], value[1:-1], value[2:]])), value[1:-1])
    keys = out.reshape(len(times), value.shape[1])
    for c in range(value.shape[1]):
        seen = np.flatnonzero(good[:, c])
        if not len(seen):
            continue
        there, v = t[seen], value[seen, c]
        z = np.minimum(np.searchsorted(there, times), len(seen) - 1)
        a = np.maximum(z - 1, 0)
        gap = there[z] - there[a]
        between = (times >= there[a]) & (times <= there[z]) & (gap <= GAP_S + EXACT_S) & (run[seen[a]] == run[seen[z]])
        last = np.abs(times - there[z]) <= np.abs(times - there[a])
        on = np.abs(times - there[np.where(last, z, a)]) <= EXACT_S
        f = np.where(between, (times - there[a]) / np.maximum(gap, 1e-9), last)
        told = between | on
        keys[told, c] = np.round((v[a] * (1 - f) + v[z] * f)[told] * 254)
    return out


def pack_bends(a: np.ndarray) -> str:
    return base64.b64encode(a.astype(np.uint8).tobytes()).decode()
