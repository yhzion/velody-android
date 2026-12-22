"""What can be seen of a surface."""
from __future__ import annotations

import math

import nvdiffrast.torch as dr
import torch
import torch.nn.functional as F

_context = None


def raster(clip: torch.Tensor, faces: torch.Tensor, side: int) -> torch.Tensor:
    global _context
    _context = _context or dr.RasterizeCudaContext()
    return dr.rasterize(_context, clip.contiguous(), faces, (side, side), grad_db=False)[0]


def outside(vertices: torch.Tensor, faces: torch.Tensor, points: torch.Tensor, views: int = 64, side: int = 1024) -> tuple[torch.Tensor, torch.Tensor]:
    """From what share of the directions around each face is seen, and which of the points on or near the surface are seen
    at all. Half of what the model makes is the inner side of its own walls."""
    i = torch.arange(views, device="cuda") + 0.5
    up, round_ = 1 - 2 * i / views, i * math.pi * (3 - math.sqrt(5))
    flat = (1 - up * up).sqrt()
    index = faces.int().contiguous()
    face_seen = torch.zeros(len(faces) + 1, device="cuda")
    point_seen = torch.zeros(len(points), dtype=torch.bool, device="cuda")
    for towards in torch.stack([flat * round_.cos(), up, flat * round_.sin()], 1):
        right = F.normalize(torch.linalg.cross(towards, torch.tensor([0.0, 1, 0], device="cuda")), dim=0)
        axes = torch.stack([right, torch.linalg.cross(towards, right), -towards], 1) / 1.75  # the cube's corners still fit
        r = raster(F.pad(vertices @ axes, (0, 1), value=1)[None], index, side)[0]
        face_seen[r[..., 3].long().unique()] += 1 / views
        at = points @ axes
        depth = torch.where(r[..., 3] > 0, r[..., 2], 9.0)
        x, y = ((at[:, :2] * 0.5 + 0.5) * side).long().clamp(0, side - 1).unbind(1)
        point_seen |= at[:, 2] < depth[y, x] + 0.012 / 1.75
    return face_seen[1:], point_seen
