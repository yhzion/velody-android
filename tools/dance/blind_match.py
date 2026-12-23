"""Which dance is she doing? For a judge that does not know the songs: python3 tools/dance/blind_match.py <folder> <others> [model] [rounds]

<folder> and <others> hold one strip-<key>.png a song (silhouettes.mjs). The judge sees one strip of <folder> and, numbered in another order each
time, all strips of <others>: the same moments danced by other people than the one she learned from. No names, no words, a fresh conversation each."""
from __future__ import annotations

import base64
import io
import json
import random
import re
import sys
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

folder, others = Path(sys.argv[1]), Path(sys.argv[2])
model, rounds = (sys.argv[3:] or ["anthropic/claude-opus-5-6"])[0], int((sys.argv[4:] or ["5"])[0])
keys = sorted(p.stem[6:] for p in others.glob("strip-*.png") if (folder / p.name).is_file())
ASK = ("The first picture shows sixteen moments, half a count apart, of a round cartoon figure that dances, sometimes with arms and legs; read left to right, then the next row. "
       "The second picture shows {n} dances by people as stick figures, numbered, each with its own sixteen moments at the same counts. One of them is the dance of the figure, done by somebody else. "
       "Compare moment by moment which arm is up or out, how wide the legs are, where the body leans and turns.\nAnswer only with the numbers of the three likeliest, best first, comma separated.")


def data(image: Image.Image) -> dict:
    out = io.BytesIO()
    image.save(out, "PNG")
    return {"type": "image_url", "image_url": {"url": "data:image/png;base64," + base64.b64encode(out.getvalue()).decode()}}


def guess(job: tuple[str, int]) -> list[str]:
    key, n = job
    order = random.Random(f"{key}{n}").sample(keys, len(keys))
    w, h = 740, 186
    sheet = Image.new("RGB", (2 * (w + 60), (len(order) + 1) // 2 * (h + 10)), "black")
    pen = ImageDraw.Draw(sheet)
    for i, k in enumerate(order):
        x, y = i % 2 * (w + 60), i // 2 * (h + 10)
        pen.text((x + 28, y + h // 2), str(i + 1), fill="yellow", anchor="mm", font=ImageFont.load_default(36))
        sheet.paste(Image.open(others / f"strip-{k}.png").convert("RGB").resize((w, h)), (x + 56, y))
    body = {"model": model, "max_tokens": 3000, "messages": [{"role": "user", "content": [data(Image.open(folder / f"strip-{key}.png").convert("RGB")), data(sheet), {"type": "text", "text": ASK.format(n=len(keys))}]}]}
    r = urllib.request.Request("http://127.0.0.1:10100/v1/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json", "Authorization": "Bearer opencodex-loopback"})
    try:
        said = json.load(urllib.request.urlopen(r, timeout=180))["choices"][0]["message"]["content"] or ""
    except OSError as why:
        return [f"({why})"]
    return [order[int(i) - 1] for i in re.findall(r"\d+", said)[-3:] if 0 < int(i) <= len(order)]


names = json.loads((others / "songs.json").read_text())
jobs = [(k, n) for n in range(rounds) for k in keys]
with ThreadPoolExecutor(6) as pool:
    said = list(zip(jobs, pool.map(guess, jobs)))
first, three = sum(g[:1] == [k] for (k, _), g in said), sum(k in g for (k, _), g in said)
print(f"{model}: {first} of {len(jobs)} at the first guess, {three} among three (by chance {len(jobs) / len(keys):.0f}, {3 * len(jobs) / len(keys):.0f})")
for k in keys:
    print(f"  {names[k]}: {sum(g[:1] == [k] for (j, _), g in said if j == k)} first, {sum(k in g for (j, _), g in said if j == k)} among three, of {rounds}")
