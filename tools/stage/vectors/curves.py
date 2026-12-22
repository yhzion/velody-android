"""Outlines of pixel shapes as few smooth cubic curves with true corners (Schneider's fit, compiled)."""
from __future__ import annotations

import cv2
import numpy as np
from numba import njit

ARM = 6  # half pixels to each side over which a corner is judged
TURN = 0.62  # cosine: a sharper turn than about 52 degrees is a corner
REACH = 10  # half pixels over which a direction is measured: less would follow the stairs of the pixels


@njit(cache=True)
def smooth(p, sigma):
    """Runs along the closed outline and averages away the stairs of the pixels."""
    n = len(p)
    r = min(int(2.5 * sigma), (n - 1) // 2)
    k = np.exp(-0.5 * (np.arange(-r, r + 1) / sigma) ** 2)
    k /= k.sum()
    out = np.empty_like(p)
    for i in range(n):
        x = y = 0.0
        for j in range(-r, r + 1):
            q = i + j
            q = q + n if q < 0 else q - n if q >= n else q
            x += k[j + r] * p[q, 0]
            y += k[j + r] * p[q, 1]
        out[i, 0], out[i, 1] = x, y
    return out


@njit(cache=True)
def corners(p, loose):
    """Sharp turns of edges that can be seen; a faint edge has none."""
    n = len(p)
    arm = min(ARM, n // 4)
    found = []
    if arm >= 2:
        cos = np.ones(n)
        for i in range(n):
            ax, ay = p[i, 0] - p[i - arm, 0], p[i, 1] - p[i - arm, 1]
            j = (i + arm) % n
            bx, by = p[j, 0] - p[i, 0], p[j, 1] - p[i, 1]
            size = np.hypot(ax, ay) * np.hypot(bx, by)
            if size > 1e-9 and loose[i] < 2:
                cos[i] = (ax * bx + ay * by) / size
        for i in range(n):
            if cos[i] < TURN:
                top = True
                for j in range(1, arm + 1):
                    if cos[i - j] < cos[i] or cos[(i + j) % n] <= cos[i]:
                        top = False
                        break
                if top:
                    found.append(i)
    out = np.empty(len(found), np.int64)
    for i in range(len(found)):
        out[i] = found[i]
    return out


@njit(cache=True)
def bend(p, u, t1x, t1y, t2x, t2y, q):
    """The least-squares cubic through both ends with given end directions, into q."""
    ax, ay, dx, dy = p[0, 0], p[0, 1], p[-1, 0], p[-1, 1]
    c00 = c01 = c11 = x0 = x1 = 0.0
    for i in range(len(p)):
        s = u[i]
        r = 1 - s
        b0, b1, b2, b3 = r * r * r, 3 * s * r * r, 3 * s * s * r, s * s * s
        ex, ey = p[i, 0] - ax * (b0 + b1) - dx * (b2 + b3), p[i, 1] - ay * (b0 + b1) - dy * (b2 + b3)
        c00 += b1 * b1
        c01 += b1 * b2
        c11 += b2 * b2
        x0 += b1 * (t1x * ex + t1y * ey)
        x1 += b2 * (t2x * ex + t2y * ey)
    c01 *= t1x * t2x + t1y * t2y
    det = c00 * c11 - c01 * c01
    chord = np.hypot(dx - ax, dy - ay)
    l1 = l2 = -1.0
    if abs(det) > 1e-12:
        l1, l2 = (x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det
    if l1 < 0.02 * chord or l2 < 0.02 * chord or l1 > 3 * chord or l2 > 3 * chord:
        l1 = l2 = chord / 3
    q[0], q[1], q[2], q[3] = ax, ay, ax + t1x * l1, ay + t1y * l1
    q[4], q[5], q[6], q[7] = dx + t2x * l2, dy + t2y * l2, dx, dy


@njit(cache=True)
def toward(p, i, j):
    x, y = p[j, 0] - p[i, 0], p[j, 1] - p[i, 1]
    size = np.hypot(x, y)
    return (x / size, y / size) if size > 1e-9 else (1.0, 0.0)


@njit(cache=True)
def fit(p, tol, first, last, out):
    """Appends cubic pieces for an open run of points; cuts where one piece strays further than the local tolerance."""
    jobs = [(0, len(p) - 1, first, last)]
    q = np.empty(8)
    while jobs:
        lo, hi, a, b = jobs.pop()
        run = p[lo:hi + 1]
        n = len(run)
        x, y = run[-1, 0] - run[0, 0], run[-1, 1] - run[0, 1]
        chord = np.hypot(x, y)
        if chord > 8:  # what is straight to the eye is a line; the longer, the more stairs it may bridge
            straight, slack = True, min(0.25 + chord / 200, 0.7)
            for i in range(1, n - 1):
                if abs(x * (run[i, 1] - run[0, 1]) - y * (run[i, 0] - run[0, 0])) > slack * chord:
                    straight = False
                    break
            if straight:
                out.append((run[0, 0], run[0, 1], run[0, 0] + x / 3, run[0, 1] + y / 3, run[-1, 0] - x / 3, run[-1, 1] - y / 3,
                            run[-1, 0], run[-1, 1]))
                continue
        u = np.zeros(n)
        for i in range(1, n):
            u[i] = u[i - 1] + np.hypot(run[i, 0] - run[i - 1, 0], run[i, 1] - run[i - 1, 1])
        if u[-1] < 1e-9:
            continue
        u /= u[-1]
        cut, worst = n // 2, 0.0
        for _ in range(5):
            bend(run, u, a[0], a[1], b[0], b[1], q)
            worst, cut = 0.0, n // 2
            for i in range(1, n - 1):
                s = u[i]
                r = 1 - s
                b0, b1, b2, b3 = r * r * r, 3 * s * r * r, 3 * s * s * r, s * s * s
                ex = q[0] * b0 + q[2] * b1 + q[4] * b2 + q[6] * b3 - run[i, 0]
                ey = q[1] * b0 + q[3] * b1 + q[5] * b2 + q[7] * b3 - run[i, 1]
                far = (ex * ex + ey * ey) / (tol[lo + i] * tol[lo + i])
                if far > worst:
                    worst, cut = far, i
                # a better parameter for the same point
                d1x = 3 * (r * r * (q[2] - q[0]) + 2 * r * s * (q[4] - q[2]) + s * s * (q[6] - q[4]))
                d1y = 3 * (r * r * (q[3] - q[1]) + 2 * r * s * (q[5] - q[3]) + s * s * (q[7] - q[5]))
                d2x = 6 * (r * (q[4] - 2 * q[2] + q[0]) + s * (q[6] - 2 * q[4] + q[2]))
                d2y = 6 * (r * (q[5] - 2 * q[3] + q[1]) + s * (q[7] - 2 * q[5] + q[3]))
                den = d1x * d1x + d1y * d1y + ex * d2x + ey * d2y
                if abs(den) > 1e-12:
                    u[i] = min(max(s - (ex * d1x + ey * d1y) / den, 0.0), 1.0)
            if worst <= 1 or worst > 30:
                break
        if worst <= 1 or n < 5:
            out.append((q[0], q[1], q[2], q[3], q[4], q[5], q[6], q[7]))
            continue
        cut = min(max(cut, 2), n - 3)
        k = lo + cut
        x, y = toward(p, min(k + min(REACH, cut), hi), max(k - min(REACH, n - 1 - cut), lo))
        jobs.append((k, hi, (-x, -y), b))
        jobs.append((lo, k, a, (x, y)))


@njit(cache=True)
def closed(raw, loose, tol):
    """One closed outline, given as points half a pixel apart; loose >= 1 says how little each point matters."""
    n = len(raw)
    fine, wide = smooth(raw, 4.0 * tol), smooth(raw, 15.0 * tol)  # a coarser drawing has a calmer hand
    ease = smooth(np.stack((loose, loose), 1), 4.0)[:, 0]
    p = np.empty_like(raw)
    for i in range(n):
        w = min(max((ease[i] - 1.3) / 2, 0.0), 1.0)
        p[i] = fine[i] * (1 - w) + wide[i] * w
    sharp = corners(smooth(raw, 1.2), ease)
    q = np.empty_like(p)
    for i in range(n):  # the points were taken a quarter pixel inside the true edge
        dx, dy = p[(i + 1) % n, 0] - p[i - 1, 0], p[(i + 1) % n, 1] - p[i - 1, 1]
        size = max(np.hypot(dx, dy), 1e-9)
        q[i, 0], q[i, 1] = p[i, 0] - dy / size * 0.25, p[i, 1] + dx / size * 0.25
    light = smooth(raw, 0.8)
    for i in sharp:  # averaging blunts a corner: put its tip back
        q[i] = light[i] + (light[i] - fine[i]) * 0.6
    limit = ease * tol
    pieces = [(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0)]
    starts = sharp if len(sharp) else np.zeros(1, np.int64)
    for s in range(len(starts)):
        a = starts[s]
        m = (starts[(s + 1) % len(starts)] - a) % n
        if m == 0:
            m = n
        run, slack = np.empty((m + 1, 2)), np.empty(m + 1)
        for i in range(m + 1):
            run[i], slack[i] = q[(a + i) % n], limit[(a + i) % n]
        if len(sharp):
            first, last = toward(run, 0, min(REACH, m)), toward(run, m, max(m - REACH, 0))
        else:
            last = toward(q, min(REACH, n // 3), n - min(REACH, n // 3))
            first = (-last[0], -last[1])
        fit(run, slack, first, last, pieces)
    out = np.empty((len(pieces) - 1, 8))
    for i in range(1, len(pieces)):
        for k in range(8):
            out[i - 1, k] = pieces[i][k]
    return out


def outline(shape: np.ndarray, later: np.ndarray, loose: np.ndarray, tol: float) -> list[np.ndarray]:
    """All closed curves of a mask, as rows of eight numbers. Holes that later shapes will cover are not cut out."""
    big = cv2.resize(shape, None, fx=2, fy=2, interpolation=cv2.INTER_NEAREST)
    found, tree = cv2.findContours(big, cv2.RETR_CCOMP, cv2.CHAIN_APPROX_NONE)
    curves = []
    for contour, links in zip(found, tree[0] if tree is not None else (), strict=True):
        p = contour[:, 0]
        if links[3] >= 0:
            x, y, w, h = cv2.boundingRect(contour)
            hole = np.zeros((h, w), np.uint8)
            cv2.drawContours(hole, [contour - (x, y)], 0, 1, -1)
            ys, xs = np.nonzero(hole & (1 - big[y:y + h, x:x + w]))
            if len(ys) < 24 or later[(ys + y) // 2, (xs + x) // 2].all():
                continue
        elif len(p) < 8 or cv2.contourArea(contour) < 12:
            continue
        pieces = closed((p + 0.5) / 2, loose[p[:, 1] // 2, p[:, 0] // 2].astype(np.float64), tol)
        if len(pieces):
            curves.append(pieces)
    return curves
