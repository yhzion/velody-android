"""Second stage of the audit: a strong model with eyes, from another maker than the author of the screens, looks at what
audit.mjs kept and judges what cannot be measured. It does not see the measurements, so the two check each other.

  python3 tools/stage/audit.py /tmp/audit [--model opencode-go/gemini-4-argon] [--only weather,sea-whale-port] [--jobs 4] [--again]

Adds `judge` to every request in <dir>/audit.json and a joint table; what is judged already is not asked again.
"""
from __future__ import annotations

import argparse
import base64
import json
import re
import statistics
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

CHAT_URL = "http://127.0.0.1:10100/v1/chat/completions"
MARKS = ("glance", "beauty", "own", "intact", "flow")
RUBRIC = """You are the strictest design director alive, judging the screen of a voice assistant on a foldable phone. A person
said something aloud; a model then drew this whole screen live as the answer, while a voice answers too. The luminous little
creature with a face is Velody, the assistant herself; she belongs on every screen. The clock and gear on top belong to the system.

You get two images. First a contact sheet: "before" is the screen at the moment of speaking (what the previous answer left, or
only Velody), then the same screen over time from left to right, seconds above each frame. Then the last frame, full size.

Give five marks from 0 to 10. 5 is what an ordinary good app does, 7 is clearly good, 9 would win an award; most screens deserve 3 to 6.
glance  a person at arm's length has the answer to exactly this request within two seconds from the last frame. An answer to
        another question, a missing key fact, or an answer one must search for is at most 3.
beauty  composition, type, colour, light, depth, craft of the drawing.
own     this could only be the picture of this one answer. Card grids, dashboards, generic gradients with a few icons,
        stock layouts and pictures that would fit any other question are at most 3.
intact  nothing is broken: text cut, overlapping, hard to read or meaningless; empty or half-drawn parts; shapes that make no
        sense, wrong anatomy, badly drawn things, stray remains of the previous answer; Velody covered. Any such defect that a
        person would notice is at most 5, one that hurts the answer at most 2.
flow    judged on the sheet: something meaningful comes early, the picture grows instead of being replaced again and again, and
        it grew out of the previous screen rather than cutting.

List under "broken" every defect you can actually point at (at most six), each with the time in seconds where it shows best and
where on the screen; an empty list is a good answer when there is none. Do not list matters of taste there, and do not
report the size of text in the small frames.

Output one JSON object only:
{"sees": "what the last frame shows and says, one sentence", "glance": n, "beauty": n, "own": n, "intact": n, "flow": n,
 "broken": [{"t": seconds, "where": "...", "what": "..."}], "fix_first": "the single change that would help most, one sentence"}"""


def look(folder: Path, row: dict, model: str) -> dict:
    def picture(suffix: str) -> dict:
        data = base64.b64encode((folder / f"{row['name']}{suffix}.jpg").read_bytes()).decode()
        return {"type": "image_url", "image_url": {"url": f"data:image/jpeg;base64,{data}", "detail": "high"}}

    body = {"model": model, "reasoning_effort": "medium", "messages": [
        {"role": "system", "content": RUBRIC},
        {"role": "user", "content": [{"type": "text", "text": f'The person said: "{row["ask"]}"'}, picture(""), picture("-final")]}]}
    req = urllib.request.Request(CHAT_URL, data=json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json", "Authorization": "Bearer opencodex-loopback"})
    with urllib.request.urlopen(req, timeout=300) as r:
        text = json.load(r)["choices"][0]["message"]["content"]
    verdict = json.loads(re.search(r"\{.*\}", text, re.S)[0])
    return {"model": model, **{k: verdict[k] for k in ("sees", *MARKS, "broken", "fix_first")}}


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("folder", type=Path)
    p.add_argument("--model", default="opencode-go/gemini-4-argon")
    p.add_argument("--only", default="")
    p.add_argument("--jobs", type=int, default=4)
    p.add_argument("--again", action="store_true")
    a = p.parse_args()
    file = a.folder / "audit.json"
    audit = json.loads(file.read_text())
    wanted = [o for o in a.only.split(",") if o]
    rows = [r for r in audit["requests"] if (a.again or "judge" not in r) and (not wanted or any(o in r["name"] for o in wanted))]
    failed = []
    with ThreadPoolExecutor(a.jobs) as pool:
        for row, job in [(r, pool.submit(look, a.folder, r, a.model)) for r in rows]:
            try:
                row["judge"] = job.result()
            except Exception as exc:  # noqa: BLE001  one refused answer must not lose the others
                failed.append(f"{row['name']}: {str(exc)[:160]}")
    judged = [r for r in audit["requests"] if "judge" in r]
    if judged:
        audit["run"]["judge"] = {"model": a.model, "requests": len(judged),
                                 "median": {k: statistics.median(r["judge"][k] for r in judged) for k in MARKS}}
    for r in judged:
        severe = any(f["sev"] == 3 for f in r["findings"])
        r["pass"] = not severe and r["judge"]["glance"] >= 7 and r["judge"]["intact"] >= 7 and r["judge"]["beauty"] >= 6
    file.write_text(json.dumps(audit, ensure_ascii=False, indent=1))

    print(f"{'request':<27}{'measured':>8}  " + " ".join(f"{k:>6}" for k in MARKS) + "  pass  measured | seen")
    for r in sorted(judged, key=lambda r: r["judge"]["glance"] + r["judge"]["intact"] + r["score"] / 10):
        kinds = " ".join(dict.fromkeys(f["kind"] for f in r["findings"] if f["sev"] > 1)) or "-"
        seen = "; ".join(b["what"] for b in r["judge"]["broken"][:2]) or "-"
        print(f"{r['name']:<27}{r['score']:>8}  " + " ".join(f"{r['judge'][k]:>6}" for k in MARKS)
              + f"  {'yes ' if r['pass'] else 'no  '}  {kinds} | {seen[:150]}")
    if judged:
        print(f"\n{sum(r['pass'] for r in judged)} of {len(judged)} pass; medians {audit['run']['judge']['median']}")
    for f in failed:
        print("not judged:", f)


if __name__ == "__main__":
    main()
