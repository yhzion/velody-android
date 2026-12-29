"""The ear's two models and torchaudio's resampling as TorchScript, which libvelody_align runs without Python. Run by
tools/ears/align.part.sh with the ear's own interpreter; the weights are the ones torchaudio fetches (TORCH_HOME).

    align_export.py OUT_FOLDER"""

import os
import sys
from pathlib import Path

import torch
from torchaudio.functional import resample
from torchaudio.pipelines import HDEMUCS_HIGH_MUSDB_PLUS, MMS_FA


class Letters(torch.nn.Module):
    """`phones(q)[0]` of align.py."""

    def __init__(self, phones: torch.nn.Module):
        super().__init__()
        self.phones = phones

    def forward(self, q: torch.Tensor) -> torch.Tensor:
        return self.phones(q)[0]


class Resample(torch.nn.Module):
    """`resample(sound, 44100, 16000)` of align.py, the kernel made on the card as there."""

    def forward(self, sound: torch.Tensor) -> torch.Tensor:
        return resample(sound, 44100, 16000)


def main(out: Path) -> None:
    out.mkdir(parents=True, exist_ok=True)
    models = {
        "demucs": lambda: HDEMUCS_HIGH_MUSDB_PLUS.get_model().eval(),
        "mms": lambda: Letters(MMS_FA.get_model(with_star=False)).eval(),
        "resample": lambda: Resample().eval(),
    }
    for name, make in models.items():
        with torch.no_grad():
            scripted = torch.jit.script(make())
        made = out / f".{name}.pt"
        scripted.save(str(made))
        os.replace(made, out / f"{name}.pt")  # a helper that runs keeps the file it opened


if __name__ == "__main__":
    main(Path(sys.argv[1]))
