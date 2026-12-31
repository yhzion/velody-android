"""Build-time only: trace the models of server.py for the card into a fresh private directory."""

import argparse
import sys
from pathlib import Path

import torch
from transformers import masking_utils
from transformers.models.sam3.modeling_sam3 import Sam3VisionEncoderOutput

sys.path[:0] = [str(Path(__file__).resolve().parents[1]), str(Path(__file__).resolve().parents[2] / "eyes")]
from depth_head import head  # noqa: E402

import server  # noqa: E402  the models


class Seer(torch.nn.Module):
    """SAM in two steps: a picture is seen once, and each name is then looked for in what was seen."""

    def __init__(self, eyes):
        super().__init__()
        self.model = eyes.seer

    def see(self, pixels):
        seen = self.model.get_vision_features(pixel_values=pixels)
        return tuple(seen.fpn_hidden_states), tuple(seen.fpn_position_encoding)

    def find(self, hidden, places, ids, attention):
        seen = Sam3VisionEncoderOutput(fpn_hidden_states=hidden, fpn_position_encoding=places)
        found = self.model(vision_embeds=seen, input_ids=ids, attention_mask=attention)
        return found.pred_logits, found.presence_logits, found.pred_masks

    def find_full(self, hidden, places, ids, attention):
        return self.find(hidden, places, ids, attention)


class Gauge(torch.nn.Module):
    def __init__(self, eyes):
        super().__init__()
        self.model = eyes.gauge

    def forward(self, pixels):
        return self.model(pixel_values=pixels).predicted_depth


def tensors(told):
    return [told] if isinstance(told, torch.Tensor) else [one for part in told for one in tensors(part)]


def alike(name, told, expected):
    for a, b in zip(tensors(told), tensors(expected), strict=True):
        if not torch.isfinite(a).all() or not torch.equal(a, b):
            raise ValueError(f"{name} differs from eager inference")


@torch.inference_mode()
def export(folder):
    # A trace takes the way of its example, as the original would: a name that fills its place to the end has no mask, and is reckoned otherwise.
    masking_utils.is_tracing = lambda *_: False
    eyes, chance = server.Eyes(), torch.Generator().manual_seed(8192)

    def pixels(high, wide):
        return torch.randn((1, 3, high, wide), generator=chance).to("cuda")

    seer, views = Seer(eyes).eval(), [pixels(1008, 1008).tanh().to(torch.bfloat16) for _ in range(2)]
    names = ["red car", "cat", "a person who holds an umbrella", "the small wooden boat with a blue sail on the far left side of the lake", "빨간 우산", "", " ".join(["tree"] * 30)]
    asks = [eyes.reader(text=name, return_tensors="pt").to("cuda") for name in names]
    seen = seer.see(views[0])
    ways = {"find": asks[0], "find_full": asks[-1]}
    if [bool(ask.attention_mask.all()) for ask in ways.values()] != [False, True]:
        raise ValueError("the examples do not go both ways")
    torch.jit.trace_module(seer, {"see": (views[0],)} | {way: (*seen, ask.input_ids, ask.attention_mask) for way, ask in ways.items()}, check_trace=False).save(str(folder / "seer.pt"))
    eyes.gauge.head.forward = head.__get__(eyes.gauge.head)
    gauge, sizes = Gauge(eyes).eval(), [pixels(518, 924), pixels(518, 518), pixels(924, 518), pixels(518, 1120)]
    torch.jit.trace(gauge, (sizes[0],), check_trace=False).save(str(folder / "gauge.pt"))
    torch._C._set_graph_executor_optimize(False)  # as shim/vectors.cpp
    loaded = torch.jit.load(str(folder / "seer.pt")).eval()
    for view in views:
        seen = seer.see(view)
        alike("the seer's look", loaded.see(view), seen)
        for ask in asks:
            find = loaded.find_full if ask.attention_mask.all() else loaded.find
            alike("the seer's search", find(*seen, ask.input_ids, ask.attention_mask), seer.find(*seen, ask.input_ids, ask.attention_mask))
    loaded = torch.jit.load(str(folder / "gauge.pt")).eval()
    for size in sizes:
        alike("the depth", loaded(size), gauge(size))
    words = eyes.reader.tokenizer.backend_tokenizer
    words.no_truncation()
    # as Sam3Processor asks for them
    words.enable_padding(length=asks[0].input_ids.shape[1], pad_id=eyes.reader.tokenizer.pad_token_id, pad_token=eyes.reader.tokenizer.pad_token)
    words.save(str(folder / "tokenizer.json"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    export(parser.parse_args().folder)
