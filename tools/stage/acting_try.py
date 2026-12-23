#!/usr/bin/env python3
"""Lets one model dress Velody for a recorded song, in the notation of op="act", and says what it cost. Nothing of the live stage is touched.
    acting_try.py <recording.jsonl> <out.json> [model] [effort]
The out file is read by character.mjs strip."""
import json
import re
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "backend/stage"))
import cues  # noqa: E402
import models  # noqa: E402
import song_acting  # noqa: E402

ASK = """You direct Velody, a luminous drop of liquid with a face, in the video of this song: she tells its content by her looks and props. Your best work.
{COSTUME}

First one line: IDEA: the double meaning or image of this song that her costume plays with, and the costume, in at most 25 words.
What is "also called so" and can be worn is the heart of the costume, on her from the first second, with its lettering where it has some.
Then only rows, in the order of the song, the first one dresses her whole at t0.5 (hair, clothes, accessory):
line:word feelings | what changes in her looks | her tint
7:3 is the third word of line 7: the act hits when it is sung. Example of three rows:
t0.5 cool8 | +hoodie:zip #2a2536, +trainers | #7ad0ff #5b5bd6 #ff5f8f
4:1 mischief6 joy4 | +ribbon #ffd23f, !camera
5:2 longing7
feelings: 1-9, one to three of them. Looks: + puts on and keeps, - takes off, ! only for this moment, ~ plays with what she has on;
name[:way] [#colour #colour] [@dots|stripes|check|hearts|stars|camo] ['text']. Never repeat what she has on. Leave a part out when nothing changes; the tint only
at a turn of the story. Every line gets a row on its telling word. Neighbours differ; a returning hook returns with its own face and prop.
Held things come with !, on the word that names or means them, gone with the next row. Beside hair and clothes she wears at most three things; one look
per section, so that each change is seen. Names only from the lists, numbers behind feelings only.
FEELINGS: {FEELINGS}
WARDROBE: {NAMES}
A thing that is missing, at most three, before its row: <cue op="piece" id="radar" at="front" colors="#33ff88 #0a2a18">a o 0 0 24|lb2 M0 0L16 -16</cue>, strokes within
-40..40 divided by |, each `brush shape`: a b c the colours, l before it a line, a number behind it the width; shape: an SVG path or `o x y rx ry`.
"""


def main() -> None:
    recording, out, model, effort = (*sys.argv[1:], *(None,) * 4)[:4]
    model = model or "datamaker/bunker-flash"
    music = [json.loads(r) for r in open(recording) if '"music"' in r][-1]["value"]
    system = ASK.replace("{COSTUME}", song_acting.COSTUME).replace("{FEELINGS}", song_acting.feelings()).replace("{NAMES}", song_acting.names())
    lines = "\n".join(f"{l['n']} {l['text']}" for l in music["lyrics"])
    also = song_acting.namesakes(music["title"], music.get("artist", ""), model)
    user = f'"{music["title"]}" by {music.get("artist", "")}, {music["beats"]["tempo"]:.0f} BPM.\nAlso called so: {also or "nothing"}\nLines:\n{lines}'
    t0, said, first = time.monotonic(), [], []
    parser, pieces = cues.CueParser(), []

    def heard(text: str) -> None:
        said.append(text)
        pieces.extend(parser.feed(text))
        if not first and re.search(r"(?m)^t?\d[^\n]*\n", "".join(said)):
            first.append(time.monotonic() - t0)

    models.stream_model(model, system, user, heard, threading.Event(), 9000, effort=effort)
    took = time.monotonic() - t0
    raw = "".join(said)
    rows = [r.strip() for r in raw.splitlines() if re.match(r"\s*(t\d|\d+(:\d+)?\s)", r)]
    idea = next(iter(re.findall(r"IDEA:\s*(.+)", raw)), "")
    own = [{"id": cues.attr(p, "id"), "at": cues.attr(p, "at"), "colors": cues.attr(p, "colors") or "", "art": cues.words(p)} for p in pieces if cues.attr(p, "op") == "piece"]
    Path(out).write_text(json.dumps({"title": music["title"], "artist": music.get("artist"), "model": model, "music": music, "idea": idea, "rows": rows, "pieces": own, "raw": raw}, ensure_ascii=False))
    known = set(re.findall(r"([a-z0-9]+)(?::|\b)", song_acting.names())) | {p["id"].lower() for p in own if p["id"]}
    asked = [n for r in rows for n in re.findall(r"(?:^|[|,;])\s*[+\-~!]\s*([a-z0-9]+)", r)]
    print(f"{music['title']}: {model} effort {effort or 'none'}: first act {first[0] if first else -1:.1f} s, all {took:.1f} s; {len(system + user)} characters in, {len(raw)} out; "
          f"{len(rows)} rows for {len(music['lyrics'])} lines, {len(asked)} looks, unknown: {sorted({n for n in asked if n not in known})}\n  {idea}\n  also: {also}")


if __name__ == "__main__":
    main()
