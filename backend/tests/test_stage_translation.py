"""2026-12-24: he took the translation back, and the lines that were laid already kept it (tools/stage/translationtest.mjs, on the real page)."""
import re
import shutil
import subprocess
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[2] / "tools/stage"
BROWSER = re.search(r"executablePath: '([^']+)'", (TOOLS / "page.mjs").read_text())[1]


@unittest.skipUnless(shutil.which("node") and Path(BROWSER).exists(), "needs the workstation's browser")
class TranslationRemovedTest(unittest.TestCase):
    def test_a_translation_that_is_taken_back_goes_from_the_lines_that_are_there(self) -> None:
        run = subprocess.run(["node", "--no-warnings", str(TOOLS / "translationtest.mjs")], capture_output=True, text=True, timeout=90)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
