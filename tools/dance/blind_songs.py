"""Lets a model that sees nothing but Velody's silhouette guess the song: python3 tools/dance/blind_songs.py <folder> [model] [rounds]

<folder> has one strip-<key>.png a song, white shape on black without face, colours, words or counts (silhouettes.mjs), and songs.json,
{key: "title - artist"}. Every strip is asked about on its own, without its name, in a fresh conversation; the songs to choose from are the
same for all of them, in another order each time, and hold as many well-known dances that are not among the strips."""
from __future__ import annotations

import base64
import json
import os
import random
import re
import sys
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

folder, model, rounds = Path(sys.argv[1]), (sys.argv[2:] or ["anthropic/claude-opus-5-6"])[0], int((sys.argv[3:] or ["3"])[0])
songs = json.loads((folder / "songs.json").read_text())
OTHERS = ["Gee - Girls' Generation", "Sorry Sorry - Super Junior", "TT - TWICE", "DDU-DU DDU-DU - BLACKPINK", "Bang Bang Bang - BIGBANG", "Next Level - aespa", "ELEVEN - IVE", "Any Song - ZICO",
          "Macarena - Los del Rio", "Thriller - Michael Jackson", "Perfect Night - LE SSERAFIM"]
WHO = os.environ.get("WHO", "A round cartoon figure, sometimes with arms and legs,")  # a control shows the real dancer instead
strips = {k: folder / f"strip-{k}.png" for k in songs if (folder / f"strip-{k}.png").is_file()}
names = [*songs.values(), *OTHERS]


def guess(job: tuple[str, int]) -> list[str]:
    key, n = job
    order = random.Random(f"{key}{n}").sample(names, len(names))
    ask = (WHO + " dances in the chorus of a song and means its best-known move. Sixteen moments, half a count apart, read left to right, "
           "then the next row. Which song is it? Compare the arms, the legs and the rhythm of the poses with what you know of each dance.\n" + "\n".join(f"{i}. {s}" for i, s in enumerate(order, 1))
           + "\nAnswer only with the numbers of your three best guesses, best first, comma separated.")
    body = {"model": model, "max_tokens": 3000, "messages": [{"role": "user", "content": [
        {"type": "text", "text": ask}, {"type": "image_url", "image_url": {"url": "data:image/png;base64," + base64.b64encode(strips[key].read_bytes()).decode()}}]}]}
    r = urllib.request.Request("http://127.0.0.1:10100/v1/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json", "Authorization": "Bearer opencodex-loopback"})
    try:
        said = json.load(urllib.request.urlopen(r, timeout=180))["choices"][0]["message"]["content"] or ""
    except OSError as why:
        return [f"({why})"]
    return [order[int(i) - 1] for i in re.findall(r"\d+", said)[-3:] if 0 < int(i) <= len(order)]


jobs = [(k, n) for n in range(rounds) for k in strips]
with ThreadPoolExecutor(6) as pool:
    said = list(zip(jobs, pool.map(guess, jobs)))
first = sum(g[:1] == [songs[k]] for (k, _), g in said)
three = sum(songs[k] in g for (k, _), g in said)
print(f"{model}: {first} of {len(jobs)} at the first guess, {three} among three (by chance {len(jobs) / len(names):.1f}, {3 * len(jobs) / len(names):.1f})")
for k in strips:
    print(f"  {songs[k]}: " + " | ".join(", ".join(("*" if s == songs[k] else "") + s.split(" - ")[0] for s in g) for (j, _), g in said if j == k))
