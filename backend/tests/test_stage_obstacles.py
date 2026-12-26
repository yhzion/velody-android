import shutil
import subprocess
import unittest
from pathlib import Path


class ObstaclesTest(unittest.TestCase):
    @unittest.skipUnless(shutil.which('node'), 'needs node')
    def test_staged_paths_and_landings(self):
        script = Path(__file__).resolve().parents[2] / 'tools/stage/obstacletest.mjs'
        subprocess.run(['node', '--no-warnings', script], check=True, timeout=15)
