"""Velody's quick 3D from one picture, a first stage while Pixal3D makes the fine one: FLiTo (Apple), on loopback only.

POST /solid   the cut-out picture as PNG (RGBA, straight colour) -> the thing as binary glTF (upstream FLiTo: latent tokens,
              SDF mesh, Gaussian colours). 422 when nothing takes shape.
GET  /health  200 once the model is loaded and warm.

Apple Machine Learning Research Model: research purposes only, no commercial use. The code and weights are fetched on the
machine by tools/flito/install.sh and are never committed. Opt-in: nothing starts this unless velody-flito is enabled.
"""

from __future__ import annotations

import io
import json
import logging
import os
import struct
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

os.environ.setdefault("CUDA_VISIBLE_DEVICES", "0")
os.environ.setdefault("ATTN_BACKEND", "xformers")  # TRELLIS's dense attention; flash-attn is not installed
os.environ.setdefault("PYTORCH_CUDA_ALLOC_CONF", "expandable_segments:True")

REPO = Path(os.environ.get("FLITO_REPO", Path.home() / "llms/flito/ml-flito"))
CHECKPOINTS = Path(
    os.environ.get(
        "FLITO_CHECKPOINTS",
        Path.home() / ".cache/huggingface/hub/models--apple--FLiTo/snapshots/c672b01568d2541820e26509a7b577bf3607c27d",
    )
)
VARIANTS = {"1step": "flito_1step.ckpt", "4step": "flito_4step_dmdinit.ckpt"}
VARIANT = os.environ.get("FLITO_VARIANT", "1step")
PORT = int(os.environ.get("FLITO_PORT", "8190"))
SIDE = 518  # the picture size the model was trained with
VOXEL = "lito_new_ft_voxel.ckpt"

sys.path.insert(0, str(REPO / "src"))

import cv2  # noqa: E402
import numpy as np  # noqa: E402
import torch  # noqa: E402
from PIL import Image  # noqa: E402

log = logging.getLogger("flito")


def framed(cut: np.ndarray, side: int, fill: float = 0.8) -> np.ndarray:
    """The thing in the middle of a transparent square, as the model was taught to see things (straight RGBA, 0..1)."""
    h, w = cut.shape[:2]
    scale = fill * side / max(h, w)
    size = max(1, round(w * scale)), max(1, round(h * scale))
    solid = cut.copy()
    solid[..., :3] *= cut[..., 3:]
    solid = cv2.resize(solid, size, interpolation=cv2.INTER_AREA if scale < 1 else cv2.INTER_CUBIC).clip(0, 1)
    solid[..., :3] = (solid[..., :3] / np.maximum(solid[..., 3:], 1 / 255)).clip(0, 1)
    out = np.zeros((side, side, 4), np.float32)
    x, y = (side - size[0]) // 2, (side - size[1]) // 2
    out[y : y + size[1], x : x + size[0]] = solid
    return out


def upright(glb: bytes) -> bytes:
    """FLiTo's world has z up and faces x; glTF has y up and faces z, as Pixal3D's models do. One turning node above all."""
    size = int.from_bytes(glb[12:16], "little")
    tree = json.loads(glb[20 : 20 + size])
    scene = tree["scenes"][tree.get("scene", 0)]
    tree["nodes"].append({"rotation": [-0.5, -0.5, -0.5, 0.5], "children": scene["nodes"]})  # x, y, z <- y, z, x
    scene["nodes"] = [len(tree["nodes"]) - 1]
    head = json.dumps(tree, separators=(",", ":")).encode()
    head += b" " * (-len(head) % 4)
    rest = glb[20 + size :]
    return struct.pack("<III", 0x46546C67, 2, 20 + len(head) + len(rest)) + struct.pack("<II", len(head), 0x4E4F534A) + head + rest


class Workshop:
    """The model, loaded once on the GPU; one thing at a time."""

    def __init__(self) -> None:
        from lito.eval_scripts import st_model_utils
        from lito.models import sdf_mesh

        self.device = torch.device("cuda")
        self.sdf_mesh = sdf_mesh
        checkpoint = str(CHECKPOINTS / VARIANTS[VARIANT])
        mdict = st_model_utils.load_model(
            checkpoint_url=checkpoint,
            download_dir_root=str(REPO / "artifacts/checkpoints"),
            dtype=torch.float,
            device=self.device,
            skip_fd_losses=True,
        )
        self.model = mdict["model"].to(self.device).eval()
        self.model.freeze()
        self.tokens = self.model.pretrained_tokenizer
        self.checkpoint = checkpoint
        self.mesh_decoder = sdf_mesh.load_mesh_decoder(checkpoint_filename=checkpoint, mesh_decoder_config=self.tokens.mesh_decoder_config, device=self.device)["module"]
        self.decoder_id = f"{sdf_mesh.mesh_decoder_digest(checkpoint_filename=checkpoint)['digest'][:8]}@cuda"
        self.voxel = sdf_mesh.load_voxel_decoder(
            checkpoint_url=str(CHECKPOINTS / VOXEL),
            template=self.tokens.voxel_decoder,
            download_dir_root=str(REPO / "artifacts/checkpoints"),
        )["module"].to(self.device)
        self.decoder = sdf_mesh.SdfMeshDecoder(
            mesh_decoders={self.decoder_id: self.mesh_decoder},
            finetuned_voxel_decoder=self.voxel,
            attn_backend="xformers",
            autocast_dtype=torch.bfloat16,
        )
        self.lock = threading.Lock()

    def sample(self, cond: torch.Tensor) -> dict:
        # The recorded sampler recipes of the two released checkpoints (configs/flito/*.yaml, valid_samplers "q").
        with torch.no_grad(), torch.autocast(device_type="cuda", dtype=torch.bfloat16):
            if VARIANT == "1step":
                return self.model.inference_sample_latent_imf(cond_rgba=cond, ode_num_steps=1, use_ema=True)
            return self.model.inference_sample_latent(cond_rgba=cond, ode_sampling_method="euler", ode_num_steps=4, cfg_scale=1.0, use_ema=True)

    def make(self, cutout: np.ndarray) -> bytes:
        torch.manual_seed(0)
        cond = torch.from_numpy(framed(cutout, SIDE)).to(self.device)[None, None]
        out = self.sample(cond)
        latent, coord = out["unnormalized_latent"], out["latent_coord"]

        def gaussians():
            with torch.no_grad(), torch.autocast(device_type="cuda", dtype=torch.bfloat16):
                return self.tokens.inference_estimate_gaussians(
                    fpoint_latent=latent,
                    latent_coord=coord,
                    init_coord_src="voxel_decoder",
                    steps_for_sample_xyz=50,
                    attn_backend="xformers",
                )[0]

        res = self.decoder.decode(
            st_model=self.tokens,
            fpoint_latent=latent,
            decoder_id=self.decoder_id,
            cells="finetuned",
            colour="gaussians",
            gaussians_fn=gaussians,
            cache_key=None,
        )
        return res["glb"]

    def warm(self) -> None:
        """The first call compiles kernels; a disc stands in for a picture."""
        y, x = np.mgrid[-1:1:256j, -1:1:256j]
        disc = np.dstack([np.full_like(x, 0.7), np.full_like(x, 0.5), np.full_like(x, 0.3), (x * x + y * y < 0.6)])
        try:
            self.make(disc.astype(np.float32))
        except ValueError:
            log.warning("the warm-up disc did not take shape")


class Handler(BaseHTTPRequestHandler):
    shop: Workshop
    ready = False

    def answer(self, status: int, body: bytes = b"", kind: str = "text/plain") -> None:
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self) -> None:
        self.answer(200 if self.path == "/health" and Handler.ready else 404)

    def do_POST(self) -> None:
        if self.path != "/solid":
            return self.answer(404)
        body = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        try:
            cutout = np.asarray(Image.open(io.BytesIO(body)).convert("RGBA"), np.float32) / 255
        except OSError:
            return self.answer(400, b"not a picture")
        with Handler.shop.lock:
            try:
                data = Handler.shop.make(cutout)
            except ValueError as exc:
                return self.answer(422, str(exc).encode())
            except Exception:
                log.exception("no quick model from this picture")
                return self.answer(500, b"no model")
        self.answer(200, upright(data), "model/gltf-binary")

    def log_message(self, *_: object) -> None:
        pass


def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(levelname)s %(message)s", stream=sys.stdout)

    t0 = time.monotonic()
    Handler.shop = Workshop()
    Handler.shop.warm()
    Handler.ready = True
    log.info("ready after %.0fs on 127.0.0.1:%d, variant %s, %.1f GB on the GPU", time.monotonic() - t0, PORT, VARIANT, torch.cuda.memory_allocated() / 1e9)
    ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()


if __name__ == "__main__":
    main()
