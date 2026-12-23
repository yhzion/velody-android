"""How near everything in a painted picture is: a grey map beside it, for the camera of a scene that moves through it.

A process of its own on the processor, never on the GPU of the painter, the ear and the voice. One JSON pair per line on stdin,
[picture, map]; answered on stdout by an empty line, or by what went wrong. It leaves when nobody has asked for a while.

It runs in the environment of the image model, which has all it needs, with the weights of Depth-Anything-V2-Small from the cache."""
from __future__ import annotations

import json
import os
import select
import sys
from pathlib import Path

IDLE_S = 300
MODEL = "depth-anything/Depth-Anything-V2-Small-hf"
SIDE = 392  # pixels that the model sees; 0.3 to 0.5 s with these threads
THREADS = 8


def main() -> None:
    import numpy as np
    import torch
    from PIL import Image, ImageFilter
    from transformers import AutoImageProcessor, AutoModelForDepthEstimation

    os.nice(5)
    torch.set_num_threads(THREADS)
    reader, model = AutoImageProcessor.from_pretrained(MODEL), AutoModelForDepthEstimation.from_pretrained(MODEL).eval()

    @torch.inference_mode()
    def measure(picture: str, target: str) -> None:
        im = Image.open(picture).convert("RGB")
        near = model(**reader(im, return_tensors="pt", size={"height": SIDE, "width": SIDE})).predicted_depth[0].numpy()
        near = (near - near.min()) / max(float(np.ptp(near)), 1e-6) * 255  # 255 is nearest
        grey = Image.fromarray(near.astype(np.uint8)).resize((im.width // 2, im.height // 2), Image.Resampling.BICUBIC)
        grey = grey.filter(ImageFilter.MaxFilter(5)).filter(ImageFilter.GaussianBlur(2))  # so that the edge of a near thing does not tear
        part = Path(target).with_suffix(".part")
        grey.save(part, "WEBP", lossless=True)
        part.rename(target)

    while select.select([sys.stdin], [], [], IDLE_S)[0] and (line := sys.stdin.readline()):
        try:
            measure(*json.loads(line))
            print(flush=True)
        except Exception as why:  # noqa: BLE001  this picture stays flat, the next one may not
            print(" ".join(repr(why).split())[:300], flush=True)


if __name__ == "__main__":
    main()
