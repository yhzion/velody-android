"""What the page may ask of a phone, tried in a real browser (tools/stage/smoothtest.mjs)."""
import re
import shutil
import subprocess
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[2] / "tools/stage/smoothtest.mjs"
BROWSER = re.search(r"CHROME = '([^']+)'", SCRIPT.read_text())[1]


@unittest.skipUnless(shutil.which("node") and Path(BROWSER).exists(), "needs the workstation's browser")
class SmoothTest(unittest.TestCase):
    def test_the_page_keeps_within_what_a_phone_can_carry(self) -> None:
        run = subprocess.run(["node", str(SCRIPT)], capture_output=True, text=True, timeout=180)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
