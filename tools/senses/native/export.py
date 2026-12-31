"""Build-time only: trace the two pinned models for one device into a fresh private directory."""

import argparse
import runpy
from pathlib import Path

import torch
from transformers import masking_utils


class Sound(torch.nn.Module):
    def __init__(self, senses):
        super().__init__()
        self.encoder = senses.ear.audio_encoder
        self.head = senses.ear.audio_head
        self.register_buffer("words", senses.words.clone())
        self.register_buffer("scale", senses.ear.text_audio_logit_scale.float().detach())
        self.register_buffer("bias", senses.ear.text_audio_logit_bias.float().detach())

    def forward(self, audio):
        samples = audio.to(torch.bfloat16).reshape(1, 1, -1)
        mask = torch.ones_like(samples[:, 0, :], dtype=torch.int32)
        heard = self.encoder(samples, padding_mask=mask, return_dict=True)
        frames = self.head(heard.last_hidden_state)[0].float()
        return frames @ self.words.T * self.scale + self.bias


class Meaning(torch.nn.Module):
    """One set of weights and three ways through them. The original leaves a mask away that hides nothing, and the card then reckons with
    other kernels: `plain` has none, `long` has one for the layers that look no farther than `window`, `padded` has one for all."""

    def __init__(self, senses, window):
        super().__init__()
        self.text = senses.meaning.language_model
        self.register_buffer("window", torch.tensor(window))  # a trace forgets plain numbers

    def way(self, ids, attention):
        return "padded" if not attention.all() else "plain" if ids.shape[1] < self.window else "long"

    def plain(self, ids, attention):
        return self.forward(ids, attention)

    def long(self, ids, attention):
        return self.forward(ids, attention)

    def padded(self, ids, attention):
        return self.forward(ids, attention)

    def forward(self, ids, attention):
        hidden = self.text(input_ids=ids, attention_mask=attention).last_hidden_state.float()
        mask = attention[..., None]
        return torch.nn.functional.normalize((hidden * mask).sum(1) / mask.sum(1), dim=-1)


def save(model, path, examples, way=lambda *inputs: "forward"):
    model.eval()
    # A trace takes the way of its example, as the original would; transformers else keeps every mask while it is traced.
    asked, masking_utils.is_tracing = masking_utils.is_tracing, lambda *_: False
    try:
        firsts = {way(*inputs): inputs for inputs in reversed(examples)}
        traced = torch.jit.trace_module(model, firsts, check_trace=False)
    finally:
        masking_utils.is_tracing = asked
    traced.save(str(path))
    if examples[0][0].is_cuda:
        torch._C._set_graph_executor_optimize(False)  # as shim/senses.cpp
    loaded = torch.jit.load(str(path)).eval()
    with torch.inference_mode():
        for inputs in examples:
            actual = getattr(loaded, way(*inputs))(*inputs)
            if not torch.isfinite(actual).all() or not torch.equal(actual, model(*inputs)):
                raise ValueError(f"{path.name} differs from eager inference")


def window(senses, batch):
    """How far the layers look that do not see everything."""
    seen, original = set(), masking_utils._ignore_bidirectional_mask_sdpa

    def ask(mask, length, local=None):
        seen.add(local)
        return original(mask, length, local)

    masking_utils._ignore_bidirectional_mask_sdpa = ask
    try:
        senses.meaning.language_model(input_ids=batch[0], attention_mask=batch[1])
    finally:
        masking_utils._ignore_bidirectional_mask_sdpa = original
    (local,) = seen - {None}
    return local


@torch.no_grad()
def export(folder, device):
    reference = runpy.run_path(str(Path(__file__).resolve().parents[1] / "server.py"))
    senses = reference["Senses"](device)
    save(Sound(senses), folder / "ear.pt", [(torch.zeros(48000, device=device),), (torch.linspace(-0.25, 0.25, 24960, device=device),)])
    batches = []
    hello, walk, snow = "task: search result | query: hello", "title: none | text: 여름철 산책", "title: none | text: " + "눈 " * 800
    for texts in [[hello], [snow], [hello, walk], [hello] * 3, [snow, snow], [snow, walk]]:
        batch = senses.reads(texts, padding=True, truncation=True, max_length=768, return_tensors="pt").to(device)
        batches.append((batch.input_ids, batch.attention_mask))
    meaning = Meaning(senses, window(senses, batches[0]))
    save(meaning, folder / "meaning.pt", batches, meaning.way)
    tokenizer = senses.reads.backend_tokenizer
    tokenizer.no_truncation()
    tokenizer.no_padding()
    tokenizer.save(str(folder / "tokenizer.json"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("device", nargs="?", default="cpu")
    args = parser.parse_args()
    export(args.folder, args.device)
