"""What Velody promises as an actress, tried in a real browser (tools/stage/charactertest.mjs)."""
import re
import shutil
import subprocess
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[2] / "tools/stage/charactertest.mjs"
BROWSER = re.search(r"CHROME = '([^']+)'", SCRIPT.read_text())[1]


@unittest.skipUnless(shutil.which("node") and Path(BROWSER).exists(), "needs the workstation's browser")
class CharacterTest(unittest.TestCase):
    def test_she_acts_what_is_sung(self) -> None:
        run = subprocess.run(["node", "--no-warnings", str(SCRIPT)], capture_output=True, text=True, timeout=180)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
