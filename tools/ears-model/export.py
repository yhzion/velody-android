"""Offline CPU export. Run with the ear interpreter and two local torchaudio checkpoints.

    export.py NATIVE_DIR hdemucs_high_trained.pt model.pt

Only the exported files and the libtorch libraries are needed for inference.
"""

import argparse
import tempfile
from pathlib import Path

import torch
from torchaudio.functional import resample
from torchaudio.pipelines import HDEMUCS_HIGH_MUSDB_PLUS, MMS_FA
from torchaudio.pipelines._wav2vec2 import utils


class Letters(torch.nn.Module):
    def __init__(self, phones: torch.nn.Module):
        super().__init__()
        self.phones = phones

    def forward(self, q: torch.Tensor) -> torch.Tensor:
        return self.phones(q)[0]


class Resample(torch.nn.Module):
    def forward(self, sound: torch.Tensor) -> torch.Tensor:
        return resample(sound, 44100, 16000)


def phones(checkpoint: Path) -> torch.nn.Module:
    # MMS_FA.get_model(with_star=False) without the URL loader. The original checkpoint has three extra labels.
    state = torch.load(checkpoint, map_location="cpu", weights_only=True)
    utils._remove_aux_axes(state, MMS_FA._remove_aux_axis)
    model = utils._get_model(MMS_FA._model_type, MMS_FA._params)
    model.load_state_dict(state)
    return utils._extend_model(model, normalize_waveform=MMS_FA._normalize_waveform, apply_log_softmax=True, append_star=False).eval()


@torch.no_grad()
def export(native: Path, unmix: torch.nn.Module, mms: torch.nn.Module) -> None:
    out = native / "align"
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out) as folder:
        tmp = Path(folder)
        # The torchaudio 2.11 decoder's optional skip tensor prevents scripting. Only the batch varies at runtime.
        sample = torch.zeros(1, 2, 12 * 44100)
        torch.jit.trace(unmix, sample, check_trace=False).save(str(tmp / "demucs.pt"))
        torch.jit.script(Letters(mms).eval()).save(str(tmp / "mms.pt"))
        torch.jit.script(Resample().eval()).save(str(tmp / "resample.pt"))
        for path in tmp.iterdir():
            path.replace(out / path.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("native", type=Path)
    parser.add_argument("demucs", type=Path)
    parser.add_argument("mms", type=Path)
    args = parser.parse_args()
    demucs = HDEMUCS_HIGH_MUSDB_PLUS._model_factory_func()
    demucs.load_state_dict(torch.load(args.demucs, map_location="cpu", weights_only=True))
    export(args.native, demucs.eval(), phones(args.mms))
