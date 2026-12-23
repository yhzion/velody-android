"""What kind of music a song is, as its recording sounds: genre, mood, dance and voice, without any language model.

palate.py hears 519 styles of record shops in it; here they become the few genres that the stage knows. Several styles mean something else in
another language: what a Japanese record shop calls kayōkyoku or enka is trot when it is sung in Korean, and its world folk is gugak.

    async for told in of(track, beats): track["taste"] = told        # after a second, and again, better, from the whole song
    genre(track)                                                     # "trot", or None as long as nothing has been heard

    track["taste"] = {
      "genre": [["trot", 0.71], ["ballad", 0.1], ...],               # keys of GENRES, the likeliest first, together 1 at most
      "style": [["enka", 0.52], ["disco", 0.2], ...],                # finer: salsa, bachata, house, techno, dubstep, dancehall, swing, ...
      "mood": {"valence": 0.6, "arousal": 0.7, "words": ["happy", "energetic", "love"]},   # 0 is sad or calm, 1 glad or wild
      "dance": 0.61, "acoustic": 0.45, "electronic": 0.09,           # 0 to 1
      "voice": "female",                                             # female, male, mixed or none
      "rap": 0.02,                                                   # near 1: it is rapped more than sung
      "energy": [0.4, 0.8, ...],                                     # of every section of the ear; it follows the measurements
      "sections": [{"start": 0.0, "end": 14.2, "energy": 0.4, "valence": 0.5, "arousal": 0.3, "dance": 0.2, "voice": "none"}, ...],
      "from": "part" or "whole"}                                     # what has been heard of it
"""
from __future__ import annotations

import asyncio
import json
import logging
import math
import re
import time
from collections.abc import AsyncIterator, Awaitable, Callable
from functools import cache
from pathlib import Path

import songs

log = logging.getLogger("taste")
GENRES = ("kpop", "ballad", "trot", "gugak", "citypop", "jpop", "pop", "rock", "metal", "punk", "indie", "folk", "country", "hiphop", "rnb", "funk", "edm",
          "synthwave", "ambient", "jazz", "blues", "classical", "latin", "reggae", "children",
          "soundtrack", "carol")  # these two are known from what is written about a song; nobody hears them
PART_S = 20  # so much of a song is enough for a first answer
INSIDE = 0.3  # and that far in it has shown what it is; its first seconds often are only an intro
PATIENCE_S = 30.0

# What a style of the record shops is here: the first pattern that is found in "Family---Style" counts. Names with a star are none of
# GENRES: what they are depends on the language, see SUNG_IN.
STYLES: tuple[tuple[str, dict[str, float]], ...] = (
    ("Pop---K-pop", {"kpop": 1}), ("Pop---J-pop", {"jpop": 1}), ("J-Rock", {"jpop": .8, "rock": .3}), ("Pop---City Pop", {"citypop": 1}), ("Pop---Enka", {"trot": 1}),
    ("Kayōkyoku", {"*kayo": 1}), ("Pop---Ballad", {"ballad": 1}), ("Pop---Indie Pop", {"indie": 1}),
    ("Pop---Chanson", {"*old": .6}), ("Pop---(Schlager|Levenslied|Light Music)|Luk Thung|Nhạc Vàng|Canzone Napoletana|Laïkó|Dangdut|Copla", {"*old": 1}),
    ("Pop---Vocal", {"ballad": .3, "jazz": .2}), ("Pop---(Karaoke|Novelty|Parody|Break-In)", {}), ("Pop---Bollywood", {"pop": .5}), ("^Pop---|Dance-pop", {"pop": 1}),
    ("Contemporary R&B|Neo Soul|---Soul$|Rhythm & Blues|RnB/Swing|New Jack Swing|Swingbeat|UK Street Soul|Gospel", {"rnb": 1}),
    ("^Funk / Soul---Psychedelic", {"funk": .3, "rock": .3}), ("Italo-Disco|Chillwave", {"synthwave": .6}),
    ("^Funk / Soul|Disco(?! Polo)|Hi NRG|Freestyle|Jazz-Funk", {"funk": 1}), ("Hip Hop---Instrumental", {"ambient": .6, "hiphop": .4}), ("^Hip Hop---|Electronic---(Hip Hop|Trip Hop|Grime)", {"hiphop": 1}),
    ("Synthwave|Vaporwave|Darkwave|Berlin-School", {"synthwave": 1}), ("---Synth-pop|---New Wave", {"synthwave": .45, "pop": .3}),
    ("---(Ambient|Dark Ambient|Drone|New Age|Modern Classical|Downtempo)$", {"ambient": 1}),
    ("Electronic---(Experimental|Abstract|Noise|Musique Concrète|Electroacoustic|Sound Collage|Harsh Noise Wall|Leftfield|IDM)", {"ambient": .4}),
    ("Electronic---(Latin|Neofolk|Industrial)", {}), ("Electronic---Dub$", {"reggae": .6}), ("^Electronic---", {"edm": 1}),
    ("Bossa ?[Nn]ova|Latin Jazz|Afro-Cuban", {"latin": .7, "jazz": .5}), ("^Latin---|Flamenco|Fado|Andean|Chacarera|Pasodoble", {"latin": 1}),
    ("^Reggae---|Rock---Ska", {"reggae": 1}), ("Jazz---Easy Listening|Rock---Lounge", {"jazz": .3}), ("^Jazz---(Free|Avant)", {"jazz": .6}), ("^Jazz---", {"jazz": 1}),
    ("^Blues---|Blues Rock", {"blues": 1}), ("^Classical---|^Brass", {"classical": 1}), ("Stage & Screen---(Score|Soundtrack|Theme)", {"classical": .3}),
    ("^Children's", {"children": 1}), ("^Non-Music|^Stage", {}), ("---(Country|Bluegrass|Honky Tonk|Hillbilly|Western Swing|Cajun|Appalachian Music)$", {"country": 1}),
    ("Country Rock", {"country": .7, "rock": .4}), ("Southern Rock", {"country": .4, "rock": .6}), ("---Folk$|Celtic|Folk Rock|Rock---Acoustic|Sea Shanties|Neofolk", {"folk": 1}), ("^Folk, World", {"*world": 1}),
    ("Rock---.*(Metal|Thrash|Deathcore|Grindcore|Goregrind|Pornogrind)", {"metal": 1}), ("Rock---.*(Punk|Hardcore|Oi$|Crust|Power Violence|Emo)", {"punk": 1}),
    ("Rock---(Indie Rock|Dream Pop|Shoegaze|Lo-Fi|Jangle Pop|Brit Pop|Post Rock|Math Rock)", {"indie": 1}), ("Rock---Alternative Rock", {"indie": .5, "rock": .6}),
    ("Rock---Pop Rock", {"rock": .5, "pop": .4}), ("Rock---Doo Wop", {"rnb": .6}), ("^Rock---", {"rock": 1}))
SUNG_IN: dict[str, dict[str, dict[str, float]]] = {
    "ko": {"*kayo": {"trot": .8, "ballad": .1}, "*old": {"trot": 1}, "*world": {"gugak": 1}, "folk": {"folk": .5, "gugak": .5}, "pop": {"kpop": .9}, "jpop": {"kpop": .6}},
    "ja": {"*kayo": {"citypop": .5, "jpop": .5}, "*old": {"trot": .4, "jpop": .4}, "*world": {"folk": 1}, "pop": {"jpop": .9}, "kpop": {"jpop": .9}},
    "": {"*kayo": {"citypop": .5, "trot": .3}, "*old": {"pop": .5}, "*world": {"folk": .7}}}
MORE = 0.2  # kin styles are heard together: how much several of them say beyond the clearest one. Pop alone has no clear one
SLOW = 0.5
GUITAR = ("Rock---Acoustic", "Rock---Folk Rock", "Rock---Soft Rock", "Pop---Vocal", "Pop---Ballad")  # with these Korean folk is a singer's, not gugak
NO_MOOD = {"action", "adventure", "advertising", "background", "ballad", "children", "christmas", "commercial", "corporate", "documentary", "film", "game", "holiday",
           "melodic", "movie", "nature", "soundscape", "sport", "summer", "trailer", "travel"}  # what the network calls a mood and is none


@cache
def _shares(style: str) -> dict[str, float]:
    return next((share for pattern, share in STYLES if re.search(pattern, style)), {})


def genres(styles: dict[str, float], tongue: str, dance: float = 1.0) -> list[list]:
    """[[key of GENRES, how likely], ...], the likeliest first, of a recording in which these styles are heard, sung in this language."""
    signs: dict[str, list[float]] = {}
    for style, p in styles.items():
        for name, share in _shares(style).items():
            for key, part in SUNG_IN[tongue].get(name, {name: 1.0}).items():
                signs.setdefault(key, []).append(min(p * share * part, 0.999))
    likely = {}
    for key, ps in signs.items():
        any_of = 1 - math.prod(1 - p for p in ps)
        likely[key] = any_of if key == "pop" else max(ps) + MORE * (any_of - max(ps))
    if tongue == "ko":
        # the shops call every Korean song k-pop; one that nobody can dance to is a ballad, if anything of that is heard
        slow = SLOW * (1 - dance) * likely.get("kpop", 0) if likely.get("ballad", 0) > 0.1 else 0
        likely |= {"kpop": likely.get("kpop", 0) - slow, "ballad": min(1.0, likely.get("ballad", 0) + slow)}
        likely["folk"] = min(1.0, likely.get("folk", 0) * (1 + 2 * max(styles.get(s, 0) for s in GUITAR)))
    total = max(1.0, sum(likely.values()))
    return sorted(([key, round(p / total, 3)] for key, p in likely.items() if p > 0), key=lambda g: -g[1])


def tongue(track: dict) -> str:
    """The language of a song by its letters: "ko", "ja", or "" for any other."""
    text = " ".join([track.get("title", ""), track.get("artist", ""), *(l["text"] for l in track.get("lyrics") or [])])
    korean, japanese = len(re.findall("[가-힣]", text)), len(re.findall("[ぁ-ヿ]", text))
    return "ko" if korean > max(1, japanese) else "ja" if japanese > 1 or re.search("[一-鿿]{2}", text) else ""


def _mean(values: list[float]) -> float:
    return round(sum(values) / len(values), 2) if values else 0.0


def _voice(steps: dict[str, list[float]]) -> str:
    """Whose voice it is; the moments in which it is clear count."""
    sung = [(v, f) for v, f in zip(steps["voice"], steps["female"]) if v > 0.5]
    if len(sung) < 0.25 * len(steps["voice"]):
        return "none"
    female = sum(v * f for v, f in sung) / sum(v for v, _ in sung)
    return "female" if female > 0.58 else "male" if female < 0.45 else "mixed"


def record(heard: dict, track: dict, beats: dict | None = None) -> dict:
    """What the stage gets, from what palate.py has heard and, if it is there already, what the ear has measured."""
    steps, styles = heard["steps"], heard["styles"]
    out = {"genre": genres(styles, tongue(track), _mean(steps["dance"]))[:5], "style": [[name.split("---")[1].lower(), p] for name, p in sorted(styles.items(), key=lambda s: -s[1])[:8]],
           "mood": {"valence": _mean(steps["valence"]), "arousal": _mean(steps["arousal"]), "words": [w for w in heard["words"] if w not in NO_MOOD][:3]},
           "dance": _mean(steps["dance"]), "acoustic": _mean(steps["acoustic"]), "electronic": _mean(steps["electronic"]), "voice": _voice(steps),
           "rap": round(max((p for name, p in styles.items() if re.search("^Hip Hop---(?!Instrumental|Turntablism|Beatbox)|Pop Rap", name)), default=0.0), 2),
           "from": heard["from"]}
    if beats and heard["from"] == "whole":
        out["sections"] = []
        for start, end in zip(beats["sections"], [*beats["sections"][1:], beats["duration"]]):
            part = {k: v[int(start / heard["every"]): max(int(start / heard["every"]) + 1, round(end / heard["every"]))] or v[-1:] for k, v in steps.items()}
            level = beats["energy"][int(start * beats["fps"]): int(end * beats["fps"])]
            out["sections"].append({"start": start, "end": end, "energy": _mean(level), **{k: _mean(part[k]) for k in ("valence", "arousal", "dance")}, "voice": _voice(part)})
        out["energy"] = [s["energy"] for s in out["sections"]]
    return out


def genre(track: dict) -> str | None:
    found = (track.get("taste") or {}).get("genre")
    return found[0][0] if found else None


# ------------------------------------------------------------------ hearing it

palate = songs.Resident(Path.home() / ".local/share/velody/palate", "palate.py")


def _file(track: dict) -> Path:
    return songs.HEARD / f"{re.sub(r'[^\w-]', '_', track['id'])}-taste.json"


async def _heard(audio: str, part: list[float] | None) -> dict:
    async for answer in palate.ask("styles", PATIENCE_S, audio=audio, part=part):
        return {**answer, "from": "part" if part else "whole"}
    raise RuntimeError("no answer")


async def of(track: dict, beats: Callable[[], Awaitable[dict]], singing: Awaitable | None = None) -> AsyncIterator[dict]:
    """The taste of a track: soon, from a part of it; then from the whole; then with its sections, when `beats` has measured them. A song that has
    been heard before has it at once. `singing` ends when the recording of a song of her own is complete. Nothing comes when it cannot be heard."""
    file, t0 = _file(track), time.monotonic()
    try:
        if file.is_file():
            heard = json.loads(file.read_text())
        else:
            audio = track.get("path") or track["url"]
            inside = 0.0 if singing else max(0.0, INSIDE * ((track.get("duration_ms") or 0) / 1000 - PART_S))
            heard = await _heard(str(Path(audio).with_suffix(".wav")) if singing else audio, [inside, PART_S])
            yield (first := record(heard, track))
            log.info("%s sounds like %s after %.1fs", track["title"], first["genre"][:3], time.monotonic() - t0)
            if singing:
                await asyncio.wait([singing])
            heard = await _heard(audio, None)
            file.parent.mkdir(exist_ok=True)
            file.write_text(json.dumps(heard, ensure_ascii=False))
        yield (told := record(heard, track))
        log.info("%s is %s, %s voice, dance %.2f, after %.1fs", track["title"], told["genre"][:3], told["voice"], told["dance"], time.monotonic() - t0)
        yield record(heard, track, await beats())
    except Exception as why:  # noqa: BLE001  whatever it was, the song goes on without it
        log.warning("%s: nobody knows how it sounds: %s", track["title"], repr(why)[:200])
