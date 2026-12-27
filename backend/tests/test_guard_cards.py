"""Every card that conversation support can lay on the screen, seen on the real page (tools/stage/cardstest.mjs): whole inside the screen, on none of the signs, a table in line."""
import re
import shutil
import subprocess
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[2] / "tools/stage"
BROWSER = re.search(r"executablePath: '([^']+)'", (TOOLS / "page.mjs").read_text())[1]


@unittest.skipUnless(shutil.which("node") and Path(BROWSER).exists(), "needs the workstation's browser")
class CardsOnTheScreenTest(unittest.TestCase):
    def test_every_form_of_card_lies_whole_on_the_screen_clear_of_the_signs_and_its_table_in_line(self) -> None:
        """1.2.1: the values of a table began at a place of their own in each line, and cards were laid where the signs of conversation support stand."""
        run = subprocess.run(["node", "--no-warnings", str(TOOLS / "cardstest.mjs")], capture_output=True, text=True, timeout=90)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
