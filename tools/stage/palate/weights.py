# /// script
# requires-python = "==3.12.*"
# dependencies = ["torch==2.14.1", "transformers==4.57.6", "onnx", "onnxruntime==1.32.0", "numpy"]
# [[tool.uv.index]]
# name = "cpu"
# url = "https://download.pytorch.org/whl/cpu"
# explicit = true
# [tool.uv.sources]
# torch = { index = "cpu" }
# ///
"""Fetches the networks of backend/stage/palate.py and shrinks the large one: 88 MB instead of 331, in whole numbers, for any length up to 30 s.
Does nothing when they are there. All are by the Music Technology Group, Universitat Pompeu Fabra, CC BY-NC-SA 4.0."""
from __future__ import annotations

import json
import os
import urllib.request
from pathlib import Path

HOME = Path(os.environ.get("VELODY_PALATE", Path.home() / ".local/share/velody/palate/weights"))
MAEST, REVISION = "mtg-upf/discogs-maest-30s-pw-129e-519l", "6c35f32a350f74351870937d5ae0bae1d898d1df"
SITE = "https://essentia.upf.edu/models/"
SMALL = {"effnet": "feature-extractors/discogs-effnet/discogs-effnet-bsdynamic-1", "musicnn": "feature-extractors/musicnn/msd-musicnn-1",
         "deam": "classification-heads/deam/deam-msd-musicnn-2", "emomusic": "classification-heads/emomusic/emomusic-msd-musicnn-2",
         **{ours: f"classification-heads/{name}/{name}-discogs-effnet-1" for ours, name in
            {"dance": "danceability", "female": "gender", "voice": "voice_instrumental", "acoustic": "mood_acoustic", "electronic": "mood_electronic",
             "words": "mtg_jamendo_moodtheme"}.items()}}


def fetch(path: str) -> bytes:
    with urllib.request.urlopen(SITE + path, timeout=120) as r:
        return r.read()


def shrink(target: Path) -> list[str]:
    """MAEST with only as many places in time as there is sound, telling also what it has understood before it says it in styles; returns their names."""
    import torch
    from onnxruntime.quantization import QuantType, quantize_dynamic
    from transformers import ASTForAudioClassification

    whole = ASTForAudioClassification.from_pretrained(MAEST, revision=REVISION).eval()
    body = whole.audio_spectrogram_transformer
    entry = body.embeddings

    class Short(torch.nn.Module):
        def __init__(self):
            super().__init__()
            self.whole = whole
            places = entry.position_embeddings.detach()
            self.first = torch.nn.Parameter(torch.cat([entry.cls_token, entry.distillation_token], 1).detach() + places[:, :2])
            self.place = torch.nn.Parameter(places[:, 2:].reshape(1, 9, 187, 768).permute(0, 3, 1, 2).contiguous())

        def forward(self, mel):
            x = (mel - 2.06755686098554) / (2 * 1.268292820667291)  # from its preprocessor_config.json
            x = entry.patch_embeddings.projection(x[:, None].transpose(2, 3))
            x = (x + self.place[:, :, :, : x.shape[3]]).flatten(2).transpose(1, 2)
            x = torch.cat([self.first.expand(x.shape[0], -1, -1), x], 1)
            for layer in body.encoder.layer:
                x = layer(x)
                x = x[0] if isinstance(x, tuple) else x
            x = body.layernorm(x)
            sense = (x[:, 0] + x[:, 1]) / 2
            return whole.classifier(sense), sense

    large = target.with_suffix(".large")
    torch.onnx.export(Short().eval(), (torch.zeros(1, 1250, 96),), str(large), input_names=["mel"], output_names=["styles", "sense"],
                      dynamic_axes={"mel": {0: "n", 1: "t"}, "styles": {0: "n"}, "sense": {0: "n"}}, opset_version=17, dynamo=False)
    half = target.with_suffix(".part")
    quantize_dynamic(str(large), str(half), weight_type=QuantType.QInt8, op_types_to_quantize=["MatMul"], per_channel=True)
    large.unlink()
    half.rename(target)
    return [whole.config.id2label[i] for i in range(whole.config.num_labels)]


def main() -> None:
    HOME.mkdir(parents=True, exist_ok=True)
    if (HOME / "labels.json").is_file():
        return
    for name, path in SMALL.items():
        (HOME / f"{name}.onnx").write_bytes(fetch(f"{path}.onnx"))
    words = json.loads(fetch(SMALL["words"] + ".json"))["classes"]
    labels = {"styles": shrink(HOME / "maest.onnx"), "words": words}
    (HOME / "labels.json").write_text(json.dumps(labels, ensure_ascii=False))  # last: from now on it is complete


if __name__ == "__main__":
    main()
