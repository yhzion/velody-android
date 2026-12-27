"""Takes out of a film (film.mjs) the frame in which the last syllable of every line has just been sung, for typeread.py.
  python3 tools/stage/filmlines.py <film.mp4> <out folder> <recording.jsonl>:<from s>:<for s> ...      (the same parts as the film)"""
import json
import subprocess
import sys
from pathlib import Path

film, out, *parts = sys.argv[1:]
begun = 0.0
for part in parts:
    file, start, length = part.rsplit(":", 2)
    start, length = float(start), float(length)
    song = [r["value"] for r in map(json.loads, filter(str.strip, open(file))) if r["type"] == "data" and r["key"] == "music"][-1]
    folder = Path(out) / Path(file).stem
    folder.mkdir(parents=True, exist_ok=True)
    lines = []
    for n, l in enumerate(song["lyrics"]):
        at = min((l.get("chars") or [l["end"] - 0.3])[-1] + 0.1, l["end"])
        if start + 0.5 < l["t"] and at < start + length - 0.2:
            subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-ss", f"{begun + at - start:.3f}", "-i", film, "-frames:v", "1", "-q:v", "2", str(folder / f"{n}.jpg")], stdin=subprocess.DEVNULL, check=True, timeout=60)
            lines.append({"n": n, "text": l["text"]})
    (folder / "lines.json").write_text(json.dumps(lines, ensure_ascii=False))
    print(folder, len(lines), "lines")
    begun += length
