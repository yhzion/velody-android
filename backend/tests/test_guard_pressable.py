"""Everything on the page that can be pressed, whatever else is shown beside it (tools/stage/pressable.mjs)."""
import re
import shutil
import subprocess
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[2] / "tools/stage"
BROWSER = re.search(r"executablePath: '([^']+)'", (TOOLS / "page.mjs").read_text())[1]


@unittest.skipUnless(shutil.which("node") and Path(BROWSER).exists(), "needs the workstation's browser")
class PressableTest(unittest.TestCase):
    def test_every_button_that_is_seen_is_whole_and_under_nothing(self) -> None:
        """1.0.6: the words lay over the orb and the settings; 1.2.31: the sign of the archive lay on the pills and on what closes a card."""
        run = subprocess.run(["node", "--no-warnings", str(TOOLS / "pressable.mjs")], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=90)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
