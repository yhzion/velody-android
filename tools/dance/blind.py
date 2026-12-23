"""Lets a model that sees nothing but the strips guess the dances: python3 tools/dance/blind.py <folder with strip-*.png> [model]"""
import base64
import json
import random
import re
import sys
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

folder, model = Path(sys.argv[1]), (sys.argv[2:] or ["anthropic/claude-sonnet-5-6"])[0]
strips = {p.stem[6:]: p for p in sorted(folder.glob("strip-*.png"))}


def guess(style: str) -> list[str]:
    names = random.Random(style).sample(sorted(strips), len(strips))
    ask = ("A cartoon drop of liquid with a face dances; it has a body but perhaps no limbs, so its whole body leans, bends, sinks, stretches, turns, jumps and travels like the dancer's hips, chest and "
           "head would. The picture shows three typical moves of one dance, one per row, eight moments each from left to right; under each moment stands its count (+ is the half count), the thin line is the floor, and the frame does not move, so that you see how far she travels, jumps and sinks. Which dance is it? Choose from: "
           f"{', '.join(names)}. Look at silhouette, travel, height, rhythm and accents. Answer only with your three best guesses, best first, comma separated.")
    body = {"model": model, "max_tokens": 3000, "messages": [{"role": "user", "content": [
        {"type": "text", "text": ask}, {"type": "image_url", "image_url": {"url": "data:image/png;base64," + base64.b64encode(strips[style].read_bytes()).decode()}}]}]}
    r = urllib.request.Request("http://127.0.0.1:10100/v1/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json", "Authorization": "Bearer opencodex-loopback"})
    try:
        said = json.load(urllib.request.urlopen(r, timeout=180))["choices"][0]["message"]["content"] or ""
    except OSError as why:
        return [f"({why})"]
    return [w for w in re.findall(r"[a-z][\w-]*", said.lower()) if w in strips][:3]


with ThreadPoolExecutor(6) as pool:
    said = dict(zip(strips, pool.map(guess, strips)))
first, three = [s for s, g in said.items() if g[:1] == [s]], [s for s, g in said.items() if s in g]
print(f"{model}: {len(first)} of {len(strips)} at the first guess, {len(three)} among three (by chance {1}, {3})")
for style, g in said.items():
    print(f"  {'+' if style in first else 'o' if style in three else '-'} {style}: {', '.join(g)}")
