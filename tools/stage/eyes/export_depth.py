"""Writes Depth-Anything-V2-Small, as depth.py loads it, as an ONNX graph for `velody-eyes depth`.

  ~/llms/comfyui/.venv/bin/python tools/stage/eyes/export_depth.py [TARGET]

The weights are read from the Hugging Face cache; nothing is asked of the network and no graphics card is used."""
from __future__ import annotations

import os
import sys
from pathlib import Path

os.environ["CUDA_VISIBLE_DEVICES"] = ""
os.environ["HF_HUB_OFFLINE"] = "1"

import torch
from depth_head import head
from transformers import AutoModelForDepthEstimation

MODEL = "depth-anything/Depth-Anything-V2-Small-hf"
TARGET = Path.home() / ".local/share/velody/depth/depth-anything-v2-small.onnx"


class Near(torch.nn.Module):
    """The picture in, how near every pixel is out: what depth.py takes of the answer."""

    def __init__(self):
        super().__init__()
        self.model = AutoModelForDepthEstimation.from_pretrained(MODEL).eval()
        self.model.head.forward = head.__get__(self.model.head)

    def forward(self, pixel_values: torch.Tensor) -> torch.Tensor:
        return self.model(pixel_values=pixel_values).predicted_depth


def main() -> None:
    target = Path(sys.argv[1]) if len(sys.argv) > 1 else TARGET
    target.parent.mkdir(parents=True, exist_ok=True)
    part = target.with_name(target.name + ".part")
    torch.onnx.export(Near().eval(), (torch.zeros(1, 3, 392, 560),), part, input_names=["pixel_values"], output_names=["predicted_depth"],
                      dynamic_axes={"pixel_values": {2: "height", 3: "width"}, "predicted_depth": {1: "height", 2: "width"}},
                      opset_version=18, dynamo=False)
    part.rename(target)
    print(target, target.stat().st_size)


if __name__ == "__main__":
    main()
