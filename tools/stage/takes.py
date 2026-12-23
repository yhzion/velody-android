"""Writes the recording of a song as the stage would send it, without a server: its measurements, its place and its lines. film.mjs, taketest.mjs and
others play it. The place comes from a model, from a file with what a model once wrote, or from the rules.
  python3 tools/stage/takes.py <songs.json> <track id> <out.jsonl> [--model datamaker/bunker-flash] [--hands model] --said folder [--blind] [--korean file]"""
import argparse
import json
import re
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parents[2] / "backend"
sys.path[:0] = [str(HERE), str(HERE / "stage")]
import glyphs  # noqa: E402
import song_concept  # noqa: E402
import song_space  # noqa: E402
import type_direction  # noqa: E402
from cues import with_attr  # noqa: E402

args = argparse.ArgumentParser()
args.add_argument("songs"), args.add_argument("id"), args.add_argument("out")
args.add_argument("--model", default="datamaker/bunker-flash"), args.add_argument("--hands", default="datamaker/bunker-flash")
args.add_argument("--said", required=True), args.add_argument("--blind", action="store_true"), args.add_argument("--korean")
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
ink, palette = sheet.get("INK", "#f4f1ea").lower(), [c.lower() for c in sheet.get("PALETTE", "#101418 #2a3a44 #8a5a3a #d8c8a8 #f4f1ea").split()]
folder = Path(a.said)  # keeps what the models have said, so that the page can be changed without asking again
folder.mkdir(parents=True, exist_ok=True)


def told(name: str, ask) -> str:
    file = folder / name
    if not file.is_file():
        t0 = time.monotonic()
        file.write_text(ask())
        print(f"{name}: {time.monotonic() - t0:.1f} s")
    return file.read_text()


seen = None if a.blind else song_concept.course(song, scenes, a.model)
about = f'The song: "{song["title"]}" by {song.get("artist")}, {round(song["tempo"])} BPM, {song["duration"]:.0f} s'
journey = song_space.read_journey(told("journey.txt", lambda: song_space.write(song_space.JOURNEY, song_space.journey_prompt(about, scenes, text, sheet, seen, []), a.model, threading.Event())), scenes)
with ThreadPoolExecutor(12) as pool:
    said = list(pool.map(lambda k: told(f"s{k}.txt", lambda: song_space.write(song_space.system_of(ink), song_space.scene_prompt(journey, k, scenes[k], text, ink, palette), a.hands, threading.Event())), range(len(scenes))))
written = [song_space.whole(song_space.read_scene(one), ink, palette) for one in said]
if missing := [k for k, w in enumerate(written) if not w]:
    sys.exit(f"no place was written for {missing}")
plan = {"ink": ink, "palette": palette, "scenes": song_space.chain(scenes, journey, written)}
rows = [{"type": "moment", "id": 1}, {"type": "data", "key": "music", "value": {k: song[k] for k in ("id", "title", "artist", "tempo", "duration", "url", "beats", "lyrics") if k in song}},
        {"type": "space", "id": song["id"], "from": 0, "plan": plan}]
korean = json.loads(Path(a.korean).read_text()) if a.korean else {}
for k, s in enumerate(sections):
    for n in s["lines"]:
        cues = [(f"l{n}", type_direction.verse(n, text[n], sheet, s["energy"], act=next((l["act"] for c in plan["scenes"] if (l := c["lines"].get(str(n))) and "act" in l), None), song=text))]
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
