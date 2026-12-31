"""What the service of ``server.py`` makes of the depth of one picture: the grid the page builds his surroundings of, and the road under
the camera, so that the page can lay it flat. The camera sits wherever he holds or mounts the phone; nothing is assumed of its pitch."""

from __future__ import annotations

import base64
import math

import numpy as np

LONGEST = 224  # points along the longer side of the grid
FAR_M = 120.0  # beyond it a depth is a guess, and the map and its sky stand there
LEVEL = ([0.0, 1.0, 0.0], 1.4)  # a camera held level at a man's chest, when no road can be seen
ON_IT_M = 0.12  # nearer to a plane than this counts as on it
# How far the road's normal may be turned from the camera's down. He may hold the phone far down; a wall he faces is then still
# turned at least 40 degrees the other way.
DOWN = math.radians(50)  # the camera looks down on the road
UP = math.radians(35)  # or a little up, away from it
ASIDE = math.sin(math.radians(35))  # or is rolled to a side


def grid(width: int, height: int) -> tuple[int, int]:
    """(columns, rows) of the picture's own shape."""
    scale = LONGEST / max(width, height)
    return round(width * scale), round(height * scale)


def packed(depth: np.ndarray) -> str:
    """Metres as centimetres in 16 bits, line by line, 0 where there is nothing within reach."""
    near = np.where(np.isfinite(depth) & (depth > 0) & (depth <= FAR_M), depth, 0)
    return base64.b64encode(np.round(near * 100).astype("<u2").tobytes()).decode()


def ground(depth: np.ndarray, focal: float) -> tuple[list[float], float]:
    """(down, height): the unit normal of the road in the camera's coordinates (x right, y down, z ahead), and how high the camera
    stands over it. Looked for in the lower part of the picture, among the planes that lie under the camera."""
    rows, columns = depth.shape
    top, left = rows * 3 // 5, columns // 8
    near = depth[top:, left : columns - left]
    v, u = np.nonzero(np.isfinite(near) & (near > 1.5) & (near < 30))
    z = near[v, u]
    points = np.stack([(u + left + 0.5 - columns / 2) / focal * z, (v + top + 0.5 - rows / 2) / focal * z, z], 1)
    if len(points) < 50:
        return LEVEL
    picks = points[np.random.default_rng(0).integers(0, len(points), (200, 3))]
    normals = np.cross(picks[:, 1] - picks[:, 0], picks[:, 2] - picks[:, 0])
    lengths = np.linalg.norm(normals, axis=1)
    normals = normals[lengths > 1e-9] / lengths[lengths > 1e-9, None]
    starts = picks[lengths > 1e-9, 0]
    normals *= np.where(normals[:, 1:2] < 0, -1, 1)
    offsets = (normals * starts).sum(1)
    pitch = np.arctan2(normals[:, 2], normals[:, 1])
    fits = (np.abs(normals[:, 0]) < ASIDE) & (pitch > -UP) & (pitch < DOWN) & (offsets > 0.6) & (offsets < 3.5)
    if not fits.any():
        return LEVEL
    normals, offsets = normals[fits], offsets[fits]
    on = np.abs(points @ normals.T - offsets) < ON_IT_M
    best = on[:, on.sum(0).argmax()]
    if best.sum() < 0.2 * len(points):
        return LEVEL
    centre = points[best].mean(0)
    normal = np.linalg.svd(points[best] - centre, full_matrices=False)[2][2]
    normal = -normal if normal[1] < 0 else normal
    return [round(float(n), 4) for n in normal], round(float(normal @ centre), 2)
