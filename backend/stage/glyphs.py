"""Letters as shapes: the outlines of the stage's own typefaces, cut into the parts a syllable is built of.

A letter on the song screen is a thing with a body and not text in a font, so the page needs its drawing. All typefaces of
the stage are under the SIL Open Font License, which allows their outlines to be used in any work.

Units are thousandths of an em, x to the right, y down, 0 on the baseline. A letter is {"w": advance, "p": parts}; a part is
{"c": pieces, "h": hulls}; a piece is one outline with its holes, each a flat list of x, y; a hull is the convex body around
a piece, for whatever collides with it. A Korean syllable has one part for each of its jamo, in the order they are written.
"""
from __future__ import annotations

import contextlib
import functools
import json
import re
import sqlite3
import threading
import unicodedata
from pathlib import Path

from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.ttLib import TTFont

from common import DATA

FONTS = DATA / "fonts"
SPARE = Path("/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc")  # Noto too, for the Japanese and Chinese letters that the Korean cut of it leaves out
KEPT = DATA / "glyphs.db"
MAKE = 7  # goes up when letters are cut another way, so that nothing old is used
STEPS = 6  # straight pieces for one curve at most
FINE = 1.6  # how far a straight piece may be from its curve
HULL = 8  # corners of a hull
TALL = "ㅏㅐㅑㅒㅓㅔㅕㅖㅣ"  # vowels that stand beside the consonant
FLAT = "ㅗㅛㅜㅠㅡ"  # those that lie under it
VOWELS = "ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ"
Contour = list[tuple[float, float]]
_lock = threading.Lock()  # a font that is being read is no thing for two threads


# ------------------------------------------------------------------ finding the outline

@functools.cache
def _faces(changed: int) -> dict[str, list[tuple[tuple[int, int], str, list[tuple[int, int]]]]]:
    """family -> its files, each with the weights and the characters it holds."""
    faces: dict = {}
    for body in re.findall(r"@font-face\s*{([^}]*)}", (FONTS / "fonts.css").read_text()):
        def of(name: str) -> str:
            m = re.search(rf"{name}:\s*([^;]+)", body)
            return m[1].strip() if m else ""
        weights = [int(w) for w in re.findall(r"\d+", of("font-weight"))] or [400]
        ranges = [(int(a, 16), int(z or a, 16)) for a, z in re.findall(r"U\+([0-9a-fA-F]+)(?:-([0-9a-fA-F]+))?", of("unicode-range"))]
        faces.setdefault(of("font-family").strip("'\""), []).append(((weights[0], weights[-1]), re.search(r"url\(['\"]?([^)'\"]+)", of("src"))[1], ranges))
    return faces


def _all_faces() -> dict:
    try:
        return _faces((FONTS / "fonts.css").stat().st_mtime_ns)
    except FileNotFoundError:  # no typefaces here: the words are text
        return {}


def weight_of(family: str, wanted: int) -> int:
    """The weight nearest to it that the typeface has."""
    spans = {span for span, _, _ in _all_faces().get(family, [])}
    return min((min(max(wanted, a), z) for a, z in spans), key=lambda w: abs(w - wanted), default=400)


@functools.lru_cache(160)
def _font(file: str) -> tuple[TTFont, dict[int, str]]:
    font = TTFont(FONTS / file)
    return font, font.getBestCmap()


@functools.cache
def _spare() -> TTFont:
    return TTFont(SPARE, fontNumber=0)


def _drawing(family: str, weight: int, char: str) -> tuple[float, list[Contour]] | None:
    """Advance and outlines of a character, or None where the typeface does not have it."""
    code = ord(char)
    for (a, z), file, ranges in _all_faces().get(family, []):
        if not a <= weight <= z or ranges and not any(x <= code <= y for x, y in ranges):
            continue
        font, names = _font(file)
        if (name := names.get(code)) is None:
            continue
        glyphs = font.getGlyphSet(location={"wght": weight} if "fvar" in font else None)
        pen = DecomposingRecordingPen(glyphs)
        glyphs[name].draw(pen)
        k = 1000 / font["head"].unitsPerEm
        return glyphs[name].width * k, _flat(pen.value, k)
    if family.startswith("Noto") and SPARE.is_file() and (name := (spare := _spare()).getBestCmap().get(code)):
        glyphs = spare.getGlyphSet()
        pen = DecomposingRecordingPen(glyphs)
        glyphs[name].draw(pen)
        k = 1000 / spare["head"].unitsPerEm
        return glyphs[name].width * k, _flat(pen.value, k)
    return None


def _flat(drawing: list, k: float) -> list[Contour]:
    """Curves as short straight pieces, no more of them than the eye needs."""
    out: list[Contour] = []
    at = (0.0, 0.0)

    def curve(points: list[tuple[float, float]]) -> None:
        """One Bezier curve of any degree from where the pen is."""
        nonlocal at
        points = [at, *points]
        bend = max(abs(a[0] - 2 * b[0] + c[0]) + abs(a[1] - 2 * b[1] + c[1]) for a, b, c in zip(points, points[1:], points[2:]))
        n = max(1, min(STEPS, round((bend / (4 * FINE)) ** 0.5 + 0.5)))
        for i in range(1, n + 1):
            t, level = i / n, points
            while len(level) > 1:
                level = [((1 - t) * p[0] + t * q[0], (1 - t) * p[1] + t * q[1]) for p, q in zip(level, level[1:])]
            out[-1].append(level[0])
        at = points[-1]

    for op, args in drawing:
        if op == "qCurveTo" and args[-1] is None:  # a round thing without a corner begins half way between two of its points
            (ax, ay), (bx, by) = args[-2], args[0]
            begin = (ax + bx) / 2, (ay + by) / 2
            args = (*args[:-1], begin)
            at = begin[0] * k, -begin[1] * k
            out.append([at])
        args = [(x * k, -y * k) for x, y in filter(None, args)] if args else []
        if op == "moveTo":
            out.append([args[0]])
            at = args[0]
        elif op == "lineTo":
            out[-1].append(args[0])
            at = args[0]
        elif op == "qCurveTo":
            for i, p in enumerate(args[:-1]):
                q = args[i + 1]
                curve([p, q if i == len(args) - 2 else ((p[0] + q[0]) / 2, (p[1] + q[1]) / 2)])
        elif op == "curveTo":
            curve(args)
    return [_clean(c) for c in out if len(_clean(c)) > 2]


def _clean(c: Contour) -> Contour:
    c = [p for i, p in enumerate(c) if abs(p[0] - c[i - 1][0]) + abs(p[1] - c[i - 1][1]) > 0.5]
    return c


# ------------------------------------------------------------------ what belongs together

def _area(c: Contour) -> float:
    return sum(a[0] * b[1] - b[0] * a[1] for a, b in zip(c, c[1:] + c[:1])) / 2


def _inside(p: tuple[float, float], c: Contour) -> bool:
    x, y = p
    odd = False
    for (ax, ay), (bx, by) in zip(c, c[1:] + c[:1]):
        if (ay > y) != (by > y) and x < (bx - ax) * (y - ay) / (by - ay) + ax:
            odd = not odd
    return odd


class Blob:
    """One outline with its holes."""

    def __init__(self, outer: Contour, holes: list[Contour] = ()):
        self.contours = [outer, *holes]
        xs, ys = [p[0] for p in outer], [p[1] for p in outer]
        self.x0, self.x1, self.y0, self.y1 = min(xs), max(xs), min(ys), max(ys)
        self.w, self.h, self.x, self.y = self.x1 - self.x0, self.y1 - self.y0, (self.x0 + self.x1) / 2, (self.y0 + self.y1) / 2

    def cut(self, along: int, at: float, side: int) -> Blob | None:
        """What lies on one side of a line across it."""
        kept = []
        for c in self.contours:
            out = []
            for p, q in zip(c, c[1:] + c[:1]):
                a, b = (p[along] - at) * side, (q[along] - at) * side
                if a >= 0:
                    out.append(p)
                if a * b < 0:
                    t = a / (a - b)
                    out.append((p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t))
            if len(out) > 2 and abs(_area(out)) > 60:
                kept.append(out)
        return Blob(kept[0], kept[1:]) if kept else None


def _blobs(contours: list[Contour]) -> list[Blob]:
    if not contours:
        return []
    outside = _area(max(contours, key=lambda c: abs(_area(c)))) > 0
    outer = [c for c in contours if (_area(c) > 0) == outside]
    holes: dict[int, list[Contour]] = {i: [] for i in range(len(outer))}
    for hole in contours:
        if (_area(hole) > 0) == outside:
            continue
        around = [i for i, c in enumerate(outer) if _inside(hole[0], c)]
        if around:
            holes[min(around, key=lambda i: abs(_area(outer[i])))].append(hole)
        else:  # drawn the other way round, but no hole in anything
            holes[len(outer)] = []
            outer.append(hole[::-1])
    return [Blob(c, holes[i]) for i, c in enumerate(outer) if abs(_area(c)) > 40]


# ------------------------------------------------------------------ syllables

def jamo(char: str) -> tuple[int, str, bool] | None:
    """Number of the first consonant, the vowel, and whether there is a last consonant."""
    n = ord(char) - 0xAC00
    return (n // 588, VOWELS[n % 588 // 28], n % 28 > 0) if 0 <= n < 11172 else None


def _gap(values: list[float], low: float, high: float, usual: float) -> float:
    """The middle of the widest gap between the values within the bounds."""
    inside = sorted([low, high, *(v for v in values if low < v < high)])
    a, b = max(zip(inside, inside[1:]), key=lambda g: g[1] - g[0] - 0.4 * abs((g[0] + g[1]) / 2 - usual))
    return (a + b) / 2


def _jamo_parts(blobs: list[Blob], vowel: str, last: bool) -> list[list[Blob]]:
    """The pieces of a syllable, sorted into its jamo by where they stand in it. Strokes that have grown together are cut."""
    x0, x1 = min(b.x0 for b in blobs), max(b.x1 for b in blobs)
    y0, y1 = min(b.y0 for b in blobs), max(b.y1 for b in blobs)
    w, h = max(x1 - x0, 1), max(y1 - y0, 1)
    X, Y = (lambda x: (x - x0) / w), (lambda y: (y - y0) / h)
    tall, flat = vowel in TALL, vowel in FLAT
    end: list[Blob] = []
    if last:
        line = _gap([Y(b.y0) for b in blobs], 0.4, 0.78, 0.62)
        end = [b for b in blobs if Y(b.y0) >= line]
        if not end or len(end) == len(blobs):  # grown together
            at = y0 + 0.62 * h
            end = [c for b in blobs if (c := b.cut(1, at, 1))]
            blobs = [c for b in blobs if (c := b.cut(1, at, -1))]
        else:
            blobs = [b for b in blobs if Y(b.y0) < line]
            high = min(end, key=lambda b: b.y0)  # a vowel that lies low
            if flat and len(end) > 1 and high.w > 0.7 * w and high.h < 0.25 * h and not any(b.w > 0.7 * w and Y(b.y) > 0.4 for b in blobs):
                end.remove(high)
                blobs.append(high)
    top, bottom = min(b.y0 for b in blobs), max(b.y1 for b in blobs)
    first: list[Blob]
    second: list[Blob]
    if tall:
        line = _gap([X(b.x) for b in blobs], 0.42, 0.86, 0.66)
        second = [b for b in blobs if X(b.x) >= line]
        first = [b for b in blobs if X(b.x) < line]
        cut = 0, x0 + 0.62 * w
    elif flat:
        bar = max(blobs, key=lambda b: b.w - b.h + 0.4 * b.y)
        second = [bar]
        if last:  # a last consonant drawn in several strokes
            end += [b for b in blobs if b is not bar and b.y0 > bar.y0 and b.y > bar.y]
        first = [b for b in blobs if b is not bar and b not in end]
        cut = 1, top + (0.55 if not last else 0.6) * (bottom - top)
    else:  # it lies under the consonant and stands beside it
        beside = [b for b in blobs if X(b.x) > 0.6 and b.h > 0.4 * (bottom - top) or X(b.x1) > 0.9]
        rest = [b for b in blobs if b not in beside]
        under = max(rest, key=lambda b: b.y + 0.3 * b.w, default=None)
        if len(rest) > 1:
            beside.append(under)
        second, first = beside, [b for b in blobs if b not in beside]
        cut = 0, x0 + 0.62 * w
    if not first or not second:
        along, at = cut
        whole = first or second
        first = [c for b in whole if (c := b.cut(along, at, -1))]
        second = [c for b in whole if (c := b.cut(along, at, 1))]
    return [p for p in (first, second, end) if p]


def _parts(char: str, blobs: list[Blob]) -> list[list[Blob]]:
    if (syllable := jamo(char)) and blobs:
        return _jamo_parts(blobs, syllable[1], syllable[2])
    groups: list[list[Blob]] = []
    for b in blobs:  # outlines that lie over each other are one piece
        near = [g for g in groups if any(min(a.x1, b.x1) >= max(a.x0, b.x0) and min(a.y1, b.y1) >= max(a.y0, b.y0) for a in g)]
        groups = [g for g in groups if g not in near] + [[b, *(a for g in near for a in g)]]
    if 1 < len(groups) <= 3 and ord(char) < 0x2000:  # the dot of an i is a thing of its own
        return sorted(groups, key=lambda g: -sum(b.h * b.w for b in g))
    return [blobs] if blobs else []


def _hull(c: Contour) -> Contour:
    """The convex body around an outline, with few corners."""
    points = sorted({(round(x), round(y)) for x, y in c})
    half = []
    for order in (points, points[::-1]):
        side: Contour = []
        for p in order:
            while len(side) > 1 and (side[-1][0] - side[-2][0]) * (p[1] - side[-2][1]) - (side[-1][1] - side[-2][1]) * (p[0] - side[-2][0]) <= 0:
                side.pop()
            side.append(p)
        half += side[:-1]
    while len(half) > HULL:  # the corner that says least goes
        n = len(half)
        half.pop(min(range(n), key=lambda i: abs(_area([half[i - 1], half[i], half[(i + 1) % n]]))))
    return half


# ------------------------------------------------------------------ what others call

def _numbers(c: Contour) -> list[int]:
    return [round(v) for p in c for v in p]


def draw(family: str, weight: int, char: str) -> dict | None:
    """A letter as shapes, or None where the typeface does not have it."""
    found = _drawing(family, weight, char)
    if not found:
        return None
    parts = _parts(char, _blobs(found[1]))
    return {"w": round(found[0]), "p": [{"c": [[_numbers(c) for c in b.contours] for b in part],
                                         "h": [_numbers(_hull(b.contours[0])) for b in sorted(part, key=lambda b: -b.w * b.h)[:3]]} for part in parts]}


def _db() -> sqlite3.Connection:
    db = sqlite3.connect(KEPT, timeout=10)
    db.execute("CREATE TABLE IF NOT EXISTS glyphs (font TEXT, char TEXT, made INTEGER, shape TEXT, PRIMARY KEY (font, char, made))")
    return db


def letters(family: str, weight: int, text: str) -> dict | None:
    """All letters of a text as shapes, {"font": name, "glyphs": {letter: shape}}. None when one of them cannot be drawn in this
    typeface: a word half in another one is no word."""
    weight = weight_of(family, weight)
    font = f"{family}|{weight}"
    chars = sorted({c for c in unicodedata.normalize("NFC", text) if not c.isspace()})
    with contextlib.closing(_db()) as db:
        marks = ",".join("?" * len(chars))
        glyphs = {c: json.loads(s) for c, s in db.execute(f"SELECT char, shape FROM glyphs WHERE font = ? AND made = ? AND char IN ({marks})", (font, MAKE, *chars))}
        fresh = {}
        for c in chars:
            if c in glyphs:
                continue
            with _lock:
                shape = draw(family, weight, c)
            if shape is None:
                return None
            glyphs[c] = fresh[c] = shape
        if fresh:
            with db:
                db.executemany("INSERT OR REPLACE INTO glyphs VALUES (?, ?, ?, ?)", [(font, c, MAKE, json.dumps(s, separators=(",", ":"))) for c, s in fresh.items()])
    return {"font": font, "glyphs": glyphs}
