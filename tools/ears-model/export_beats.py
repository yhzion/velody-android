"""Export the pinned Beat This! front end and frame model, then compare both with eager inference. With --cuda for the card, in half precision."""

import argparse
import hashlib
import io
import tempfile
from pathlib import Path

import torch
from rotary_embedding_torch import RotaryEmbedding

from beat_this.inference import load_model
from beat_this.model.beat_tracker import BeatThis
from beat_this.preprocessing import LogMelSpect

EXPECTED_SHA256 = "8c328b45f59d8dd3dff219253ff6a8d6482be57d0133a29140e2febbf8eb8331"
MEL_BINS = 128
WAVEFORM_LENGTHS = (513, 4410, 661_500)  # Reflect padding requires more than half the FFT window.
BEAT_LENGTHS = (1500, 14, 67, 1499)
SEED = 1234


class BeatOutputs(torch.nn.Module):
    """Wrap the model's ``{"beat", "downbeat"}`` dict as a tuple."""

    def __init__(self, model: BeatThis) -> None:
        super().__init__()
        self.model = model

    def forward(self, x: torch.Tensor) -> tuple[torch.Tensor, torch.Tensor]:
        outputs = self.model(x)
        return outputs["beat"], outputs["downbeat"]


def verified_model(checkpoint: Path, device: str) -> BeatThis:
    data = checkpoint.read_bytes()
    if hashlib.sha256(data).hexdigest() != EXPECTED_SHA256:
        raise ValueError("wrong Beat This! checkpoint")
    # load_model passes this stream to torch.load(weights_only=True), so it cannot fall back to a URL.
    return load_model(io.BytesIO(data), device=device)


def _require_equal(actual: torch.Tensor, expected: torch.Tensor, label: str) -> None:
    if actual.shape != expected.shape or actual.dtype != expected.dtype or not torch.equal(actual, expected):
        raise RuntimeError(f"export mismatch: {label}")


@torch.inference_mode()
def verify(mel_path: Path, beats_path: Path, mel: LogMelSpect, reference: BeatThis, device: str) -> None:
    if device == "cuda":
        torch._C._set_graph_executor_optimize(False)  # as shim/beats.cpp
    loaded_mel = torch.jit.load(str(mel_path)).eval()
    loaded_beats = torch.jit.load(str(beats_path)).eval()
    generator = torch.Generator().manual_seed(SEED)
    for length in WAVEFORM_LENGTHS:
        waveform = (torch.randn(length, generator=generator, dtype=torch.float32) * 0.1).to(device)
        _require_equal(loaded_mel(waveform), mel(waveform), f"mel length={length}")
    for frames in BEAT_LENGTHS:
        x = torch.randn(1, frames, MEL_BINS, generator=generator, dtype=torch.float32).to(device)
        beat, downbeat = loaded_beats(x)
        with torch.autocast(device, enabled=device == "cuda"):
            expected = reference(x)
        _require_equal(beat, expected["beat"], f"beat frames={frames}")
        _require_equal(downbeat, expected["downbeat"], f"downbeat frames={frames}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cuda", action="store_true")
    parser.add_argument("checkpoint", type=Path)
    parser.add_argument("output_dir", type=Path)
    args = parser.parse_args()

    device = "cuda" if args.cuda else "cpu"
    reference = verified_model(args.checkpoint, device)
    args.output_dir.mkdir(parents=True, exist_ok=True)

    export_model = verified_model(args.checkpoint, device)
    # Caching would hard-code a branch on the length already seen when tracing the shared rotary embedding.
    for module in export_model.modules():
        if isinstance(module, RotaryEmbedding):
            module.cache_if_possible = False

    mel = LogMelSpect(device=device).eval()
    with tempfile.TemporaryDirectory(dir=args.output_dir) as folder:
        tmp = Path(folder)
        # TorchScript requires a float for the power parameter. Compare against the unchanged eager constructor.
        torch.jit.script(LogMelSpect(power=1.0, device=device).eval()).save(str(tmp / "mel.pt"))
        with torch.inference_mode(), torch.autocast(device, enabled=args.cuda, cache_enabled=False):
            trace = torch.jit.trace(BeatOutputs(export_model).eval(), torch.zeros(1, 65, MEL_BINS, device=device), check_trace=False)
            trace.save(str(tmp / "beats.pt"))
        verify(tmp / "mel.pt", tmp / "beats.pt", mel, reference, device)
        for name in ("mel.pt", "beats.pt"):
            (tmp / name).replace(args.output_dir / name)


if __name__ == "__main__":
    main()
