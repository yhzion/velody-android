"""The waves of her dances and the joints of her fingers, on a clock of their own (tools/stage/phrasetest.mjs)."""
import shutil
import subprocess
import unittest
from pathlib import Path

TEST = Path(__file__).resolve().parents[2] / "tools/stage/phrasetest.mjs"


class PhrasesTest(unittest.TestCase):
    @unittest.skipUnless(shutil.which("node"), "needs node")
    def test_a_wave_goes_through_her_and_leaves_nothing_behind(self) -> None:
        run = subprocess.run(["node", "--no-warnings", str(TEST)], capture_output=True, text=True, timeout=120)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
