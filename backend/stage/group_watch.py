"""Everybody in a video of a group, and what the camera did meanwhile: the part of the watcher (dance_watch.py) that follows all, not one.

It runs in the watcher's process and with its models; `eye` is that module. Nothing is fetched: the video is a file of this machine that
somebody was allowed to hand over, no link and no list of other files, and only its pictures are opened. watch_group() writes one compressed
.npz without objects, for its owner alone and only when it is whole, N pictures and M sights of somebody:
  t             float64 (N)        seconds, the pictures' own time stamps
  size          int64 (2)          lines and columns of the picture
  shot          int32 (N)          from 0; another number is another shot
  flow          float32 (N, 4)     what stands behind the people has moved since the picture before: to the right and down, in shares of the
                                   picture's width and height, at its middle; the logarithm of how much it has grown; radians it has turned,
                                   clockwise on the screen. A camera that pans to the right moves it to the left.
  camera_score  float32 (N)        how sure that is, 0 to 1. At 0 nothing is known, and the flow is 0 only because nothing else can be said
  frame         int32 (M)          which of the N pictures, rising
  track         int32 (M)          from 1; one number is one person within one shot, and never comes back in another
  xy            float32 (M, 133, 2) pixels
  z             float32 (M, 133)   metres, coarse, as the watcher reads them
  score         float32 (M, 133)   0 to 1; 0 wherever a point was not measured: unclear, outside of the picture, or somebody else's
  box           float32 (M, 4)     x0 y0 x1 y1, pixels
Who is who is told by place, pace and clothes. Faces tell nothing here, and the points of their outlines (23 to 90) are not kept: all zeros.
After a cut everybody is somebody new, for nothing in the pictures proves who they are; so is whoever comes out from behind another one who
is dressed alike when it could be either. While somebody is hidden there is no row."""
from __future__ import annotations

import contextlib
import math
import os
import stat
import time
from collections import deque
from collections.abc import Iterable, Iterator
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import BinaryIO

import numpy as np

MOST = 20  # people in one picture, the tallest first: beyond them stands the audience
CLEAR = 0.3  # a point below this was not seen (skeleton.py)
FACE = slice(23, 91)

# ------------------------------------------------------------------ the camera

LINES = 360  # of the pictures the camera is read from
GRID = (3, 4)  # rows and columns of fields; every field has one vote, however much a wall of lights glitters in it
OF_FIELD = 20  # points looked for in every field
BARE = 2e-4  # corners weaker than this are the noise of a bare wall
LOOSE = 0.6  # pixels a point may be away from where the camera would have put it
FEW, ENOUGH = 8, 20  # points that agree: fewer prove nothing, more prove no more
FAINT = 0.2  # a camera less sure than this is not told at all
SURE = 0.6  # and one as sure as this has seen the same place in both pictures


def glance(small: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """A stamp of the picture, for cuts, and a small gray one, for the camera."""
    import cv2
    k = min(1.0, LINES / min(small.shape[:2]))
    gray = cv2.cvtColor(small, cv2.COLOR_BGR2GRAY)
    return cv2.resize(small, (32, 18), interpolation=cv2.INTER_AREA), cv2.resize(gray, None, fx=k, fy=k, interpolation=cv2.INTER_AREA)


def background(one: np.ndarray, other: np.ndarray, boxes: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Points beside the people in one gray picture, and where they are in the next; NaN for those that are lost on the way there or back."""
    import cv2
    h, w = one.shape
    still = (cv2.cornerMinEigenVal(one, 3) >= BARE).astype(np.uint8) * 255
    for x0, y0, x1, y1 in boxes:
        more = 4 + 0.06 * (y1 - y0)  # hair, sleeves and shadows
        still[int(max(0, y0 - more)): int(max(0, y1 + more)), int(max(0, x0 - more)): int(max(0, x1 + more))] = 0
    found = []
    for r in range(GRID[0]):
        for c in range(GRID[1]):
            top, left = h * r // GRID[0], w * c // GRID[1]
            field = slice(top, h * (r + 1) // GRID[0]), slice(left, w * (c + 1) // GRID[1])
            if still[field].any():
                points = cv2.goodFeaturesToTrack(one[field].copy(), OF_FIELD, 0.05, 8, mask=still[field].copy())
                if points is not None:
                    found.append(points.reshape(-1, 2) + [left, top])
    if not found:
        return np.zeros((0, 2)), np.zeros((0, 2))
    a = np.concatenate(found).astype(np.float32).reshape(-1, 1, 2)
    b, there, _ = cv2.calcOpticalFlowPyrLK(one, other, a, None, winSize=(17, 17), maxLevel=3)
    home, back, _ = cv2.calcOpticalFlowPyrLK(other, one, b, None, winSize=(17, 17), maxLevel=3)
    a, b, home = (v.reshape(-1, 2).astype(float) for v in (a, b, home))
    b[(there.ravel() == 0) | (back.ravel() == 0) | (np.linalg.norm(home - a, axis=1) > 0.5)] = np.nan
    return a, b


def lens(a: np.ndarray, b: np.ndarray, size: tuple[int, int]) -> tuple[np.ndarray, float]:
    """The one shift, growth and turn that takes most fields of the picture from points `a` to points `b` (NaN: lost), and how sure it is.
    Points are complex numbers here: such a movement is then a product and a sum. A field whose points are lost votes against it."""
    nothing = np.zeros(4), 0.0
    h, w = size
    there = np.flatnonzero(np.isfinite(b).all(1))
    if len(there) < FEW:
        return nothing
    field = (a[:, 1] / h * GRID[0]).astype(int).clip(0, GRID[0] - 1) * GRID[1] + (a[:, 0] / w * GRID[1]).astype(int).clip(0, GRID[1] - 1)
    vote = 1 / np.maximum(np.bincount(field)[field], 3)  # one or two points are no whole field
    vote = (vote / vote.sum())[there]
    field = field[there]
    p, q = ((v[there] - [w / 2, h / 2]) @ [1, 1j] for v in (a, b))
    i, j = np.random.default_rng(0).integers(len(there), size=(2, 200))
    far = np.abs(p[i] - p[j]) > 0.1 * w
    i, j = i[far], j[far]
    s = (q[i] - q[j]) / (p[i] - p[j])
    sane = (np.abs(np.abs(s) - 1) < 0.2) & (np.abs(s.imag) < 0.2)  # in one picture
    if not sane.any():
        return nothing
    s, i = s[sane], i[sane]
    t = q[i] - s * p[i]
    off = np.abs(s[:, None] * p + t[:, None] - q)
    best = int((np.maximum(0, 1 - off / LOOSE) * vote).sum(1).argmax())
    s, t = s[best], t[best]
    for _ in range(3):
        on = np.abs(s * p + t - q) < LOOSE
        if on.sum() < FEW:
            return nothing
        v = vote[on] / vote[on].sum()
        p0, q0 = v @ p[on], v @ q[on]
        s = (v * (p[on] - p0).conj()) @ (q[on] - q0) / (v @ np.abs(p[on] - p0) ** 2)
        t = q0 - s * p0
    agree, fields = float(vote[on].sum()), len(np.unique(field[on]))
    score = float(np.clip((agree - 0.35) / 0.35, 0, 1)) * min(1.0, on.sum() / ENOUGH) * min(1.0, (fields - 1) / 4)
    if score < FAINT:
        return nothing
    return np.array([t.real / w, t.imag / h, math.log(abs(s)), math.atan2(s.imag, s.real)]), score


def doubted(looks: list, shot: np.ndarray, flow: np.ndarray, score: np.ndarray, size: tuple[int, int]) -> np.ndarray:
    """Where all behind them slides and two or more people stay where they are on the screen, it is a wall of lights that moves, or a camera
    that goes along with them. The pictures do not say which, so it counts as unsure."""
    score = score.copy()
    for (a, one, _), (b, other, _) in zip(looks, looks[1:]):
        if shot[a] != shot[b] or min(len(one), len(other)) < 2:
            continue
        slid = np.linalg.norm(flow[a + 1: b + 1, :2].sum(0) * size[::-1])
        if slid > 0.01 * size[1]:
            went = np.linalg.norm(middle(other)[None] - middle(one)[:, None], axis=2).min(1)
            if np.median(went) < 0.3 * slid:
                score[a + 1: b + 1] = np.minimum(score[a + 1: b + 1], 0.35)
    return score


# ------------------------------------------------------------------ cuts

CUT = 0.3  # how unlike two stamps are at least, on both sides of a cut; 0.56 is chance
HOLD = 4  # pictures on both sides that must all be unlike: a flash of up to three is no cut


def shots(stamps: np.ndarray, sure: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """The number of the shot of every picture, and which pictures are two at once, where one shot melts into the next. `sure` is the camera's
    score: who has seen the same place in both pictures has seen a light go on, not a cut. A slow change of all the light looks like melting,
    and is taken for it: people are then somebody new without need, which is better than the other way round."""
    n = len(stamps)
    x = stamps.reshape(n, -1, 3).astype(np.float32)
    x = (x - x.mean(1, keepdims=True)).reshape(n, -1)
    spread = x.std(1)

    def unlike(lag: int) -> np.ndarray:
        return np.abs(x[lag:] - x[:-lag]).mean(1) / (spread[lag:] + spread[:-lag] + 8)
    least, step = np.full(n, np.inf), np.zeros(n)
    least[0], step[1:] = 0, unlike(1)
    far = {lag: unlike(lag) for lag in range(1, min(n, 2 * HOLD))}
    for back in range(1, HOLD + 1):
        for on in range(HOLD):
            if back + on in far:
                least[back: n - on] = np.minimum(least[back: n - on], far[back + on])
    starts = []
    for i in np.flatnonzero((least > CUT) & (sure < SURE)):
        around = np.r_[step[max(1, i - 8): i], step[i + 1: i + 9]]
        if not len(around) or step[i] > 2.5 * np.median(around):  # in a whip of the camera all pictures are unlike
            starts.append(int(i))
    melting = np.zeros(n, bool)
    for wide in (1, 4, 10):
        if n <= 2 * wide:
            break
        a, m, b = x[:-2 * wide], x[wide: -wide], x[2 * wide:]
        whole = np.maximum(((b - a) ** 2).sum(1), 1e-6)
        part = ((m - a) * (b - a)).sum(1) / whole
        rest = ((m - a - part[:, None] * (b - a)) ** 2).sum(1) / whole  # what is in the middle one and in neither of the others
        at = np.flatnonzero((unlike(2 * wide) > CUT) & (np.abs(part - 0.5) < 0.2) & (rest < 0.06)) + wide
        for run in np.split(at, np.flatnonzero(np.diff(at) > 1) + 1):
            if len(run):
                i = int(run[len(run) // 2])
                if all(abs(i - s) > 2 * wide for s in starts):
                    starts.append(i)
                melting[run[0] - wide: run[-1] + wide + 1] = True
    shot = np.zeros(n, np.int32)
    shot[starts] = 1
    return np.cumsum(shot).astype(np.int32), melting


# ------------------------------------------------------------------ who is who

ALIKE = 0.8  # clothes that do not tell two people apart
LONG = 5  # looks behind somebody after which nobody knows any more where one was going


def middle(boxes: np.ndarray) -> np.ndarray:
    return (boxes[..., :2] + boxes[..., 2:]) / 2


def steady(flow: np.ndarray, score: np.ndarray, shot: np.ndarray, size: tuple[int, int]) -> tuple[np.ndarray, np.ndarray]:
    """What takes the points of every picture (complex, from its middle) to where they would be in the first of the shot: a factor and a shift.
    An unsure camera has stood still."""
    grow, move = np.ones(len(shot), complex), np.zeros(len(shot), complex)
    for i in range(1, len(shot)):
        if shot[i] != shot[i - 1]:
            continue
        grow[i], move[i] = grow[i - 1], move[i - 1]
        if score[i] >= SURE:
            s = np.exp(flow[i, 2] + 1j * flow[i, 3])
            grow[i] /= s
            move[i] -= grow[i] * (flow[i, 0] * size[1] + 1j * flow[i, 1] * size[0])
    return grow, move


def laid(boxes: np.ndarray, grow: complex, move: complex, size: tuple[int, int]) -> np.ndarray:
    at = (middle(boxes) - [size[1] / 2, size[0] / 2]) @ [1, 1j] * grow + move
    at, half = np.stack([at.real, at.imag], 1), (boxes[:, 2:] - boxes[:, :2]) / 2 * abs(grow)
    return np.hstack([at - half, at + half])


def parted(eye, own: list[tuple[np.ndarray, np.ndarray, np.ndarray]]) -> list[tuple[np.ndarray, np.ndarray]]:
    """The ways (looks, boxes, clothes) of one shot, each cut in two where its owner came out from behind somebody dressed alike and it may
    as well be the other one: both had to go on about as they went for the ways to be believed."""
    split: list[set[int]] = [set() for _ in own]

    def going(way: tuple, k: int, until: int) -> np.ndarray:
        at, boxes, _ = way
        j = max(0, k - 3)
        return middle(boxes[k]) + (middle(boxes[k]) - middle(boxes[j])) / max(1, at[k] - at[j]) * (until - at[k])
    for a, (at, boxes, worn) in enumerate(own):
        for k in np.flatnonzero(np.diff(at) > 1):
            gone, came = at[k], at[k + 1]
            for b, (at_b, boxes_b, worn_b) in enumerate(own):
                if a == b or at_b[0] > gone or at_b[-1] < came or float(worn @ worn_b) < ALIKE:
                    continue
                before, after = (np.array([np.interp(i, at_b, boxes_b[:, c]) for c in range(4)]) for i in (gone, came))
                if not eye.near(boxes[k], before) and not eye.near(boxes[k + 1], after):
                    continue  # it was something else that hid them
                a0, b0 = going(own[a], k, came), going(own[b], int(np.searchsorted(at_b, gone, "right")) - 1, came)
                a1, b1 = middle(boxes[k + 1]), middle(after)
                keep = np.linalg.norm(a0 - a1) + np.linalg.norm(b0 - b1)
                swap = np.linalg.norm(a0 - b1) + np.linalg.norm(b0 - a1)
                if came - gone > LONG or swap < 1.5 * keep:
                    split[a].add(int(k) + 1)
                    split[b].add(int(np.searchsorted(at_b, came)))
    return [(at[i:j], boxes[i:j]) for (at, boxes, _), cuts in zip(own, split) for i, j in zip([0, *sorted(cuts)], [*sorted(cuts), len(at)])]


def ways(eye, looks: list, shot: np.ndarray, flow: np.ndarray, score: np.ndarray, size: tuple[int, int]) -> dict[int, list[tuple[int, np.ndarray]]]:
    """(track, box) of everybody in every picture, from `looks`: (picture, boxes, clothes). Between two looks one after the other they move on
    a straight line; beside a look at which they were not seen only the very next picture is theirs."""
    who: dict[int, list[tuple[int, np.ndarray]]] = {}
    grow, move = steady(flow, score, shot, size)
    track = 0
    for s in range(int(shot[-1]) + 1):
        here = [look for look in looks if shot[look[0]] == s]
        if not here:
            continue
        frames, inside = [n for n, _, _ in here], np.flatnonzero(shot == s)
        first, last = int(inside[0]), int(inside[-1])
        still = [laid(boxes, grow[n], move[n], size) for n, boxes, _ in here]
        own = [(np.array(t.at), np.array(t.boxes), t.worn) for t in eye.follow([(b, worn) for b, (_, _, worn) in zip(still, here)])]
        for at, places in parted(eye, own):
            if len(at) < min(3, len(here)):
                continue  # seen once or twice where one could have been seen more often: a poster, a shadow
            track += 1
            boxes = [here[i][1][np.abs(still[i] - place).sum(1).argmin()] for i, place in zip(at, places)]
            for k, (i, box) in enumerate(zip(at, boxes)):
                n = frames[i]
                came = k > 0 and at[k - 1] == i - 1
                goes = k + 1 < len(at) and at[k + 1] == i + 1
                a = n if came else first if i == 0 else n - 1
                z = frames[i + 1] - 1 if goes else last if i == len(here) - 1 else n + 1
                for m in range(a, z + 1):
                    there = box + (boxes[k + 1] - box) * (m - n) / (z + 1 - n) if goes and m > n else box
                    who.setdefault(m, []).append((track, there))
    return who


# ------------------------------------------------------------------ the bodies

def measured(eye, xy: np.ndarray, score: np.ndarray, boxes: np.ndarray, size: tuple[int, int]) -> tuple[np.ndarray, np.ndarray]:
    """The scores of all people of one picture, 0 for what is no measurement of them, and who of them was seen at all. The reader of bodies
    takes the one in front for the one behind when their boxes lie over each other: a body read twice belongs to the box that fits it."""
    score = np.where((score >= CLEAR) & (xy >= 0).all(-1) & (xy < size[::-1]).all(-1), np.minimum(score, 1), 0)
    score[:, FACE] = 0
    seen = score[:, :17] > 0
    own = seen.sum(1) >= 5
    tall = boxes[:, 3] - boxes[:, 1]
    fit = [np.linalg.norm(np.median(xy[k, :17][seen[k]], 0) - middle(boxes[k])) / tall[k] if own[k] else np.inf for k in range(len(boxes))]
    for a in range(len(boxes)):
        for b in range(a + 1, len(boxes)):
            if not (own[a] and own[b]) or eye.overlap(boxes[a], boxes[b]) < 0.05:
                continue
            same = (np.linalg.norm(xy[a] - xy[b], axis=1) < 0.03 * min(tall[a], tall[b])) & (score[a] > 0) & (score[b] > 0)
            if same[:17].sum() >= max(4, 0.5 * min(seen[a].sum(), seen[b].sum())):
                own[a if fit[a] > fit[b] else b] = False
            else:
                score[a if boxes[a, 3] < boxes[b, 3] else b][same] = 0  # who stands higher in the picture stands behind
    return score, own & ((score[:, :17] > 0).sum(1) >= 5)


def bodies(eye, cap, span: tuple[float, float], step: int, who: dict, size: tuple[int, int], body, hand, pool: ThreadPoolExecutor) -> Iterable[tuple]:
    """(picture, track, xy, z, score, box) of everybody who was seen, picture by picture."""
    def prepare(n: int, picture: np.ndarray) -> tuple:
        small, k = eye.lower(picture)
        cuts = [eye.cut_out(small, box * k, body) for _, box in who[n]]
        return n, picture, [(eye.fed(cut)[None], corner / k, scale / k) for cut, corner, scale in cuts]

    def finish(n: int, picture: np.ndarray, read: list) -> list[tuple]:
        xy, z, score = (np.stack(v) for v in zip(*read))
        for k in range(len(read)):
            eye.read_hands(picture, xy[k], score[k], hand)
        boxes = np.array([box for _, box in who[n]])
        score, own = measured(eye, xy, score, boxes, size)
        xy[:, FACE], z[:, FACE] = 0, 0
        return [(n, who[n][k][0], xy[k].astype(np.float32), z[k].astype(np.float32), score[k].astype(np.float32), boxes[k]) for k in np.flatnonzero(own)]
    todo = ((n, picture) for n, _, picture in eye.pictures(cap, *span, step, lambda n: n in who))
    ahead: deque = deque()
    done: deque = deque()
    while True:
        while len(ahead) < 6 and (one := next(todo, None)) is not None:
            ahead.append(pool.submit(prepare, *one))
        if not ahead:
            break
        n, picture, cuts = ahead.popleft().result()
        done.append(pool.submit(finish, n, picture, [eye.read_body(body(x), corner, scale, body) for x, corner, scale in cuts]))
        if len(done) > 12:
            yield from done.popleft().result()
    for one in done:
        yield from one.result()


# ------------------------------------------------------------------ a video

def looked(eye, cap, span: tuple[float, float], step: int, people, pool: ThreadPoolExecutor) -> tuple:
    """The first way through the video: time stamps, size, stamps of the pictures, the people at every look, the camera, and at how many looks
    there were more than MOST people."""
    t, stamps, looks, pending, crowded, size = [], [], [], deque(), 0, (0, 0)
    grays: list[tuple[int, np.ndarray]] = []  # since the last look, that one among them
    flow, score = {}, {}

    def camera(n: int, one: np.ndarray, other: np.ndarray, boxes: np.ndarray) -> tuple:
        return n, *lens(*background(one, other, boxes * (one.shape[0] / size[0])), one.shape)

    def take() -> None:
        n, flow_, score_ = pending.popleft().result()
        flow[n], score[n] = flow_, score_

    def send(boxes: np.ndarray) -> None:
        for (_, one), (n, other) in zip(grays, grays[1:]):
            pending.append(pool.submit(camera, n, one, other, boxes))
        del grays[:-1]
        while len(pending) > 24:
            take()
    for n, second, picture in eye.pictures(cap, *span, step):
        size, (small, k) = picture.shape[:2], eye.lower(picture)
        stamp, gray = glance(small)
        t.append(second)
        stamps.append(stamp)
        grays.append((n, gray))
        if n % eye.LOOK == 0:
            boxes = eye.boxes_in(small, people)
            crowded += len(boxes) > MOST
            boxes = boxes[np.argsort(boxes[:, 1] - boxes[:, 3], kind="stable")[:MOST]]
            before = looks[-1][1] if looks else np.zeros((0, 4))
            looks.append((n, boxes / k, [eye.colours(small, box) for box in boxes]))
            send(np.concatenate([before, boxes / k]))  # whoever stood in the way before or stands there now
    if not t:
        raise ValueError("there is no picture in this part of the video")
    send(looks[-1][1])
    while pending:
        take()
    none = np.zeros(4)
    return (np.array(t), size, np.stack(stamps), looks, np.array([flow.get(n, none) for n in range(len(t))]), np.array([score.get(n, 0.0) for n in range(len(t))]), crowded)


FIRST = {b"ftyp", b"moov", b"mdat", b"free", b"skip", b"wide", b"pnot"}  # one of these begins every mp4 and mov
LEADS = {b"moov", b"trak", b"mdia", b"minf", b"dinf"}  # to the table of the files that the pictures lie in


def boxes_of(f: BinaryIO, at: int, end: int) -> Iterator[tuple[bytes, int, int]]:
    """(kind, begin, end) of what lies one after the other in this part of an mp4 or mov."""
    while at + 8 <= end:
        f.seek(at)
        head = f.read(16)
        long, begin = int.from_bytes(head[:4], "big"), at + 8
        if long == 1:
            long, begin = int.from_bytes(head[8:], "big"), at + 16
        elif long == 0:
            long = end - at
        if begin > at + long or at + long > end:
            raise ValueError("this video is broken off")
        yield head[4:8], begin, at + long
        at += long


def contained(f: BinaryIO) -> None:
    """A ValueError unless this is a file of the kinds mp4, mov, mkv or webm that has all its pictures in itself. Its content tells, not its name:
    OpenCV would follow a playlist under any name."""
    about = os.fstat(f.fileno())
    if not stat.S_ISREG(about.st_mode):
        raise ValueError("a group is read from a file of this machine, and from nothing else")
    head = f.read(256)
    if head.startswith(b"\x1aE\xdf\xa3") and (b"matroska" in head or b"webm" in head):
        return  # its pictures always lie in it
    if head[4:8] not in FIRST:
        raise ValueError("this is no video")
    film, todo = False, [(0, about.st_size)]
    while todo:
        for kind, begin, end in boxes_of(f, *todo.pop()):
            if kind in LEADS:
                film |= kind == b"moov"
                todo.append((begin, end))
            elif kind == b"dref":
                for _, flags, _ in boxes_of(f, begin + 8, end):
                    f.seek(flags)
                    if not int.from_bytes(f.read(4), "big") & 1:  # 1: in this very file
                        raise ValueError("the pictures of this video lie in another file")
            elif kind in (b"rmra", b"cmov"):  # a list of other films, and a table packed so that nobody sees where it leads
                raise ValueError("this video does not say plainly where its pictures lie")
    if not film:
        raise ValueError("this is no video")


@contextlib.contextmanager
def handed_over(target: Path) -> Iterator[BinaryIO]:
    """A file that nobody else may read, and that takes the place of `target` only once it is whole. No link leads it elsewhere: not one in the
    place of its folder, of itself, or of what a killed process has left."""
    part, folder = target.name + ".part", os.open(target.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        with contextlib.suppress(FileNotFoundError):
            os.unlink(part, dir_fd=folder)
        with os.fdopen(os.open(part, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=folder), "wb") as f:
            try:
                yield f
                f.flush()
                os.fsync(f.fileno())
                os.replace(part, target.name, src_dir_fd=folder, dst_dir_fd=folder)
            except BaseException:
                os.unlink(part, dir_fd=folder)
                raise
    finally:
        os.close(folder)


def watch_group(eye, video: str, out: str, people, body, hand, pool: ThreadPoolExecutor, span: list | None = None) -> dict:
    """Reads everybody in `video`, or in the seconds `span` of it, into the file `out` (see above), and says in a few numbers what is there."""
    import cv2
    begun = time.monotonic()
    try:
        file = open(video, "rb", opener=lambda path, flags: os.open(path, flags | os.O_NOFOLLOW | os.O_NONBLOCK))  # a pipe would keep us waiting
    except OSError as why:
        raise ValueError("a group is read from a file of this machine, and from nothing else") from why
    with file:
        contained(file)
        # the very file that was looked at, whatever lies under its name by now; other readers of OpenCV take a name for a pattern or a command
        cap = cv2.VideoCapture(f"/proc/self/fd/{file.fileno()}", cv2.CAP_FFMPEG)
    if not cap.isOpened():
        raise ValueError("this is no video")
    step, (a, b) = eye.pace(cap), span or (0.0, math.inf)
    t, size, stamps, looks, flow, score, crowded = looked(eye, cap, (a, b), step, people, pool)
    if (np.diff(t) <= 0).any():
        raise ValueError("the time stamps of the video do not rise")
    shot, melting = shots(stamps, score)
    unknown = melting | (np.diff(shot, prepend=-1) != 0)  # nothing has moved from one shot into another
    flow[unknown], score[unknown] = 0, 0
    score = doubted(looks, shot, flow, score, size)
    who = {n: there for n, there in ways(eye, looks, shot, flow, score, size).items() if not melting[n]}
    rows = list(bodies(eye, cap, (a, b), step, who, size, body, hand, pool)) if who else []
    frame, track, xy, z, points, box = zip(*rows) if rows else ([],) * 6
    target = Path(out)
    target.parent.mkdir(parents=True, exist_ok=True)
    with handed_over(target) as f:
        np.savez_compressed(
            f, t=t, size=np.array(size, np.int64), shot=shot, flow=flow.astype(np.float32), camera_score=score.astype(np.float32),
            frame=np.array(frame, np.int32), track=np.array(track, np.int32), xy=np.array(xy, np.float32).reshape(-1, 133, 2),
            z=np.array(z, np.float32).reshape(-1, 133), score=np.array(points, np.float32).reshape(-1, 133), box=np.array(box, np.float32).reshape(-1, 4))
    return {"file": str(target), "frames": len(t), "shots": int(shot[-1]) + 1, "tracks": len(set(track)), "rows": len(rows),
            "camera": round(float((score >= SURE).mean()), 3), "crowded": int(crowded), "took": round(time.monotonic() - begun, 1)}
