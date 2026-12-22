"""A picture becomes a drawing: few smooth shapes, sorted into the things they belong to.

Regions of the picture (regions.py) belong to parts, parts are drawn back to front, and whatever a part hides is filled in
behind it, so a part can move, turn or leave without tearing a hole. Every visible edge is one contour (curves.py), drawn once.
"""
from __future__ import annotations

import re
from dataclasses import dataclass, replace

import cv2
import numpy as np

from curves import outline
from regions import borders, boxes, compact, merge, model, moments, split, tidy

STEP = 4.5  # Lab units: a colour change that the eye would miss is drawn flat
CLEAR = 9.0  # Lab units per pixel: from here on an edge is followed exactly; fainter and hidden ones ever more loosely
EDGE = 8  # px the drawing reaches beyond the frame, so that the frame itself is never an outline


@dataclass
class Part:
    name: str
    mask: np.ndarray  # bool, picture size


@dataclass
class Layer:
    names: list[str]
    label: str
    index: int = 0
    count: int = 1
    parent: int = -1
    depth: float = 0.0
    box: tuple[int, int, int, int] = (0, 0, 0, 0)


def slug(name: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-") or "part"


# ---- parts ---------------------------------------------------------------------------------------------------------

def arrange(parts: list[Part], shape: tuple[int, int]) -> tuple[list[Layer], np.ndarray]:
    """Which part every pixel belongs to: the smallest one that claims it. Things within things become their children."""
    layers, small = [Layer([], "")], [np.ones(0, bool)]
    where = np.zeros(shape, np.int32)
    for p in sorted(parts, key=lambda p: -np.count_nonzero(p.mask)):
        coarse, name = p.mask[1::3, 1::3], slug(p.name)
        area = np.count_nonzero(coarse)
        if area < 4:
            continue
        shared = [0] + [np.count_nonzero(s & coarse) for s in small[1:]]
        twin = next((i for i in range(1, len(small)) if shared[i] > 0.8 * np.count_nonzero(small[i])), None)
        if twin:  # two words for one thing
            if name not in layers[twin].names:
                layers[twin].names.append(name)
            continue
        inside = [i for i in range(1, len(small)) if shared[i] > 0.85 * area]
        where[p.mask] = len(layers)
        layers.append(Layer([name], name, parent=inside[-1] if inside else -1))
        small.append(coarse)
    return layers, where


def settle(first: np.ndarray, n: int, where: np.ndarray, layers: int, cutout: bool) -> tuple[np.ndarray, np.ndarray]:
    """Moves the borders of parts onto the edges of the picture, and cuts a region only where a part truly divides it.
    Returns the regions and the layer of each."""
    pair = first.astype(np.int64) * layers + where
    count = np.bincount(pair.ravel(), minlength=n * layers).reshape(n, layers)
    where8 = where.astype(np.uint8 if layers < 256 else np.uint16)
    deep = cv2.dilate(where8, np.ones((7, 7), np.uint8)) == cv2.erode(where8, np.ones((7, 7), np.uint8))
    stays = np.bincount(pair.ravel(), deep.ravel(), minlength=n * layers).reshape(n, layers) >= 24
    main = count.argmax(1)
    stays[np.arange(n), main] = True
    if cutout:  # the outline of a cut-out is known exactly
        main = np.where(main == layers - 1, count[:, :-1].argmax(1), main)
        stays = np.where(np.arange(layers) == layers - 1, count > 0, stays)
        stays[np.arange(n), main] |= count[:, :-1].sum(1) > 0
    target = np.where(stays, np.arange(layers), main[:, None]) + np.arange(n)[:, None] * layers
    number = np.cumsum(stays.ravel()) - 1
    return number[target.ravel()[pair]].astype(np.int32), np.nonzero(stays.ravel())[0] % layers


def absorb(regions: np.ndarray, owner: np.ndarray, least: int) -> np.ndarray:
    """Specks of one part inside another belong to what surrounds them, and so do the thin rims that nobody named."""
    where = owner[regions]
    speck = np.zeros(where.shape, np.uint8)
    for layer in np.unique(where):
        _, marks, stats, _ = cv2.connectedComponentsWithStats((where == layer).astype(np.uint8), connectivity=4)
        small = stats[:, cv2.CC_STAT_AREA] < least
        small[0] = False
        speck |= small[marks]
    rest = (where == 0).astype(np.uint8)
    speck |= rest & ~cv2.morphologyEx(rest, cv2.MORPH_OPEN, np.ones((9, 9), np.uint8)) & 1
    return fill(regions, speck > 0) if speck.any() and not speck.all() else regions


def fill(regions: np.ndarray, hole: np.ndarray) -> np.ndarray:
    """Every pixel of the hole goes to the nearest region outside it."""
    _, nearest = cv2.distanceTransformWithLabels(hole.astype(np.uint8), cv2.DIST_L2, 5, labelType=cv2.DIST_LABEL_PIXEL)
    source = np.zeros(int(nearest.max()) + 1, regions.dtype)
    source[nearest[~hole]] = regions[~hole]
    return np.where(hole, source[nearest], regions)


def reclaim(regions: np.ndarray, owner: np.ndarray, sums: np.ndarray, least: int) -> np.ndarray:
    """A small region that clings to a part and looks like nothing in its own layer is a piece of that part: a rim, the tip
    of an ear. What does look like its layer is a view through the part, and stays."""
    n = len(owner)
    colour = sums[:, 6:9] / sums[:, :1]
    a, b, length = borders(regions, n, np.zeros(n, np.int64))
    a, b, length = np.concatenate([a, b]), np.concatenate([b, a]), np.concatenate([length, length])
    around = np.bincount(a, length, n)
    out = owner.copy()
    for r in np.nonzero((sums[:, 0] < least) & (owner >= 0))[0]:
        kin = (owner == owner[r]) & (sums[:, 0] >= least)
        if kin.any() and np.linalg.norm(colour[kin] - colour[r], axis=1).min() < 10:
            continue
        beside = a == r
        shared = np.bincount(owner[b[beside]] + 1, length[beside])
        shared[:2] = 0  # neither the empty place nor what nobody named
        if owner[r] + 1 < len(shared):
            shared[owner[r] + 1] = 0
        if shared.max() > 0.35 * around[r]:
            out[r] = shared.argmax() - 1
        elif owner[r] == 0 and sums[r, 0] < least / 6 and beside.any():  # a crumb of nothing
            out[r] = -2
    return out


def round_shape(mask: np.ndarray) -> tuple[float, float, float] | None:
    """A sun or a moon behind something is still a disc: centre and radius when enough of the visible outline says so."""
    outer = max(cv2.findContours(mask.astype(np.uint8), cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_NONE)[0], key=len)[:, 0]
    p = outer[::max(1, len(outer) // 240)].astype(np.float64)
    a, b, c = p[np.random.default_rng(0).integers(0, len(p), (3, 400))]  # circles through three points of the outline
    b, c = b - a, c - a
    d = 2 * (b[:, 0] * c[:, 1] - b[:, 1] * c[:, 0])
    d[np.abs(d) < 1e-6] = np.inf
    bb, cc = (b * b).sum(1), (c * c).sum(1)
    x, y = (c[:, 1] * bb - b[:, 1] * cc) / d + a[:, 0], (b[:, 0] * cc - c[:, 0] * bb) / d + a[:, 1]
    r = np.hypot(x - a[:, 0], y - a[:, 1])
    on = np.abs(np.hypot(p[:, 0] - x[:, None], p[:, 1] - y[:, None]) - r[:, None]) < np.maximum(1.5, 0.015 * r)[:, None]
    on[r > 0.55 * np.ptp(p, 0).max()] = False  # a huge circle is near to everything
    q = p[on[on.sum(1).argmax()]]
    x, y, k = np.linalg.lstsq(np.c_[2 * q, np.ones(len(q))], (q * q).sum(1), rcond=None)[0]
    r = max(k + x * x + y * y, 1.0) ** 0.5
    seen = np.unique((np.degrees(np.arctan2(q[:, 1] - y, q[:, 0] - x)) // 12).astype(int))
    ys, xs = np.nonzero(mask)
    within = (np.hypot(xs - x, ys - y) < 1.03 * r + 2).mean()
    return (x, y, r) if len(seen) >= 14 and len(q) > 0.25 * len(p) and within > 0.97 else None


def stack(layers: list[Layer], where: np.ndarray, near: np.ndarray, discs: dict[int, tuple]) -> list[int]:
    """Back to front. What reaches around another thing or cannot complete its disc lies behind; otherwise the nearer thing is
    in front."""
    small = where[4::8, 4::8]
    depth = near[4::8, 4::8]
    ids = [i for i in range(len(layers)) if layers[i].parent < 0 and (small == i).any()]
    lost = [i for i in range(len(layers)) if layers[i].parent < 0 and i not in ids]
    if not ids:
        return lost
    masks = np.stack([small == i for i in ids])
    hulls, wide = np.zeros_like(masks), np.zeros_like(masks)
    for k, mask in enumerate(masks):
        points = cv2.findNonZero(mask.astype(np.uint8))
        hull = np.zeros(small.shape, np.uint8)
        cv2.fillConvexPoly(hull, cv2.convexHull(points), 1)
        hulls[k], wide[k] = hull > 0, cv2.dilate(mask.astype(np.uint8), np.ones((5, 5), np.uint8)) > 0
    flat = lambda v: v.reshape(len(ids), -1).astype(np.float32)  # noqa: E731
    size = flat(masks).sum(1)
    around = flat(hulls) @ flat(masks).T / size[None]  # [a, b]: how much of b lies within the reach of a
    touch = flat(masks) @ flat(wide).T
    level = (flat(masks) * depth.ravel()) @ flat(wide).T / np.maximum(touch, 1)  # depth of a where it meets b
    front = around - around.T + 2.0 * (level.T - level)  # [a, b] > 0: b is in front of a
    front[(touch == 0) | (touch.T == 0)] = 0
    rows, columns = np.mgrid[4:where.shape[0]:8, 4:where.shape[1]:8]
    for i, (x, y, r) in discs.items():
        if i in ids:
            covered = (np.hypot(columns - x, rows - y) < 0.95 * r) & (small != i)
            takes = (masks & covered).sum((1, 2)) > 0.01 * np.pi * (r / 8) ** 2
            takes[0] = False
            front[ids.index(i), takes], front[takes, ids.index(i)] = 1, -1
    far = (flat(masks) @ depth.ravel()) / size
    left, order = list(range(len(ids))), []
    while left:  # the farthest of those that nothing left must lie behind; in a circle, the least contradicted one
        lowest = min(left, key=lambda k: (max(0.0, float(np.maximum(front[left, k], 0).max()) - 0.03), float(far[k])))
        left.remove(lowest)
        order.append(ids[lowest])
    full = []

    def place(i: int) -> None:
        full.append(i)
        for child in sorted((j for j in range(len(layers)) if layers[j].parent == i), key=lambda j: -(where == j).sum()):
            place(child)
    for i in order + lost:
        place(i)
    return full


def uncover(regions: np.ndarray, gone: np.ndarray, box: np.ndarray, discs: list[tuple[int, tuple]], reach: np.ndarray,
            broad: np.ndarray) -> None:
    """Continues what surrounds a part into the place where the part is, in the picture of regions."""
    top, left = max(0, box[0] - 2), max(0, box[2] - 2)
    view = regions[top:box[1] + 2, left:box[3] + 2]
    hole = gone[view]
    if hole.all() or not hole.any():
        return
    known = ~hole & broad[view]  # a sliver does not spread
    if not known.any():
        known = ~hole
    _, nearest = cv2.distanceTransformWithLabels((~known).astype(np.uint8), cv2.DIST_L2, 5, labelType=cv2.DIST_LABEL_PIXEL)
    source = np.zeros(int(nearest.max()) + 1, regions.dtype)
    source[nearest[known]] = view[known]
    view[hole] = source[nearest[hole]]
    ys, xs = np.nonzero(hole)
    for region, (x, y, r) in discs:
        within = (xs + left - x) ** 2 + (ys + top - y) ** 2 < r * r
        view[ys[within], xs[within]] = region
    for region in np.unique(view[hole]):
        a = reach[region]
        a[0], a[1], a[2], a[3] = min(a[0], box[0]), max(a[1], box[1]), min(a[2], box[2]), max(a[3], box[3])


# ---- drawing -------------------------------------------------------------------------------------------------------

def join(values) -> str:
    """Tenths of a pixel, as short as path data allows: "3.2-.5 10"."""
    out, dotted = "", False
    for v in values:
        whole, tenth = divmod(abs(v), 10)
        text = ("-" if v < 0 else "") + (str(whole) if whole or not tenth else "") + (f".{tenth}" if tenth else "")
        out += text if not out or text[0] == "-" or (text[0] == "." and dotted) else " " + text
        dotted = tenth > 0
    return out


def path(curves: list[np.ndarray]) -> str:
    """Closed outlines as relative path data. A curve is a list of cubic pieces; a flat piece becomes a line."""
    d = []
    for curve in curves:
        pieces = np.round(curve * 10).astype(int).reshape(-1, 8).tolist()
        d.append("M" + join(pieces[0][:2]))
        last = ""
        for x, y, ax, ay, bx, by, ex, ey in pieces:
            ax, ay, bx, by, ex, ey = ax - x, ay - y, bx - x, by - y, ex - x, ey - y
            bend = max(abs(ex * ay - ey * ax), abs(ex * by - ey * bx))
            step, values = ("l", (ex, ey)) if bend <= 3 * (ex * ex + ey * ey) ** 0.5 else ("c", (ax, ay, bx, by, ex, ey))
            text = join(values)
            d.append(step + text if step != last else text if text[0] == "-" else " " + text)
            last = step
        d.append("z")
    return "".join(d)


def shade(colour: np.ndarray) -> str:
    rgb = cv2.cvtColor(np.clip(colour, (0, -127, -127), (100, 127, 127)).astype(np.float32).reshape(1, 1, 3), cv2.COLOR_Lab2RGB)[0, 0]
    r, g, b = (int(v) for v in np.clip(np.round(rgb * 255), 0, 255))
    text = f"{r:02x}{g:02x}{b:02x}"
    return "#" + (text[::2] if text[::2] == text[1::2] else text)


def paint(sums: np.ndarray, tag: str, defs: list[str]) -> str:
    """One colour, or a straight gradient when the region changes visibly from one end to the other."""
    fit = model(sums)
    centre, mean, slope = fit[:2], fit[2:5], fit[5:11].reshape(2, 3)
    along, strength, _ = np.linalg.svd(slope, full_matrices=False)
    along = along[:, 0]
    n, x, y = sums[0], *centre
    spread = np.array([[sums[3] / n - x * x, sums[4] / n - x * y], [sums[4] / n - x * y, sums[5] / n - y * y]])
    half = 1.7 * max(float(along @ spread @ along), 0.0) ** 0.5
    if strength[0] * half * 2 < STEP:
        return shade(mean)
    (x1, y1), (x2, y2) = centre - along * half, centre + along * half
    stops = [shade(mean + (along @ slope) * v) for v in (-half, half)]
    name = f"{tag}{len(defs)}"
    defs.append(f'<linearGradient id="{name}" gradientUnits="userSpaceOnUse" x1="{x1:.0f}" y1="{y1:.0f}" x2="{x2:.0f}" '
                f'y2="{y2:.0f}"><stop stop-color="{stops[0]}"/><stop offset="1" stop-color="{stops[1]}"/></linearGradient>')
    return f"url(#{name})"


def draw(regions, mine, reach, loose, fills: list[str], tolerance: float, disc: tuple | None) -> list[str]:
    """The shapes of one layer, large ones first; each reaches a little under the next, so no seam ever shows."""
    top, left = reach[mine, 0].min(), reach[mine, 2].min()
    box = np.s_[top:reach[mine, 1].max(), left:reach[mine, 3].max()]
    rank = np.full(len(reach), -1)
    rank[mine] = 0
    size = np.bincount(regions[box].ravel(), minlength=len(reach))
    order = mine[np.argsort(-size[mine], kind="stable")]
    order = order[size[order] > 0]
    rank[order] = np.arange(len(order))
    level, slack = np.pad(rank[regions[box]], 3, constant_values=-1), np.pad(loose[box], 3, mode="edge")
    out = []
    for k, r in enumerate(order):
        if disc and r == disc[0]:  # a sun or a moon is a true circle
            x, y, radius = disc[1]
            out.append(f'<circle fill="{fills[r]}" cx="{x - EDGE:.1f}" cy="{y - EDGE:.1f}" r="{radius:.1f}"/>')
            continue
        a, b, c, d = reach[r] - (top, top, left, left)
        view = np.s_[max(a, 0):b + 6, max(c, 0):d + 6]
        crop = level[view]
        own, later = (crop == k).astype(np.uint8), crop > k
        curves = outline(own | (cv2.dilate(own, np.ones((5, 5), np.uint8)) & later), later, slack[view], tolerance)
        if curves:
            shift = np.tile((left + max(c, 0) - 3 - EDGE, top + max(a, 0) - 3 - EDGE), 4)
            out.append(f'<path fill="{fills[r]}" d="{path([p + shift for p in curves])}"/>')
    return out


def bands(size: np.ndarray, mine: np.ndarray, near: np.ndarray, regions: np.ndarray) -> list[np.ndarray]:
    """What nobody named, split by distance where the distances themselves leave a gap."""
    far = np.bincount(regions.ravel(), near.ravel(), minlength=len(size)) / size
    order = mine[np.argsort(far[mine])]
    d, w = far[order], size[order]
    cuts = [0, len(order)]
    for _ in range(2):  # at most far, middle, near: the best cut in two of any band, while it is worth it
        best = (0.0, 0)
        for lo, hi in zip(cuts, cuts[1:], strict=False):
            if hi - lo < 2:
                continue
            ww, dw = np.cumsum(w[lo:hi]), np.cumsum(w[lo:hi] * d[lo:hi])
            a, b = ww[:-1], ww[-1] - ww[:-1]
            gain = a * b / ww[-1] * (dw[:-1] / a - (dw[-1] - dw[:-1]) / b) ** 2 / w.sum()
            k = int(gain.argmax())
            best = max(best, (float(gain[k]), lo + k + 1))
        if best[0] < 0.006:
            break
        cuts = sorted([*cuts, best[1]])
    return [order[lo:hi] for lo, hi in zip(cuts, cuts[1:], strict=False)]


def trace(rgb: np.ndarray, alpha: np.ndarray | None, parts: list[Part], near: np.ndarray, tag: str,
          shapes: int = 260, limit: int = 60_000) -> str:
    """rgb: uint8 picture. near: 0 far .. 1 near. tag: a short prefix that keeps gradient names apart on a page."""
    h, w = rgb.shape[:2]
    layers, where = arrange(parts, (h, w))
    if alpha is not None:
        where = np.where(alpha > 127, where, len(layers))
    first, n, pure, lab, edge = split(rgb)
    regions, owner = settle(first, n, where, len(layers) + 1, alpha is not None)
    regions = absorb(regions, owner, h * w // 4000)
    regions, kept = compact(regions.astype(np.int32), len(owner))
    owner = owner[kept]
    sums = moments(regions, len(owner), pure)
    # what somebody named and what is small (an eye, a lantern) keeps detail that a large plain does without
    area = np.bincount(where.ravel(), minlength=len(layers) + 1) / where.size
    care = np.clip((0.03 / np.maximum(area, 1e-6)) ** 0.5, 1, 4)
    care[0] = 1
    worth, tolerance, dense = 45.0, 0.6, 1.4  # dense: bytes that a pixel of border takes at least
    while True:
        a, b, length = borders(regions, len(owner), owner)
        joined = merge(sums, a, b, length / care[owner[a]], worth, shapes)
        regions, kept = compact(joined[regions].astype(np.int32), len(owner))
        owner = owner[kept]
        owner = np.where(owner == len(layers), -1, owner)
        sums = sums[kept]
        owner = reclaim(regions, owner, sums, h * w // 700)
        if (owner == -2).any():
            regions = fill(regions, owner[regions] == -2)
        regions = tidy(regions, owner, sums, lab, worth, 6)
        regions, kept = compact(regions, len(owner))
        owner = owner[kept]
        sums = moments(regions, len(owner), pure)
        border = np.count_nonzero(regions[1:] != regions[:-1]) + np.count_nonzero(regions[:, 1:] != regions[:, :-1])
        size = border * dense
        last = not len(a)  # every part is one shape already
        if size <= limit or last:
            svg = compose(regions, owner, sums, layers, near, edge, tag, tolerance)
            if len(svg) <= limit or last:
                return svg
            size, dense = len(svg), len(svg) / border * 0.85
        over = size / limit * 1.05
        worth, tolerance = worth * over ** 2, min(tolerance * over ** 0.5, 1.2)
        shapes = int(min(shapes, len(owner)) / over ** 0.6)


def compose(regions, owner, sums, named: list[Layer], near, edge, tag: str, tolerance: float) -> str:
    h, w = regions.shape
    layers = [Layer([], ""), *(replace(layer) for layer in named[1:])]
    owner = owner.copy()
    rest = np.nonzero(owner == 0)[0]
    if len(rest):
        groups = bands(sums[:, 0], rest, near, regions)
        words = {1: ["back"], 2: ["far", "near"], 3: ["far", "middle", "near"]}[len(groups)]
        layers[0].names = [words[0]]
        for word, group in zip(words[1:], groups[1:], strict=True):
            owner[group] = len(layers)
            layers.append(Layer([word], word))
    where = owner[regions]
    sizes = np.bincount(owner[owner >= 0], sums[owner >= 0, 0], minlength=len(layers))
    discs = {}
    for i in range(1, len(named)):
        if sizes[i] > 0.002 * h * w and (disc := round_shape(where == i)):
            discs[i] = disc
    order = [i for i in stack(layers, where, near, discs) if (owner == i).any()]
    for name in {layers[i].names[0] for i in order}:
        same = [i for i in order if layers[i].names[0] == name]
        for k, i in enumerate(same):
            layers[i].index, layers[i].count = k, len(same)
            layers[i].label = name if len(same) == 1 else f"{name}-{k + 1}"
    defs: list[str] = []
    fills = [paint(s, tag, defs) for s in sums]
    seen = np.pad(regions, EDGE, mode="edge")
    loose = np.pad(np.clip(CLEAR / (edge + 0.1), 1, 2.5), EDGE, mode="edge")
    reach = boxes(seen, len(owner))
    spans = {i: np.nonzero(owner == i)[0] for i in order}
    for i in order:
        a, b, c, d = reach[spans[i]].min(0)[0], reach[spans[i]].max(0)[1], reach[spans[i]].min(0)[2], reach[spans[i]].max(0)[3]
        mask = where[max(a - EDGE, 0):b - EDGE, max(c - EDGE, 0):d - EDGE] == i
        layers[i].depth = float(np.median(near[max(a - EDGE, 0):b - EDGE, max(c - EDGE, 0):d - EDGE][mask]))
        layers[i].box = (max(c - EDGE, 0), max(a - EDGE, 0), min(d - EDGE, w), min(b - EDGE, h))
    whole = {i: (int(spans[i][sums[spans[i], 0].argmax()]), (x + EDGE, y + EDGE, r)) for i, (x, y, r) in discs.items() if i in spans}
    broad = sums[:, 0] > 0.002 * h * w  # what may continue behind a part; a disc only fills its own circle
    broad[np.isin(owner, list(whole))] = False
    drawn = {}
    for k in range(len(order) - 1, -1, -1):  # from the front: draw a layer, then uncover what it hid
        mine = spans[order[k]]
        drawn[order[k]] = draw(seen, mine, reach, loose, fills, tolerance, whole.get(order[k]))
        box = np.array([reach[mine, 0].min(), reach[mine, 1].max(), reach[mine, 2].min(), reach[mine, 3].max()])
        gone = np.zeros(len(owner), bool)
        gone[mine] = True
        hidden = gone[seen[box[0]:box[1], box[2]:box[3]]]
        loose[box[0]:box[1], box[2]:box[3]][hidden] = 4
        uncover(seen, gone, box, [whole[i] for i in order[:k] if i in whole], reach, broad)

    def group(i: int) -> str:
        layer = layers[i]
        inner = "".join(drawn[i]) + "".join(group(j) for j in order if layers[j].parent == i)
        x1, y1, x2, y2 = layer.box
        return (f'<g id="{layer.label}" class="{" ".join(layer.names)}" transform-origin="{(x1 + x2) // 2} {(y1 + y2) // 2}" '
                f'style="--i:{layer.index};--n:{layer.count};--near:{layer.depth:.2f}">{inner}</g>')
    body = "".join(group(i) for i in order if layers[i].parent < 0)
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}"><defs>{"".join(defs)}</defs>{body}</svg>'
