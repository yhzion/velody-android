"""Makes the one file the server starts from: only the parts of FLiTo that turn a photo into a thing, in the precision
they run in. Run once: `python pack.py` (needs the network and about 5 GB while it works)."""
from __future__ import annotations

import sys
from pathlib import Path

sys.modules.setdefault("av", None)
import torch
from huggingface_hub import hf_hub_download

from lito.eval_scripts.st_model_utils import load_model
from lito.models import sdf_mesh

PACK = Path.home() / "llms/flito/flito-4step.pt"


def lean(module: torch.nn.Module) -> torch.nn.Module:
    """The linear layers run in bfloat16 under autocast anyway; the norms and embeddings keep their full precision."""
    for m in module.modules():
        if isinstance(m, torch.nn.Linear):
            m.to(torch.bfloat16)
    return module


def main() -> None:
    torch.compiler.set_stance("force_eager")
    maker = load_model(checkpoint_url=hf_hub_download("apple/FLiTo", "flito_4step_dmdinit.ckpt"), dtype=torch.float)["model"]
    tokens = maker.pretrained_tokenizer
    cells = sdf_mesh.load_voxel_decoder(hf_hub_download("apple/FLiTo", "lito_new_ft_voxel.ckpt"), template=tokens.voxel_decoder)["module"]
    maker.velocity_estimator = lean(maker.velocity_estimator_ema.module)
    lean(maker.patch_encoder)
    for owner, unused in [(maker, "velocity_estimator_ema"), (tokens, "fpoint_encoder"), (tokens, "velocity_decoder"),
                          (tokens, "flow_t_encoder"), (tokens, "lpips_model")]:
        delattr(owner, unused)
    sdf_mesh.drop_dense_grid(tokens.mesh_decoder)
    PACK.parent.mkdir(parents=True, exist_ok=True)
    torch.save({"maker": maker, "cells": cells}, PACK)
    print(PACK, f"{PACK.stat().st_size / 1e9:.1f} GB")


if __name__ == "__main__":
    main()
