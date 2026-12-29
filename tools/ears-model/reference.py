"""Synthetic CPU reference for probe.sh. The seeded MMS_FA case checks wiring, not trained model parity."""

import ast
import sys
from pathlib import Path

import torch
from torchaudio.functional import resample
from torchaudio.pipelines import HDEMUCS_HIGH_MUSDB_PLUS, MMS_FA
from torchaudio.pipelines._wav2vec2 import utils

from export import export, phones


def reference():
    # Only compile the model methods. No decoder, other models, service imports or device setup.
    source = Path(__file__).resolve().parents[2] / "backend/stage/align.py"
    tree = ast.parse(source.read_text(encoding="utf-8"))
    ear = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "Ear")
    pieces = next(node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == "pieces")
    methods = [node for node in ear.body if isinstance(node, ast.FunctionDef) and node.name in {"isolate", "letters", "sounds"}]
    ear.body = list(methods)
    for method in methods:
        if method.name == "letters":
            # CPU float32 instead of CUDA half precision.
            for index, node in enumerate(method.body):
                if isinstance(node, ast.With):
                    assert ast.unparse(node.items[0].context_expr) == "torch.autocast('cuda', torch.float16)"
                    method.body[index : index + 1] = node.body
                    break
    tree.body = [pieces, ear]
    namespace = {"torch": torch, "RATE": 44100, "resample": resample}
    exec(compile(tree, str(source), "exec"), namespace)
    return namespace["Ear"]()


@torch.no_grad()
def main(native: Path, trace: Path, checkpoint: Path | None = None) -> None:
    ear = reference()
    # The saved graph bakes in CUDA device constants. Recover its weights, never run the graph.
    ear.unmix = HDEMUCS_HIGH_MUSDB_PLUS._model_factory_func().eval()
    ear.unmix.load_state_dict(torch.jit.load(str(trace), map_location="cpu").state_dict())
    if checkpoint is None:
        print("MMS_FA untrained full architecture, seed 578: wiring check only")
        torch.manual_seed(578)
        model = utils._get_model(MMS_FA._model_type, MMS_FA._params)
        ear.phones = utils._extend_model(model, normalize_waveform=MMS_FA._normalize_waveform, apply_log_softmax=True, append_star=False).eval()
    else:
        print("MMS_FA local checkpoint")
        ear.phones = phones(checkpoint)
    torch.manual_seed(1234)
    mix = torch.randn(55261, 2).T * 0.08
    voice = ear.isolate(mix)
    scores, step = ear.sounds(voice, mix.mean(0))
    assert voice.std() > 0 and scores[:, :-1].std() > 0
    print(f"Python eager voice={voice.shape}, log={scores.shape}, step={step!r}")
    for name, values in (("stereo", mix.T), ("mono", mix.mean(0)), ("voice", voice), ("log", scores), ("prob", scores.exp())):
        values.numpy().tofile(native / name)
    (native / "step").write_text(repr(step), encoding="ascii")
    export(native, ear.unmix, ear.phones)


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
