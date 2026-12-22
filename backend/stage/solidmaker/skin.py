"""The photograph itself becomes the skin of the thing wherever the camera saw it; elsewhere the model's own colours stay.

The model paints about three screen pixels per point, which loses faces and lettering. So its thing is laid exactly under
the photograph: first the camera is found, then what is still displaced is followed by optical flow. The texture is a
picture from that camera in which the photograph fades into the model's colours towards every edge, so there is no seam.
"""
from __future__ import annotations

from dataclasses import dataclass

import cv2
import numpy as np
import nvdiffrast.torch as dr
import torch
import torch.nn.functional as F

from maker import Shape
from mesh import WHITE
from sight import raster

TEXTURE = 1024


def normals(vertices: torch.Tensor, faces: torch.Tensor) -> torch.Tensor:
    a, b, c = vertices[faces].unbind(1)
    face = torch.cross(b - a, c - a, dim=1)
    out = torch.zeros_like(vertices)
    for corner in range(3):
        out.index_add_(0, faces[:, corner], face)
    return F.normalize(out, dim=1)


@dataclass
class Camera:
    """pitch, yaw, roll, log distance, log focal length, shift x, shift y: one row per camera."""
    p: torch.Tensor

    def turn(self) -> torch.Tensor:
        (sx, sy, sz), (cx, cy, cz) = self.p[:, :3].sin().unbind(1), self.p[:, :3].cos().unbind(1)
        o, i = torch.zeros_like(sx), torch.ones_like(sx)
        rx, ry, rz = (torch.stack(m, 1).view(-1, 3, 3) for m in ([i, o, o, o, cx, -sx, o, sx, cx], [cy, o, sy, o, i, o, -sy, o, cy], [cz, -sz, o, sz, cz, o, o, o, i]))
        return rz @ rx @ ry

    def view(self, vertices: torch.Tensor) -> torch.Tensor:
        """Points in front of each camera (n, v, 3); it looks along -Z."""
        return vertices[None] @ self.turn().transpose(1, 2) - F.pad(self.p[:, 3:4].exp(), (2, 0))[:, None]

    def position(self) -> torch.Tensor:
        """Where the first camera stands."""
        return self.turn()[0, 2] * self.p[0, 3].exp()

    def pose(self) -> list[float]:
        """Yaw and pitch that turn the thing as this photograph saw it (three.js: rotation.set(pitch, yaw, 0))."""
        return [round(self.p[0, i].item(), 4) for i in (1, 0)]

    def clip(self, seen: torch.Tensor) -> torch.Tensor:
        """Clip coordinates with Y down, as pictures have their first row on top."""
        focal, x, y = self.p[:, 4].exp()[:, None], self.p[:, 5][:, None], self.p[:, 6][:, None]
        z = -seen[..., 2]
        return torch.stack([seen[..., 0] * focal + x * z, -seen[..., 1] * focal + y * z, (z - 2) * 0.5, z], -1)


def find_camera(shape: Shape, faces: torch.Tensor, picture: torch.Tensor) -> tuple[Camera, float]:
    """Which camera makes the thing look like the picture (side, side, premultiplied RGBA)? Also says how far it is off."""
    fov, pitch = torch.meshgrid(torch.tensor([0.25, 0.6]), torch.tensor([-0.05, 0.25, 0.6]), indexing="ij")
    focal = 1 / torch.tan(fov.reshape(-1) / 2)
    reach = shape.vertices.norm(dim=1).max().item()
    zero = torch.zeros(6)
    start = torch.stack([pitch.reshape(-1), zero, zero, (focal * reach / 0.85).log(), focal.log(), zero, zero], 1).cuda()
    pace = torch.tensor([0.03, 0.02, 0.01, 0.02, 0.02, 0.02, 0.02], device="cuda")

    def improve(p: torch.Tensor, side: int, turns: int) -> tuple[torch.Tensor, torch.Tensor]:
        want = F.interpolate(picture.permute(2, 0, 1)[None], (side, side), mode="area").permute(0, 2, 3, 1)
        p = p.clone().requires_grad_()
        moment, power = torch.zeros_like(p), torch.zeros_like(p)
        best, least = p.detach().clone(), torch.full((len(p),), 1e9, device="cuda")
        for turn in range(turns + 1):
            cam = Camera(p)
            clip = cam.clip(cam.view(shape.vertices))
            r = raster(clip, faces, side)
            rgb = dr.interpolate(shape.rgb[None].contiguous(), r, faces)[0]
            solid = (r[..., 3:] > 0).float()
            got = dr.antialias(torch.cat([rgb * solid, solid], -1), r, clip.contiguous(), faces)
            off = (got - want).abs()
            loss = off[..., :3].mean((1, 2, 3)) + 2 * off[..., 3].mean((1, 2))
            better = loss.detach() < least
            least = torch.where(better, loss.detach(), least)
            best[better] = p.detach()[better]
            if turn == turns:
                break
            g, = torch.autograd.grad(loss.sum(), p)
            moment, power = 0.8 * moment + 0.2 * g, 0.95 * power + 0.05 * g * g
            step = (moment / (1 - 0.8 ** (turn + 1))) / ((power / (1 - 0.95 ** (turn + 1))).sqrt() + 1e-8)
            with torch.no_grad():
                p -= pace * step * (1 - turn / turns) * (96 / side)
        return best, least

    rough, off = improve(start, 96, 40)
    fine, off = improve(rough[off.argmin()][None], 256, 30)
    return Camera(fine), off.item()


def even_light(shape: Shape, normal: torch.Tensor, to_camera: torch.Tensor) -> torch.Tensor:
    """What the photograph kept in shadow is invented dark by the model; the far side is lifted towards the near side,
    smoothly over directions, and never by more than a shadow explains."""
    bright = (shape.rgb @ torch.tensor([0.299, 0.587, 0.114], device="cuda")).clamp(min=0.02).log()
    basis = F.pad(normal, (1, 0), value=1)
    ridge = torch.diag(torch.tensor([0, 0.02, 0.02, 0.02], device="cuda")) * len(basis)
    fit = basis @ torch.linalg.solve(basis.T @ basis + ridge, basis.T @ bright)
    facing = (normal * to_camera).sum(1)
    near = fit[facing > 0.5].mean() if (facing > 0.5).any() else fit.mean()
    lift = (near - fit).clamp(0, 1.1) * torch.sigmoid(-(facing - 0.05) * 9)
    return (shape.rgb * lift.exp()[:, None]).clamp(0, 1)


def true_outline(rgb: torch.Tensor, uv: torch.Tensor, facing: torch.Tensor, depth: torch.Tensor, picture: np.ndarray,
                 r: torch.Tensor, faces: torch.Tensor) -> torch.Tensor:
    """Where the surface turns away from the camera the model likes to draw a dark or pale line; the photograph knows better."""
    solid = cv2.erode((picture[..., 3] > 0.97).astype(np.uint8), np.ones((7, 7), np.uint8))
    rim = cv2.GaussianBlur(1 - cv2.erode(solid, np.ones((19, 19), np.uint8)).astype(np.float32), (0, 0), 3)
    edge = bleed((picture[..., :3] * 255).round().astype(np.uint8), solid > 0).astype(np.float32) / 255
    drawn = dr.interpolate(depth[None, :, None].contiguous(), r, faces)[0][0, ..., 0]
    nearest = -F.max_pool2d(-torch.where(r[0, ..., 3] > 0, drawn, 99.0)[None, None], 9, 1, 4)
    look = lambda image: F.grid_sample(image, (uv * 2 - 1)[None, None], mode="bilinear", align_corners=False)[0, :, 0].T
    known = look(torch.from_numpy(np.dstack([edge, rim])).cuda().permute(2, 0, 1)[None])
    close = (depth - look(nearest)[:, 0]).abs() < 0.12
    weight = known[:, 3:] * (((0.85 - facing.abs()) / 0.3).clamp(0, 1) * close)[:, None]
    return rgb * (1 - weight) + known[:, :3] * weight


def dress(shape: Shape, picture: np.ndarray, small: torch.Tensor) -> tuple[Shape, torch.Tensor, np.ndarray, torch.Tensor, torch.Tensor, list[float], float]:
    """The shape with evened colours, its normals, the texture, where every point lies in it, which points the camera saw,
    the pose the photograph shows, and how far the shape is from its picture. `picture` (TEXTURE pixels, straight) and `small` (premultiplied) are framed alike."""
    faces = shape.faces.int().contiguous()
    camera, off = find_camera(shape, faces, small)
    with torch.no_grad():
        seen = camera.view(shape.vertices)
        clip = camera.clip(seen)
        normal = normals(shape.vertices, shape.faces)
        to_camera = F.normalize(camera.position() - shape.vertices, dim=1)
        rgb = even_light(shape, normal, to_camera)
        facing = (normal * to_camera).sum(1, keepdim=True)

        uv = clip[0, :, :2] / clip[0, :, 3:] * 0.5 + 0.5
        r = raster(clip, faces, TEXTURE)
        rgb = true_outline(rgb, uv, facing[:, 0], -seen[0, :, 2], picture, r, faces)
        drawn, _ = dr.interpolate(torch.cat([rgb, facing, -seen[0, :, 2:]], 1)[None].contiguous(), r, faces)
        solid = r[0, ..., 3] > 0
        own, front, depth = drawn[0, ..., :3], drawn[0, ..., 3], drawn[0, ..., 4]

        moved = follow((own * solid[..., None]).cpu().numpy(), picture[..., :3] * picture[..., 3:])
        worn = torch.from_numpy(cv2.remap(picture, moved, None, cv2.INTER_LINEAR)).cuda()

        # the photograph counts where the surface looks at the camera, away from outlines, folds and see-through edges
        blur = lambda x, k: F.avg_pool2d(x[None, None], k, 1, k // 2, count_include_pad=False)[0, 0]
        hidden = torch.where(solid, depth, 99.0)
        fold = -F.max_pool2d(-hidden[None, None], 9, 1, 4)[0, 0]
        step = (F.max_pool2d(torch.where(solid, depth, -99.0)[None, None], 9, 1, 4)[0, 0] - fold > 0.06) | ~solid
        sure = (~step & (worn[..., 3] > 0.97)).float()
        sure = blur((blur(sure, 13) > 0.98).float(), 13)
        trust = (sure * ((front - 0.25) / 0.3).clamp(0, 1))[..., None]
        # the model's paint is a little off the photograph's: it is brought to the same tone everywhere, seen or not
        weight = trust.sum().clamp(min=1)
        tone = (((worn[..., :3] * trust).sum((0, 1)) / weight + 0.02) / ((own * trust).sum((0, 1)) / weight + 0.02)).clamp(0.7, 1.4)
        own, rgb = (own * tone).clamp(0, 1), (rgb * tone).clamp(0, 1)
        skin = torch.where(solid[..., None], own * (1 - trust) + worn[..., :3] * trust, torch.zeros_like(own))

        at = (uv * 2 - 1)[None, None]
        behind = F.grid_sample(hidden[None, None], at, mode="nearest", align_corners=False)[0, 0, 0]
        visible = ((-seen[0, :, 2] - behind).abs() < 0.02) & (facing[:, 0] > 0.12)
        texture = bleed((skin.cpu().numpy() * 255).round().astype(np.uint8), solid.cpu().numpy())
        texture[:WHITE, :WHITE] = 255
    return Shape(shape.vertices, shape.faces, rgb), normal, texture, uv, visible, camera.pose(), off


def follow(mine: np.ndarray, photo: np.ndarray) -> np.ndarray:
    """Where in the photograph each pixel of the drawn thing really is."""
    half = [cv2.cvtColor((cv2.resize(x, (512, 512), interpolation=cv2.INTER_AREA) * 255).astype(np.uint8), cv2.COLOR_RGB2GRAY) for x in (mine, photo)]
    flow = cv2.DISOpticalFlow_create(cv2.DISOPTICAL_FLOW_PRESET_MEDIUM).calc(half[0], half[1], None)
    flow = cv2.resize(cv2.GaussianBlur(flow, (0, 0), 4), (TEXTURE, TEXTURE)) * (TEXTURE / 512)
    y, x = np.mgrid[:TEXTURE, :TEXTURE].astype(np.float32)
    return np.dstack([x, y]) + flow.clip(-24, 24)


def bleed(texture: np.ndarray, solid: np.ndarray) -> np.ndarray:
    """Colours run on beyond the outline, so that no smaller version of the texture mixes in emptiness."""
    level, known = texture.astype(np.float32) * solid[..., None], solid.astype(np.float32)
    stack = [(level, known)]
    while len(known) > 4:
        level, known = (cv2.resize(x, None, fx=0.5, fy=0.5, interpolation=cv2.INTER_AREA) for x in (level, known))
        stack.append((level, known))
    fill = stack[-1][0] / np.maximum(stack[-1][1], 1e-4)[..., None]
    for level, known in reversed(stack[:-1]):
        fill = cv2.resize(fill, known.shape[::-1], interpolation=cv2.INTER_LINEAR)
        k = known[..., None]
        fill = np.where(k > 0.01, level / np.maximum(k, 1e-4), fill)
    out = np.where(solid[..., None], texture, fill.clip(0, 255).astype(np.uint8))
    return out
