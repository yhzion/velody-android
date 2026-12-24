"""The moment near the end of a song in which she holds the microphone out to the one who watches and wants him to sing.

A model that knows the song says whether an audience would sing along at its climax, which words, and what she calls around them. Code holds that
against what has been measured: the words are really sung there, late and loud, and what she calls fits between sung words and begins on a beat. What
does not pass is dropped, and the song is as it was. The page performs the moment (web/singalong.js); the gateway is told when it is and what is sung,
so that his singing is taken for no request (side_talk.py)."""
from __future__ import annotations

import asyncio
import html
import json
import logging
import re
import threading
import time
import zlib
from bisect import bisect_left

import model_choice
import models
import songs
import type_direction

log = logging.getLogger("sing_along")
PLAN_S = 40.0  # for one model; the song goes on without the moment
LATE = 2 / 3  # of the song: it comes after that
LOUD = 0.85  # of the loudest section: as loud is it around these words
AROUND_S = 2.0
VOICE_S = 0.3  # so long the last syllable of a line sounds
LONGEST_S = 7.0  # nobody sings more than that from the screen at one go
AGAIN_S = 8.0  # so soon the same words come again, or it is another moment
MOST_S = 24.0  # all of it together
MOST_CALL = 12  # letters of a call
REST_S = 0.55  # what one can see of a rest inside a line
ARM_S = 2.5  # so long she holds the microphone out while somebody else sings
SHOUT_S = 1.6  # so long he has to shout back after "안 들려!" where the song does not sing it again
CALLS = -10  # their numbers among the lines: this one and those below it
NO_ROOM = "those words are not sung late and loud there, or nobody rests long enough before them for a call, or the call is one of the words."
TIMES = 3  # so often at most he is asked to sing
HANDS = (("Nanum Pen Script", 400), ("Nanum Pen Script", 400)), (("Jua", 400), ("Bagel Fat One", 400))  # her own hand, Korean and Latin; the second where the song itself is written by hand

PROMPT = """You are the singer's stage director. Near the end of a concert a singer sometimes turns to the audience at the climax, calls for them ("Say!"), holds the microphone
out, lets them sing one short line, puts a hand to the ear ("뭐라고?"), and lets them sing it again. Velody, who performs this song on the screen of one Korean listener, may do that
with him once. Decide whether she does it in this song.

Think of how this song is really received: would a crowd that knows it shout or sing this very line back, without being taught? That takes a line that is short, comes back,
and is known by everybody who knows the song: its hook, its title, a chant. "No" is a good answer and a frequent one. Always no for a lullaby, a ballad or a love song that is quiet,
tender or weeps, a hymn of prayer, a song one listens to with closed eyes, and a song whose late lines are all long, quick or unknown. A singer who asks for shouts there breaks the spell.

You get the lines of the last third as they are sung: number, how long nobody sings before it and after it, how long it lasts, how often its words come in the whole song, and in how
many seconds they come again. (1.2 s) inside a line is a rest there. She can call only where a line, or the part of it that he sings, is marked ROOM: LINE is one of those. If none of them
is a line that a crowd would sing, the answer is no. Best is a place where the same words come again soon: then she can ask for more. He needs 0.5 to 5 s to sing the words.

Answer in exactly this form, no other word. First what you know of the song, then what follows from it:
KNOWN: the words of this very song that everybody who knows it could shout, its hook or its title, or "none"
MOOD: how it is listened to, in at most 6 words
SING: yes
LINE: 41
WORDS: the words of that line that he sings, copied exactly; all of it, or the part a crowd takes over, at most 7 words
CALL: what she calls before it
EAR: what she calls in the rest after it, a hand to her ear
PRAISE: what she calls when he has sung
TIMES: how often he sings them, 1, 2 or 3; 2 or more where the song itself sings these words again within 8 s, for asking once more is the fun of it; else 1
WHY: at most 12 words

or, when the mood forbids it, when nothing is known by everybody, or when no ROOM line has those words or a chant that belongs to them, only
KNOWN: ...
MOOD: ...
SING: no
WHY: at most 12 words

The calls are hers, not lyrics: one to three short words each, at most 9 letters, with "!" or "?", as the singer of this very song would shout them in a hall. A trot singer calls otherwise than an idol,
a rapper or a rock band, and otherwise for a party than for a love song: "다 같이!", "여러분!", "소리 질러!", "박수!", "Say!", "크게!"; "뭐라고?", "안 들려!", "더 크게!", "한 번 더!", "그게 다야?"; "그렇지!",
"최고다!", "좋다!", "이거지!" are such calls, and there are more. Take those that fit this song, not the first ones that come to mind. He is Korean, he reads Hangul and simple English and nothing else: she calls in Korean, in the warm, casual tone of a concert, or, where the song lives in English, "Say!" or
"One more!". So it is for a Japanese or a Spanish song, too: Korean calls, never in its own script. The three differ from each other, and none is a word of the line.
What he sings has words or is a chant of at least three syllables; an "ooh" alone is nothing to sing back."""


# ------------------------------------------------------------------ what is known of the song

def bare(text: str) -> str:
    return re.sub(r"[\W_]", "", text.lower())


def _letters(line: dict) -> list[tuple[str, bool]] | None:
    """The letters of a line as they were timed, each with whether it stands in brackets: what others call in between; None when they were not timed one by one."""
    out, deep = [], 0
    for c in line["text"]:
        deep += c == "("
        if not c.isspace():
            out.append((c, deep > 0))
        deep = max(0, deep - (c == ")"))
    return out if len(out) == len(line["chars"]) else None


def _voices(line: dict) -> list[tuple[float, float]]:
    """From when to when the voice of the singer is in a line, without the rests in it and without what others call."""
    letters = _letters(line)
    if letters is None:
        whole = line["text"].strip()
        return [] if whole.startswith("(") and whole.endswith(")") and whole.count("(") == 1 else [(line["chars"][0], line["chars"][-1] + VOICE_S)]
    out: list[tuple[float, float]] = []
    for t, (_, aside) in zip(line["chars"], letters):
        if aside:
            continue
        if out and t - out[-1][1] < REST_S:
            out[-1] = (out[-1][0], t + VOICE_S)
        else:
            out.append((t, t + VOICE_S))
    return out


def _mean(values: list[float], fps: float, a: float, z: float) -> float:
    part = values[int(max(0, a) * fps): int(z * fps) + 1]
    return sum(part) / len(part) if part else 0.0


class Ground:
    """The measurements of a song, as far as the moment asks for them."""

    def __init__(self, lines: list[dict], beats: dict):
        beats = {"energy": [], **beats}
        self.lines = [l for l in lines if l.get("chars")]
        self.b = beats
        self.beats = beats.get("beats") or []
        self.duration = beats["duration"]
        self.spans = [(l["chars"][0], l["chars"][-1] + VOICE_S) for l in self.lines]
        self.voices = sorted(v for l in self.lines for v in _voices(l))
        energy, fps = beats["energy"], beats["fps"]
        self.usual = sorted(energy)[len(energy) // 2] if energy else 1.0
        starts = beats["sections"]
        self.sections = [(a, z, _mean(energy, fps, a, z)) for a, z in zip(starts, [*starts[1:], self.duration])]
        self.top = max((level for *_, level in self.sections), default=1.0)

    def loud(self, a: float, z: float) -> bool:
        """Whether something is sung where the song is loud. The section it is in tells less: the last one has the end of the song in it."""
        energy, fps = self.b["energy"], self.b["fps"]
        return _mean(energy, fps, a - AROUND_S, z + AROUND_S) >= LOUD * self.top and _mean(energy, fps, a, z) >= 0.9 * self.usual

    def voiced(self, a: float, z: float) -> bool:
        """Whether there is a voice; where nobody could tell it, the words are believed."""
        vocal = self.b.get("vocal")
        return not vocal or _mean(vocal, self.b["fps"], a, z) > 0.15

    def before(self, t: float) -> float:
        """Since when nobody has sung before a moment."""
        return max((min(z, t) for a, z in self.voices if a < t - 1e-6), default=0.0)

    def after(self, t: float) -> float:
        """Until when nobody sings after a moment."""
        return min((max(a, t) for a, z in self.voices if z > t + 0.05), default=self.duration)

    def on(self, a: float, z: float) -> list[float]:
        """The beats from a to z."""
        return self.beats[bisect_left(self.beats, a): bisect_left(self.beats, z + 1e-6)]


def need(call: str) -> float:
    """Seconds in which one calls it. As lettering it stands longer, beside what is sung and never over it."""
    syllables = len(re.findall(r"[가-힣]|[aeiouy]+", call.lower()))
    return 0.15 + 0.11 * max(1, syllables)


# ------------------------------------------------------------------ the question

def question(track: dict, ground: Ground, sheet: dict | None = None) -> str:
    sheet = sheet or {}
    taste = track.get("taste") or {}
    said = {"title": track.get("title"), "artist": track.get("artist"), "tempo": round(ground.b.get("tempo") or 0) or None, "kind": [k for k, _ in taste.get("genre", [])[:2]] or sheet.get("GENRE"),
            "about": sheet.get("ABOUT"), "mood": sheet.get("MOOD"), "seconds": round(ground.duration)}
    all_ = [bare(l["text"]) for l in ground.lines]
    rows = [json.dumps({k: v for k, v in said.items() if v}, ensure_ascii=False), "", "The lines of the last third:"]
    for k, l in enumerate(ground.lines):
        a, z = ground.spans[k]
        if a >= LATE * ground.duration:
            before, after = a - ground.before(a), ground.after(z) - z
            again = next((ground.spans[j][0] - z for j in range(k + 1, len(all_)) if all_[j] == all_[k]), None)
            soon = f", again in {again:.1f} s" if again is not None and again < 2 * AGAIN_S else ""
            rows.append(f"{l['n']} {'ROOM ' if _roomy(ground, k) else ''}| rest {before:.1f} s before, {after:.1f} s after | {z - a:.1f} s | {all_.count(all_[k])}x{soon} | {_with_rests(l)}")
    return "\n".join(rows)


def _with_rests(line: dict) -> str:
    """The words of a line, and in them how long nobody sings."""
    chars = line["chars"]
    rests = {i: rest for i in range(1, len(chars)) if (rest := chars[i] - chars[i - 1] - VOICE_S) >= REST_S} if _letters(line) else {}
    out, i = [], 0
    for c in line["text"]:
        if not c.isspace():
            if i in rests:
                out.append(f"({rests[i]:.1f} s) ")
            i += 1
        out.append(c)
    return "".join(out)


def _roomy(ground: Ground, k: int) -> bool:
    """Whether a short call fits before a line, or in a rest inside it, at a place that is loud."""
    a, z = ground.spans[k]
    begins = [a, *(t for t, _ in _voices(ground.lines[k])[1:])]
    return ground.loud(a, z) and any(_between(ground, ground.before(t), t, "Say!", late=True) for t in begins)


def read(text: str) -> dict | None:
    """What a model has answered; None when it is no answer. {"sing": False} is one."""
    said = {m[1].upper(): m[2].strip().strip("\"'“”`*") for m in re.finditer(r"(?m)^[\s*`-]*(SING|LINE|WORDS|CALL|EAR|PRAISE|TIMES|WHY)\s*\**\s*:\s*\**\s*(.+)$", text, re.I)}
    if "SING" not in said:
        return None
    if not said["SING"].lower().startswith("y"):
        return {"sing": False, "why": said.get("WHY", "")[:120]}
    number = {k: int(m[0]) if (m := re.search(r"\d+", said.get(k, ""))) else None for k in ("LINE", "TIMES")}
    if number["LINE"] is None or not said.get("CALL"):
        return None
    calls = {k.lower(): re.sub(r"[^0-9A-Za-z가-힣\s!?~.,']", "", said.get(k, "")).strip() for k in ("CALL", "EAR", "PRAISE")}
    return {"sing": True, "line": number["LINE"], "words": said.get("WORDS", ""), **{k: v if 0 < len(bare(v)) <= MOST_CALL else "" for k, v in calls.items()},
            "times": min(TIMES, max(1, number["TIMES"] or 1)), "why": said.get("WHY", "")[:120]}


async def choose(track: dict, lines: list[dict], beats: dict, sheet: dict | None = None) -> dict | None:
    """The choice of a model that knows the song. It is kept with the words it was made for, so that a song is sung along in the same way every time."""
    ground = Ground(lines, beats)
    if not any(_roomy(ground, k) and a >= LATE * ground.duration for k, (a, _) in enumerate(ground.spans)):
        return None  # nobody need be asked: there is no room for a call
    words = zlib.crc32("\n".join(f"{l['n']} {l['text']}" for l in ground.lines).encode())
    file = songs.HEARD / f"{re.sub(r'[^\w-]', '_', track['id'])}-{words:08x}-sing.json"
    if file.is_file():
        return json.loads(file.read_text())
    ask = question(track, ground, sheet)
    for model in model_choice.pool("song"):
        chosen = await _asked(track, model, ask)
        if chosen and chosen["sing"] and not fit(chosen, lines, beats):  # it is told once what did not go
            again = f"{ask}\n\nYou chose line {chosen['line']}, \"{chosen['words']}\". She cannot do it there: {NO_ROOM} Choose another line that is marked ROOM and that a crowd would sing, or answer no."
            second = await _asked(track, model, again)
            chosen = second if second and (not second["sing"] or fit(second, lines, beats)) else {"sing": False, "why": f"no room at line {chosen['line']}"}
        if chosen:
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(json.dumps(chosen, ensure_ascii=False))
            return chosen
    return None


async def _asked(track: dict, model: str, ask: str) -> dict | None:
    t0, said, stop = time.monotonic(), [], threading.Event()
    try:
        await asyncio.wait_for(asyncio.to_thread(models.stream_model, model, PROMPT, ask, said.append, stop, 400, effort="none"), PLAN_S)
    except Exception as why:  # noqa: BLE001  the song goes on without it
        log.warning("%s: %s was stopped after %.1fs: %s", track.get("title"), model, time.monotonic() - t0, repr(why)[:160])
    finally:
        stop.set()
    if chosen := read("".join(said)):
        log.info("%s: %s after %.1fs: %s", track.get("title"), model, time.monotonic() - t0, json.dumps(chosen, ensure_ascii=False))
    return chosen


# ------------------------------------------------------------------ whether the song has room for it

def _part(line: dict, words: str) -> tuple[int, int] | None:
    """Where in a line some words are, as the numbers of their first and last letter; all of it when it is said in other words or its letters were not timed one by one."""
    letters = [c for c in line["text"] if not c.isspace()]
    whole = (0, len(line["chars"]) - 1)
    kept = [i for i, c in enumerate(letters) if bare(c)]
    at = "".join(bare(letters[i]) for i in kept).find(bare(words)) if bare(words) else -1
    if at < 0:
        return None
    if len(letters) != len(line["chars"]) or len("".join(bare(letters[i]) for i in kept)) != len(kept):
        return whole
    return kept[at], kept[at + len(bare(words)) - 1]


def _turn(ground: Ground, k: int, words: str) -> dict | None:
    """Line k as something that he sings: {k, n, t, end}; None when these words are not sung there."""
    line = ground.lines[k]
    part = _part(line, words)
    if part is None:
        return None
    a, z = line["chars"][part[0]], line["chars"][part[1]] + VOICE_S
    if not 0.45 <= z - a <= LONGEST_S or not ground.voiced(a, z):
        return None
    return {"k": k, "n": line["n"], "t": a, "end": z, "chars": list(part)}


def _between(ground: Ground, a: float, z: float, call: str, late: bool) -> tuple[float, float] | None:
    """When she calls between two moments in which somebody sings: from a beat on, the last or the first that leaves enough time to read it."""
    if not call:
        return None
    fits = [b for b in ground.on(a, z) if b + need(call) <= z + 0.03]
    return (at := fits[-1 if late else 0], at + need(call)) if fits else None


def _moment(ground: Ground, chosen: dict, first: dict) -> dict | None:
    """The whole moment when he sings from this line on, or None when there is no room for it."""
    call = _between(ground, ground.before(first["t"]), first["t"], chosen["call"], late=True)
    if call is None:
        return None
    calls, turns, steps = [(*call, chosen["call"])], [first], [{"t": call[0], "do": "call"}]

    def out(turn: dict, least: float) -> bool:
        """She holds the microphone out on the last beat before he begins, or the first on which she can."""
        fits = ground.on(least, turn["t"] - 0.2) or ground.on(least, turn["t"] + 0.45)[:1]
        if fits:
            steps.append({"t": fits[-1], "do": "out"})
        return bool(fits)

    if not out(first, call[0] + 0.3):
        return None
    while True:
        last = turns[-1]
        again = None
        if len(turns) < chosen["times"]:
            again = next((t for k in range(last["k"] + 1, len(ground.lines)) if ground.spans[k][0] <= last["end"] + AGAIN_S and (t := _turn(ground, k, chosen["words"])) and ground.loud(t["t"], t["end"])), None)
            if again and again["end"] - call[0] > MOST_S:
                again = None
        if again or len(turns) == 1:  # after the last of several he is praised
            free = ground.after(last["end"])
            heard = _between(ground, last["end"], free if again else free - SHOUT_S, chosen["ear"], late=False)
            if heard:
                calls.append((*heard, chosen["ear"]))
                steps.append({"t": heard[0], "do": "ear"})
        if not again:
            break
        if steps[-1]["do"] == "out" and again["t"] - last["end"] > ARM_S and (rest := ground.on(last["end"] - 0.05, again["t"] - 1.2)):
            steps.append({"t": rest[0], "do": "front"})  # nobody holds out an arm for so long
        if not out(again, max(steps[-1]["t"] + 0.3, last["end"] - 0.1)):
            break
        turns.append(again)
    # she is delighted, on the first beat on which he has sung and she has nothing else to do
    asked = steps[-1]["do"] == "ear"
    glad = next(iter(ground.on((calls[-1][1] + SHOUT_S - 0.3) if asked else turns[-1]["end"] - 0.05, ground.duration)), None)
    if glad is None:
        return None
    steps.append({"t": glad, "do": "joy"})
    if chosen["praise"] and glad >= turns[-1]["end"] - 0.06 and glad + need(chosen["praise"]) <= ground.after(glad) + 0.03:
        calls.append((glad, glad + need(chosen["praise"]), chosen["praise"]))
    beat = 60 / (ground.b.get("tempo") or 110)
    rest = ground.on(glad + max(1.1, 2 * beat) - 0.05, ground.duration)
    comes = ground.on(call[0] - max(1.5, 2 * beat) - 0.1, call[0] - 0.5)
    if not rest or not comes:
        return None
    steps = [{"t": comes[0], "do": "front"}, *steps, {"t": rest[0], "do": "back"}]
    return {"from": comes[0], "till": rest[0], "words": chosen["words"], "turns": [{**t, "t": round(t["t"], 3), "end": round(t["end"], 3)} for t in turns], "steps": steps,
            "calls": [{"n": CALLS - i, "t": a, "end": round(z, 3), "text": text} for i, (a, z, text) in enumerate(calls)]}


def fit(chosen: dict | None, lines: list[dict], beats: dict) -> dict | None:
    """The moment as the page performs it, on the beats of this recording, or None. The words are the model's choice; where the same words are sung more than once
    late in the song, the place with the most room for her calls is taken, and among equals the one that the model has named."""
    if not chosen or not chosen.get("sing") or not chosen.get("call") or not beats.get("energy"):
        return None
    ground = Ground(lines, beats)
    if len(ground.beats) < 32:
        return None
    named = next((k for k, l in enumerate(ground.lines) if l["n"] == chosen["line"]), None)
    if named is None or _part(ground.lines[named], chosen["words"]) is None:
        return None  # it has made up a line
    if bare(chosen["call"]) in bare(chosen["words"]):
        return None  # nobody could tell her call from the line
    best, most = None, 0.0
    for k in range(len(ground.lines)):
        turn = _turn(ground, k, chosen["words"])
        if turn is None or turn["t"] < LATE * ground.duration or not ground.loud(turn["t"], turn["end"]):
            continue
        if moment := _moment(ground, chosen, turn):
            worth = 2.0 * len(moment["calls"]) + 1.5 * min(len(moment["turns"]), chosen["times"]) + (0.8 if k == named else 0.0) - 0.01 * abs(k - named)
            if worth > most:
                best, most = moment, worth
    return best


# ------------------------------------------------------------------ what goes to the page, and to the gateway

def cues(moment: dict, sheet: dict | None) -> dict[str, str]:
    """Her calls as lettering: in the matter of the song, but in a hand and a colour of her own, and a little askew, as nothing that is sung. Name -> cue."""
    law = type_direction.letters_line(sheet)
    kind = " ".join(filter(None, ((sheet or {}).get("TYPE", ""), (sheet or {}).get("STYLE", ""))))
    hand = HANDS[1 if type_direction.faces(kind) == HANDS[0] else 0]
    out = {}
    for i, call in enumerate(moment["calls"]):
        font, weight = hand[not re.search(r"[^\x00-\u024f\u2000-\u206f]", call["text"])]
        words = " ".join(f'<b turn="{-7 if i % 2 == 0 else 5}">{html.escape(w)}</b>' for w in call["text"].split())
        out[f"call{i}"] = f'<cue layer="letters" line="{call["n"]}" font="{font}" weight="{weight}" matter="{law.get("matter") or "paper"}" set="fill" color="2" in="" hold="" out="">{words}</cue>'
    return out


def asked(cue: str, text: str, turn: dict) -> str:
    """The line that he is to sing: his words large and in the colour in which they fill, whatever else is in it small."""
    first, last = turn["chars"]
    out, i = [], 0
    for word in type_direction.phrases(text):
        his = i <= last and i + len(word) > first
        out.append(f'<b size="{1 if his else 0.42}"{" color=" + chr(34) + "2" + chr(34) if his else ""}>{html.escape(word)}</b>')
        i += len(word)
    return f"{type_direction.TAG.match(cue)[0]}{' '.join(out)}</cue>"


def told(moment: dict, text: dict[int, str]) -> dict:
    """What the gateway has to know to take what he sings for no request."""
    return {"from": moment["from"], "till": moment["till"], "words": moment["words"], "lines": list(dict.fromkeys(text[t["n"]] for t in moment["turns"])), "calls": [c["text"] for c in moment["calls"]]}
