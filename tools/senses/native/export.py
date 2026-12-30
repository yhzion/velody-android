"""Build-time only: trace the two pinned CPU models into a fresh private directory."""

import argparse
import runpy
from pathlib import Path

import torch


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
    def __init__(self, senses):
        super().__init__()
        self.text = senses.meaning.language_model

    def forward(self, ids, attention):
        hidden = self.text(input_ids=ids, attention_mask=attention).last_hidden_state.float()
        mask = attention[..., None]
        return torch.nn.functional.normalize((hidden * mask).sum(1) / mask.sum(1), dim=-1)


def save(model, path, examples):
    traced = torch.jit.trace(model.eval(), examples[0], check_trace=False)
    traced.save(str(path))
    loaded = torch.jit.load(str(path), map_location="cpu").eval()
    with torch.inference_mode():
        for inputs in examples:
            actual = loaded(*inputs)
            if not torch.isfinite(actual).all() or not torch.equal(actual, model(*inputs)):
                raise ValueError(f"{path.name} differs from eager inference")


@torch.no_grad()
def export(folder):
    reference = runpy.run_path(str(Path(__file__).resolve().parents[1] / "server.py"))
    senses = reference["Senses"]("cpu")
    save(Sound(senses), folder / "ear.pt", [(torch.zeros(48000),), (torch.linspace(-0.25, 0.25, 24960),)])
    batches = []
    for texts in [["task: search result | query: hello", "title: none | text: 여름철 산책"], ["title: none | text: " + "눈 " * 800]]:
        batch = senses.reads(texts, padding=True, truncation=True, max_length=768, return_tensors="pt")
        batches.append((batch.input_ids, batch.attention_mask))
    save(Meaning(senses), folder / "meaning.pt", batches)
    tokenizer = senses.reads.backend_tokenizer
    tokenizer.no_truncation()
    tokenizer.no_padding()
    tokenizer.save(str(folder / "tokenizer.json"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    export(parser.parse_args().folder)
