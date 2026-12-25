"""Makes backend/stage/web/matter.webp: the surfaces of the space of a song, one square under the other, each of which goes on in itself on all sides.

    python3 tools/stage/matter.py [name ...]        paints all of them, or only these again, with the resident image model

The space has its colours from the song, so a square holds no colour and no light of its own: only how much lighter or darker a point is than what lies around
it, 128 being no difference. space.js colours the matter with it and raises it. The order is that of ``SKINS`` in space.js. Look at the sheet it leaves in
/tmp/matter.png before the file is taken: a surface with one striking spot shows that it repeats."""
import os
import sys
import tempfile
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[2] / "backend"
os.environ["CUE_DATA"] = SCRATCH = tempfile.mkdtemp(prefix="matter-")
Path(SCRATCH, "materials").mkdir()
sys.path[:0] = [str(ROOT / "stage"), str(ROOT)]
import painter  # noqa: E402
from common import MATERIALS  # noqa: E402

OUT = ROOT / "stage/web/matter.webp"
SIDE = 512
LOOK = ("macro scan of a material, {}, seen exactly from the front, filling the whole frame, perfectly even flat light without shadows or highlights, the same everywhere, "
        "no single striking spot, no edges, no objects, seamless repeating texture, in sharp fine detail")
SURFACES = {
    "plaster": "matte lime plaster wall with fine trowel strokes and tiny pores, pale grey",
    "stone": "rough hewn limestone with fine grain, small pits and shallow chisel marks, pale grey",
    "concrete": "bare fair-faced concrete with small air holes, faint stains and hairline cracks, grey",
    "marble": "honed marble with very few soft faint thin veins and much calm cloudy ground, white and pale grey",
    "wood": "oak veneer with fine even straight vertical grain running from top to bottom, short pores and fibres, no knots, no planks, light brown",
    "metal": "brushed steel with very fine short horizontal brush lines from left to right, evenly spread, without broad bands, grey",
    "cloth": "extreme close-up of plain woven linen, hundreds of thick threads crossing over and under each other in a regular dense weave, pale grey",
    "brick": "surface of one fired clay brick, sandy and pitted, without any joints, pale terracotta",
    "asphalt": "road asphalt with small crushed stones of different greys in dark tar",
    "sand": "flat fine dry beach sand, thousands of single grains, no ripples, no footprints, pale beige",
    "snow": "fresh snow surface with fine crystals and soft tiny crumbs, white",
    "rust": "heavily rusted iron plate, flaking scales and pitted corrosion, brown",
    "velvet": "crushed velvet cloth with short pile brushed in different directions, grey",
    "paper": "handmade cotton paper with visible fibres and soft tooth, off-white",
}


def closed(a: np.ndarray, band: int = 96) -> np.ndarray:
    """Goes on in itself: near its edges it turns into itself moved by half, which has its own edges in the middle."""
    for axis in (0, 1):
        n = a.shape[axis]
        t = np.clip(np.minimum(np.arange(n), np.arange(n)[::-1]) / band, 0, 1)
        t = (t * t * (3 - 2 * t))[:, None] if axis == 0 else (t * t * (3 - 2 * t))[None, :]
        # blended as differences of one strength, so that the band is not duller than the rest
        a = (a * t + np.roll(a, n // 2, axis) * (1 - t)) / np.sqrt(t * t + (1 - t) ** 2)
    return a


def around(a: np.ndarray, sigma: float) -> np.ndarray:
    """What lies around each point, over the edges as well."""
    fy, fx = np.fft.fftfreq(a.shape[0])[:, None], np.fft.fftfreq(a.shape[1])[None, :]
    return np.fft.ifft2(np.fft.fft2(a) * np.exp(-2 * (np.pi * sigma) ** 2 * (fx ** 2 + fy ** 2))).real


def surface(path: Path, name: str) -> np.ndarray:
    a = np.log(np.asarray(Image.open(path).convert("L").resize((SIDE, SIDE), Image.LANCZOS), float) + 12)
    a = closed(a - around(a, SIDE / 9))
    a -= around(a, SIDE / 9)
    if name == "metal":  # a lighter band across the whole square would be seen again and again
        a -= a.mean(axis=1, keepdims=True)
    a = np.tanh(a / a.std() / 2.6) * 2.6  # nothing stands out so far that it is found again two metres on
    return np.clip(128 + a / a.std() * 42, 0, 255).astype(np.uint8)


def seam(a: np.ndarray) -> float:
    """The step over the edges against one inside; 1 is none."""
    a = a.astype(float)
    return max(np.abs(a[:, 0] - a[:, -1]).mean() / np.abs(np.diff(a, axis=1)).mean(), np.abs(a[0] - a[-1]).mean() / np.abs(np.diff(a, axis=0)).mean())


def main() -> None:
    again = sys.argv[1:] or list(SURFACES)
    old = np.asarray(Image.open(OUT).convert("L")) if OUT.exists() else None
    rows = []
    for n, (name, what) in enumerate(SURFACES.items()):
        if name in again or old is None:
            painter.paint(f"{name}.webp", LOOK.format(what), (1024, 1024))
            rows.append(surface(MATERIALS / f"{name}.webp", name))
            print(f"{name}: seam {seam(rows[-1]):.2f}", flush=True)
        else:
            rows.append(old[n * SIDE:(n + 1) * SIDE])
    Image.fromarray(np.concatenate(rows)).save(OUT, "WEBP", quality=72, method=6)
    sheet = Image.new("L", (7 * 300, 2 * 300))
    for n, row in enumerate(rows):
        sheet.paste(Image.fromarray(np.tile(row, (2, 2))).resize((296, 296), Image.LANCZOS), (n % 7 * 300, n // 7 * 300))
    sheet.save("/tmp/matter.png")
    print(f"{OUT}: {OUT.stat().st_size // 1024} kB")
    os._exit(0)  # the painter's threads would wait for more


if __name__ == "__main__":
    main()
