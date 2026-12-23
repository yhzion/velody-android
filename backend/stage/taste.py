"""What kind of music a song is, as its recording sounds: genre, mood, dance and voice, without any language model.

palate.py hears it, in a process of its own; here it becomes one record for everybody who makes something of the song.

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
import re
import time
from collections.abc import AsyncIterator, Awaitable, Callable
from pathlib import Path

import songs

log = logging.getLogger("taste")
GENRES = ("kpop", "ballad", "trot", "gugak", "citypop", "jpop", "pop", "rock", "metal", "punk", "indie", "folk", "country", "hiphop", "rnb", "funk", "edm",
          "synthwave", "ambient", "jazz", "blues", "classical", "latin", "reggae", "children",
          "soundtrack", "carol")  # these two are known from what is written about a song; nobody hears them
PART_S = 15  # so much of a song is enough for a first answer
INSIDE = 0.3  # and that far in it has shown what it is; its first seconds often are only an intro
PATIENCE_S = 30.0

RARE = 0.1  # how much of it is left when a genre is heard in a song of another language
ELSEWHERE: dict[str | None, tuple[str, ...]] = {"ko": ("jpop", "pop", "country"), "ja": ("kpop", "gugak", "pop", "country"), "": ("gugak", "jpop", "kpop", "trot")}  # by the language of the song
NO_MOOD = {"action", "adventure", "advertising", "background", "ballad", "children", "christmas", "commercial", "corporate", "documentary", "film", "game", "holiday",
           "melodic", "movie", "nature", "soundscape", "sport", "summer", "trailer", "travel"}  # what the network calls a mood and is none


def genres(heard: dict[str, float], tongue: str | None) -> list[list]:
    """[[key of GENRES, how likely], ...], the likeliest first: what is heard, and what is known of the words."""
    likely = {key: p * (RARE if key in ELSEWHERE.get(tongue, ()) else 1) for key, p in heard.items()}
    total = sum(likely.values()) or 1
    return sorted(([key, round(p / total, 3)] for key, p in likely.items()), key=lambda g: -g[1])


def tongue(track: dict) -> str | None:
    """The language of a song by its letters: "ko", "ja", "" for any other; None when only a name in Latin letters is known."""
    words = [l["text"] for l in track.get("lyrics") or []]
    text = " ".join([track.get("title", ""), track.get("artist", ""), *words])
    korean, japanese = len(re.findall("[가-힣]", text)), len(re.findall("[ぁ-ヿ]", text))
    return "ko" if korean > max(1, japanese) else "ja" if japanese > 1 or re.search("[一-鿿]{2}", text) else "" if words else None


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
    out = {"genre": genres(heard["genre"], tongue(track))[:5], "style": [[name.split("---")[1].lower(), p] for name, p in sorted(styles.items(), key=lambda s: -s[1])[:8]],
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
    """The taste of a track: soon, from a part of it; then from the whole and with its sections, when `beats` has measured them, because the ear
    needs the machine first. A song that has been heard before has it at once. `singing` ends when the recording of a song of her own is complete.
    Nothing comes when it cannot be heard."""
    file, t0 = _file(track), time.monotonic()
    try:
        heard = json.loads(file.read_text()) if file.is_file() else None
        if not heard:
            audio = track.get("path") or track["url"]
            inside = 0.0 if singing else max(0.0, INSIDE * ((track.get("duration_ms") or 0) / 1000 - PART_S))
            heard = await _heard(str(Path(audio).with_suffix(".wav")) if singing else audio, [inside, PART_S])
        yield (told := record(heard, track))
        log.info("%s sounds like %s after %.1fs", track["title"], told["genre"][:3], time.monotonic() - t0)
        if singing:
            await asyncio.wait([singing])
        measured = await beats()
        if heard["from"] == "part":
            heard = await _heard(audio, None)
            file.parent.mkdir(exist_ok=True)
            file.write_text(json.dumps(heard, ensure_ascii=False))
        yield (told := record(heard, track, measured))
        log.info("%s is %s, %s voice, dance %.2f, after %.1fs", track["title"], told["genre"][:3], told["voice"], told["dance"], time.monotonic() - t0)
    except Exception as why:  # noqa: BLE001  whatever it was, the song goes on without it
        log.warning("%s: nobody knows how it sounds: %s", track["title"], repr(why)[:200])
