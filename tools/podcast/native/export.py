"""Build-time only: trace the voice model of voices.py for the card into a fresh private directory."""

import argparse
import shutil
import sys
from pathlib import Path

import numpy as np
import torch
from libra_tts import LibraTTS
from libra_tts.torch_backend import CodecDecoder, Op, _decode_step, _Frame, _rms

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import voices  # noqa: E402  the pinned revision


def tensors(thing):
    if isinstance(thing, torch.Tensor):
        return [thing]
    if isinstance(thing, Op):
        thing = vars(thing)
    if isinstance(thing, dict):
        thing = thing.values()
    return [one for part in thing for one in tensors(part)] if isinstance(thing, (list, tuple, type({}.values()))) else []


def flat(state):
    """The stream state of the codec in one row, as shim/voices.cpp keeps it."""
    return tuple(tensors([state[key] for key in ("pre", "K", "V", "up", "conv0", "prev", "res", "out")]))


def nested(row, like):
    row = iter(row)

    def fill(part):
        return next(row) if isinstance(part, torch.Tensor) else [fill(one) for one in part]

    return {key: fill(like[key]) for key in ("pre", "K", "V", "up", "conv0", "prev", "res", "out")}


class Sizes(dict):
    """While a graph is traced, the size of a tensor is itself a tensor."""

    def __missing__(self, size):
        return self[int(size)]


class Speaker(torch.nn.Module):
    """`TorchBackend.generate` without its loop: a prompt is read once, then a frame is made at a time. The state is given and changed in
    place, so that the frame can be replayed as one launch on the card."""

    def __init__(self, libra):
        super().__init__()
        self.back, self.sampling = libra.backend, libra.cfg.sampling
        back = self.back
        back.tok = Sizes(back.tok)
        for stack in (back.talker, back.predictor):
            for layer in stack.layers:
                for name in ("q", "k", "v", "gate", "up") if "qkv_V" in layer else ():
                    layer[name].V = None  # stacked already
        held = [back.talker.layers, back.predictor.layers, vars(back), [vars(part) for part in (back.talker, back.predictor)]]
        held += [[vars(one) for one in (back.text_emb, back.codec_emb, *back.pred_emb)], back.pred_head]
        for tensor in {id(one): one for one in tensors(held)}.values():
            self.register_buffer(f"held{len(self._buffers)}", tensor)

    def read(self, text, text_real, codec, codec_real, real, last, keys, values):
        back, stack = self.back, self.back.talker
        n, long = text.shape
        x = back.text_embed(text) * text_real[..., None].to(back.dtype) + back.codec_emb(codec) * codec_real[..., None].to(back.dtype)
        before = torch.tril(torch.ones(long, long, dtype=torch.bool, device=text.device))[None, None]
        mask = (before & real[:, None, None, :]) | torch.eye(long, dtype=torch.bool, device=text.device)

        def write(i, k, v):
            keys[i][:, :, :long] = k
            values[i][:, :, :long] = v
            return k, v

        turn = stack.rope(torch.arange(long, device=text.device)[None].expand(n, long))
        for i in range(len(stack.layers)):
            x = stack.layer(i, x, turn, write, mask)
        return _rms(x, stack.norm, stack.eps)[torch.arange(n, device=text.device), last]

    def step(self, h, seen, seed, frame, pos, codes, eos, places, keys, values, near_keys, near_values):
        state = _Frame.__new__(_Frame)
        state.h, state.seen, state.seed, state.frame, state.pos, state.codes, state.eos = h, seen, seed, frame, pos, codes, eos
        state.keys, state.K, state.V, state.pK, state.pV = places, keys, values, near_keys, near_values
        self.back._step(state, self.sampling)
        return codes


class Sounder(torch.nn.Module):
    def __init__(self, decoder: CodecDecoder, most):
        super().__init__()
        self.decoder = decoder
        for tensor in tensors(decoder.params):
            self.register_buffer(f"held{len(self._buffers)}", tensor)
        turns = [decoder.aux(at, min(decoder.CHUNK, most - at))[:2] for at in range(0, most, decoder.CHUNK)]
        for name, table in zip(("cos", "sin"), zip(*turns)):
            self.register_buffer(name, torch.cat(table))
        for n, tensor in enumerate(flat(decoder.initial_state())):
            self.register_buffer(f"first{n}", tensor)

    def forward(self, codes, state, cos, sin, mask):
        like = self.decoder.initial_state()
        sound, state = _decode_step(self.decoder.params, nested(state, like), codes, cos, sin, mask, self.decoder.c)
        return sound, flat(state)


def alike(name, told, expected):
    for a, b in zip(tensors(told), tensors(expected), strict=True):
        if not torch.equal(a, b) or (a.is_floating_point() and not torch.isfinite(a).all()):
            raise ValueError(f"{name} differs from eager inference")


@torch.inference_mode()
def export(folder):
    # a graph has no scatter_ of a bool
    scatter = torch.Tensor.scatter_
    torch.Tensor.scatter_ = lambda self, dim, index, source: scatter(self, dim, index, 1 if source is True else source)
    libra = LibraTTS(voices.MODEL, backend="cuda", compile=False)
    back, chance = libra.backend, torch.Generator().manual_seed(24000)
    speaker = Speaker(libra).eval()

    def drawn(top, *shape):
        return torch.randint(0, top, shape, generator=chance).to("cuda")

    def prompt(n, long, room):
        frame = _Frame(back, n, room)
        ends = [long - 3 * i for i in range(n)]
        real = torch.arange(long)[None] < torch.tensor(ends)[:, None]
        starts = torch.arange(long)[None].expand(n, long) >= 4
        asked = (drawn(150000, n, long), real, drawn(3000, n, long), real & starts, real, torch.tensor(ends) - 1)
        return [one.to("cuda") for one in asked] + [frame.K, frame.V], frame

    def places(frame):
        return [frame.h, frame.seen, frame.seed, frame.frame, frame.pos, frame.codes, frame.eos, frame.keys, frame.K, frame.V, frame.pK, frame.pV]

    asked, frame = prompt(2, 40, 256)
    torch.jit.trace_module(speaker, {"read": tuple(asked), "step": tuple(places(frame))}, check_trace=False).save(str(folder / "speaker.pt"))
    # A graph keeps the way its convolutions were asked for: exact ones, as `CodecDecoder.decode` does.
    torch.backends.cudnn.allow_tf32 = False
    most = libra.cfg.max_frames
    sounder = Sounder(back.decoder, most).eval()

    def heard(length, start=0, state=None):
        return drawn(2048, 1, length, 16), state or flat(back.decoder.initial_state()), *back.decoder.aux(start, length)

    torch.jit.trace(sounder, heard(48), check_trace=False).save(str(folder / "sounder.pt"))
    torch._C._set_graph_executor_optimize(False)  # as shim/voices.cpp
    loaded = torch.jit.load(str(folder / "speaker.pt")).eval()
    for n, long, room in ((1, 31, 256), (3, 57, 512), (2, 40, 256)):
        ours, mine = prompt(n, long, room)
        theirs = [one.clone() if isinstance(one, torch.Tensor) else [part.clone() for part in one] for one in ours]
        told = speaker.read(*ours), loaded.read(*theirs)
        alike("the reading", (told[1], theirs[6:]), (told[0], ours[6:]))
        yours = _Frame(back, n, room)
        yours.K, yours.V = theirs[6:]
        for frame, h in ((mine, told[0]), (yours, told[1])):
            frame.h.copy_(h)
            frame.seed.copy_(torch.arange(n) * 7919 + 1234)
        for turn in range(5):
            for frame, model in ((mine, speaker), (yours, loaded)):
                frame.frame.fill_(turn)
                frame.pos.copy_(torch.tensor([long - 3 * i + turn for i in range(n)]))
                model.step(*places(frame))
            alike("a frame", places(yours), places(mine))
    loaded = torch.jit.load(str(folder / "sounder.pt")).eval()
    for lengths in ((48, *range(1, 32)), (48, *range(32, 48))):
        ours, theirs, at = None, None, 0
        for length in lengths:
            codes, state, cos, sin, mask = heard(length, at, ours)
            if not torch.equal(cos, sounder.cos[at : at + length]) or not torch.equal(sin, sounder.sin[at : at + length]):
                raise ValueError("a table differs")
            sound, ours = sounder(codes, state, cos, sin, mask)
            told, theirs = loaded(codes, theirs or state, cos, sin, mask)
            alike("the sound", (told, theirs), (sound, ours))
            at += length
    for name in ("config.json", "tokenizer.json"):
        shutil.copyfile(Path(voices.MODEL) / name, folder / name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    export(parser.parse_args().folder)
