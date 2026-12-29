"""The installed worker resumes a script, using only synthetic speech and an isolated encoder."""

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
VOICES = """import json, os, sys, wave
from pathlib import Path
assert Path(sys.argv[1]) == Path(os.environ["EXPECTED_VOICES"])
assert os.environ["CUDA_VISIBLE_DEVICES"] == "1"
lines = json.load(sys.stdin)
Path("spoken").write_text(json.dumps(lines))
if os.getenv("FAIL"):
    sys.exit("a private line")
with wave.open(sys.argv[2], "wb") as audio:
    audio.setnchannels(1)
    audio.setsampwidth(2)
    audio.setframerate(100)
    audio.writeframes(bytes(2 * 6100))
"""


class PodcastTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.room = Path(tmp.name)
        self.job = self.room / "job"
        self.job.mkdir()
        self.order = {"job": "q-" + "1" * 32, "revision": 1, "request": {}, "episode_dir": str(self.room / "episodes")}
        self.lines = [["sam", "안녕하세요."], ["sofia", "반가워요."]]
        (self.job / "script-1.json").write_text(json.dumps({"title": "제주 이야기", "topics": ["제주"], "lines": self.lines}))
        for name, code in (("voices", VOICES), ("ffmpeg", 'import sys\nfrom pathlib import Path\nPath(sys.argv[-1]).write_bytes(b"m4a")\n')):
            file = self.room / name
            file.write_text(f"#!{sys.executable}\n{code}")
            file.chmod(0o700)

    def attempt(self, n, fail=False):
        folder = self.job / f"a{n}"
        folder.mkdir()
        (folder / "order.json").write_text(json.dumps(self.order))
        env = {
            "HOME": str(self.room),
            "PATH": f"{self.room}:{os.environ['PATH']}",
            "TMPDIR": str(folder),
            "VELODY_PODCAST_PYTHON": str(self.room / "voices"),
            "VELODY_PODCAST_GPU": "1",
            "EXPECTED_VOICES": str(ROOT / "tools/podcast/voices.py"),
            "FAIL": "yes" if fail else "",
        }
        done = subprocess.run([ROOT / "tools/native/run.sh", "velody-work", "podcast", folder], cwd=folder, env=env, capture_output=True, timeout=20, umask=0o077)
        self.assertEqual((done.returncode, done.stdout, done.stderr), (75 if fail else 0, b"", b""))
        return folder

    def test_the_episode_is_a_track_and_a_retry_does_not_speak_again(self):
        folder = self.attempt(1)
        self.assertEqual(json.loads((folder / "spoken").read_text()), self.lines)
        digest = hashlib.sha256((self.order["job"] + "\n1").encode()).hexdigest()[:32]
        episode = f"velody-pod-{digest}"
        result = json.loads((folder / "result.json").read_text())
        self.assertEqual(result, {"id": episode, "title": "제주 이야기", "artist": "벨로디", "duration_ms": 61000, "topics": ["제주"]})
        self.assertEqual([file.name for file in (self.room / "episodes").iterdir()], [f"{episode}.m4a"])
        (self.room / "voices").unlink()
        (self.room / "ffmpeg").unlink()
        retry = self.attempt(2)
        self.assertEqual(json.loads((retry / "result.json").read_text()), result)
        self.assertFalse((retry / "spoken").exists())

    def test_a_voice_failure_keeps_the_script_but_not_the_diagnostic(self):
        folder = self.attempt(1, fail=True)
        self.assertEqual(json.loads((folder / "spoken").read_text()), self.lines)
        self.assertEqual(json.loads((folder / "failure.json").read_text()), {"code": "voices_failed"})
        self.assertFalse((folder / "result.json").exists())
        self.assertFalse((self.job / "made-1.json").exists())
        self.assertTrue((self.attempt(2) / "result.json").exists())
