"""Exercise the scheduled learner without any recording, service or external search."""

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SUMMARY = "asked {}, known {}, not yet again {}, learned 0, failed 0"


class LessonsTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.data = self.home / "cue"
        self.folder = self.data / "dances"
        self.folder.mkdir(parents=True)
        self.state = self.home / "state.json"
        self.env = {
            "HOME": str(self.home),
            "CUE_DATA": str(self.data),
            "VELODY_STATE": str(self.state),
            "VELODY_GATEWAY_HEALTH": "http://127.0.0.1:0/health",
            "PATH": os.environ["PATH"],
            "TZ": "UTC",
        }

    def worker(self, *args, payload=None):
        return subprocess.run([ROOT / "tools/native/run.sh", "velody-work", *args], cwd=self.home, env=self.env, text=True, input=payload, capture_output=True, timeout=15)

    def test_existing_and_deferred_songs_do_not_consume_the_quota(self):
        done = {"title": "Finished", "artist": "Nobody", "id": "abcdefghij1"}
        later = {"title": "Later", "artist": "Nobody", "id": "abcdefghij2"}
        self.state.write_text(json.dumps({"played": [done, later]}))
        (self.folder / "abcdefghij1.jsonl").write_text(json.dumps({"version": 1, "song": done}) + "\n")
        (self.folder / "abcdefghij1.keypoints.npz").write_bytes(b"synthetic")
        (self.folder / "unlearned.json").write_text(json.dumps({later["id"]: dict(later, again=4000000000, why="not yet")}))
        result = self.worker("dances", "--played", "--most", "0")
        self.assertEqual((result.returncode, result.stdout.strip()), (0, SUMMARY.format(2, 1, 1)), result.stderr)
        (self.folder / "abcdefghij1.keypoints.npz").unlink()
        result = self.worker("dances", "--played", "--most", "0")
        self.assertEqual((result.returncode, result.stdout.strip()), (0, SUMMARY.format(2, 0, 1) + ", stopped: 0 songs are enough for one run"), result.stderr)

    def test_gateway_unavailable_and_an_empty_queue(self):
        result = self.worker("dances", "--played", "--until", "07:00")
        self.assertEqual((result.returncode, result.stdout, result.stderr), (0, SUMMARY.format(0, 0, 0) + "\n", ""))

    def test_usage_and_invalid_deadlines_are_distinct(self):
        bad = self.worker("dances", "missing artist")
        self.assertEqual(bad.returncode, 2)
        self.assertIn("artist - title", bad.stderr)
        late = self.worker("dances", "--until", "30:00")
        self.assertEqual(late.returncode, 1)
        self.assertIn("ValueError: hour must be in 0..23", late.stderr)

    def test_child_rejects_broken_json_without_approving_it(self):
        result = self.worker("premium-night", "prepare", payload="{")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(list(json.loads(result.stdout)), ["error"])
