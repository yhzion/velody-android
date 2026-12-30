"""Build-time only: trace the two pinned models of server.py for one device into a fresh private directory."""

import argparse
import json
import sys
from pathlib import Path

import torch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import server  # noqa: E402  the pinned models


class Things(torch.nn.Module):
    """What the detector finds, the surest first: how sure, which of its labels, and the box in shares of the picture. The rest of
    `post_process_object_detection` needs the picture's size."""

    def __init__(self, eyes):
        super().__init__()
        self.model = eyes.finds

    def forward(self, pixels):
        found = self.model(pixel_values=pixels)
        return found.logits, found.pred_boxes


class Depth(torch.nn.Module):
    def __init__(self, eyes):
        super().__init__()
        self.model = eyes.measures

    def forward(self, pixels):
        return self.model(pixel_values=pixels).predicted_depth


def head(self, hidden_states, patch_height, patch_width):
    """`DepthAnythingDepthEstimationHead.forward`, but for `int()`: with it the graph keeps the size of the one picture it was traced with."""
    depth = self.conv1(hidden_states[self.head_in_index])
    depth = torch.nn.functional.interpolate(depth, (patch_height * self.patch_size, patch_width * self.patch_size), mode="bilinear", align_corners=True)
    depth = self.conv3(self.activation1(self.conv2(depth)))
    return (self.activation2(depth) * self.max_depth).squeeze(dim=1)


def save(model, path, examples):
    model.eval()
    traced = torch.jit.trace(model, (examples[0],), check_trace=False)
    traced.save(str(path))
    if examples[0].is_cuda:
        torch._C._set_graph_executor_optimize(False)  # as shim/road.cpp
    loaded = torch.jit.load(str(path)).eval()
    for pixels in examples:
        told, expected = loaded(pixels), model(pixels)
        for a, b in zip(told if isinstance(told, tuple) else [told], expected if isinstance(expected, tuple) else [expected], strict=True):
            if not torch.isfinite(a).all() or not torch.equal(a, b):
                raise ValueError(f"{path.name} differs from eager inference at {tuple(pixels.shape)}")


@torch.inference_mode()
def export(folder, device):
    eyes = server.Eyes(device)
    chance = torch.Generator().manual_seed(8132)

    def pixels(high, wide):
        return torch.randn((1, 3, high, wide), generator=chance).to(device)

    save(Things(eyes), folder / "things.pt", [pixels(640, 640).sigmoid(), pixels(640, 640).sigmoid()])
    eyes.measures.head.forward = head.__get__(eyes.measures.head)
    save(Depth(eyes), folder / "depth.pt", [pixels(518, 924), pixels(518, 518), pixels(686, 518), pixels(924, 518), pixels(518, 1120)])
    labels = eyes.finds.config.id2label
    (folder / "labels.json").write_text(json.dumps([labels[i] for i in range(len(labels))]))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("device", nargs="?", default="cpu")
    args = parser.parse_args()
    export(args.folder, args.device)
