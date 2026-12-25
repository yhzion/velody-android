"""A song that a group dances: only a whole score is played, on the clock of the song (tools/stage/ensembletest.mjs, made up from nothing, without a picture or a sound)."""
import shutil
import subprocess
import unittest
from pathlib import Path

TEST = Path(__file__).resolve().parents[2] / "tools/stage/ensembletest.mjs"


class EnsembleTest(unittest.TestCase):
    @unittest.skipUnless(shutil.which("node"), "needs node")
    def test_a_group_keeps_to_its_score_and_a_broken_one_is_not_played(self) -> None:
        run = subprocess.run(["node", "--no-warnings", str(TEST)], capture_output=True, text=True, timeout=60)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
