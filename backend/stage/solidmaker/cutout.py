"""The main thing of a photograph, cut out of whatever is behind it. BiRefNet (MIT) looks twice: at the whole scene, then
closely at the thing it found, so that a small subject gets edges as fine as a large one."""
from __future__ import annotations

import io

import cv2
import numpy as np
import torch
import torch.nn.functional as F
from PIL import Image, ImageOps
from pymatting import estimate_foreground_ml
from transformers import AutoModelForImageSegmentation

LARGEST = 1600  # pixels of the longer side that are worth looking at
LOOK = 1024


class NothingThere(ValueError):
    """The photograph has no single thing in front of a background."""


def open_photo(data: bytes) -> Image.Image:
    img = ImageOps.exif_transpose(Image.open(io.BytesIO(data)))
    img.thumbnail((LARGEST, LARGEST), Image.Resampling.LANCZOS, reducing_gap=2)
    return img


def box_of(mask: np.ndarray, margin: float) -> tuple[slice, slice]:
    ys, xs = np.flatnonzero(mask.any(1)), np.flatnonzero(mask.any(0))
    m = int(margin * max(ys[-1] - ys[0], xs[-1] - xs[0])) + 1
    return slice(max(0, ys[0] - m), ys[-1] + 1 + m), slice(max(0, xs[0] - m), xs[-1] + 1 + m)


def main_thing(alpha: np.ndarray) -> np.ndarray:
    """Without the other things: the piece that is largest and nearest to the middle stays, and pieces of real size close to it."""
    n, label, stats, centres = cv2.connectedComponentsWithStats((alpha > 0.5).astype(np.uint8), connectivity=8)
    h, w = alpha.shape
    if n == 1 or stats[1:, cv2.CC_STAT_AREA].max() < 0.002 * h * w:
        raise NothingThere("no subject in this photo")
    area = stats[1:, cv2.CC_STAT_AREA]
    away = (((centres[1:] - (w / 2, h / 2)) / (w, h)) ** 2).sum(1)
    best = 1 + int(np.argmax(area * np.exp(-3 * away)))
    distance = cv2.distanceTransform((label != best).astype(np.uint8), cv2.DIST_L2, 3)
    reach = 0.03 * max(stats[best, cv2.CC_STAT_WIDTH], stats[best, cv2.CC_STAT_HEIGHT])
    keep = label == best
    for i in range(1, n):
        if i != best and area[i - 1] > 0.02 * area[best - 1] and distance[label == i].min() < reach:
            keep |= label == i
    others = (label > 0) & ~keep
    near = cv2.dilate(keep.astype(np.uint8), np.ones((3, 3), np.uint8), iterations=max(2, round(reach / 3))) > 0  # hair and soft edges
    return np.where(near & ~others, alpha, 0)


class Cutter:
    def __init__(self) -> None:
        self.net = AutoModelForImageSegmentation.from_pretrained("ZhengPeng7/BiRefNet", trust_remote_code=True).cuda().half().eval()
        self.mean = torch.tensor([0.485, 0.456, 0.406], device="cuda").view(1, 3, 1, 1)
        self.std = torch.tensor([0.229, 0.224, 0.225], device="cuda").view(1, 3, 1, 1)

    @torch.no_grad()
    def look(self, rgb: np.ndarray) -> np.ndarray:
        x = torch.from_numpy(np.ascontiguousarray(rgb)).cuda().permute(2, 0, 1)[None].float() / 255
        x = F.interpolate(x, (LOOK, LOOK), mode="bilinear", antialias=True)
        a = self.net(((x - self.mean) / self.std).half())[-1].sigmoid().float()
        return F.interpolate(a, rgb.shape[:2], mode="bilinear")[0, 0].clamp(0, 1).cpu().numpy()

    def cut(self, img: Image.Image) -> np.ndarray:
        """The thing, tightly framed: (h, w, 4) float32 in 0..1, colours not multiplied by the opacity."""
        if img.has_transparency_data and (own := np.array(img.convert("RGBA")))[..., 3].min() < 128:
            rgba = own.astype(np.float32) / 255  # somebody cut it out already
            alpha = main_thing(rgba[..., 3])
            at = box_of(alpha > 0.02, 0)
            return np.dstack([rgba[..., :3], alpha])[at]
        rgb = np.array(img.convert("RGB"))
        first = main_thing(self.look(rgb))
        at = box_of(first > 0.5, 0.12)
        alpha = main_thing(self.look(rgb[at]))
        tight = box_of(alpha > 0.02, 0)
        rgb, alpha = rgb[at][tight].astype(np.float32) / 255, alpha[tight]
        colour = estimate_foreground_ml(rgb, alpha)  # edges lose the light of the background they stood before
        return np.dstack([colour.clip(0, 1), alpha]).astype(np.float32)


def poster(cut: np.ndarray, largest: int = 1024) -> bytes:
    img = Image.fromarray((cut * 255).round().astype(np.uint8), "RGBA")
    img.thumbnail((largest, largest), Image.Resampling.LANCZOS)
    out = io.BytesIO()
    img.save(out, "PNG", compress_level=3)
    return out.getvalue()


def framed(cut: np.ndarray, side: int, fill: float = 0.8) -> np.ndarray:
    """The thing in the middle of a transparent square, as the 3D model was taught to see things."""
    h, w = cut.shape[:2]
    scale = fill * side / max(h, w)
    size = max(1, round(w * scale)), max(1, round(h * scale))
    solid = cut.copy()
    solid[..., :3] *= cut[..., 3:]
    solid = cv2.resize(solid, size, interpolation=cv2.INTER_AREA if scale < 1 else cv2.INTER_CUBIC).clip(0, 1)
    solid[..., :3] = (solid[..., :3] / np.maximum(solid[..., 3:], 1 / 255)).clip(0, 1)
    out = np.zeros((side, side, 4), np.float32)
    x, y = (side - size[0]) // 2, (side - size[1]) // 2
    out[y:y + size[1], x:x + size[0]] = solid
    return out
