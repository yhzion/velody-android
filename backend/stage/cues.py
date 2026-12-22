"""Cues: the pieces of a screen, cut out of a model's raw text the moment each one is complete, and the space they share."""
from __future__ import annotations

import math
import re

import painter
import vectors
from common import MATERIALS

CUE_OPEN = re.compile(r"<cue\b", re.I)
CUE_CLOSE = re.compile(r"</cue>", re.I)
SCRIPT = re.compile(r"<script\b.*?(</script\s*>|$)", re.I | re.S)
# As a browser reads it: a quote means something only behind "=". One that is not closed yet is no tag yet.
TAG = re.compile(r"""<[a-z](?:[^>=]|=\s*+(?:"[^"]*"|'[^']*'|(?!["'])))*+>""", re.I)
ATTR = re.compile(r"""([^\s"'>/=]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?""")
SOLID = re.compile(r'\sdata-solid="([\w.-]+)"')
MAX_CUE = 24000


class CueParser:
    """Feeds raw model text; yields each cue string the moment it is complete."""

    def __init__(self):
        self.buf = ""

    def feed(self, text: str) -> list[str]:
        self.buf += text
        out = []
        while True:
            m = CUE_OPEN.search(self.buf)
            if not m:
                self.buf = self.buf[-8:]  # keep a possible partial "<cue"
                return out
            start = m.start()
            tag = TAG.match(self.buf, start)
            if tag and tag[0].endswith("/>"):  # self-closing <cue ... />
                out.append(tag[0][:-2].rstrip() + "></cue>")
                self.buf = self.buf[tag.end() :]
            elif tag and (close := CUE_CLOSE.search(self.buf, tag.end())):
                out.append(self.buf[start : close.end()])
                self.buf = self.buf[close.end() :]
            elif len(self.buf) - start > MAX_CUE:  # it will never end; what comes after its beginning may be good
                self.buf = self.buf[m.end() :]
            else:
                self.buf = self.buf[start:]
                return out


def clean(cue: str) -> str | None:
    """The cue without anything that runs, with its pictures and 3D things already being made."""
    if len(cue) > MAX_CUE:
        return None
    # a space in place of what is taken out, so that the pieces around it cannot join into something new
    cue = TAG.sub(lambda tag: ATTR.sub(lambda a: " " if a[1].lower().startswith("on") else a[0], tag[0]), SCRIPT.sub(" ", cue))
    if not TAG.match(cue):  # a script began inside its own tag
        return None
    return vectors.order_drawings(painter.order_pictures(SOLID.sub(_order_solid, cue)))


def _order_solid(m: re.Match) -> str:
    import solids
    return f' data-material="{solids.order(m[1]) if (MATERIALS / m[1]).is_file() else m[1]}"'


def attr(cue: str, name: str) -> str | None:
    tag = TAG.match(cue)
    return next((next((v for v in a.groups()[1:] if v is not None), None) for a in ATTR.finditer(tag[0]) if a[1] == name), None) if tag else None


def with_attr(cue: str, name: str, value: str) -> str:
    head = TAG.match(cue)[0]
    bare = ATTR.sub(lambda a: "" if a[1] == name else a[0], head)
    value = value.replace('"', "&quot;")
    return f'{bare[:4]} {name}="{value}"{bare[4:]}{cue[len(head):]}'


def words(cue: str) -> str:
    """What can be read in a cue."""
    return re.sub(r"\s+", " ", re.sub(r"<[^>]*>", " ", re.sub(r"<style\b.*?(?:</style>|$)", " ", cue, flags=re.S | re.I))).strip()


def outline(cue: str) -> str:
    """What a cue is, in one line, so the next answer can grow out of it."""
    kind = attr(cue, "op") or attr(cue, "layer") or "info"
    things = " ".join(sorted(set(re.findall(r'data-material="([\w.-]+)"', cue))))
    return f'- id="{attr(cue, "id")}" {kind} place="{attr(cue, "place") or "full"}" {things} {words(cue)[:90]}'.rstrip()


# ------------------------------------------------------------------ space: boxes (x, y, w, h) in fractions of the screen

Box = tuple[float, float, float, float]
FULL: Box = (0.0, 0.0, 1.0, 1.0)


def box(place: str | None) -> Box | None:
    """None is the whole screen, behind everything."""
    try:
        x, y, w, h = (float(v) for v in re.split(r"[\s,]+", (place or "").strip()))
    except ValueError:
        return None
    if not all(map(math.isfinite, (x, y, w, h))):
        return None
    x, y = min(max(x, 0.0), 0.98), min(max(y, 0.0), 0.98)
    return x, y, min(max(w, 0.02), 1 - x), min(max(h, 0.02), 1 - y)


def spot(b: Box) -> str:
    return " ".join(f"{v:.3f}".rstrip("0").rstrip(".") for v in b)


def into(b: Box, room: Box) -> Box:
    """A box of an answer that owns only `room` of the screen."""
    return room[0] + b[0] * room[2], room[1] + b[1] * room[3], b[2] * room[2], b[3] * room[3]


def within(b: Box, area: Box) -> Box:
    """The part of a box that lies in the area; all of the area when next to nothing does."""
    x, y = max(b[0], area[0]), max(b[1], area[1])
    w, h = min(b[0] + b[2], area[0] + area[2]) - x, min(b[1] + b[3], area[1] + area[3]) - y
    return (x, y, w, h) if w > 0 and h > 0 and w * h > 0.3 * b[2] * b[3] else area


def touch(a: Box, b: Box) -> bool:
    return min(a[0] + a[2], b[0] + b[2]) - max(a[0], b[0]) > 0.01 and min(a[1] + a[3], b[1] + b[3]) - max(a[1], b[1]) > 0.01


def yield_room(b: Box, others: list[Box]) -> Box:
    """Two things cannot be in the same place: the later one keeps its largest side that is still free."""
    for x, y, w, h in others:
        bx, by, bw, bh = b
        if not touch(b, (x, y, w, h)):
            continue
        sides = [(bx, by, x - bx, bh), (x + w, by, bx + bw - x - w, bh), (bx, by, bw, y - by), (bx, y + h, bw, by + bh - y - h)]
        b = max(sides, key=lambda s: max(s[2], 0) * max(s[3], 0))
        if b[2] < 0.05 or b[3] < 0.04:
            return bx, by, bw, bh  # nothing useful would be left; the overlap was meant
    return b


def free_room(taken: list[Box]) -> Box:
    """The largest empty rectangle."""
    xs = sorted({0.0, 1.0, *(v for b in taken for v in (b[0], b[0] + b[2]))})
    best = (0.0, 0.8, 1.0, 0.2)
    size = 0.0
    for i, x in enumerate(xs):
        for x2 in xs[i + 1 :]:  # down this column, from one thing that stands in it to the next
            y = 0.0
            for top, bottom in [*sorted((b[1], b[1] + b[3]) for b in taken if b[0] < x2 and b[0] + b[2] > x), (1.0, 1.0)]:
                if (x2 - x) * (top - y) > size:
                    size, best = (x2 - x) * (top - y), (x, y, x2 - x, top - y)
                y = max(y, bottom)
    return best


def share(n: int, wide: bool) -> list[Box]:
    """Equal rooms for n answers that are on the screen at the same time, along its longer side."""
    gap = 0.03
    if n == 1:
        return [FULL]
    if n > 3:
        across, down = 2, (n + 1) // 2
    else:
        across, down = (n, 1) if wide else (1, n)
    w, h = (1 - gap * (across - 1)) / across, (1 - gap * (down - 1)) / down
    return [((i % across) * (w + gap), (i // across) * (h + gap), w, h) for i in range(n)]
