"""Export the pinned CPU model with an image-dependent output size and check it against the unmodified model."""

import sys
from pathlib import Path

import torch
from transformers import AutoModelForDepthEstimation

REVISION = "5426e4f0f36572d16453bbda7a8389317b1bef99"


class Depth(torch.nn.Module):
    def __init__(self, model):
        super().__init__()
        self.model = model

    def forward(self, pixels):
        return self.model(pixel_values=pixels).predicted_depth


@torch.inference_mode()
def export(folder: Path) -> None:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "eyes"))
    from export_depth import MODEL, head

    torch.set_num_threads(8)
    reference = AutoModelForDepthEstimation.from_pretrained(MODEL, revision=REVISION, local_files_only=True).eval()
    generator = torch.Generator().manual_seed(10067)
    sample = torch.randn((1, 3, 392, 490), generator=generator)
    # The original head casts the output dimensions to int, which freezes the aspect ratio when traced.
    original = reference.head.forward
    reference.head.forward = head.__get__(reference.head)
    try:
        graph = torch.jit.trace(Depth(reference).eval(), sample, check_trace=False)
    finally:
        reference.head.forward = original
    destination = folder / "depth.pt"
    graph.save(str(destination))
    loaded = torch.jit.load(str(destination), map_location="cpu").eval()
    for height, width in [(392, 392), (392, 518), (518, 392), (196, 392)]:
        data = torch.randn((1, 3, height, width), generator=generator)
        expected = reference(pixel_values=data).predicted_depth
        actual = loaded(data)
        if not torch.isfinite(actual).all() or not torch.equal(actual, expected):
            raise ValueError(f"depth graph differs from eager inference at {width}x{height}")


if __name__ == "__main__":
    export(Path(sys.argv[1]))
