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
from the transcription service and kept only where the voice agrees with them. With "settle": true, words that are not confirmed are
placed all the same, by the wave of the voice (``glide``), `fits` still saying what the ear thinks of them.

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
SUNG = 0.06  # so loud, of this recording's loudest voice, somebody sings (`hush` trusts 0.05, `overhear` 0.07)
REST = 0.3  # a rest in the singing shorter than this belongs to a line, in seconds
STINT = 0.2  # shorter than this is no word
GLIDE_S = 0.2  # the least time between the beginnings of two lines nobody could confirm, as `follow` keeps them apart
GLIDE_LETTER = 0.015  # the least time such a line takes by its letters: nobody sings faster than 65 in a second (of 682 lines on the path, the fastest, a stutter of "eh", 64)
GLIDE_REST = 0.5  # a line that lands less than this before the voice comes back stays where the path put it (it may be sung softly there)
GLIDE_GAP = 1.5  # a rest longer than this ends a line on the stage: the voice is done with it (shorter ones are its own)
GLIDE_PACE = 0.6  # the longest time such a line is spread over, for each of its letters: of 647 confirmed lines 6 take longer, all but one of them held over an instrumental
GLIDE_HOLD = 6.0  # after its last letter a line stays while the voice holds, at most this long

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

    @staticmethod
    def singing(env: np.ndarray) -> np.ndarray:
        """Where the voice sings, in steps of 10 ms: loud, with rests shorter than `REST` closed and stints shorter than `STINT` dropped."""
        on = np.convolve(env, np.ones(3) / 3, "same") > SUNG
        edges = np.flatnonzero(np.diff(np.r_[False, on, False].astype(int)))
        on[:] = False
        held: list[list[int]] = []
        for a, b in zip(edges[::2], edges[1::2]):
            if held and (a - held[-1][1]) / FINE < REST:
                held[-1][1] = b
            else:
                held.append([a, b])
        for a, b in held:
            if (b - a) / FINE >= STINT:
                on[a:b] = True
        return on


    def glide(self, found: list[dict | None], lines: list[dict], env: np.ndarray, duration: float) -> list[dict]:
        """Lines nobody could confirm, placed all the same (2026-12-26: they are to be shown late, by the analysis of the wave): each
        where its letters fit the voice best in order, however unsure the aligner was of them, letter by letter as it placed them. A line
        the path leaves out between two others lies where its share of the letters of the way from the one to the other is, its letters
        spread evenly. Kept graceful by the wave of the voice: none where nobody sings (a line that lands in silence waits for the voice)
        nor where it hardly sings once a line has begun, never two at once nor gone faster than anybody sings (what would be is left out:
        no line of what is sung here, and it would only flash by), none spread over more time than a slow line of its letters takes, and
        each over at the next line, at a rest too long to be its own, or six seconds after its last letter.
        Where no letter of the lines can be told from the voice, the times they came with stand in, else each begins after its share of
        the singing. Measured on 14 recordings against what the ear confirmed of them (2026-12-26): a line begins within 0.5 s of that
        for 88 % and within 2 s for 95 % (median 0.02 s), spread over the singing by their letters alone 9 % and 25 %; their ends lie as
        close for 87 % and 94 %. A syllable's dip in the envelope is no better a place to begin than the first letter, and lines held to
        a share of the song's own pace moved a fourth of a ballad's: neither is used."""
        on = self.singing(env)
        size = [max(2, len(tight(l["text"]))) for l in lines]
        at: list[float | None] = [float(f["chars"][0]) if f else None for f in found]
        order = list(range(len(lines)))  # the lines `at` still speaks of: some are left out on the way
        known = [n for n, t in enumerate(at) if t is not None]
        if not known:
            where = np.flatnonzero(on)
            if all(l.get("t") is not None for l in lines):
                at = [float(l["t"]) for l in lines]
            elif not len(where):
                return []
            else:
                at = [float(where[min(int(sum(size[:n]) / sum(size) * len(where)), len(where) - 1)] / FINE) for n in range(len(lines))]
        else:
            first, known = known[0], [k - known[0] for k in known]
            order, at = order[first:], at[first:]  # before anything the path has nothing is sung here
            for n, t in enumerate(at):
                if t is None:
                    before = max((k for k in known if k < n), default=None)
                    after = min((k for k in known if k > n), default=None)
                    if before is not None and after is not None:  # beyond what the path has it is not sung here
                        at[n] = at[before] + sum(size[order[before]:order[n]]) / sum(size[order[before]:order[after]]) * (at[after] - at[before])
        cut = next((n for n, t in enumerate(at) if t is None), len(at))  # beyond what the path has it is not sung here
        at, order = at[:cut], order[:cut]
        if not at:
            return []

        def waiting(t: float) -> float | None:
            """A line that lands in a real silence waits for the voice. None when it lies beyond the recording, or when nobody sings from there on."""
            i = max(int(t * FINE), 0)
            if i >= len(on):
                return None
            if on[i]:
                return t
            after = np.flatnonzero(on[i:])
            if not len(after):
                return None
            return (i + int(after[0])) / FINE if after[0] > GLIDE_REST * FINE else t

        waited = [waiting(t) for t in at]
        cut = next((n for n, t in enumerate(waited) if t is None), len(waited))  # from the first that nobody sings, nothing is sung here
        at, order = waited[:cut], order[:cut]
        if not at:
            return []
        kept: list[int] = []  # the lines kept, by their place in `at`
        for n, begin in enumerate(at):  # graceful: never two at once, nor gone faster than anybody sings
            if kept and begin < at[kept[-1]] + max(GLIDE_S, GLIDE_LETTER * size[order[kept[-1]]]):
                continue  # no line of what is sung here: it would only flash by
            kept.append(n)

        def held(begin: float, till: float) -> tuple[float, float]:
            """Till when the voice keeps coming back for a line that begins here and is done by `till`, and how long it sings in between."""
            piece = on[int(begin * FINE): int(till * FINE)]
            edges = np.flatnonzero(np.diff(np.r_[False, piece, False].astype(int)))  # every stint begins and ends at every other edge
            rests = [(int(b), int(a) - int(b), GLIDE_GAP if k + 1 < len(edges[1::2]) else GLIDE_REST) for k, (a, b) in enumerate(zip([*edges[2::2], len(piece)], edges[1::2]))]
            cut = next((b for b, rest, limit in rests if rest > limit * FINE), len(piece))  # a rest too long in between, or silence at the end
            return begin + cut / FINE, piece[:cut].sum() / FINE

        def window(k: int, after: int | None) -> tuple[float, float]:
            """Till when the voice keeps coming back for the line at `kept[k]`, to be followed by `kept[after]`, and how long it sings in between."""
            n = kept[k]
            till = at[kept[after]] if after is not None else duration
            return held(at[n], till if found[order[n]] else min(till, at[n] + GLIDE_PACE * size[order[n]] + GLIDE_GAP))

        def letters(n: int) -> list[float] | None:
            """The line's letters one by one as the aligner placed them, moved with the line and never spread slower than a line is sung; None in between."""
            f = found[order[n]]
            if not f:
                return None
            chars = [at[n] + c - f["chars"][0] for c in (list(f["chars"]) + [f["chars"][-1]] * size[order[n]])[: size[order[n]]]]
            if (long := chars[-1] - chars[0]) > (spare := GLIDE_PACE * size[order[n]] + GLIDE_GAP):
                chars = [at[n] + (c - at[n]) * spare / long for c in chars]
            return chars

        stays = [k for k in range(len(kept)) if window(k, k + 1 if k + 1 < len(kept) else None)[1] >= GLIDE_LETTER * size[order[kept[k]]]]
        out = []  # where the voice hardly sings once a line has begun, no line of what is sung here is: left out
        for s, k in enumerate(stays):
            n, after = kept[k], stays[s + 1] if s + 1 < len(stays) else None
            begin, till = at[n], at[kept[after]] if after is not None else duration
            end, chars = window(k, after)[0], letters(n)
            if chars:
                end = max(min(end, chars[-1] + GLIDE_HOLD), begin + min(0.3, till - begin))
            else:  # in between two others: evenly over its own time
                end = max(end, begin + min(0.3, till - begin))
                chars = [begin + (end - begin) * 0.85 * j / size[order[n]] for j in range(size[order[n]])]
            out.append({"n": lines[order[n]]["n"], "t": begin, "end": end, "text": lines[order[n]]["text"], "chars": chars})
        return out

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
            if not lines and request.get("settle"):  # to be shown all the same, late: where their letters fit the voice, by its wave
                lines = self.glide(self.place(p, step, [l["text"] for l in known], unsung=True), known, env, beats["duration"])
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
        floor = int(lines[i - 1]["end"] * FINE) + 1 if i else 0  # never back before the line before is done
        for j in range(max(12, k - 30, floor), k + 10):
            if env[j: j + 4].min(initial=1) > 0.15 and env[j - 12: j].max() < 0.15 and j / FINE < l["chars"][min(1, len(l["chars"]) - 1)]:
                l["t"] = l["chars"][0] = j / FINE
                break
        stop = min(lines[i + 1]["t"] if i + 1 < len(lines) else duration, l["chars"][-1] + GLIDE_HOLD)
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
