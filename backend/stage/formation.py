"""Where everybody of a group stands, and from where the camera looks: one stage out of several videos of the same performance.

recover(sources, members, frames) takes what was read from videos that were laid over the same recording before. It never guesses who somebody is:
a name comes only from "tracks", which a person has filled in. What was not measured is said to be missing, and is never made to look measured.

A source: {"id", "edition", "kind": "wide" | "broadcast" | "individual", "offset": seconds of the video at which the recording begins,
  "tracks": {track: member}, "data": arrays or an open npz, "mirrored": the video shows a mirror (left out: it does not), "calibration"}
Its data, a row a picture (N) and a row for everybody in a picture (M):
  t (N) seconds; size [lines, columns]; shot (N) another number after a cut; camera_score (N) 0 to 1
  flow (N, 4)   how the background moved since the picture before: right and down in shares of width and height, logarithm of the scale,
                radians clockwise on the screen; scale and turn are about the middle of the picture. The first row of a shot says nothing
  frame, track (M); xy (M, 133, 2) pixels; z (M, 133) metres away from us; score (M, 133); box (M, 4) pixels
"calibration" is one of these or a list of them, one for a shot, marked on the floor in the pixels of the file as it is (also when it is a mirror):
  {"t": seconds of the video, "points": [[x, y, stage x, stage z], ...]}   four at least, six or more so that a wrong one shows
  {"t": seconds of the video, "homography": 3 x 3, pixels to stage x and z}
Without "t" it is for the only shot there is. A wide camera is taken to stand still where nothing can be told of its movement.

Stage: one length is the standing height of a dancer, x to the right of the audience's picture, y up, z towards the audience, the floor is y = 0.

How a place is found: a foot that stays where it is while the background is held still stands on the floor, so its pixel is a point of the floor. The
body is upright above its feet, in a plane that faces the camera. A camera that nobody calibrated is reckoned from feet whose places are known from a
calibrated one at the same moment, for one shot at a time, and must explain all of them with one place, one lens and the measured
movement of the background. The size of a dancer in the picture never tells a distance. A camera that travels does not fit, and is reported.

The answer:
  actors {member: {
    track (n)          number of the member while on stage, 0 while a calibrated wide video shows the stage without them
    observed (n)       the place and the body were both measured here; everything else is filled in, or not known
    interpolated (n)   filled in over at most BRIDGE frames between two measured places
    root (n, 2)        x and z of the pelvis; feet (n, 2, 3) x y z, first L then R of skeleton.py; planted (n, 2)
    uncertainty (n)    of the root, one deviation, infinite where nothing was measured
    source (n)         index in "sources" of the video from which the body was read, -1 for none
    eye, lean          (n, 3), (n) camera centre and roll in radians of that very observation; nan without calibration
    points             {"t", "xy", "z", "score", "box", "who", "size"} for skeleton.pieces() and then skeleton.body(); who is -1 where nobody was read,
                       another number for every video, shot and track. Only calibrated pictures supply them, unless none shows this member at all
  }}                   root and feet are nan throughout for somebody who was never placed, so that no reader can take them for a place
  camera None or {"rail" (n, 4) yaw, elevation, roll in degrees and range, "aim" (n, 3), "shot" (n), "observed" (n), "distance" (n), "fov" (n), "source"}
    The camera stands at aim + range * (sin yaw cos elevation, sin elevation, cos yaw cos elevation). Roll is positive when the camera turns
    clockwise. The aim is where the line of sight passes the mark of the stage, not a dancer. Range is that of a lens of LENS degrees which shows
    things at the aim as large, because the stage has one lens; "distance" and "fov" are those of the real camera. All nan where nothing is known.
  sources [{"id", "kind", "used", "why", "late_ms", "against", "geometry": [{"shot", "from", "till", "how", "rms", "contacts", "why"}]}]
  conflicts [{"kind", "source", "members", "from", "till", ...}]   what contradicts itself, also where others settled it
  gaps [{"member", "from", "till", "why", "filled"}]   on stage, not measured; filled: short enough to be interpolated
  blockers [{"scope": "source" | "camera" | "member", "id", "from", "till", "why"}]   what has to be settled before this may be a reference
Spans are frames, half open."""
from __future__ import annotations

from itertools import combinations
from types import SimpleNamespace

import numpy as np

import skeleton

FPS = skeleton.FPS
RANK = {"wide": 0, "broadcast": 1, "individual": 2}  # whom to believe when two videos disagree about the time
LENS = 52.0  # degrees from top to bottom, the lens of web/way.js on a wide screen
MARK = np.array([0.0, 0.55, 0.0])  # what the aim of a camera is measured at

SEEN = 0.3  # score of a point
APART_S = 0.07  # seconds between two pictures over which a movement is a straight line
SURE = 0.5  # camera_score; group_watch.py gives 0.35 to a background that may be a wall of lights
PATCH = 3  # pictures without a measured movement of the camera that may be bridged
LEAP = 0.35  # standing heights in one picture: nobody moves so, only a cut does
STILL = 6  # frames for which a foot stays: at the top of a jump it hangs for less
STAYS = 0.014  # standing heights by which a standing foot may shiver in the picture
LIFTED = 0.22  # a still foot that seems so much farther away than it is hangs in the air
AIRBORNE = 24  # frames between two contacts over which the depth of a body is known
WEAK = 0.35  # a place that may be wrong by more is none
NEAR = 0.18  # two videos mean the same place
AGREES = 15  # frames without a break for which another video says the same: two who pass each other are at one place for less
MISFIT = 0.012  # share of the picture's height by which a camera may miss its points
CONTACTS = 6
TOUCH, HIDES = 0.3, 0.7  # share of the smaller box that lies in the other
BRIDGE = 15
AWAY = 15  # frames without somebody on a stage that is seen whole, before they have left it
LAG = 12  # frames in which another offset is looked for
MOVING = 0.006  # standing heights a frame that joints rise or sink on average: below it only the shiver of the reader is left

FEET = (((20, 21, 22), 16), ((17, 18, 19), 15))  # big toe, small toe, heel and ankle, L and R
HIPS = [11, 12]
BODY = 23  # points of the body and the feet
MOVES = [skeleton.P[k] for k in ("nose", "elbowL", "elbowR", "wristL", "wristR", "kneeL", "kneeR", "ankleL", "ankleR")]
SHAPES = {"t": ("N",), "shot": ("N",), "flow": ("N", 4), "camera_score": ("N",), "frame": ("M",), "track": ("M",), "xy": ("M", 133, 2),
          "z": ("M", 133), "score": ("M", 133), "box": ("M", 4), "size": (2,)}


class Refused(ValueError):
    """Why a source is not used."""


def _runs(mask: np.ndarray) -> list[tuple[int, int]]:
    return [(int(a), int(b)) for a, b in np.flatnonzero(np.diff(np.r_[False, mask, False])).reshape(-1, 2)]


def _spans(use: np.ndarray, *keys: np.ndarray) -> list[tuple[int, int]]:
    """The runs in which every key stays the same."""
    change = np.zeros(len(use) + 1, bool)
    change[[0, -1]] = True
    for k in keys:
        change[1:-1] |= k[1:] != k[:-1]
    first = use & (change[:-1] | ~np.r_[False, use[:-1]])
    last = use & (change[1:] | ~np.r_[use[1:], False])
    return [(int(a), int(b) + 1) for a, b in zip(np.flatnonzero(first), np.flatnonzero(last))]


def _between(v: np.ndarray, a: np.ndarray, b: np.ndarray, part: np.ndarray) -> np.ndarray:
    w = part.reshape(-1, *[1] * (v.ndim - 1))
    return v[a] * (1 - w) + v[b] * w


def _share(a: np.ndarray, b: np.ndarray) -> np.ndarray:
    """What share of the smaller box lies in the other."""
    wide = np.minimum(a[:, 2:], b[:, 2:]) - np.maximum(a[:, :2], b[:, :2])
    least = np.minimum(*(np.prod(q[:, 2:] - q[:, :2], axis=1) for q in (a, b)))
    return np.prod(np.maximum(0, wide), axis=1) / np.maximum(least, 1e-9)


# ------------------------------------------------------------------ the camera
# Pictures are measured from their middle, in shares of their height, x to the right and y down. A camera is a lens f in the same unit, a turn R
# whose rows are its right, its down and its forward on the stage, and its place C.

def _project(f: np.ndarray, R: np.ndarray, C: np.ndarray, at: np.ndarray) -> np.ndarray:
    q = np.einsum("...ij,...j->...i", R, at - C)
    return q[..., :2] / np.maximum(q[..., 2:], 0.05) * np.asarray(f)[..., None]


def _rays(f: np.ndarray, R: np.ndarray, p: np.ndarray) -> np.ndarray:
    d = np.concatenate([p / f[:, None], np.ones((len(p), 1))], 1)
    return skeleton.unit(np.einsum("...ji,...j->...i", R, d))


def _floor(C: np.ndarray, d: np.ndarray) -> np.ndarray:
    """Where rays meet the floor; nan for those that hardly go down."""
    down = d[:, 1:2]
    return np.where(down < -0.02, C - d * C[:, 1:2] / np.minimum(down, -0.02), np.nan)


def _views(f: float, R: np.ndarray, g: int, moves: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Lens and turn in every picture of a shot, from those in picture g and from how the background moves while the camera turns and zooms."""
    if not moves.any():
        return np.full(len(moves), f), np.broadcast_to(R, (len(moves), 3, 3))
    logs = np.cumsum(moves[:, 2])
    lens = f * np.exp(logs - logs[g])
    turn = skeleton.matrices(np.stack([-moves[:, 1] / lens, moves[:, 0] / lens, moves[:, 3]], 1))
    way = np.empty((len(moves), 3, 3))
    way[0] = np.eye(3)
    for i in range(1, len(moves)):
        way[i] = turn[i] @ way[i - 1]
    return lens, way @ way[g].T @ R


def _held(moves: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """(s, b): a background point z, a complex number, stays at z * exp(-s) - b."""
    s = np.cumsum(moves[:, 2] + 1j * moves[:, 3])
    return s, np.cumsum((moves[:, 0] + 1j * moves[:, 1]) * np.exp(-s))


def _homography(a: np.ndarray, b: np.ndarray) -> np.ndarray:
    def even(v: np.ndarray) -> np.ndarray:
        s = 1 / max(1e-9, float(v.std()))
        return np.array([[s, 0, -s * v[:, 0].mean()], [0, s, -s * v[:, 1].mean()], [0, 0, 1]])
    one, two = even(a), even(b)
    p, q = (np.column_stack([v, np.ones(len(v))]) @ m.T for v, m in ((a, one), (b, two)))
    none = np.zeros_like(p)
    rows = np.concatenate([np.hstack([-p, none, p * q[:, :1]]), np.hstack([none, -p, p * q[:, 1:2]])])
    return np.linalg.inv(two) @ np.linalg.eigh(rows.T @ rows)[1][:, 0].reshape(3, 3) @ one


def _start(H: np.ndarray, at: np.ndarray, p: np.ndarray) -> tuple[float, np.ndarray, np.ndarray]:
    """The camera that sees the floor so. Seen in a mirror it comes out below the floor."""
    H = H / np.linalg.norm(H)
    (a, b, _), (c, d, _), (e, k, _) = H
    # the two directions of the floor are as long as each other and at right angles; that tells the lens
    one, two = np.array([a * b + c * d, a * a + c * c - b * b - d * d]), np.array([e * k, e * e - k * k])
    square = -(one @ two) / max(one @ one, 1e-12)
    best = None
    for f in [1.0, 2.0, 4.0] + ([square ** -0.5] if 0.0025 < square < 11 else []):
        m = H / np.array([[f], [f], [1.0]])
        m *= 2 / max(1e-9, np.linalg.norm(m[:, 0]) + np.linalg.norm(m[:, 1]))
        if (at[:, [0, 2]] @ m[2, :2] + m[2, 2]).mean() < 0:
            m = -m
        x = skeleton.unit(m[:, 0])
        z = skeleton.unit(m[:, 1] - x * (x @ m[:, 1]))
        R = np.stack([x, np.cross(z, x), z], 1)
        C = -R.T @ m[:, 2]
        off = float(((_project(f, R, C, at) - p) ** 2).sum())
        if best is None or off < best[0]:
            best = off, (f, R, C)
    return best[1]


def _refined(f: float, R: np.ndarray, C: np.ndarray, error) -> tuple[float, np.ndarray, np.ndarray]:
    """Levenberg and Marquardt's way to the least squares of error(f, R, C)."""
    def made(p: np.ndarray) -> tuple[float, np.ndarray, np.ndarray]:
        return f * float(np.exp(np.clip(p[0], -3, 3))), skeleton.matrices(p[1:4]) @ R, C + p[4:]
    p, damp, h = np.zeros(7), 1e-3, 1e-5
    e = error(*made(p))
    for _ in range(40):
        J = np.stack([(error(*made(p + d)) - e) / h for d in np.eye(7) * h], 1)
        A = J.T @ J
        step = np.linalg.lstsq(A + damp * np.diag(np.diag(A) + 1e-9), -J.T @ e, rcond=None)[0]
        new = error(*made(p + step))
        if new @ new < e @ e:
            done = e @ e - new @ new <= 1e-7 * (e @ e)
            p, e, damp = p + step, new, damp * 0.3
            if done:
                break
        else:
            damp *= 5
            if damp > 1e8:
                break
    return made(p)


def _fitted(p: np.ndarray, at: np.ndarray, row: np.ndarray, moves: np.ndarray, least: int) -> SimpleNamespace:
    """The one camera that sees floor points `at` as `p` in the pictures `row` of a shot: {g, f, R, C, rms, count} or {why}."""
    if len(p) < least:
        return SimpleNamespace(why="few_points")
    flat = at[:, [0, 2]]
    if np.linalg.svd(flat - flat.mean(0), compute_uv=False)[1] / len(flat) ** 0.5 < 0.12:
        return SimpleNamespace(why="flat_points")  # all on a line: any elevation would do
    g = int(np.median(row))
    s, b = _held(moves)
    z = ((p[:, 0] + 1j * p[:, 1]) * np.exp(-s[row]) - b[row] + b[g]) * np.exp(s[g])
    still = np.stack([z.real, z.imag], 1)
    keep = np.ones(len(p), bool)
    for _ in range(3):
        f, R, C = _start(_homography(flat[keep], still[keep]), at[keep], still[keep])
        if C[1] < 0:
            return SimpleNamespace(why="mirrored")

        def error(f_: float, R_: np.ndarray, C_: np.ndarray, use: np.ndarray = keep) -> np.ndarray:
            lens, turn = _views(f_, R_, g, moves)
            return (_project(lens[row[use]], turn[row[use]], C_, at[use]) - p[use]).ravel()
        f, R, C = _refined(f, R, C, error)
        off = np.linalg.norm(error(f, R, C, np.ones(len(p), bool)).reshape(-1, 2), axis=1)
        good = off <= max(3 * float(np.median(off)), MISFIT / 2)
        if good.sum() < max(least, 0.7 * len(p)):
            return SimpleNamespace(why="camera_residual")
        if (good == keep).all():
            break
        keep = good
    rms = float(np.sqrt((off[keep] ** 2).mean()))
    if not np.isfinite(rms) or rms > MISFIT:
        return SimpleNamespace(why="camera_residual")
    if not 0.3 <= f <= 20 or C[1] < 0.05:
        return SimpleNamespace(why="camera_lens")
    return SimpleNamespace(why=None, g=g, f=f, R=R, C=C, rms=rms, count=int(keep.sum()))


# ------------------------------------------------------------------ one video, in the time of the song

def _checked(source: dict) -> dict:
    try:
        d = {k: np.array(source["data"][k]) for k in SHAPES}
    except (KeyError, TypeError, ValueError):
        raise Refused("data") from None
    count = {"N": len(d["t"]) if d["t"].ndim else 0, "M": len(d["frame"]) if d["frame"].ndim else 0}
    if any(d[k].dtype.kind not in "biuf" or d[k].shape != tuple(count.get(c, c) for c in shape) for k, shape in SHAPES.items()):
        raise Refused("data")
    for k in ("t", "flow", "camera_score", "xy", "z", "score", "box", "size"):
        d[k] = d[k].astype(float)
    if count["N"] < 2 or not np.isfinite(d["t"]).all() or np.any(np.diff(d["t"]) <= 0) or not np.isfinite(d["box"]).all() or not np.all(d["size"] > 0):
        raise Refused("data")
    if any(np.any(d[k] != np.floor(d[k])) for k in ("frame", "track", "shot")) or np.any(d["track"] <= 0) or np.any((d["frame"] < 0) | (d["frame"] >= count["N"])):
        raise Refused("data")
    for k in ("frame", "track", "shot"):
        d[k] = d[k].astype(np.int64)
    if len(set(zip(d["frame"].tolist(), d["track"].tolist()))) != count["M"]:
        raise Refused("data")
    blind = ~(np.isfinite(d["xy"]).all(2) & np.isfinite(d["z"]) & np.isfinite(d["score"]))
    d["xy"][blind], d["z"][blind], d["score"][blind] = 0, 0, 0
    lost = ~(np.isfinite(d["flow"]).all(1) & np.isfinite(d["camera_score"]))
    d["flow"][lost], d["camera_score"][lost] = 0, 0
    if source.get("mirrored"):
        d = skeleton.turned(d)
        d["flow"] = d["flow"] * [-1, 1, 1, -1]
    return d


class _Clip:
    """A source as 30 frames a second of the song: what was seen in each frame, by whom, and how the camera moved."""

    def __init__(self, source: dict, members: list[str], frames: int, log: list):
        self.id, self.kind, self.log, self.n = source["id"], source.get("kind"), log, frames
        if self.kind not in RANK:
            raise Refused("kind")
        try:
            self.offset = float(source["offset"])
            named = {int(k): v for k, v in source["tracks"].items()}
        except (KeyError, TypeError, ValueError, AttributeError):
            raise Refused("offset_or_tracks") from None
        if not np.isfinite(self.offset):
            raise Refused("offset_or_tracks")
        self.mirrored = bool(source.get("mirrored"))
        self.data = d = _checked(source)
        self.h, self.w = d["size"]
        self.time = d["t"] - self.offset
        for track, member in named.items():
            if member not in members:
                self.note("member", 0, frames, [str(member)], track=track)
        self.named = {k: v for k, v in named.items() if v in members}
        self._cut()
        self._sample()
        self.people = {m: p for m in members if (p := self._person(m)) is not None}
        n = frames
        self.f, self.R, self.C, self.rms = np.full(n, np.nan), np.full((n, 3, 3), np.nan), np.full((n, 3), np.nan), np.zeros(n)
        self.why: dict[int, str] = {}
        self.how: dict[int, SimpleNamespace] = {}

    def note(self, kind: str, a: int, b: int, members: list[str] = (), **more) -> None:
        self.log.append({"kind": kind, "source": self.id, "members": list(members), "from": int(a), "till": int(b), **more})

    def _frame(self, row: int) -> int:
        return int(np.clip(round(self.time[row] * FPS), 0, self.n))

    def _middle(self, px: np.ndarray) -> np.ndarray:
        return (px - [self.w / 2, self.h / 2]) / self.h

    def _cut(self) -> None:
        """Shots, and links: stretches of a shot in which the movement of the camera is known from one picture to the next."""
        d, n = self.data, len(self.time)
        cut = np.r_[True, np.diff(d["shot"]) != 0]
        move = d["flow"] * [self.w / self.h, 1, 1, 1]
        sure = d["camera_score"] >= SURE
        if self.kind == "wide":
            move[~sure], sure[:] = 0, True
        move[cut] = 0
        # everybody from one picture to the next they are seen in, against what the background did
        order = np.lexsort((d["frame"], d["track"]))
        a, b = order[:-1], order[1:]
        same = d["track"][a] == d["track"][b]
        a, b = a[same], b[same]
        row, next_ = d["frame"][b], d["frame"][b] - d["frame"][a] == 1
        size = np.maximum(d["box"][:, 3] - d["box"][:, 1], 1) / self.h
        grow, went = np.exp(move[row, 2] + 1j * move[row, 3]), move[row, 0] + 1j * move[row, 1]
        leap = np.full(len(a), np.inf)
        hips = d["score"][:, HIPS].min(1) > SEEN
        for at, seen in ((d["xy"][:, HIPS].mean(1), hips), ((d["box"][:, :2] + d["box"][:, 2:]) / 2, hips | True)):  # points that leap alone are misread
            z = self._middle(at) @ [1, 1j]
            leap = np.minimum(leap, np.where(seen[a] & seen[b], np.abs(z[b] - grow * z[a] - went) / size[b], np.inf))
        self.doubtful: dict[int, int] = {}  # track: the row from which it may be somebody else
        broken = np.zeros(n, bool)
        for r in np.unique(row[next_ & (leap > LEAP)]):
            here = next_ & (row == r)
            if cut[r]:
                continue
            if np.median(leap[here]) > LEAP:
                other = abs(float(np.median(np.log(size[b[here]] / size[a[here]])))) > 0.15
                if sure[r] or other:
                    cut[r] = True
                    self.note("unmarked_cut", self._frame(r), self._frame(r) + 1)
                broken[r] = True
            else:
                for k in np.flatnonzero(here & (leap > LEAP)):
                    self._suspect("track_leap", int(d["track"][b[k]]), int(r))
        many, stay = np.bincount(d["frame"], minlength=n), np.bincount(row[next_], minlength=n)
        for r in np.flatnonzero((many[1:] >= 2) & (many[:-1] >= 2) & (stay[1:] == 0) & ~cut[1:]) + 1:
            cut[r] = True
            self.note("unmarked_cut", self._frame(r), self._frame(r) + 1)
        shot = np.cumsum(cut)
        farthest = np.zeros(n)
        np.maximum.at(farthest, row[next_], leap[next_])  # where nobody leaps it was a flash and no cut
        for k in np.flatnonzero((shot[d["frame"][a]] != shot[row]) & ~(next_ & (farthest[row] <= LEAP))):
            self._suspect("track_across_cut", int(d["track"][b[k]]), int(row[k]))  # nobody can be followed over a cut
        move[cut | broken] = 0
        known, edge = np.ones(n, bool), cut | broken | np.r_[True, np.diff(self.time) > APART_S]
        for s, e in _runs(~sure & ~edge):
            beside = [r for r in (s - 1, e) if 0 <= r < n and sure[r] and not edge[r]]
            if e - s <= PATCH and beside:
                move[s:e], known[s:e] = move[beside].mean(0), False
            else:
                move[s:e], edge[s:e] = 0, True
        move[edge] = 0
        link = np.cumsum(edge)
        if self.kind == "wide":
            for s, e in _spans(np.ones(n, bool), link):
                if np.abs(np.cumsum(move[s:e], 0)).max() < 0.01:
                    move[s:e] = 0  # a camera that stands does not creep away over a whole song
        self.row_shot, self.row_link, self._move, self._known = shot, link, move, known

    def _suspect(self, kind: str, track: int, row: int) -> None:
        if row < self.doubtful.get(track, len(self.time)):
            self.doubtful[track] = row
            who = [self.named[track]] if track in self.named else []
            self.note(kind, self._frame(row), self._frame(row) + 1, who, track=track)

    def _sample(self) -> None:
        s, link, now = self.time, self.row_link, np.arange(self.n) / FPS
        low = np.searchsorted(s, now + 0.004, "right") - 1
        valid = low >= 0
        low = np.maximum(low, 0)
        high = np.minimum(low + 1, len(s) - 1)
        far = s[high] - s[low]
        inside = (high > low) & (link[high] == link[low]) & (far <= APART_S)
        self.valid = valid & (inside | (np.abs(now - s[low]) <= 0.045))
        self.low, self.high = low, high
        self.part = np.where(inside, np.clip((now - s[low]) / np.maximum(far, 1e-9), 0, 1), 0.0)
        self.link, self.shot = (np.where(self.valid, k[low], -1) for k in (link, self.row_shot))
        way = _between(np.cumsum(self._move, 0), low, high, self.part)
        self.moves = np.diff(way, axis=0, prepend=way[:1])
        self.moves[np.r_[True, np.diff(self.link) != 0] | ~self.valid] = 0
        self.known = self.valid & self._known[low] & self._known[high]
        stray = np.zeros(len(s), bool)
        stray[self.data["frame"][~np.isin(self.data["track"], list(self.named))]] = True
        self.stray = stray[low] | stray[high]  # somebody is there whom nobody has named
        self.links = {int(self.link[a]): (a, b) for a, b in _spans(self.valid, self.link)}
        turn, back = np.zeros(self.n, complex), np.zeros(self.n, complex)
        for a, b in self.links.values():
            turn[a:b], back[a:b] = _held(self.moves[a:b])
        self.turn, self.back = turn, back

    def held(self, p: np.ndarray) -> np.ndarray:
        """Points of every frame, a complex number each, where they would be if the camera of this link had not moved."""
        return (p @ [1, 1j]) * np.exp(-self.turn) - self.back

    def _person(self, member: str) -> SimpleNamespace | None:
        d, n = self.data, self.n
        a, b, track = np.full(n, -1), np.full(n, -1), np.zeros(n, int)
        dup, doubt = np.zeros(n, bool), np.zeros(n, bool)
        for t in (t for t, m in self.named.items() if m == member):
            own = np.flatnonzero(d["track"] == t)
            at = np.full(len(self.time), -1)
            at[d["frame"][own]] = own
            one, two = at[self.low], at[self.high]
            one = np.where((one < 0) & (self.part > 0.5), two, one)
            two = np.where((two < 0) | (self.part == 0), one, two)
            here = self.valid & (one >= 0)
            dup |= here & (a >= 0)
            a, b, track = (np.where(here, new, old) for new, old in ((one, a), (two, b), (t, track)))
            if t in self.doubtful:
                doubt |= here & (d["frame"][one] >= self.doubtful[t])
        have = a >= 0
        if not have.any():
            return None
        for s, e in _runs(dup):
            self.note("duplicate", s, e, [member])
        body = self._middle(_between(d["xy"][:, :BODY], a, b, self.part))
        conf = np.minimum(d["score"][a, :BODY], d["score"][b, :BODY]) * have[:, None]
        box = _between(d["box"], a, b, self.part)
        box = np.concatenate([self._middle(box[:, :2]), self._middle(box[:, 2:])], 1)
        deep = np.stack([_between(d["z"][:, list(toes)].mean(1), a, b, self.part) for toes, _ in FEET], 1)
        return SimpleNamespace(member=member, a=a, b=b, track=track, have=have, dup=dup, doubt=doubt, hidden=np.zeros(n, bool), touch=np.zeros(n, bool),
                               body=body, conf=conf, box=box, deep=deep, tall=_tall(body, conf, box), runs=[],
                               foot=np.zeros((n, 2, 2)), still=np.zeros((n, 2), bool), sees=np.zeros((n, 2), bool), piece=np.full(n, -1))

    def untangle(self) -> None:
        """Two who are before each other: whose points are those of the other, and whether they came out as they went in."""
        steps = np.arange(self.n)
        for p, q in combinations(self.people.values(), 2):
            both = p.have & q.have & ~p.dup & ~q.dup
            if not both.any():
                continue
            share = np.where(both, _share(p.box, q.box), 0)
            size = (p.tall + q.tall) / 2
            shown = (np.minimum(p.conf, q.conf)[:, :17] > SEEN) & both[:, None]
            apart = (np.linalg.norm(p.body[:, :17] - q.body[:, :17], axis=2) * shown).sum(1) / np.maximum(shown.sum(1), 1)
            merged = (shown.sum(1) >= 6) & (apart < 0.12 * size)
            lost, lower = both & ((share > HIDES) | merged), p.box[:, 3] - q.box[:, 3]
            p.hidden |= lost & (lower < 0.02)  # who stands lower in the picture is in front; when nobody does, neither is known
            q.hidden |= lost & (lower > -0.02)
            touch = both & (share > TOUCH)
            p.touch |= touch
            q.touch |= touch
            free = both & ~touch
            hips = [(self.held(k.body[:, HIPS].mean(1)), k.conf[:, HIPS].min(1) > SEEN) for k in (p, q)]
            boxes = [self.held((k.box[:, :2] + k.box[:, 2:]) / 2) for k in (p, q)]
            size = size * np.exp(-self.turn.real)
            for s, e in _runs(~free):
                i = s - 1
                if i < 0 or e >= self.n or not touch[s:e].any() or self.link[i] != self.link[e]:
                    continue
                k, j = min(e - i, 30), max(0, i - 5)
                steady = j < i and free[j:i].all() and (self.link[j:i] == self.link[i]).all()
                one, two = (v if good[[j, i, e]].all() else box for (v, good), box in zip(hips, boxes))
                x, y = (v[i] + ((v[i] - v[j]) / (i - j) * k if steady else 0) for v in (one, two))
                keep = abs(one[e] - x) + abs(two[e] - y)
                swap = abs(one[e] - y) + abs(two[e] - x)
                if swap + 0.25 * size[i] < keep:
                    for v in (p, q):
                        v.doubt |= v.have & (steps >= s) & ((v.track == v.track[e]) | (steps < e))
                    self.note("crossing", s, e, [p.member, q.member])

    def settle(self) -> None:
        """Points without their shiver, and the feet that stand."""
        for p in self.people.values():
            p.suspect = p.doubt.copy()  # whom another video has cleared since does not vouch for others
            p.runs = _spans(p.have & ~p.hidden & ~p.dup, self.link, p.track)
            for k, (s, e) in enumerate(p.runs):
                good = p.conf[s:e] > SEEN
                p.piece[s:e] = k
                p.body[s:e] = body = skeleton.soft(skeleton._filled(p.body[s:e], good), 0.7)
                wide = np.lib.stride_tricks.sliding_window_view(np.pad(p.tall[s:e], 15, mode="edge"), 31)
                p.tall[s:e] = tall = np.percentile(wide, 80, axis=1)
                for j, (toes, ankle) in enumerate(FEET):
                    use = [i for i in toes if good[:, i].mean() > 0.5]
                    if use:
                        p.foot[s:e, j], sees = body[:, use].mean(1), good[:, use].any(1)
                    else:
                        p.foot[s:e, j], sees = body[:, ankle] + np.outer(tall, [0, 0.045]), good[:, ankle]
                    p.sees[s:e, j] = sees & (np.abs(p.foot[s:e, j]) <= [self.w / self.h / 2, 0.5]).all(1)
            for j in (0, 1):
                z = self.held(p.foot[:, j])
                z, tall = np.stack([z.real, z.imag], 1), p.tall * np.exp(-self.turn.real)
                for s, e in _spans(p.sees[:, j], p.piece):
                    if e - s >= STILL:
                        wide = np.lib.stride_tricks.sliding_window_view(z[s:e], STILL, axis=0)
                        stays = np.ptp(wide, axis=2).max(1) <= STAYS * tall[s: s + len(wide)]
                        p.still[s:e, j] = np.convolve(stays.astype(int), np.ones(STILL, int)) > 0

    def see(self, link: int, cam: SimpleNamespace, how: str) -> None:
        a, b = self.links[link]
        self.f[a:b], self.R[a:b] = _views(cam.f, cam.R, cam.g, self.moves[a:b])
        self.C[a:b], self.rms[a:b] = cam.C, cam.rms
        self.how[link] = SimpleNamespace(how=how, rms=cam.rms, contacts=cam.count)
        self.why.pop(link, None)

    def forget(self, link: int, why: str) -> None:
        a, b = self.links[link]
        self.f[a:b], self.R[a:b], self.C[a:b] = np.nan, np.nan, np.nan
        self.how.pop(link, None)
        self.why[link] = why

    def calibrate(self, told: dict | list | None) -> None:
        for one in [told] if isinstance(told, dict) else told or []:
            if one.get("t") is None and self.row_shot[-1] > 1:
                self.why.update(dict.fromkeys(self.links, "calibration_anchor"))
                return
            row = 0 if one.get("t") is None else int(np.abs(self.data["t"] - float(one["t"])).argmin())
            # a camera that stands is calibrated for its whole shot, any other one for as long as its movement is known
            links = [k for k, (a, b) in self.links.items() if self.row_shot[np.searchsorted(self.row_link, k)] == self.row_shot[row]
                     and (k == self.row_link[row] or (self.kind == "wide" and not self.moves[a:b].any() and not self._move[self.row_link == self.row_link[row]].any()))]
            try:
                p, at = self._marks(one)
            except (KeyError, TypeError, ValueError, np.linalg.LinAlgError):
                self.why.update(dict.fromkeys(links, "calibration"))
                continue
            cam = _fitted(p, at, np.zeros(len(p), int), np.zeros((1, 4)), 4)
            for k in links:
                a, b = self.links[k]
                g = int(np.clip(round(self.time[row] * FPS), a, b - 1))
                if cam.why:
                    self.why[k] = cam.why
                elif self.moves[a:b].any() and abs(g / FPS - self.time[row]) > 0.05:
                    self.why[k] = "calibration_anchor"
                else:
                    cam.g = g - a
                    self.see(k, cam, "calibrated")

    def _marks(self, told: dict) -> tuple[np.ndarray, np.ndarray]:
        """Pixels from the middle and the places on the stage they show."""
        if told.get("points") is not None:
            marks = np.array(told["points"], float).reshape(-1, 4)
            px, at = marks[:, :2], marks[:, 2:]
        else:
            H = np.array(told["homography"], float).reshape(3, 3)
            px = np.array([[x * self.w, y * self.h] for y in (0.6, 0.8, 1.0) for x in (0.2, 0.5, 0.8)])
            q = np.column_stack([px, np.ones(len(px))]) @ H.T
            below = q[:, 2] * q[7, 2] > 0  # on the side of the horizon on which the floor is
            px, at = px[below], q[below, :2] / q[below, 2:]
        if not np.isfinite(px).all() or not np.isfinite(at).all():
            raise ValueError("calibration")
        if self.mirrored:
            px = px * [-1, 1] + [self.w, 0]
        return self._middle(px), np.stack([at[:, 0], np.zeros(len(at)), at[:, 1]], 1)

    def fit(self, known: dict[str, SimpleNamespace]) -> None:
        """The cameras nobody has calibrated, from feet that stand at places known from another video."""
        for link, (a, b) in self.links.items():
            if link in self.how or link in self.why:
                continue
            if b - a < BRIDGE:
                self.why[link] = "camera_motion" if self.kind != "wide" and self.data["camera_score"][self.low[a]] < SURE else "short_shot"
                continue
            px, at, row, count = [], [], [], 0
            for member, p in self.people.items():
                if (k := known.get(member)) is None:
                    continue
                both = p.still[a:b] & k.planted[a:b] & (k.ok & ~p.doubt)[a:b, None]
                for j in (0, 1):
                    for s, e in _runs(both[:, j]):
                        if e - s < 4:
                            continue
                        count += 1
                        for i in range(s + min(15, (e - s) // 2), e, 30):  # who stands for long also tells how the camera moves
                            px.append(p.foot[a + i, j])
                            at.append(k.feet[a + i, j])
                            row.append(i)
            if count < CONTACTS:
                self.why[link] = "few_contacts" if known else "missing_calibration"
                continue
            cam = _fitted(np.array(px), np.array(at), np.array(row), self.moves[a:b], CONTACTS)
            if cam.why:
                self.why[link] = cam.why
            else:
                cam.count = count
                self.see(link, cam, "fitted")

    def place(self) -> dict[str, SimpleNamespace]:
        return {m: _placed(self, p) for m, p in self.people.items()}


def _tall(body: np.ndarray, conf: np.ndarray, box: np.ndarray) -> np.ndarray:
    """How high somebody would stand in every picture, from the bones: they are never seen longer than they are. Only a measure for shivers."""
    P, good, seen = skeleton.P, conf > SEEN, []
    for _, a, b, long in skeleton.BONES:
        for s in "LR":
            i, j = P[f"{a}{s}"], P[f"{b}{s}"]
            seen.append(np.where(good[:, i] & good[:, j], np.linalg.norm(body[:, i] - body[:, j], axis=1) / long, 0))
    trunk = body[:, HIPS].mean(1) - body[:, [5, 6]].mean(1)
    seen.append(np.where(good[:, [5, 6, 11, 12]].all(1), np.linalg.norm(trunk, axis=1) / 0.48, 0))
    tall = np.sort(seen, axis=0)[-2] * skeleton.TALL
    return np.where(tall > 0, tall, np.maximum(box[:, 3] - box[:, 1], 1e-3))


# ------------------------------------------------------------------ places on the stage

def _placed(clip: _Clip, p: SimpleNamespace) -> SimpleNamespace:
    n = clip.n
    out = SimpleNamespace(ok=np.zeros(n, bool), doubt=p.doubt, suspect=p.suspect, piece=p.piece, weak=np.zeros(n, bool), root=np.full((n, 2), np.nan),
                          u=np.full(n, np.inf), feet=np.full((n, 2, 3), np.nan), planted=np.zeros((n, 2), bool), top=np.full(n, np.nan))
    for s, e in p.runs:
        if not np.isfinite(clip.f[s]):
            continue
        f, R, C, m = clip.f[s:e], clip.R[s:e], clip.C[s:e], e - s
        ahead = R[:, 2]
        hit = np.stack([_floor(C, _rays(f, R, p.foot[s:e, j])) for j in (0, 1)], 1)
        stands = p.still[s:e] & np.isfinite(hit).all(2)
        for j in (0, 1):
            for a, b in _runs(stands[:, j]):
                way = hit[a:b, j]
                hit[a:b, j] = way.mean(0) if np.ptp(way, axis=0).max() <= 0.1 else skeleton.soft(way, 3)
        # both are still, but one seems farther away than the reader of depths says: it hangs in the air
        for a, b in _runs(stands.all(1)):
            depth = ((hit[a:b] - C[a:b, None]) * ahead[a:b, None]).sum(2) - p.deep[s + a: s + b] / skeleton.TALL
            more = float(np.median(depth[:, 1] - depth[:, 0]))
            if abs(more) > LIFTED:
                stands[a:b, int(more > 0)] = False
        known = np.flatnonzero(stands.any(1))
        if not len(known):
            continue
        middle = (np.where(stands[..., None], hit, 0)).sum(1) / np.maximum(stands.sum(1), 1)[:, None]
        steps = np.arange(m)
        at = np.stack([np.interp(steps, known, middle[known, c]) for c in range(3)], 1)
        at = skeleton.soft(at, 2)
        k = np.searchsorted(known, steps, "right")
        before, after = known[np.maximum(k - 1, 0)], known[np.minimum(k, len(known) - 1)]
        lag = np.minimum(np.abs(steps - before), np.abs(after - steps))
        lag[known] = 0
        hole = np.where((k == 0) | (k == len(known)), lag * 6, after - before)
        hole[known] = 0
        flat = skeleton.unit(ahead * [1, 0, 1])
        far = ((at - C) * flat).sum(1)

        def upright(q: np.ndarray) -> np.ndarray:
            d = _rays(f, R, q)
            return C + d * (far / np.maximum((d * flat).sum(1), 1e-6))[:, None]
        pelvis = upright(p.body[s:e, HIPS].mean(1))
        ok = (hole <= AIRBORNE) & (p.conf[s:e, HIPS] > SEEN).all(1) & (pelvis[:, 1] > 0.02) & (pelvis[:, 1] < 0.85) & (far > 0.3)
        # an error of the picture, on a floor that is seen at a flat angle
        u = np.hypot(clip.rms[s:e], 0.008 * p.tall[s:e]) / f * ((at - C) ** 2).sum(1) / C[:, 1] + 0.015 * lag
        out.weak[s:e] = ok & (u > WEAK)
        out.ok[s:e] = ok = ok & (u <= WEAK)
        out.root[s:e], out.u[s:e] = np.where(ok[:, None], pelvis[:, [0, 2]], np.nan), np.where(ok, np.maximum(u, 0.005), np.inf)
        out.planted[s:e] = stands & ok[:, None]
        for j in (0, 1):
            foot = upright(p.foot[s:e, j])
            foot[:, 1] = np.maximum(foot[:, 1], 0)
            foot = np.where(stands[:, j, None], hit[:, j] * [1, 0, 1], foot)
            out.feet[s:e, j] = np.where((ok & p.sees[s:e, j])[:, None], foot, np.nan)
        tops = (hole <= AIRBORNE) & (p.conf[s:e, 0] > SEEN)  # also of bodies that are too tall to be placed: that shows marks in a wrong unit
        out.top[s:e] = np.where(tops, upright(p.body[s:e, 0])[:, 1], np.nan)
    return out


def _merged(many: list[SimpleNamespace], n: int) -> SimpleNamespace:
    """One place out of those that several videos tell; none where they contradict each other and no majority settles it."""
    if not many:
        none = np.zeros(n, bool)
        return SimpleNamespace(ok=none, split=none, outvoted=np.zeros((0, n), bool), root=np.full((n, 2), np.nan), u=np.full(n, np.inf),
                               feet=np.full((n, 2, 3), np.nan), planted=np.zeros((n, 2), bool))
    for p in many:  # after an unclear crossing a name counts again, but only where a video that was never in doubt says the same for long enough
        for q in many:
            same = p.suspect & ~q.suspect & p.ok & q.ok & (np.linalg.norm(np.nan_to_num(p.root - q.root), axis=1) <= NEAR)
            for s, e in _spans(same, p.piece, q.piece):
                if e - s >= AGREES:
                    p.doubt[s:e] = False
    ok = np.stack([p.ok & ~p.doubt for p in many])
    root = np.stack([np.nan_to_num(p.root) for p in many])
    u = np.where(ok, np.stack([p.u for p in many]), 1e6)
    apart = np.linalg.norm(root[:, None] - root[None], axis=3)
    agree = ok[:, None] & ok[None] & (apart <= np.maximum(NEAR, 2.5 * np.hypot(u[:, None], u[None])))
    best = (agree.sum(1) - np.minimum(u, 9)).argmax(0)
    inside = agree[best, :, np.arange(n)].T
    good = inside.sum(0) * 2 > ok.sum(0)
    w = np.where(inside & good, 1 / u ** 2, 0)
    total = np.maximum(w.sum(0), 1e-12)
    place = np.where(good[:, None], (w[..., None] * root).sum(0) / total[:, None], np.nan)
    for s, e in _runs(good):
        place[s:e] = skeleton.soft(place[s:e], 1)
    feet, stands = np.stack([p.feet for p in many]), np.stack([p.planted for p in many])
    planted = ((w[..., None] * stands).sum(0) > 0.5 * total[:, None]) & good[:, None]
    part = w[..., None] * np.isfinite(feet).all(3) * np.where(planted, stands, True)
    whole = part.sum(0)
    foot = np.where(whole[..., None] > 0, (part[..., None] * np.nan_to_num(feet)).sum(0) / np.maximum(whole, 1e-12)[..., None], np.nan)
    for j in (0, 1):
        for s, e in _runs(planted[:, j]):
            if np.ptp(foot[s:e, j], axis=0).max() <= 0.12:  # what stands does not slide because another video joins in
                foot[s:e, j] = foot[s:e, j].mean(0)
    return SimpleNamespace(ok=good, split=ok.any(0) & ~good, outvoted=ok & ~inside & good, root=place, u=np.where(good, np.where(inside, u, 1e6).min(0), np.inf),
                           feet=foot, planted=planted)


# ------------------------------------------------------------------ whether the videos are at the same moment

def _motion(p: SimpleNamespace) -> tuple[np.ndarray, np.ndarray]:
    """How joints rise and sink against the hips: from every side the same."""
    v = (p.body[:, MOVES, 1] - p.body[:, HIPS, 1].mean(1)[:, None]) / p.tall[:, None]
    good = (p.conf[:, MOVES] > SEEN) & (p.conf[:, HIPS] > SEEN).all(1)[:, None] & ((p.piece >= 0) & ~p.doubt)[:, None]
    there = good[1:] & good[:-1] & (p.piece[1:] == p.piece[:-1])[:, None]
    return np.where(there, np.diff(v, axis=0), 0), there


def _late(one: _Clip, other: _Clip) -> tuple[float, float, float, int] | None:
    """(frames by which the other is later, how alike they move there, how alike they move as they lie, frames seen by both); None when too little moves."""
    pairs = [(_motion(one.people[m]), _motion(other.people[m])) for m in one.people if m in other.people]
    lags, like, seen, moving = np.arange(-LAG, LAG + 1), [], 0, False
    for d in lags:
        top = left = right = 0.0
        cells = 0
        for (a, there), (b, there_) in pairs:
            i, j = slice(max(0, -d), max(0, len(a) - max(0, d))), slice(max(0, d), max(0, len(b) - max(0, -d)))
            both = there[i] & there_[j]
            x, y = a[i] * both, b[j] * both
            top, left, right = top + float((x * y).sum()), left + float((x * x).sum()), right + float((y * y).sum())
            cells += int(both.sum())
            if d == 0:
                seen += int(both.any(1).sum())
        if d == 0:
            moving = min(left, right) > cells * MOVING ** 2
        like.append(top / max((left * right) ** 0.5, 1e-12))
    if seen < 45 or not moving:
        return None
    c = np.array(like)
    k = int(c.argmax())
    fine = 0.0
    if 0 < k < len(c) - 1:
        fine = 0.5 * (c[k - 1] - c[k + 1]) / min(-1e-9, c[k - 1] - 2 * c[k] + c[k + 1])
    return float(lags[k] + np.clip(fine, -0.5, 0.5)), float(c[k]), float(c[LAG]), seen


def _in_time(clips: list[_Clip], report: dict, log: list) -> list[_Clip]:
    """Without those that lie elsewhere than the others. Of two alone nobody can tell which one is wrong: the one that carries the stage stays."""
    wrong = []
    for one, other in combinations(sorted(clips, key=lambda c: RANK[c.kind]), 2):
        found = _late(one, other)
        if found is None:
            continue
        late, best, here, seen = found
        if report[other.id]["late_ms"] is None:
            report[other.id].update(late_ms=round(late * 1000 / FPS), against=one.id)
        why = "offset" if abs(late) >= 1.5 and best >= 0.5 and best - here >= 0.05 else "other_movement" if best < 0.25 and seen >= 5 * FPS else None
        if why:
            wrong.append((one, other, why))
            log.append({"kind": why, "source": other.id, "against": one.id, "members": sorted(set(one.people) & set(other.people)), "from": 0, "till": one.n,
                        "late_ms": round(late * 1000 / FPS), "like": round(best, 2)})
    out = list(clips)
    while wrong:
        count = {c.id: sum(c in pair[:2] for pair in wrong) for c in out}
        worst = max(out, key=lambda c: (count[c.id], RANK[c.kind], out.index(c)))
        report[worst.id].update(used=False, why=next(why for a, b, why in wrong if worst in (a, b)))
        out.remove(worst)
        wrong = [pair for pair in wrong if worst not in pair[:2]]
    return out


# ------------------------------------------------------------------ everything together

def _filled(v: np.ndarray, known: np.ndarray, on: np.ndarray) -> np.ndarray:
    """Straight ways between what is known, never through a time off stage when there is something known since."""
    out, i = np.full(v.shape, np.nan), np.arange(len(v))
    every = np.flatnonzero(known)
    if not len(every):
        return out
    for s, e in _runs(on) + _runs(~on):
        own = every[(every >= s) & (every < e)]
        use = own if len(own) else every
        for c in range(v.shape[1]):
            out[s:e, c] = np.interp(i[s:e], use, v[use, c])
    out[known] = v[known]
    return out


def _bodies(clips: list[_Clip], order: dict[str, int], member: str, n: int, bad: dict[str, np.ndarray]) -> tuple[dict, np.ndarray]:
    """The points of a member from the clearest video of every moment; it changes only for one that is much clearer. A camera whose place is not known
    supplies none, however clear it is: nobody could say from where it saw them. Only how somebody moved who is in no calibrated picture is told by it."""
    lines, columns = 1080, round(1080 * max((c.w / c.h for c in clips), default=1))
    out = {"t": np.arange(n) / FPS, "xy": np.zeros((n, 133, 2), np.float32), "z": np.zeros((n, 133), np.float32), "score": np.zeros((n, 133), np.float32),
           "box": np.zeros((n, 4), np.float32), "who": np.full(n, -1), "size": np.array([lines, columns])}
    source, those = np.full(n, -1), [c for c in clips if member in c.people]
    if not those:
        return out, source
    clear, placed = [], [(c.people[member].piece >= 0) & np.isfinite(c.f) for c in those]
    if not any(k.any() for k in placed):
        placed = [c.people[member].piece >= 0 for c in those]
    for c, there in zip(those, placed):
        p = c.people[member]
        good = np.median(p.conf[:, :17], axis=1)
        use = there & ~p.doubt & (good > SEEN) & ~bad.get(c.id, np.zeros(n, bool))
        worth = np.where(use, good * np.sqrt(np.minimum(1, p.tall * c.h / 400)), 0)
        clear.append(np.where(use, np.convolve(np.pad(worth, FPS // 2, mode="edge"), np.ones(2 * (FPS // 2) + 1), "valid") + 1e-6, 0))
    clear = np.stack(clear)
    whom, now = np.full(n, -1), -1
    for i in range(n):
        top = int(clear[:, i].argmax())
        if now < 0 or clear[now, i] * 1.4 < clear[top, i]:
            now = top
        if clear[now, i] > 0:
            whom[i] = now
    shot, track = np.full(n, -1), np.full(n, -1)
    for k, c in enumerate(those):
        i, d, p = np.flatnonzero(whom == k), c.data, c.people[member]
        a, b, part, big = p.a[i], p.b[i], c.part[i], lines / c.h
        out["xy"][i], out["box"][i] = _between(d["xy"], a, b, part) * big, _between(d["box"], a, b, part) * big
        out["z"][i], out["score"][i] = _between(d["z"], a, b, part), np.minimum(d["score"][a], d["score"][b])
        source[i], shot[i], track[i] = order[c.id], c.shot[i], p.track[i]
    for k, (s, e) in enumerate(_spans(whom >= 0, whom, shot, track)):
        out["who"][s:e] = k
    return out, source


def _absent(clips: list[_Clip], member: str, place: SimpleNamespace, n: int) -> np.ndarray:
    """Off stage: a calibrated wide video shows everybody by name, and this one is not among them, nor went behind somebody."""
    watched, seen, near = np.zeros(n, bool), np.zeros(n, bool), np.zeros(n, bool)
    for c in clips:
        if c.kind == "wide":
            watched |= c.valid & np.isfinite(c.f) & ~c.stray
        if (p := c.people.get(member)) is not None:
            seen |= p.have
            near |= p.touch
    off = np.zeros(n, bool)
    for s, e in _runs(watched & ~seen):
        if e - s < AWAY or near[max(0, s - 3): s].any() or near[e: e + 3].any():
            continue
        before, after = np.flatnonzero(place.ok[:s]), np.flatnonzero(place.ok[e:]) + e
        if len(before) and len(after) and e - s <= 3 * FPS and np.linalg.norm(place.root[before[-1]] - place.root[after[0]]) < 0.6:
            continue  # back at once at the same place: the reader has missed them
        off[s:e] = True
    return off


def _quarrels(member: str, many: list[tuple[_Clip, SimpleNamespace]], places: dict, merged: SimpleNamespace, log: list) -> None:
    """Which videos say something else, and whether they mean somebody else."""
    def told(mask: np.ndarray, one: _Clip, other: _Clip, settled: bool) -> None:
        for s, e in _runs(mask):
            if e - s < 3:
                continue
            mine = places[one.id][member].root[s:e]
            swapped = [m for m, q in places[other.id].items() if m != member and (q.ok[s:e] & (np.linalg.norm(mine - np.nan_to_num(q.root[s:e], nan=99.0), axis=1) <= NEAR)).mean() > 0.5]
            log.append({"kind": "identity" if swapped else "position", "source": one.id, "against": other.id, "members": [member, *swapped],
                        "from": s, "till": e, "settled": settled})
    for (i, (one, p)), (k, (other, q)) in combinations(enumerate(many), 2):
        both = p.ok & ~p.doubt & q.ok & ~q.doubt
        apart = both & (np.nan_to_num(np.linalg.norm(p.root - q.root, axis=1)) > NEAR)
        told(apart & merged.split, one, other, False)
        told(apart & merged.outvoted[i], one, other, True)
        told(apart & merged.outvoted[k] & ~merged.outvoted[i], other, one, True)


def _camera(clips: list[_Clip], n: int) -> tuple[dict | None, list[dict]]:
    """The way of the camera of the broadcast; without one, that of the wide video."""
    those = [c for c in clips if c.kind == "broadcast"] or [c for c in clips if c.kind == "wide"]
    if not those:
        return None, [{"scope": "camera", "id": None, "from": 0, "till": n, "why": "no_source"}]
    c = max(those, key=lambda c: (int(np.isfinite(c.f).sum()), int(c.valid.sum())))
    blockers = [{"scope": "camera", "id": c.id, "from": a, "till": b, "why": "no_picture"} for a, b in _runs(~c.valid)]
    d = c.R[:, 2]
    far = ((MARK - c.C) * d).sum(1)
    there = np.isfinite(c.f) & (np.nan_to_num(far) > 0.3)
    why = np.array([c.why.get(int(k), "aim") for k in c.link], object)
    blockers += [{"scope": "camera", "id": c.id, "from": a, "till": b, "why": str(why[a])} for a, b in _spans(c.valid & ~there, why)]
    if not there.any():
        return None, blockers
    up, rail = c.R[:, :, 1], np.full((n, 4), np.nan)
    rail[:, 0] = np.degrees(np.arctan2(-d[:, 0], -d[:, 2]))
    rail[:, 1] = np.degrees(np.arcsin(np.clip(-d[:, 1], -1, 1)))
    rail[:, 2] = np.degrees(np.arctan2(-up[:, 0], -up[:, 1]))
    rail[:, 3] = far * 0.5 / np.tan(np.radians(LENS / 2)) / c.f
    aim = c.C + d * far[:, None]
    rail[~there], aim[~there] = np.nan, np.nan
    seen = np.flatnonzero(c.valid)
    shot = c.shot[seen[np.maximum(np.searchsorted(seen, np.arange(n), "right") - 1, 0)]]
    return {"rail": rail, "aim": aim, "shot": np.unique(shot, return_inverse=True)[1] + 1, "observed": there & c.known, "distance": np.where(there, far, np.nan),
            "fov": np.degrees(2 * np.arctan(0.5 / c.f)), "source": c.id}, blockers


def recover(sources: list[dict], members: list[str], frames: int) -> dict:
    """See above. Raises ValueError only for a cast, a clock or names of sources that make no sense; bad footage is reported, not raised."""
    if type(frames) is not int or frames < 1 or not members or len(set(members)) != len(members) or not all(members):
        raise ValueError("cast or clock")
    names = [s.get("id") for s in sources]
    if len(set(names)) != len(names) or not all(names):
        raise ValueError("every source needs a name of its own")
    log: list[dict] = []
    edition = next((s["edition"] for s in sorted(sources, key=lambda s: RANK.get(s.get("kind"), 9)) if s.get("edition")), None)
    report = {s["id"]: {"id": s["id"], "kind": s.get("kind"), "used": True, "why": None, "late_ms": None, "against": None, "geometry": []} for s in sources}
    clips, told = [], {}
    for s in sources:
        try:
            if edition is None or s.get("edition") != edition:
                raise Refused("edition")
            clips.append(_Clip(s, members, frames, log))
            told[s["id"]] = s.get("calibration")
        except Refused as why:
            report[s["id"]].update(used=False, why=str(why))
    for c in clips:
        c.untangle()
        c.settle()
    every, clips = clips, _in_time(clips, report, log)

    for c in clips:
        c.calibrate(told[c.id])
    places = {c.id: c.place() for c in clips}
    for c in clips:  # a dancer who stands up is about one standing height: else the marks are in another unit, or wrong
        for link in list(c.how):
            a, b = c.links[link]
            tops = np.concatenate([p.top[a:b] for p in places[c.id].values()] or [np.zeros(0)])
            tops = tops[np.isfinite(tops)]
            if len(tops) >= FPS and not 0.7 < np.percentile(tops, 90) < 1.2:
                c.forget(link, "calibration_scale")
                places[c.id] = c.place()
    known = {m: _merged([places[c.id][m] for c in clips if m in c.people], frames) for m in members} if any(c.how for c in clips) else {}
    for c in clips:
        before = len(c.how)
        c.fit(known)
        if len(c.how) > before:
            places[c.id] = c.place()

    order = {s["id"]: i for i, s in enumerate(sources)}
    actors, gaps, blockers = {}, [], [{"scope": "source", "id": r["id"], "from": 0, "till": frames, "why": r["why"]} for r in report.values() if not r["used"]]
    for number, m in enumerate(members, 1):
        many = [(c, places[c.id][m]) for c in clips if m in c.people]
        place = _merged([p for _, p in many], frames)
        _quarrels(m, many, places, place, log)
        points, source = _bodies(clips, order, m, frames, {c.id: place.outvoted[i] | place.split for i, (c, _) in enumerate(many)})
        eye, lean = np.full((frames, 3), np.nan), np.full(frames, np.nan)
        for c, _ in many:
            take = source == order[c.id]
            eye[take] = c.C[take]
            lean[take] = np.arctan2(-c.R[take, 0, 1], -c.R[take, 1, 1])
        observed = place.ok & (points["who"] >= 0)
        seen = np.zeros(frames, bool)
        for c, _ in many:
            seen |= c.people[m].have
        on = ~_absent(clips, m, place, frames) if seen.any() else np.zeros(frames, bool)
        why = np.full(frames, "unseen", object)
        for reason, flags in (("no_geometry", lambda c, p, q: p.have), ("no_contact", lambda c, p, q: p.have & np.isfinite(c.f)), ("weak", lambda c, p, q: q.weak),
                              ("hidden", lambda c, p, q: p.hidden), ("duplicate", lambda c, p, q: p.dup), ("crossing", lambda c, p, q: p.doubt)):
            for c, q in many:
                why[flags(c, c.people[m], q)] = reason
        why[place.split] = "conflict"
        interpolated = np.zeros(frames, bool)
        for s, e in _runs(on & ~observed):
            filled = e - s <= BRIDGE and s > 0 and e < frames and bool(observed[s - 1] and observed[e])
            interpolated[s:e] = filled
            for a, b in _spans(np.ones(e - s, bool), why[s:e]):
                gaps.append({"member": m, "from": s + a, "till": s + b, "why": str(why[s + a]), "filled": filled})
                if not filled:
                    blockers.append({"scope": "member", "id": m, "from": s + a, "till": s + b, "why": str(why[s + a])})
        if not seen.any():
            blockers.append({"scope": "member", "id": m, "from": 0, "till": frames, "why": "unseen"})
        root = _filled(place.root, place.ok, on)
        feet = np.stack([_filled(place.feet[:, j], place.ok & np.isfinite(place.feet[:, j]).all(1), on) for j in (0, 1)], 1)
        missing = ~np.isfinite(feet).all(2)
        feet = np.where(missing[..., None], np.stack([root[:, 0], root[:, 0] * 0, root[:, 1]], 1)[:, None], feet)  # a foot that was never seen is below them
        actors[m] = {"track": np.where(on, number, 0), "observed": observed & on, "interpolated": interpolated, "root": root, "feet": feet,
                     "eye": eye, "lean": lean,
                     "planted": place.planted & (observed & on)[:, None], "uncertainty": np.where(observed, place.u, np.inf), "source": source, "points": points}

    camera, more = _camera(clips, frames)
    for c in every:
        for link, (a, b) in c.links.items():
            how = c.how.get(link)
            report[c.id]["geometry"].append({"shot": int(c.shot[a]), "from": a, "till": b, "how": how.how if how else None, "rms": round(how.rms, 5) if how else None,
                                             "contacts": how.contacts if how else 0, "why": c.why.get(link)})
    return {"fps": FPS, "frames": frames, "edition": edition, "actors": actors, "camera": camera, "sources": list(report.values()),
            "conflicts": sorted(log, key=lambda x: x["from"]), "gaps": gaps, "blockers": blockers + more}
