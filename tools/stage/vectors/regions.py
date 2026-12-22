"""A picture cut into the regions that one colour, or one straight colour gradient, can carry.

Mumford-Shah merging with affine colour models: two neighbours become one as long as the edge between them explains less
than it costs to draw. All loops are compiled.
"""
from __future__ import annotations

import cv2
import numpy as np
from numba import njit

GRAIN = 25_000  # first regions at most: more would only cost time
SPREAD = 60.0  # px^2: below this extent a region is taken as one colour, not as a gradient


@njit(cache=True)
def purify(lab, change, rounds):
    """Edge pixels are mixtures of both sides: each takes the colour of the calmest pixel beside it."""
    h, w, _ = lab.shape
    for _ in range(rounds):
        old, calm = lab.copy(), change.copy()
        for y in range(h):
            for x in range(w):
                by, bx, best = y, x, calm[y, x]
                for j in range(max(0, y - 1), min(h, y + 2)):
                    for i in range(max(0, x - 1), min(w, x + 2)):
                        if calm[j, i] < best:
                            by, bx, best = j, i, calm[j, i]
                lab[y, x] = old[by, bx]
                change[y, x] = best
    return lab


@njit(cache=True)
def flood(lab, near2):
    """Joins pixels of nearly the same colour into the first small regions."""
    h, w, _ = lab.shape
    root = np.arange(h * w)

    def find(i):
        while root[i] != i:
            root[i] = root[root[i]]
            i = root[i]
        return i
    for y in range(h):
        for x in range(w):
            for j, i in ((y, x - 1), (y - 1, x)):
                if j >= 0 and i >= 0:
                    d = 0.0
                    for k in range(3):
                        d += (lab[y, x, k] - lab[j, i, k]) ** 2
                    if d <= near2:
                        a, b = find(y * w + x), find(j * w + i)
                        if a != b:
                            root[max(a, b)] = min(a, b)
    out = np.empty((h, w), np.int32)
    name = np.full(h * w, -1, np.int32)
    n = 0
    for i in range(h * w):
        r = find(i)
        if name[r] < 0:
            name[r] = n
            n += 1
        out[i // w, i % w] = name[r]
    return out, n


def split(rgb: np.ndarray) -> tuple[np.ndarray, int, np.ndarray, np.ndarray, np.ndarray]:
    """First regions, their number, the colours without mixed edge pixels, the true colours, and how strong an edge every pixel sees."""
    lab = cv2.cvtColor(rgb.astype(np.float32) / 255, cv2.COLOR_RGB2Lab)
    soft = cv2.GaussianBlur(lab, (0, 0), 0.6)
    dx, dy = cv2.Scharr(soft, cv2.CV_32F, 1, 0, scale=1 / 32), cv2.Scharr(soft, cv2.CV_32F, 0, 1, scale=1 / 32)
    change = np.sqrt((dx * dx + dy * dy).sum(2))
    pure = purify(cv2.medianBlur(lab, 3), change.copy(), 2)
    alike = 1.5
    first, n = flood(pure, alike)
    while n > GRAIN:  # brush strokes and film grain: nothing that will be drawn
        alike *= 2
        first, n = flood(pure, alike)
    return first, n, pure, lab, cv2.dilate(change, np.ones((3, 3), np.uint8))


@njit(cache=True)
def moments(regions, n, lab):
    """Per region the sums behind its colour model: count, x, y, xx, xy, yy, c(3), xc(3), yc(3), cc."""
    m = np.zeros((n, 16))
    h, w = regions.shape
    for y in range(h):
        for x in range(w):
            r = m[regions[y, x]]
            r[0] += 1
            r[1] += x
            r[2] += y
            r[3] += x * x
            r[4] += x * y
            r[5] += y * y
            for k in range(3):
                c = lab[y, x, k]
                r[6 + k] += c
                r[9 + k] += x * c
                r[12 + k] += y * c
                r[15] += c * c
    return m


@njit(cache=True)
def model(r):
    """Centre, mean colour, slope along x and y, and the squared error that remains."""
    w = r[0]
    cx, cy = r[1] / w, r[2] / w
    xx, xy, yy = r[3] - w * cx * cx + SPREAD * w, r[4] - w * cx * cy, r[5] - w * cy * cy + SPREAD * w
    det = xx * yy - xy * xy
    out = np.empty(12)
    out[0], out[1] = cx, cy
    left = r[15]
    for k in range(3):
        c = r[6 + k] / w
        bx, by = r[9 + k] - w * cx * c, r[12 + k] - w * cy * c
        sx, sy = (yy * bx - xy * by) / det, (xx * by - xy * bx) / det
        out[2 + k], out[5 + k], out[8 + k] = c, sx, sy
        left -= w * c * c + sx * bx + sy * by
    out[11] = max(left, 0.0)
    return out


@njit(cache=True)
def error(p, q):
    """What remains when both are carried by one colour model."""
    w = p[0] + q[0]
    cx, cy = (p[1] + q[1]) / w, (p[2] + q[2]) / w
    xx = p[3] + q[3] - w * cx * cx + SPREAD * w
    xy = p[4] + q[4] - w * cx * cy
    yy = p[5] + q[5] - w * cy * cy + SPREAD * w
    det = xx * yy - xy * xy
    left = p[15] + q[15]
    for k in range(3):
        c = (p[6 + k] + q[6 + k]) / w
        bx, by = p[9 + k] + q[9 + k] - w * cx * c, p[12 + k] + q[12 + k] - w * cy * c
        left -= w * c * c + ((yy * bx - xy * by) * bx + (xx * by - xy * bx) * by) / det
    return max(left, 0.0)


@njit(cache=True)
def borders(regions, n, owner):
    """Every pair of neighbours of one owner once, with the length of the border between them."""
    h, w = regions.shape
    size = 1 << int(np.ceil(np.log2(n * 8 + 64)))
    keys, length = np.full(size, -1, np.int64), np.zeros(size)
    for y in range(h):
        for x in range(w):
            a = regions[y, x]
            for j, i in ((y, x + 1), (y + 1, x)):
                if j < h and i < w:
                    b = regions[j, i]
                    if a != b and owner[a] == owner[b]:
                        key = min(a, b) * n + max(a, b)
                        s = (key * 0x9E3779B97F4A7C) >> 20 & (size - 1)
                        while keys[s] != -1 and keys[s] != key:
                            s = (s + 1) & (size - 1)
                        keys[s] = key
                        length[s] += 1
    used = np.nonzero(keys >= 0)[0]
    return keys[used] // n, keys[used] % n, length[used]


@njit(cache=True)
def merge(m, a, b, length, floor, shapes):
    """Joins neighbours from the least missed edge upwards, until every edge left is worth `floor` and at most `shapes`
    regions remain. Changes m; returns for every first region the one it became."""
    n = len(m)
    root = np.arange(n)
    left = np.empty(n)
    for i in range(n):
        left[i] = model(m[i])[11]
    alive, price = n, floor / 256
    cost = np.empty(len(a))
    fresh = np.ones(n, np.bool_)
    best, mate = np.empty(n), np.empty(n, np.int64)
    step, live = np.arange(n), np.arange(n)
    while len(a):
        for i in live:
            best[i] = np.inf
        for e in range(len(a)):
            i, j = a[e], b[e]
            if fresh[i] or fresh[j]:
                cost[e] = (error(m[i], m[j]) - left[i] - left[j]) / length[e]
            if cost[e] < best[i]:
                best[i], mate[i] = cost[e], j
            if cost[e] < best[j]:
                best[j], mate[j] = cost[e], i
        joined = 0
        for i in live:
            fresh[i] = False
        for i in live:  # two that are each other's cheapest neighbour become one
            if best[i] < price and mate[i] > i and mate[mate[i]] == i:
                j = mate[i]
                m[i] += m[j]
                left[i] = model(m[i])[11]
                step[j] = root[j] = i
                fresh[i] = True
                joined += 1
        if joined == 0:
            if price >= floor and alive <= shapes:
                break
            price *= 1.5 if price < floor else 1.15
            continue
        alive -= joined
        live = live[step[live] == live]
        size = 1 << int(np.ceil(np.log2(len(a) * 2 + 16)))
        slot = np.full(size, -1, np.int64)
        kept = 0
        for e in range(len(a)):
            i, j = step[a[e]], step[b[e]]
            if i == j:
                continue
            i, j = min(i, j), max(i, j)
            s = ((i * n + j) * 0x9E3779B97F4A7C) >> 20 & (size - 1)
            while slot[s] >= 0 and (a[slot[s]] != i or b[slot[s]] != j):
                s = (s + 1) & (size - 1)
            if slot[s] >= 0:
                length[slot[s]] += length[e]
                fresh[i] = True
            else:
                slot[s] = kept
                a[kept], b[kept], length[kept], cost[kept] = i, j, length[e], cost[e]
                kept += 1
        a, b, length, cost = a[:kept], b[:kept], length[:kept], cost[:kept]
    for i in range(n):
        j = i
        while root[j] != j:
            j = root[j]
        root[i] = j
    return root


@njit(cache=True)
def compact(regions, n):
    """Numbers the regions that are left without gaps; also returns their old numbers."""
    name, old = np.full(n, -1, np.int32), np.empty(n, np.int64)
    out, k = np.empty_like(regions), 0
    h, w = regions.shape
    for y in range(h):
        for x in range(w):
            r = regions[y, x]
            if name[r] < 0:
                name[r], old[k] = k, r
                k += 1
            out[y, x] = name[r]
    return out, old[:k]


@njit(cache=True)
def tidy(regions, owner, m, lab, pull, rounds):
    """Straightens the borders: a pixel goes to the neighbour whose colour it shows, unless that makes the border longer
    than the colour is worth. `pull` is what one unit of border costs. The empty owner -1 keeps its outline."""
    h, w = regions.shape
    fits = np.empty((len(m), 12))
    for i in range(len(m)):
        fits[i] = model(m[i])
    seen, cost = np.empty(8, np.int64), np.empty(8)
    for _ in range(rounds):
        moved = 0
        for y in range(h):
            for x in range(w):
                me = regions[y, x]
                if owner[me] < 0:
                    continue
                if (x == 0 or regions[y, x - 1] == me) and (x == w - 1 or regions[y, x + 1] == me) \
                        and (y == 0 or regions[y - 1, x] == me) and (y == h - 1 or regions[y + 1, x] == me):
                    continue
                n, around = 0, 0.0
                for j in range(max(0, y - 1), min(h, y + 2)):
                    for i in range(max(0, x - 1), min(w, x + 2)):
                        if j == y and i == x:
                            continue
                        r, near = regions[j, i], 1.0 if j == y or i == x else 0.7
                        around += near
                        if owner[r] < 0:
                            continue
                        for k in range(n):
                            if seen[k] == r:
                                cost[k] -= near
                                break
                        else:
                            seen[n], cost[n] = r, -near
                            n += 1
                best, to = 1e30, me
                for k in range(n):
                    f = fits[seen[k]]
                    d = 0.0
                    for c in range(3):
                        d += (f[2 + c] + f[5 + c] * (x - f[0]) + f[8 + c] * (y - f[1]) - lab[y, x, c]) ** 2
                    total = min(d, 900.0) + pull * (cost[k] + around)
                    if total < best:
                        best, to = total, seen[k]
                if to != me:
                    regions[y, x] = to
                    moved += 1
        if moved * 2000 < h * w:
            break
    return regions


@njit(cache=True)
def boxes(regions, n):
    """Per region: top, bottom, left, right (ends exclusive)."""
    out = np.empty((n, 4), np.int64)
    out[:, 0] = out[:, 2] = 1 << 30
    out[:, 1] = out[:, 3] = 0
    h, w = regions.shape
    for y in range(h):
        for x in range(w):
            r = out[regions[y, x]]
            r[0], r[1], r[2], r[3] = min(r[0], y), max(r[1], y + 1), min(r[2], x), max(r[3], x + 1)
    return out
