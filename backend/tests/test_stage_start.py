"""2026-12-24, on his phone: for one to two seconds at the beginning of a song nothing was on the screen (tools/stage/starttest.mjs, on the real page)."""
import json
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "stage"))

import test_stage_sandbox  # noqa: F401 (first: the stage gets an empty home and not the live one)
import song_space

TOOLS = Path(__file__).resolve().parents[2] / "tools/stage"
BROWSER = re.search(r"executablePath: '([^']+)'", (TOOLS / "page.mjs").read_text())[1]
TITLE, LONG = "A Song", 72.0


def song_with_its_space(title: str = TITLE) -> list[dict]:
    beats = [0.5 * n for n in range(int(LONG * 2))]
    starts = [0.0, 24.0, 48.0]
    lyrics = [{"n": n, "t": 4.0 + 6 * n, "end": 8.0 + 6 * n, "text": f"verse number {n} goes its own way"} for n in range(10)]
    text = {line["n"]: line["text"] for line in lyrics}
    sections = [{"start": a, "end": a + 24, "energy": 0.5, "lines": [q["n"] for q in lyrics if a <= q["t"] < a + 24]} for a in starts]
    track = {"title": title, "artist": "x"}
    parts = song_space.scenes_of(sections, text, lyrics)
    journey, plans = song_space.by_rule(track, parts, {}, None, text)
    scenes = song_space.chain([], list(zip(parts, journey["scenes"], plans)))
    ink, palette = song_space.colours({}, bytes(20))
    measured = {"tempo": 120, "beats": beats, "downbeats": list(range(0, len(beats), 4)), "sections": starts, "duration": LONG, "fps": 10, "energy": [0.5] * int(LONG * 10)}
    return [{"type": "data", "key": "music", "value": {"title": title, "duration": LONG, "lyrics": lyrics, "beats": measured}},
            {"type": "data", "key": "space", "value": {"ink": ink, "palette": palette, "large": 1, "scenes": scenes}}]


@unittest.skipUnless(shutil.which("node") and Path(BROWSER).exists(), "needs the workstation's browser")
class StartTest(unittest.TestCase):
    def test_standby_keeps_active_controls_reachable_without_starting_a_broadcast(self) -> None:
        run = subprocess.run(["node", "--no-warnings", str(TOOLS / "standbytest.mjs")], capture_output=True, text=True, timeout=90)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)

    def test_a_song_player_dimmed_by_the_app_takes_no_touch_that_wakes_it(self) -> None:
        run = subprocess.run(["node", "--no-warnings", str(TOOLS / "musictransporttest.mjs")], capture_output=True, text=True, timeout=90)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)

    def test_the_screen_is_never_empty_when_a_song_begins(self) -> None:
        with tempfile.NamedTemporaryFile("w", suffix=".json", encoding="utf-8") as rows:
            json.dump(song_with_its_space(), rows)
            rows.flush()
            run = subprocess.run(["node", "--no-warnings", str(TOOLS / "starttest.mjs"), rows.name], capture_output=True, text=True, timeout=180)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
