"""Writes the recording of a song as the stage would send it, without a server: its measurements, its place and its lines. film.mjs, taketest.mjs and
others play it. The place comes from a model, from a file with what a model once wrote, or from the rules.
  python3 tools/stage/takes.py <songs.json> <track id> <out.jsonl> [--model datamaker/bunker-flash] [--rule] --said folder [--blind] [--korean file]"""
import argparse
import asyncio
import hashlib
import json
import re
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parents[2] / "backend"
sys.path[:0] = [str(HERE), str(HERE / "stage")]
import glyphs  # noqa: E402
import sing_along  # noqa: E402
import song_concept  # noqa: E402
import song_space  # noqa: E402
import type_direction  # noqa: E402
from cues import with_attr  # noqa: E402

args = argparse.ArgumentParser()
args.add_argument("songs"), args.add_argument("id"), args.add_argument("out")
args.add_argument("--model", default="datamaker/bunker-flash"), args.add_argument("--rule", action="store_true")
args.add_argument("--said", required=True), args.add_argument("--blind", action="store_true"), args.add_argument("--korean")
args.add_argument("--along", action="store_true", help="with the moment in which she wants him to sing, if the song has one")
a = args.parse_args()
song = next(s for s in json.loads(Path(a.songs).read_text()) if s["id"] == a.id)
kept = song_concept.KEPT / f"{song_concept._named(song)}-concept.json"
sheet = json.loads(kept.read_text()) if kept.is_file() else {}
lines, b = song["lyrics"], song["beats"]
text = {l["n"]: l["text"] for l in lines}
sections = []
for start, end in zip(b["sections"], [*b["sections"][1:], b["duration"]]):
    level = b["energy"][int(start * b["fps"]): int(end * b["fps"])] or [0.5]
    sections.append({"start": start, "end": end, "energy": sum(level) / len(level), "lines": [l["n"] for l in lines if start - 0.6 <= l["t"] < end - 0.6]})
scenes = song_space.scenes_of(sections, text, lines)
ink, palette = song_space.colours(sheet, hashlib.sha1(f"{song['title']}{song.get('artist')}".encode()).digest())
folder = Path(a.said)  # keeps what the models have said, so that the page can be changed without asking again
folder.mkdir(parents=True, exist_ok=True)


def told(name: str, ask) -> str:
    file = folder / name
    if not file.is_file():
        t0 = time.monotonic()
        file.write_text(ask())
        print(f"{name}: {time.monotonic() - t0:.1f} s")
    return file.read_text()


def ask(system: str, question: str, model: str, stop) -> str:
    """Asks a model, or takes what one has said to the same question before."""
    name = "journey" if system == song_space.JOURNEY else re.search(r"YOUR SCENE, (S\d+)", question)[1].lower()
    return told(f"{name}{'' if model == a.model else '-spare'}.txt", lambda: song_space.write(system, question, model, stop))


async def written() -> list[dict]:
    seen = None if a.blind else song_concept.course(song, scenes, palette, a.model)
    about = f'The song: "{song["title"]}" by {song.get("artist")}, {round(song["tempo"])} BPM, {song["duration"]:.0f} s'
    journey, plans = song_space.by_rule(song, scenes, sheet, sheet.get("GENRE", "").split(" ")[0].lower(), text)
    if a.rule:
        return song_space.chain([], list(zip(scenes, journey["scenes"], plans)))
    made = {}
    async for journey, made in song_space.described(about, scenes, text, sheet, ink, palette, seen=seen, past=[], wishes="", model=a.model, ask=ask):
        pass
    if by_rule := [k for k in range(len(scenes)) if k not in made]:
        print(f"by rule: {by_rule}")
    return song_space.chain([], [(scenes[k], journey["scenes"][k], made.get(k, plan)) for k, plan in enumerate(plans)])


along = sing_along.fit(asyncio.run(sing_along.choose(song, lines, b, sheet)), lines, b) if a.along else None
plan = {"ink": ink, "palette": palette, "scenes": asyncio.run(written())}
rows = [{"type": "moment", "id": 1}, {"type": "data", "key": "music", "value": {k: song[k] for k in ("id", "title", "artist", "tempo", "duration", "url", "beats", "lyrics") if k in song} | {"along": along}},
        {"type": "data", "key": "space", "value": {"id": song["id"], **plan}}]
korean = json.loads(Path(a.korean).read_text()) if a.korean else {}
if lines and lines[0]["t"] > 4:
    cue, shapes = type_direction.ready(with_attr(with_attr(type_direction.title(song, sheet), "id", "title"), "line", "-1"))
    rows += [shapes, {"type": "cue", "stream": "song", "seq": 0, "xml": cue}]
for name, cue in (sing_along.cues(along, sheet) if along else {}).items():
    cue, shapes = type_direction.ready(with_attr(cue, "id", name))
    rows += [shapes, {"type": "cue", "stream": "song", "seq": 0, "xml": cue}]
turns = {t["n"]: t for t in along["turns"]} if along else {}
for k, s in enumerate(sections):
    for n in s["lines"]:
        cues = [(f"l{n}", type_direction.verse(n, text[n], sheet, s["energy"], act=next((l["act"] for c in plan["scenes"] if (l := c["lines"].get(str(n))) and "act" in l), None), song=text))]
        if n in turns:
            cues = [(f"l{n}", sing_along.asked(cues[0][1], text[n], turns[n]))]
        if str(n) in korean:
            cues.append((f"l{n}-ko", type_direction.below(korean[str(n)])))
        for name, cue in cues:
            cue, shapes = type_direction.ready(with_attr(with_attr(cue, "id", name), "line", str(n)))
            if shapes:
                rows.append(shapes)
            rows.append({"type": "cue", "stream": "song", "seq": 0, "xml": cue})
Path(a.out).write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in rows))
for c in plan["scenes"]:
    print(c["t"], "hook" if c["hook"] else "", c.get("idea", "")[:110], "|", c["link"], c["thing"] or "", "from", c["entry"] or "", "|", c["move"], [x["form"] + " " + x["how"] for x in c["set"]], c["words"])
