"""What Velody promises as an actress, tried in a real browser (tools/stage/charactertest.mjs)."""
import json
import re
import shutil
import subprocess
import unittest
from pathlib import Path

from test_stage_sandbox import director  # noqa: F401  puts the stage on the path

import prompts
import song_acting

SCRIPT = Path(__file__).resolve().parents[2] / "tools/stage/charactertest.mjs"
BROWSER = re.search(r"CHROME = '([^']+)'", SCRIPT.read_text())[1]


@unittest.skipUnless(shutil.which("node") and Path(BROWSER).exists(), "needs the workstation's browser")
class CharacterTest(unittest.TestCase):
    def test_she_acts_what_is_sung(self) -> None:
        run = subprocess.run(["node", "--no-warnings", str(SCRIPT)], capture_output=True, text=True, timeout=180)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


@unittest.skipUnless(shutil.which("node"), "needs node")
class NamesTest(unittest.TestCase):
    def test_a_prompt_offers_what_the_page_has(self) -> None:
        web = SCRIPT.parents[2] / "backend/stage/web"
        ask = (f"const w = await import('{web}/wardrobe.js'), f = await import('{web}/face.js');"
               "const ways = (o) => (o && typeof o === 'object' ? Object.keys(o) : []);"
               "console.log(JSON.stringify([[...Object.entries(w.HAIR).map(([n, h]) => [n, ways(h.ways)]), ...Object.entries(w.PIECES).map(([n, p]) => [n, ways(p.art)])], f.FEELINGS]))")
        run = subprocess.run(["node", "--no-warnings", "--input-type=module", "-e", ask], capture_output=True, text=True, timeout=30, check=True)
        pieces, feelings = json.loads(run.stdout)
        page = {n: w for n, w in pieces if n not in song_acting.INSIDE or n == "bob" and w}
        told = {n: ways.split("|") if ways else [] for n, _, ways in (one.partition(":") for one in song_acting.names().split())}
        self.assertEqual(told, page)
        self.assertEqual(song_acting.feelings().split(), feelings)

    def test_an_answer_may_ask_for_every_feeling_and_gesture(self) -> None:
        text = prompts.system_prompt([])
        self.assertIn(song_acting.feelings(), text)
        page = re.findall(r"^  ([a-z]+): \[\[", (song_acting.WEB / "velody.js").read_text().split("const GESTURES = {", 1)[1].split("};", 1)[0], re.M)
        self.assertEqual(re.search(r"gesture=([a-z|]+)", text)[1].split("|"), page)


if __name__ == "__main__":
    unittest.main()
