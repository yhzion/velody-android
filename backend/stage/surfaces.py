"""Repeatable patterns for the solid surfaces of the song. The stage lights and colours them."""

from __future__ import annotations

import logging
import threading
from concurrent.futures import ThreadPoolExecutor

import numpy as np
from PIL import Image

import common
import painter
from common import TILES
from tile_index import LIBRARY, NAME, PREFIX, ROLES, remember, stamp

log = logging.getLogger("surfaces")
SIDE = 768
PATTERNS = {
    "oak-grain": "long flowing oak wood grain on a flat sawn board, honey grain, a few cathedrals and pores",
    "walnut-parquet": "walnut parquet floor, diagonal herringbone of small interlocking polished wooden boards",
    "travertine": "pale limestone travertine, organic irregular little holes and fine horizontal mineral bands",
    "black-slate": "split dark graphite slate, subtle rough overlapping cleaved rock strata",
    "veined-marble": "pale honed natural marble with a network of soft wispy branching grey veins and fine limestone grains",
    "river-pebbles": "densely packed smooth flat river pebbles, tumbled rounded shapes in warm grey tones",
    "terrazzo": "modern poured terrazzo, small angular ivory, stone and dark basalt chips in muted warm cement",
    "lime-plaster": "soft matte mineral limewash, pale ivory Venetian plaster with delicate random cloudy circular trowel marks and speckled texture",
    "cast-concrete": "cast architectural concrete, scattered air pores, fine aggregate and soft mottling",
    "kiln-brick": "weathered brickwork, staggered rows of handmade fired clay bricks in thin pale mortar",
    "glazed-mosaic": "ceramic mosaic, many small hand-glazed square tiles set in a grid with pale grout",
    "woven-linen": "close up of fine woven natural flax linen fabric, visible warp and weft with slubs, no folds",
    "wave-brocade": "woven silk brocade with a repeating scalloped ocean wave motif in two soft tones, no folds",
    "brushed-steel": "brushed stainless steel, thousands of fine matte silvery parallel horizontal strokes, uniform long linear brush grain",
    "verdigris": "oxidised copper patina, mottled teal crystalline weathering with small warm exposed copper flecks",
    "fibrous-paper": "handmade ivory mulberry paper, fine irregular fibres embedded in the paper",
    "dune-ripples": "wind rippled sand, many shallow irregular short ripples branching and merging into one another, detailed grains of sand",
    "forest-moss": "dense velvety carpet of forest moss, tiny green fronds in varied clusters",
    "carved-jade": "translucent jade stone, cool sea green with pale swirls and darker nephrite flecks, honed matte finish",
    "indigo-damask": "midnight indigo woven silk, intricate botanical damask of curling silver fern tips, all over small scale symmetrical repeat, no folds",
    "celadon-crackle": "celadon porcelain, pale turquoise glaze full of a delicate web of dark crackle lines",
    "hammered-brass": "close-up texture of irregular shallow dimpled hand hammered gold brass, tiny round dimples of consistent size, no perspective",
    "star-inlay": "intricate geometric marquetry of small eight pointed stars in walnut and ivory maple veneer, tessellated, straight on",
    "pebbled-leather": "macro of pebbled fine grain cognac leather, organic granular pores and wrinkles, no stitching",
}
SOLIDS = frozenset("plaster stone concrete marble wood metal cloth brick tile asphalt sand snow lacquer paper rust grass stripes checker planks velvet dots plastic".split())
FLOORS = {"planks": "walnut-parquet", "stone": "travertine", "concrete": "cast-concrete", "tile": "glazed-mosaic", "sand": "dune-ripples", "grass": "forest-moss"}
FINISHES = {
    "wood": "wood",
    "oak": "wood",
    "walnut": "planks",
    "bamboo": "wood",
    "marquetry": "wood",
    "steel": "metal",
    "brass": "metal",
    "copper": "metal",
    "verdigris": "rust",
    "metal": "metal",
    "pearl": "marble",
    "jade": "marble",
    "marble": "marble",
    "slate": "stone",
    "travertine": "stone",
    "celadon": "tile",
    "porcelain": "tile",
    "glazed": "tile",
    "brick": "brick",
    "concrete": "concrete",
    "linen": "cloth",
    "damask": "cloth",
    "brocade": "cloth",
    "plastic": "plastic",
    "paper": "paper",
    "plaster": "plaster",
}
_worker = ThreadPoolExecutor(1, "surface")
_lock = threading.Lock()
_pending: set[str] = set()


def _join(a: np.ndarray) -> np.ndarray:
    """Join a strip to its opposite along a low-cost path through the overlap, not a mirrored copy."""
    h, w, _ = a.shape
    # Match the repeat distance first, so brick courses and other regular patterns meet in phase.
    scan = a[::4, :, 1]
    band = SIDE // 8
    period = min(range(SIDE - band, SIDE + band + 1), key=lambda n: np.mean((scan[:, :band] - scan[:, n : n + band]) ** 2))
    overlap = w - period
    left, right = a[:, :overlap], a[:, period:]
    distance = np.mean((left[:, 6:-6] - right[:, 6:-6]) ** 2, axis=2)
    trace = np.empty(distance.shape, dtype=np.int8)
    cost = distance[0]
    for y in range(1, h):
        choices = np.stack((np.r_[np.inf, cost[:-1]], cost, np.r_[cost[1:], np.inf]))
        trace[y] = choices.argmin(axis=0) - 1
        cost = distance[y] + choices.min(axis=0)
    path = np.empty(h, dtype=int)
    path[-1] = cost.argmin()
    for y in range(h - 1, 0, -1):
        path[y - 1] = path[y] + trace[y, path[y]]
    t = np.clip((np.arange(overlap) - path[:, None]) / 12, 0, 1)
    a[:, :overlap] = right + (left - right) * (t * t * (3 - 2 * t))[:, :, None]
    return a[:, :period]


def seamless(image: Image.Image, *, brushed: bool = False) -> Image.Image:
    side = SIDE + SIDE // 4
    a = np.array(image.resize((side, side), Image.Resampling.LANCZOS), dtype=np.float32)
    # Remove broad reflections before joining: a highlight would repeat across the floor.
    light = image.convert("L").resize((6, 6), Image.Resampling.BILINEAR)
    pool = np.asarray(light.resize((side, side), Image.Resampling.BICUBIC), dtype=np.float32)
    a -= (pool - pool.mean())[:, :, None]
    if brushed:
        a -= a.mean(axis=0, keepdims=True) - 145
    a = _join(_join(a).transpose(1, 0, 2)).transpose(1, 0, 2)
    # The second cut can meet the first at different positions. Bring only their boundary pixels together.
    for b in (a, a.transpose(1, 0, 2)):
        delta = (b[-1] - b[0]) * 0.5
        for j in range(8):
            fix = delta * (1 - j / 8) ** 2
            b[j] += fix
            b[-1 - j] -= fix
    return Image.fromarray(a.round().clip(0, 255).astype(np.uint8)).resize((SIDE, SIDE), Image.Resampling.LANCZOS)


def generate(key: str, description: str) -> None:
    """Only publish a finished tile. A raw image is not a cache hit, even after an interrupted render."""
    prompt = (
        f"Seamless repeating PBR albedo texture, {description}. Orthographic scan perpendicular to a flat surface, "
        "uniform scale and neutral diffuse light. Fine detail right to all four edges. No perspective, border, "
        "objects, words, lettering, logos, glare, vignette or cast shadows."
    )

    def finish(image):
        return seamless(image, brushed=key == "tile-brushed-steel.webp")

    painter.paint(key, prompt, painter.SHAPES["square"], tile=finish)
    remember(key.removeprefix(PREFIX).removesuffix(".webp"), TILES / key)


def _prepare(key, description):
    try:
        stamp(TILES / key)
    except FileNotFoundError:
        generate(key, description)


def _order(name: str) -> str | None:
    key = f"{PREFIX}{name}.webp"
    url = f"/media/tiles/{key}"
    with _lock:
        if key in _pending:
            return url
        if not common.NAS_TEXTURES and (TILES / key).is_file():
            return url
        if len(_pending) >= 6:
            return url if common.NAS_TEXTURES else None
        job = _worker.submit(_prepare if common.NAS_TEXTURES else generate, key, PATTERNS.get(name, name.replace("-", " ")))
        _pending.add(key)
        painter.painting[key] = job

    def finished(result):
        with _lock:
            _pending.remove(key)
            if painter.painting.get(key) is result:
                del painter.painting[key]
        if not result.cancelled() and result.exception():
            log.warning("no surface %s: %s", name, result.exception())

    job.add_done_callback(finished)
    return url


def dress(scene: dict) -> None:
    """Resolve only the chosen roles. Water, lights and the words keep their own shaders."""
    requested = scene.pop("patterns", {})
    used = {p.get(field) for parts in scene["forms"].values() for p in parts for field in ("matter", "leaf")}
    used.add(scene["ground"]["matter"])
    for role in ROLES:
        m = scene["matters"][role]
        m.pop("tile", None)
        if role not in used or m["kind"] not in SOLIDS:
            continue
        name = requested.get(role)
        if not name and role == "floor" and not scene.get("told"):
            name = FLOORS.get(m["kind"])
        if m["kind"] in ("snow", "grass", "sand") and name != FLOORS.get(m["kind"]):
            continue
        if not name or name == "plain" or not NAME.fullmatch(name):
            continue
        if name in PATTERNS and (LIBRARY / f"{name}.webp").is_file():
            m["tile"] = f"/tiles/{name}.webp"
        elif url := _order(name):
            m["tile"] = url
        if "tile" in m:
            m["kind"] = next((FINISHES[word] for word in name.split("-") if word in FINISHES), m["kind"])
