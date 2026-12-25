# /// script
# requires-python = "==3.12.*"
# dependencies = ["torch==2.14.1", "torchaudio==2.11.0", "beat-this==1.1.0", "numpy"]
# [[tool.uv.index]]
# name = "cu130"
# url = "https://download.pytorch.org/whl/cu130"
# explicit = true
# [tool.uv.sources]
# torch = { index = "cu130" }
# torchaudio = { index = "cu130" }
# ///
"""Velody's ear: hears a recording, measures it, and finds when every syllable of its words is sung.

A resident process, because its models take longer to load than to work. One JSON request per line on stdin
({"id", "audio", "lines": [{"text", "t"?}] | null, "partial": the recording is still growing}), answered on stdout by {"id", "beats"} and then
{"id", "lines", "match", "order", "fits"}: known words are placed by forced alignment against the isolated voice, and `fits` tells
whether they are what is sung (None: they are in letters whose sound cannot be told); unknown words are taken
from the transcription service and kept only where the voice agrees with them.

It lives in ~/.local/share/velody/ear, installed (and repaired) by
  uv venv --allow-existing --python 3.12 ~/.local/share/velody/ear/venv
  uv pip install --python ~/.local/share/velody/ear/venv/bin/python -r backend/stage/align.py
  TORCH_HOME=~/.local/share/velody/ear/weights ~/.local/share/velody/ear/venv/bin/python backend/stage/align.py </dev/null"""
from __future__ import annotations

import base64
import io
import json
import itertools
import random
import re
import sys
import time
import traceback
import unicodedata
import urllib.request
import wave

import numpy as np
import torch
from torchaudio.functional import forced_align, merge_tokens, resample
from torchaudio.pipelines import HDEMUCS_HIGH_MUSDB_PLUS, MMS_FA

import helper
from analyze import RATE, Pulse, loudness, measure

STT = "http://127.0.0.1:8130/transcribe"
IDLE = 1800  # seconds without a song after which the graphics memory is given back
SURE = 0.3  # mean certainty of right words in a clear recording is 0.31 to 0.57, of wrong ones 0.17 to 0.27
# In a loud one right words get 0.16, too. What tells them from others is their order: they fit so much better as they are than with all
# their words backwards or shuffled, because the sounds are the same and only the song is not. Whole lines in another order are no
# measure: a song that repeats its hook is nearly the same then (Billie Jean 1.11). Measured on 25 recordings (Korean, English) and 137
# wrong pairs: the right ones 1.20 (Billie Jean), 1.22 (Smooth Criminal) and 1.40 to 1.79 times better, a choir 1.07; the wrong ones at most 1.14.
ORDER = 1.2
AGREED = 1.15  # is enough for words that two hands have written alike
NOTE = re.compile(r"[\[<].*[\]>]$|(작사|작곡|편곡|노래|lyrics?|music|composed|written|produced)\s*(by)?\s*:", re.I)  # written beside the words
FINE = 100  # steps per second of the voice envelope used for word ends

# Hangul letters as the aligner's alphabet writes them
FIRST = "g gg n d dd r m b bb s ss  j jj c k t p h".split(" ")
VOWEL = "a ae ya yae eo e yeo ye o wa wae oe yo u weo we wi yu eu yi i".split(" ")
LAST = " g gg gs n nj nh d l lg lm lb ls lt lp lh m b bs s ss ng j c k t p h".split(" ")


def spell(ch: str) -> str:
    """How one character sounds, in Latin letters; empty when nobody can tell from the character alone."""
    k = ord(ch) - 0xAC00
    if 0 <= k < 11172:
        return FIRST[k // 588] + VOWEL[k % 588 // 28] + LAST[k % 28]
    if ch.isascii():
        return ch.lower() if ch.isalpha() else ""
    name = unicodedata.name(ch, "")
    if m := re.match(r"(?:HIRAGANA|KATAKANA) LETTER (?:SMALL )?(\w+)$", name):
        return m[1].lower()
    if m := re.match(r"LATIN SMALL LETTER (\w) ", name.replace("CAPITAL", "SMALL")):
        return m[1].lower()
    return ""


def tight(text: str) -> str:
    return re.sub(r"\s", "", text)


def pieces(x: torch.Tensor, size: int, edge: int) -> torch.Tensor:
    """Overlapping windows over the last axis, stacked first."""
    n = x.shape[-1]
    return torch.nn.functional.pad(x, (edge, edge + size - n % size)).unfold(-1, size + 2 * edge, size).movedim(-2, 0)


class Ear:
    def __init__(self):
        self.pulse = Pulse()
        self.unmix = HDEMUCS_HIGH_MUSDB_PLUS.get_model().cuda().eval()
        self.phones = MMS_FA.get_model(with_star=False).cuda().eval()
        self.letter = MMS_FA.get_dict()  # "*" stands for anything that is not in the text

    def isolate(self, mix: torch.Tensor) -> torch.Tensor:
        """The singing alone."""
        size, edge, scale = RATE * 10, RATE, mix.std() + 1e-9
        out = torch.cat([self.unmix(p)[:, 3, :, edge:-edge] for p in pieces(mix / scale, size, edge).split(3)])  # few at a time: the card is shared
        return (out.movedim(0, 1).reshape(2, -1)[:, : mix.shape[1]] * scale).mean(0)

    def sounds(self, voice: torch.Tensor, mix: torch.Tensor) -> tuple[torch.Tensor, float]:
        """How likely every letter is at every step of 20 ms: what the isolated voice hides, the full mix may give away."""
        (a, step), (b, _) = self.letters(voice), self.letters(mix)
        return torch.maximum(a, b), step

    @staticmethod
    def hush(p: torch.Tensor, step: float, env: np.ndarray) -> None:
        """Where nobody sings there are no letters, whatever a guitar sounds like."""
        reach = FINE // 7
        loudest = np.lib.stride_tricks.sliding_window_view(np.pad(env, reach), 2 * reach + 1).max(1)
        at = np.minimum((np.arange(p.shape[0]) * step * FINE).astype(int), len(env) - 1)
        p[torch.from_numpy(loudest[at] < 0.05).to(p.device), 1:-1] -= 9

    def letters(self, sound: torch.Tensor) -> tuple[torch.Tensor, float]:
        x = resample(sound, RATE, 16000)
        w = pieces(x, 16000 * 20, 16000 * 2)
        w = w / (w.std(1, keepdim=True) + 1e-4)
        with torch.autocast("cuda", torch.float16):
            p = torch.cat([self.phones(q)[0] for q in w.split(3)]).float()
        a, n = round(p.shape[1] / 12), round(p.shape[1] / 1.2)
        step = 20 / n
        p = p[:, a: a + n].reshape(-1, p.shape[2])[: int(len(x) / 16000 / step)]
        return torch.cat([p, torch.zeros_like(p[:, :1])], 1), step

    def place(self, p: torch.Tensor, step: float, texts: list[str], unsung: bool = False) -> list[dict | None]:
        """The time of every character of these consecutive texts. `unsung`: the last ones may not be in the recording."""
        ids, own = [self.letter["*"]], [None]
        for i, text in enumerate(texts):
            for j, ch in enumerate(tight(text)):
                for c in spell(ch):
                    if c in self.letter:
                        ids.append(self.letter[c])
                        own.append((i, j))
            ids.append(self.letter["*"])
            own.append(None)
        real = p.shape[0]
        room = 2 * len(ids) + 2
        if unsung or real < room:
            tail = torch.full((room, p.shape[1]), -7.0, device=p.device)
            tail[:, 0] = tail[:, -1] = 0
            p = torch.cat([p, tail])
        path, score = forced_align(p[None], torch.tensor([ids], device=p.device), blank=0)
        found: list[dict] = [{} for _ in texts]
        for span, o in zip(merge_tokens(path[0].cpu(), score[0].exp().cpu()), own):
            if o:
                found[o[0]].setdefault(o[1], []).append((span.start * step, span.score))
        out = []
        for text, chars in zip(texts, found):
            if not chars or min(c[0][0] for c in chars.values()) >= real * step:
                out.append(None)
                continue
            known = sorted(chars)
            at = np.interp(np.arange(len(tight(text))), known, [chars[k][0][0] for k in known])
            out.append({"chars": [float(a) for a in at], "sure": float(np.mean([s for c in chars.values() for _, s in c]))})
        return out

    def follow(self, p: torch.Tensor, step: float, lines: list[dict], env: np.ndarray, bar: float = ORDER) -> tuple[list[dict], float, float | None]:
        """Known words, found in the voice; how certain they are, and how much better they fit than in another order. Times that came
        with them may belong to another recording of the song: they only say where to look, and how far they are off is learnt from the
        lines that are unmistakable."""
        texts = [l["text"] for l in lines]
        letters = "".join(map(tight, texts))
        if sum(1 for ch in letters if spell(ch)) < 0.3 * len(letters):
            return [], 0.0, None
        found = self.place(p, step, texts, unsung=True)
        match = certainty(found)
        words = [text.split() for text in texts]
        mixed = [word for line in words for word in line]
        random.Random(1).shuffle(mixed)
        rest = iter(mixed)
        others = [[" ".join(line[::-1]) for line in words[::-1]], [" ".join(itertools.islice(rest, len(line))) for line in words]]
        order = match / max(0.01, float(np.mean([certainty(self.place(p, step, other, unsung=True)) for other in others])))
        if all(l.get("t") is not None for l in lines) and (near := self.near(p, step, lines, found, env)):
            found = near
        elif match < SURE and order < bar:
            return [], match, order
        out = []
        for f, l in zip(found, lines):
            if not f or f["sure"] < 0.06 or out and f["chars"][0] <= out[-1]["t"] + 0.2:
                continue  # not sung in this recording, or not where the song goes on
            out.append({"n": l["n"], "t": f["chars"][0], "text": l["text"], "chars": f["chars"]})
        return out, match, order

    def near(self, p: torch.Tensor, step: float, lines: list[dict], found: list[dict | None], env: np.ndarray) -> list[dict | None] | None:
        """The same lines looked for again around the times they came with; None when those times are wrong for this recording."""
        clear = [(i, f["chars"][0] - lines[i]["t"]) for i, f in enumerate(found) if f and f["sure"] > 0.2]
        if len(clear) < 4:
            return None
        usual = max((late for _, late in clear), key=lambda x: sum(abs(late - x) < 0.8 for _, late in clear))
        clear = [(i, late) for i, late in clear if abs(late - usual) < 3]
        out, off = [], []
        for i, l in enumerate(lines):
            t = l["t"] + float(np.median([late for _, late in sorted(clear, key=lambda c: abs(c[0] - i))[:5]]))
            after = t + (lines[i + 1]["t"] - l["t"] if i + 1 < len(lines) else 6)
            if t < -0.5 or t > p.shape[0] * step - 0.5:
                out.append(None)
                continue
            a = max(0.0, t - 0.9)
            f = self.place(p[int(a / step): int(min(after + 0.4, t + 14) / step)], step, [l["text"]])[0]
            if f and f["sure"] > 0.1:
                f["chars"] = [c + a for c in f["chars"]]
                off.append(abs(f["chars"][0] - t))
            else:  # buried in the mix: from where the voice comes in, evenly
                t, n = rise(env, max(0.0, t)), len(tight(l["text"]))
                f = {"chars": [t + k * min(0.2, max(0.5, after - t) * 0.9 / n) for k in range(n)], "sure": 0.1}
            out.append(f)
        if len(off) <= len(lines) * 0.4 or np.median(off) >= 0.5:
            return None
        for i, (f, g) in enumerate(zip(out, out[1:])):
            if not f or not g or f["chars"][-1] < g["chars"][0] - 0.1:
                continue  # each was looked for alone; two that run into each other are placed again, one after the other
            a, b = min(f["chars"][0], g["chars"][0]), g["chars"][-1] + 0.3
            both = self.place(p[int(a / step): int(b / step)], step, [lines[i]["text"], lines[i + 1]["text"]])
            if all(both) and both[0]["chars"][-1] < both[1]["chars"][0]:
                for old, new in zip((f, g), both):
                    old["chars"] = [c + a for c in new["chars"]]
        return out

    def overhear(self, p: torch.Tensor, step: float, voice: torch.Tensor, env: np.ndarray) -> tuple[list[dict], float]:
        """Unknown words: transcribed phrase by phrase, believed only where the voice really makes these sounds."""
        loud = np.convolve(env, np.ones(20) / 20, "same") > 0.07
        phrases, open_, quiet = [], None, 0
        for i, on in enumerate([*loud, *[False] * FINE]):
            quiet = 0 if on else quiet + 1
            if on and open_ is None:
                open_ = i
            long = open_ is not None and i - open_ > FINE * 12
            if open_ is not None and (quiet >= 60 or long and quiet >= 12 or i - open_ > FINE * 26):
                if i - quiet - open_ > 40:
                    phrases.append((open_ / FINE, (i - quiet) / FINE))
                open_ = None
        x = resample(voice, RATE, 16000).cpu().numpy()
        out, sung, believed = [], 0.0, 0.0
        for a, b in phrases:
            sung += b - a
            a = max(0.0, a - 0.25)
            text = transcribe(x[int(a * 16000): int((b + 0.25) * 16000)])
            if not tight(text):
                continue
            f = self.place(p[int(a / step): int((b + 0.25) / step)], step, [text])[0]
            if not f or f["sure"] < SURE:
                continue
            believed += b - a
            out += phrase(text, [c + a for c in f["chars"]])
        for n, l in enumerate(out):
            l["n"] = n
        share = believed / sung if sung > 5 else 0.0
        return (out if share > 0.55 else []), share

    def hear(self, request: dict):
        """Yields the measurements, then the words."""
        mix = decode(request["audio"])
        voice = self.isolate(mix)
        beats = measure(mix, voice, self.pulse)
        yield {"beats": beats}
        p, step = self.sounds(voice, mix.mean(0))
        lines, match, order, env = [], 0.0, 0.0, loudness(voice, RATE // FINE)
        self.hush(p, step, env)
        trusted, bar = bool(request.get("lines")), AGREED if request.get("agreed") else ORDER
        if trusted:
            known = [{**l, "n": n} for n, l in enumerate(request["lines"]) if tight(l["text"]) and not NOTE.match(l["text"].strip())]
            lines, match, order = self.follow(p, step, known, env, bar)
        if not lines and not trusted and not request.get("partial") and request.get("transcribe", True) is not False:
            lines, match = self.overhear(p, step, voice, env)
        finish(lines, env, beats["duration"])
        yield {"lines": lines, "match": round(match, 2), **({"order": order and round(order, 2), "fits": order and order >= bar} if trusted else {})}


def certainty(found: list[dict | None]) -> float:
    sung = [f["sure"] for f in found if f]
    return float(np.mean(sung)) if sung else 0.0


def phrase(text: str, chars: list[float]) -> list[dict]:
    """A transcribed stretch as lines of a song: broken where the singer breathes or a sentence ends."""
    out, words, k = [], [], 0
    for w in text.split():
        words.append((w, chars[k: k + len(tight(w))]))
        k += len(tight(w))
    line: list = []
    for i, (w, at) in enumerate(words):
        line.append((w, at))
        size = sum(len(q) for q, _ in line)
        gap = words[i + 1][1][0] - at[-1] if i + 1 < len(words) else 9
        if gap > 1.1 or size >= 7 and (gap > 0.7 or w[-1] in ".,!?") or size >= 20:
            at = [c for _, a in line for c in a]
            out.append({"t": at[0], "text": " ".join(q for q, _ in line).rstrip(".,"), "chars": at})
            line = []
    for l in out:
        l["chars"] = l["chars"][: len(tight(l["text"]))]
    return out


def rise(env: np.ndarray, t: float) -> float:
    """The clearest entry of the voice within a third of a second of t."""
    ks = [k for k in range(int((t - 0.35) * FINE), int((t + 0.35) * FINE)) if 8 <= k < len(env) - 8]
    gain = {k: env[k: k + 8].mean() - env[k - 8: k].mean() - 0.3 * abs(k / FINE - t) for k in ks}
    best = max(gain, key=gain.get, default=None)
    return best / FINE if best is not None and gain[best] > 0.12 else t


def finish(lines: list[dict], env: np.ndarray, duration: float) -> None:
    """Lets every line begin with the breath it is sung on and end where the voice lets go of it, and rounds the numbers."""
    for l, after in zip(lines, lines[1:]):
        room = max(0.3, after["t"] - 0.12 - l["t"])
        if (long := l["chars"][-1] - l["t"]) > room:  # nobody sings two lines at once
            l["chars"] = [l["t"] + (c - l["t"]) * room / long for c in l["chars"]]
    for i, l in enumerate(lines):
        k = int(l["t"] * FINE)
        for j in range(max(12, k - 30), k + 10):
            if env[j: j + 4].min(initial=1) > 0.15 and env[j - 12: j].max() < 0.15 and j / FINE < l["chars"][min(1, len(l["chars"]) - 1)]:
                l["t"] = l["chars"][0] = j / FINE
                break
        stop = min(lines[i + 1]["t"] if i + 1 < len(lines) else duration, l["chars"][-1] + 6)
        k = int((l["chars"][-1] + 0.15) * FINE)
        while k < stop * FINE and k < len(env) and env[k: k + 12].max() > 0.1:
            k += 1
        l["end"] = round(min(stop, k / FINE), 2)
        l["t"] = round(l["t"], 2)
        l["chars"] = [round(c, 2) for c in l["chars"]]


def decode(source: str) -> torch.Tensor:
    raw = helper.output(["ffmpeg", "-loglevel", "error", "-i", source, "-ac", "2", "-ar", str(RATE), "-f", "f32le", "-"])
    return torch.frombuffer(bytearray(raw), dtype=torch.float32).reshape(-1, 2).T.cuda()


def transcribe(x: np.ndarray) -> str:
    f = io.BytesIO()
    with wave.open(f, "wb") as w:
        w.setparams((1, 2, 16000, 0, "NONE", None))
        w.writeframes((np.clip(x / (np.abs(x).max() + 1e-6), -1, 1) * 30000).astype("<i2").tobytes())
    body = json.dumps({"audio_wav_b64": base64.b64encode(f.getvalue()).decode()}).encode()
    with urllib.request.urlopen(urllib.request.Request(STT, data=body), timeout=30) as r:
        return json.load(r).get("text", "")


def main():
    say = sys.stdout
    sys.stdout = sys.stderr  # libraries print; the answers must stay clean
    ear = Ear()
    print(json.dumps({"ready": True}), file=say, flush=True)
    for row in helper.requests(IDLE):
        request = json.loads(row)
        t0 = time.monotonic()
        try:
            with torch.inference_mode():
                for part in ear.hear(request):
                    print(json.dumps({"id": request["id"], "took": round(time.monotonic() - t0, 2), **part}), file=say, flush=True)
        except Exception as exc:  # noqa: BLE001
            traceback.print_exc()
            print(json.dumps({"id": request["id"], "error": str(exc)[:300]}), file=say, flush=True)
        torch.cuda.empty_cache()


if __name__ == "__main__":
    main()
