"""A true map with one place marked in its middle, laid together from the tiles of OpenStreetMap."""
from __future__ import annotations

import hashlib
import io
import math
import time
from concurrent.futures import ThreadPoolExecutor

from PIL import Image, ImageDraw

from common import MATERIALS
from finder import fetch, opened, store

CREDIT = "© OpenStreetMap contributors"
SIDE = 1024  # px; it covers a phone in either posture with its names still large enough to be read
TILE = 256
PATIENCE = 5.0  # seconds for all tiles together
carriers = ThreadPoolExecutor(8, "tiles")


def paint(lat: float, lon: float, zoom: int) -> str:
    """The material key of the map around a point. Every month has its own edition, so that no file ever changes."""
    edition = time.strftime("%Y%m")
    key = f"map-{hashlib.sha1(f'{edition} {zoom} {lat} {lon}'.encode()).hexdigest()[:16]}.webp"
    if (MATERIALS / key).is_file():
        return key
    across = 2 ** zoom
    left = round((lon + 180) / 360 * across * TILE) - SIDE // 2
    top = round((1 - math.asinh(math.tan(math.radians(lat))) / math.pi) / 2 * across * TILE) - SIDE // 2
    spots = [(x, y) for x in range(left // TILE, (left + SIDE - 1) // TILE + 1) for y in range(top // TILE, (top + SIDE - 1) // TILE + 1)]
    board = Image.new("RGB", (SIDE, SIDE))
    for (x, y), tile in zip(spots, carriers.map(lambda s: _tile(edition, zoom, s[0] % across, s[1]), spots, timeout=PATIENCE)):
        board.paste(tile, (x * TILE - left, y * TILE - top))
    _mark(board)
    out = io.BytesIO()
    board.save(out, "WEBP", quality=90)
    store(key, out.getvalue())
    return key


def _tile(edition: str, zoom: int, x: int, y: int) -> Image.Image:
    f = MATERIALS / f"tile-{edition}-{zoom}-{x}-{y}.png"
    if not f.is_file():
        store(f.name, fetch(f"https://tile.openstreetmap.org/{zoom}/{x}/{y}.png", PATIENCE))
    return opened(f.read_bytes()).convert("RGB")


def _mark(board: Image.Image) -> None:
    """The blue dot of a phone's map, drawn large and made small so that its edge is smooth."""
    dot = Image.new("RGBA", (320, 320))
    pen = ImageDraw.Draw(dot)
    for radius, colour in ((156, (26, 115, 232, 60)), (60, (255, 255, 255, 255)), (44, (26, 115, 232, 255))):
        pen.ellipse((160 - radius, 160 - radius, 160 + radius, 160 + radius), colour)
    dot = dot.resize((80, 80), Image.Resampling.LANCZOS)
    board.paste(dot, ((SIDE - 80) // 2, (SIDE - 80) // 2), dot)
