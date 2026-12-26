"""2026-12-25, his words: she went right through the things on the ground, and changed her size at random while she ran about (tools/stage/blockingtest.mjs)."""
import json
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from test_stage_start import song_with_its_space

TEST = Path(__file__).resolve().parents[2] / "tools/stage/blockingtest.mjs"
TITLES = ["A Song", "Winter Sea", "The Long Road", "Paper Moon", "Glass City", "Red Balloon", "Night Train", "Garden"]  # a place, its things and its links follow from the title


class BlockingTest(unittest.TestCase):
    @unittest.skipUnless(shutil.which("node"), "needs node")
    def test_she_has_one_size_in_a_scene_and_goes_through_nothing(self) -> None:
        with tempfile.NamedTemporaryFile("w", suffix=".json", encoding="utf-8") as songs:
            json.dump([song_with_its_space(title) for title in TITLES], songs)
            songs.flush()
            run = subprocess.run(["node", "--no-warnings", str(TEST), songs.name, "--list"], capture_output=True, text=True, timeout=120)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
