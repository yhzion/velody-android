"""2026-12-24: an answer, and later a lesson that was over, stood over the songs that followed (tools/stage/staystest.mjs, on the real page)."""
import re
import shutil
import subprocess
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[2] / "tools/stage"
BROWSER = re.search(r"executablePath: '([^']+)'", (TOOLS / "page.mjs").read_text())[1]


@unittest.skipUnless(shutil.which("node") and Path(BROWSER).exists(), "needs the workstation's browser")
class StaysTest(unittest.TestCase):
    def test_nothing_of_before_stands_over_a_song(self) -> None:
        run = subprocess.run(["node", "--no-warnings", str(TOOLS / "staystest.mjs")], capture_output=True, text=True, timeout=180)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
