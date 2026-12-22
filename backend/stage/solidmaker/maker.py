"""FLiTo, reduced to what a thing on the screen needs: a cut-out picture in, coloured surfaces out."""
from __future__ import annotations

import sys
from dataclasses import dataclass
from pathlib import Path

sys.modules.setdefault("av", None)  # torchvision would load its own FFmpeg for nothing
import numpy as np
import torch
import torch.nn.functional as F
from pytorch3d.ops import knn_points
from pytorch3d.transforms import quaternion_to_matrix
from scipy import ndimage
from scipy.sparse import coo_matrix
from scipy.sparse.csgraph import connected_components

from lito.models import sdf_mesh
from plibs.ppoint import PackedPoint
from sight import outside

HOME = Path.home() / "llms/flito"
PACK = HOME / "flito-4step.pt"
sys.path.append(str(HOME / "torch/hub/facebookresearch_dinov2_main"))  # the classes of the picture encoder in the pack
STEPS = 4
SIDE = 518  # the picture size the model was trained with
SH0 = 0.28209479177387814


@dataclass
class Shape:
    """A surface in the glTF frame (Y up, the photographer on +Z), inside the cube [-1, 1]."""
    vertices: torch.Tensor  # (v, 3)
    faces: torch.Tensor  # (f, 3)
    rgb: torch.Tensor  # (v, 3) display colours


def surface(vertices: torch.Tensor, faces: torch.Tensor, gaussians: dict[str, torch.Tensor], near: int = 24) -> Shape:
    """The outer side of the walls. Every point takes the colour of the visible Gaussians that cover it, each as far as
    its own shape reaches; those within the walls are dark and would draw ink lines along every edge."""
    at = gaussians["xyz_w"].reshape(-1, 3)[:, [1, 2, 0]].float()
    open_, seen = outside(vertices, faces, at)
    face_seen = open_ > 0
    face_seen |= small_patches(faces, ~face_seen)
    vertices, faces = mended(vertices, faces[face_seen], open_[face_seen])
    used, faces = faces.unique(return_inverse=True)
    vertices = vertices[used]
    at, rgb, solid = at[seen], base_colour(gaussians)[seen], gaussians["opacity"].reshape(-1).float()[seen]
    size = gaussians["scaling"].reshape(-1, 3).float()[seen].clamp(min=2e-3)
    axes = quaternion_to_matrix(gaussians["quaternion"].reshape(-1, 4).float()[seen][:, [3, 0, 1, 2]])
    found = knn_points(vertices[None], at[None], K=min(near, len(at)))
    out = []
    for point, i, d in zip(vertices.split(65536), found.idx[0].split(65536), found.dists[0].split(65536)):
        away = (point[:, None] - at[i])[..., [2, 0, 1]]  # in the axes of the model again
        reach = (torch.einsum("vnij,vni->vnj", axes[i], away) / size[i]).square().sum(-1)
        weight = solid[i] * (torch.exp(-0.5 * reach) + 1e-6 / (d.sqrt() + 1e-3))
        out.append((weight[..., None] * rgb[i]).sum(1) / weight.sum(1, keepdim=True).clamp(min=1e-12))
    return Shape(vertices, faces, torch.cat(out))


def strangeness(gaussians: dict[str, torch.Tensor]) -> float:
    """How much the far half of an idea differs in colour from the near half: a green roof on a white car, a side left
    in the dark. The unseen side is a guess, and of several guesses the least strange one is the best."""
    at = gaussians["xyz_w"].reshape(-1, 3).float()
    colour = base_colour(gaussians) @ torch.tensor([[1, 0, 0, 1, 0, 1], [0, 1, 0, -1, 1, 0], [0, 0, 1, 0, -1, -1]], dtype=torch.float32, device="cuda")
    y, z = ((at[:, 1:].clamp(-1, 1) + 1) * 31.99).long().unbind(1)
    pixel = y * 64 + z
    halves = []
    for depth in (at[:, 0], -at[:, 0]):  # the camera of the photograph looks along -X
        front = torch.full((4096,), -9.0, device="cuda").scatter_reduce(0, pixel, depth, "amax")
        halves.append(colour[(depth > front[pixel] - 0.06) & (gaussians["opacity"].reshape(-1) > 0.3)])
    if min(map(len, halves)) == 0:
        return 9.0
    ranks = torch.linspace(0.01, 0.99, 99, device="cuda")
    near, far = (h[:: len(h) // 100_000 + 1].quantile(ranks, dim=0) for h in halves)
    return (near - far).abs().mean().item()


def base_colour(gaussians: dict[str, torch.Tensor]) -> torch.Tensor:
    return (gaussians["rgb_sh"].flatten(0, -3)[:, 0].float() * SH0 + 0.5).clamp(0, 1)


def without_strays(cells: torch.Tensor) -> torch.Tensor:
    """Leaves out what floats apart from the thing and hides behind it: the photograph never showed it."""
    grid = np.zeros((64, 64, 64), bool)
    ijk = cells.cpu().numpy()
    grid[tuple(ijk.T)] = True
    label, n = ndimage.label(grid, np.ones((3, 3, 3)))
    if n == 1:
        return cells
    first = label[63 - grid[::-1].argmax(0), np.arange(64)[:, None], np.arange(64)]  # what the camera meets first
    size, seen = np.bincount(label.ravel(), minlength=n + 1), np.bincount(first.ravel(), minlength=n + 1)
    shown = seen / np.maximum(size, 1) ** (2 / 3) > 0.25
    shown[size[1:].argmax() + 1] = True
    return cells[torch.from_numpy(shown[label[tuple(ijk.T)]]).cuda()]


def patches(faces: np.ndarray) -> np.ndarray:
    """A number for every face; faces that hang together have the same one."""
    links = coo_matrix((np.ones(2 * len(faces), np.int8), (faces[:, [0, 1]].ravel(), faces[:, [1, 2]].ravel())), shape=(faces.max() + 1,) * 2)
    return connected_components(links, directed=False)[1][faces[:, 0]]


def small_patches(faces: torch.Tensor, among: torch.Tensor, most: float = 0.01) -> torch.Tensor:
    """Unseen faces in small groups lie in the grooves of the outer wall and would leave holes; the inner wall is one large piece."""
    out = torch.zeros_like(among)
    if among.any():
        part = patches(faces[among].cpu().numpy())
        out[among] = torch.from_numpy(np.bincount(part)[part] < most * len(faces)).cuda()
    return out


def mended(vertices: torch.Tensor, faces: torch.Tensor, open_: torch.Tensor, narrow: float = 0.42, wide: float = 0.12) -> tuple[torch.Tensor, torch.Tensor]:
    """The model leaves pinholes in thin walls, through which the dark inside shows. Their walls are seen from far fewer
    directions than the surface around them; they are taken out, and every small opening gets a lid."""
    def around(x: torch.Tensor) -> torch.Tensor:  # the mean over the faces at each point
        total = torch.zeros(len(vertices), device="cuda").index_add_(0, faces.ravel(), x.repeat_interleave(3))
        return total / faces.ravel().bincount(minlength=len(vertices)).clamp(min=1)

    def extent(group: torch.Tensor, corners: torch.Tensor) -> tuple[torch.Tensor, torch.Tensor]:
        """Size and middle of every group of edges or faces."""
        n, row = int(group.max()) + 1, group[:, None].expand(-1, 3)
        gather = lambda x, how: torch.zeros(n, 3, device="cuda").scatter_reduce(0, row, x, how, include_self=False)
        return (gather(vertices[corners].amax(1), "amax") - gather(vertices[corners].amin(1), "amin")).norm(dim=1), gather(vertices[corners].mean(1), "mean")

    def groups(f: torch.Tensor) -> torch.Tensor:
        return torch.from_numpy(np.unique(patches(f.cpu().numpy()), return_inverse=True)[1]).cuda()

    here = around(open_)[faces].mean(1)
    cell = ((vertices[faces].mean(1).clamp(-1, 1) + 1) * 23.99).long().mul(torch.tensor([2304, 48, 1], device="cuda")).sum(1)
    room = torch.zeros(48 ** 3, device="cuda").scatter_reduce(0, cell, here, "mean", include_self=False)
    usual = F.max_pool3d(room.view(1, 1, 48, 48, 48), 3, 1, 1).ravel()[cell]
    pit = here < narrow * usual
    pit = (around(pit.float()) > 0)[faces].any(1)  # with the lip around it
    wall = faces[~pit]
    if pit.any():
        group = groups(faces[pit])
        pit[pit.clone()] = (extent(group, faces[pit])[0] < 0.7 * wide)[group]
        faces = faces[~pit]  # a larger one is a cavity: it stays, behind the lids of its openings
    edge = torch.cat([wall[:, [0, 1]], wall[:, [1, 2]], wall[:, [2, 0]]])
    _, same, count = (edge.amin(1) * len(vertices) + edge.amax(1)).unique(return_inverse=True, return_counts=True)
    rim = edge[count[same] == 1]
    if not len(rim):
        return vertices, faces
    ring = groups(rim[:, [0, 1, 1]])
    size, middle = extent(ring, rim)
    lid = torch.stack([rim[:, 1], rim[:, 0], len(vertices) + ring], 1)[(size < wide)[ring]]
    return torch.cat([vertices, middle]), torch.cat([faces, lid])


def without_crumbs(faces: torch.Tensor, least: float = 0.002) -> torch.Tensor:
    """Without the small pieces that float about."""
    part = patches(faces.cpu().numpy())
    return faces[torch.from_numpy(np.bincount(part)[part] > least * len(faces)).cuda()]


class Maker:
    def __init__(self) -> None:
        pack = torch.load(PACK, map_location="cuda", weights_only=False, mmap=True)
        self.maker = pack["maker"].cuda().eval()
        self.tokens = self.maker.pretrained_tokenizer
        self.cells = pack["cells"].eval()

    @torch.no_grad()
    def imagine(self, picture: torch.Tensor, tries: int, seed: int = 0) -> torch.Tensor:
        """Several ideas of the whole thing from one picture (SIDE, SIDE, straight RGBA in 0..1), as latent tokens."""
        m = self.maker
        noise = torch.randn(tries, m.num_latent, m.dim_latent, device="cuda", generator=torch.Generator("cuda").manual_seed(seed))
        with torch.autocast("cuda", dtype=torch.bfloat16):
            seen = m.get_image_conditioning(straight_rgb=picture[None, None, ..., :3], alpha=picture[None, None, ..., 3:], use_ema=False)
            x = m.flow_matching_sampling(num_steps=STEPS, x0=noise, use_ema=False, cfg_scale=1.0,
                                         cond_tokens=seen.expand(tries, -1, -1), method="euler")
        return m.unnormalize_latents_v2(x)["feature"].float()

    @torch.no_grad()
    def best(self, ideas: torch.Tensor) -> Shape:
        """The surface of the most sensible idea."""
        n = len(ideas)
        with torch.autocast("cuda", dtype=torch.bfloat16):
            room = self.tokens.estimate_occ_grid(latent_token=ideas, return_occ_grid=True)["est_occ_grid"][:, 0].float()
        filled = (room >= 0.5).permute(0, 3, 2, 1).nonzero()  # idea, x, y, z
        count = filled[:, 0].bincount(minlength=n)
        if not count.all():
            raise ValueError("nothing took shape")
        with torch.autocast("cuda"):
            clouds = self.tokens.inference_estimate_gaussians(fpoint_latent=ideas, init_coord_src="given", attn_backend="xformers",
                                                              init_coord=PackedPoint(coord=(filled[:, 1:].float() + 0.5) / 32 - 1, seq_lens=count))
        i = min(range(n), key=lambda k: strangeness(clouds[k]))
        latent = ideas[i:i + 1]
        cells = without_strays(sdf_mesh.estimate_cells(self.tokens, latent, self.cells))
        features = sdf_mesh.network_features(self.tokens.mesh_decoder, latent, cells, attn_backend="xformers")
        mesh = sdf_mesh.extract_mesh(self.tokens.mesh_decoder, features)
        return surface(mesh["vertices"][:, [1, 2, 0]], without_crumbs(mesh["faces"]), clouds[i])
