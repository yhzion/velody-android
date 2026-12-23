"""Takes the recording of a song and sets its lines as bodies, the way the server would now: for looking at and measuring real songs
without asking a model again.
  python3 tools/stage/letterize.py <recording.jsonl> <out.jsonl> [--letters "matter=paper gravity=down acts=blow jamo why=..."]
                                   [--type "serif, quiet"] [--hands cues.txt] [--bare]
--hands: lines that somebody wrote, one <cue line="n" layer="letters" ...> each; they take the place of the rules' ones.
--bare: without the pictures and drawings that belonged to single lines."""
import argparse
import json
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "backend/stage"))
import type_direction
from cues import CueParser, attr, spot, with_attr, words

args = argparse.ArgumentParser()
args.add_argument("recording")
args.add_argument("out")
args.add_argument("--letters", default="")
args.add_argument("--type", default="")
args.add_argument("--hands")
args.add_argument("--bare", action="store_true")
o = args.parse_args()
rows = [json.loads(l) for l in open(o.recording) if l.strip()]
music = [r["value"] for r in rows if r["type"] == "data" and r["key"] == "music"][-1]
lines, beats = music["lyrics"], music["beats"]
song = {k: l["text"] for k, l in enumerate(lines)}
hands = {int(attr(c, "line")): c for c in CueParser().feed(Path(o.hands).read_text())} if o.hands else {}
for n in [n for n, c in hands.items() if n not in song or re.sub(r"[\s\W]", "", words(type_direction.typed(c))) != re.sub(r"[\s\W]", "", song[n])]:
    print("other words, so the rules set line", n, words(hands.pop(n)))
sheet = {"LETTERS": o.letters, "TYPE": o.type}
starts = beats["sections"]


def section_of(t: float) -> int:
    return max((k for k, s in enumerate(starts) if s <= t + 0.6), default=0)


def loud(k: int) -> float:
    a, b = starts[k], starts[k + 1] if k + 1 < len(starts) else beats["duration"]
    level = beats["energy"][int(a * beats["fps"]): int(b * beats["fps"])]
    return sum(level) / len(level) if level else 0.5


places = {}
out = []
for r in rows:
    cue = r.get("xml", "") if r["type"] == "cue" else ""
    if cue and attr(cue, "line") is not None:
        places[int(attr(cue, "line"))] = attr(cue, "place")
        continue
    if o.bare and re.fullmatch(r"l\d+-x|m\d+", attr(cue, "id") or "") or attr(cue, "id") == "lead" and o.bare:
        continue
    out.append(r)
first = next(i for i, r in enumerate(out) if r["type"] == "data" and r["key"] == "music")
made = []
for n, l in enumerate(lines):
    k = section_of(l["t"])
    cue = hands.get(n) or type_direction.plain(n, l["text"], sheet, loud(k), before=song.get(n - 1, ""), song=song, section=k)
    until = min(l["end"] + 1.2, lines[n + 1]["t"] - 0.12) if n + 1 < len(lines) else l["end"] + 1.2
    place = attr(cue, "place") or places.get(n) or spot((0.06, (0.1, 0.42, 0.24)[n % 3], 0.88, 0.3))
    for name, value in (("id", f"l{n}"), ("line", str(n)), ("place", place), ("at", f"t:{max(0, l['t'] - 0.55):.2f}"), ("until", f"t:{until:.2f}")):
        cue = with_attr(cue, name, value)
    cue, shapes = type_direction.outlines(type_direction.typed(cue))
    dt = max(0.0, l["t"] - 12)
    if shapes:
        made.append({"dt": dt, "type": "data", "key": f"glyphs l{n}", "value": shapes})
    made.append({"dt": dt, "type": "cue", "stream": "song", "seq": 0, "xml": cue if shapes else type_direction.as_text(cue)})
rest = sorted([*out[first + 1:], *made], key=lambda r: r.get("dt", 0))
Path(o.out).write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in [*out[: first + 1], *rest]) + "\n")
print(len(made) // 2, "lines")
