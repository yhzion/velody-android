"""The page of the stage is JavaScript that no test in Python runs: every module is at least parsed as what the page loads it as, an ES module."""

import shutil
import subprocess
import unittest
from pathlib import Path

WEB = Path(__file__).resolve().parents[1] / "stage" / "web"
NODE = shutil.which("node")


class SyntaxTest(unittest.TestCase):
    @unittest.skipUnless(NODE, "node is not installed")
    def test_every_module_parses(self):
        """2026-12-25: a name declared twice in stage.js (``queue``, already that of the cues) kept the whole page from starting, and every test in Python was green."""
        for path in sorted(WEB.glob("*.js")):
            with self.subTest(path.name):
                done = subprocess.run([NODE, "--input-type=module", "--check", "-"], input=path.read_bytes(), capture_output=True, timeout=60)
                self.assertEqual(done.returncode, 0, done.stderr.decode(errors="replace")[-600:])


if __name__ == "__main__":
    unittest.main()
