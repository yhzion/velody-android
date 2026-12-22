"""Pictures redrawn as living vector art: smooth shapes grouped into the things they show, so that each can move by itself.

In a cue, `data-as="vector"` on a painted picture or on a material asks for it, and `data-parts="fox, pine tree, moon"` names
what must be movable. The picture is shown first; its drawing takes over in place as soon as it is ready.
"""
from __future__ import annotations

import hashlib
import html
import json
import logging
import os
import re
import urllib.request
from concurrent.futures import Future, ThreadPoolExecutor
from pathlib import Path

import painter
from common import MATERIALS

log = logging.getLogger("vectors")
SERVICE = os.environ.get("CUE_VECTORS", "http://127.0.0.1:8192")
FIGURE = re.compile(r'<figure\b[^>]*?\sdata-as="vector"[^>]*>', re.I)
STILL = re.compile(r"[\w-]+\.(?:webp|png|jpe?g|glb)")
drawers = ThreadPoolExecutor(3)
drawing: dict[str, Future] = {}


def named(parts: str) -> tuple[str, ...]:
    return tuple(p.strip().lower() for p in parts.split(",") if p.strip())[:12]


def drawing_key(key: str, parts: tuple[str, ...]) -> str:
    return "vec-" + hashlib.sha1("|".join((key, *parts)).encode()).hexdigest()[:12] + ".svg"


def trace(key: str, parts: tuple[str, ...] = ()) -> str | None:
    """The drawing of a picture, waiting for the picture if it is still being painted. None: the picture stays a picture."""
    out = MATERIALS / drawing_key(key, parts)
    if out.is_file():
        return out.read_text()
    try:
        if key in painter.painting:
            painter.painting[key].result(60)
        still = MATERIALS / re.sub(r"\.glb$", ".png", key)
        ask = {"path": str(still), "parts": parts, "tag": out.stem.replace("-", "")}
        with urllib.request.urlopen(urllib.request.Request(SERVICE + "/trace", data=json.dumps(ask).encode()), timeout=30) as r:
            svg = r.read().decode()
        if not (svg.startswith("<svg") and svg.endswith("</svg>")):
            raise ValueError(f"not a drawing: {svg[:80]!r}")
        part = out.with_suffix(".part")
        part.write_text(svg)
        part.rename(out)
    except Exception as e:  # painter or service away, or no room on the disk
        log.warning("no drawing of %s: %s", key, e)
        return None
    return svg


def order_drawings(cue: str) -> str:
    """Starts every drawing a cue asks for and leaves its key in `data-drawing`. Runs after painter.order_pictures."""
    def one(m: re.Match) -> str:
        key = re.search(r'\sdata-material="([^"]+)"', m[0])
        if not key or not STILL.fullmatch(key[1]):
            return m[0]
        names = re.search(r'\sdata-parts="([^"]*)"', m[0])
        parts = named(html.unescape(names[1])) if names else ()
        out = drawing_key(key[1], parts)
        if out not in drawing and not (MATERIALS / out).is_file():
            drawing[out] = work = drawers.submit(trace, key[1], parts)
            work.add_done_callback(lambda _: drawing.pop(out, None))  # the drawing is a file now, or the next cue may try again
        return re.sub(r'\sdata-as="vector"', f' data-drawing="{out}"', m[0], flags=re.I)
    return FIGURE.sub(one, cue)


def job(f: Path) -> Future | None:
    """The work that will produce this drawing."""
    return drawing.get(f.name)
