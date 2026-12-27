"""What the page may ask of a phone, tried in a real browser (tools/stage/smoothtest.mjs)."""
import asyncio
import json
import logging
import re
import shutil
import subprocess
import unittest
from pathlib import Path
from unittest import mock

from test_stage_sandbox import StageTest, director
from test_stage_walls import Page

SCRIPT = Path(__file__).resolve().parents[2] / "tools/stage/smoothtest.mjs"
BROWSER = re.search(r"CHROME = '([^']+)'", SCRIPT.read_text())[1]


@unittest.skipUnless(shutil.which("node") and Path(BROWSER).exists(), "needs the workstation's browser")
class SmoothTest(unittest.TestCase):
    def test_the_page_keeps_within_what_a_phone_can_carry(self) -> None:
        run = subprocess.run(["node", "--no-warnings", str(SCRIPT)], capture_output=True, text=True, timeout=180)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


@unittest.skipUnless(shutil.which("node"), "needs node")
class GapsTest(unittest.TestCase):
    def test_a_gap_a_little_over_33_ms_is_counted_though_it_rounds_to_33(self) -> None:
        """What the page reports of a song says how many frames were later than two screens at 60 a second: 33.4 ms is, and it must not be rounded away."""
        pace = Path(__file__).resolve().parents[1] / "stage/web/pace.js"
        program = f"import {{ Pace }} from {json.dumps(pace.as_uri())}; const p = new Pace(); p.frame(0); const seen = [];" \
                  "for (const ts of [33, 66.4, 100.4, 134.4]) { p.frame(ts); seen.push(p.report().over33); } console.log(JSON.stringify(seen));"
        run = subprocess.run(["node", "--no-warnings", "--input-type=module", "-e", program], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30)
        self.assertEqual(json.loads(run.stdout or "null"), [0, 1, 2, 3], run.stderr)


class AccountTest(StageTest):
    def test_how_a_song_went_is_one_line_in_the_log(self) -> None:
        async def link():
            yield json.dumps({"type": "pace", "song": "Starboy", "w": 821, "h": 1088, "dpr": 2.25, "frames": 9000, "late": 12, "over33": 2, "p99": 17,
                              "beat": 16.7, "step": 2, "at": [0, 0, 70, 30, 0, 0, 0], "own": 5, "drops": 1, "rises": 2, "heat": 3, "slow": 41, "without": ["glow"], "worst": [[50, "l3 set 22", 24], [34, "", 3]]})
        logging.disable(logging.NOTSET)
        self.addCleanup(logging.disable, logging.CRITICAL)
        with self.assertLogs("director", "INFO") as logs, mock.patch.object(Page, "__aiter__", lambda _: link(), create=True):
            asyncio.run(director.page_link(Page(), "fold"))
        [line] = [r.getMessage() for r in logs.records if r.getMessage().startswith("pace")]
        for part in ("fold", "Starboy", "9000 frames", "12 late", "p99 17 ms", "5 because the page was busy", "2: 70 %, 3: 30 %", "2 times up", "step 2", "heat 3", "41 % drawn at half the pace", "without glow", "50 ms (l3 set 22, page busy 24 ms)", "34 ms (no script of the page, page busy 3 ms)"):
            self.assertIn(part, line)


if __name__ == "__main__":
    unittest.main()
