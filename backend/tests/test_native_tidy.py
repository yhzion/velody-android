"""Test the worker in an empty home and never use the user's stage or the network."""

import os
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HOUR = 3600


class RetentionTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.data = self.home / "private stage"
        self.share = self.home / ".local/share/velody"
        self.now = time.time()

    def put(self, root, name, made=30, opened=30):
        file = root / name
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_bytes(b"fixture")
        os.utime(file, (self.now - opened * HOUR, self.now - made * HOUR))
        return file

    def tidy(self, *extra):
        # Set local noon in this process's child, away from the overnight classifier.
        offset = time.gmtime().tm_hour - 12
        return subprocess.run(
            [ROOT / "tools/native/run.sh", "velody-work", "tidy", *extra],
            cwd=self.home,
            env={"HOME": str(self.home), "CUE_DATA": str(self.data), "PATH": os.environ["PATH"], "TZ": f"TST{offset}"},
            text=True,
            capture_output=True,
            timeout=20,
        )

    def test_nested_songs_and_sidecars_stay_together_and_durable_assets_stay_out(self):
        kept = [
            self.put(self.data, "dances/kept.jsonl"),
            self.put(self.data, "tiles/pattern.webp"),
            self.put(self.data, "materials/a.glb"),
            self.put(self.data, "materials/a.preview.png", made=3, opened=3),
            self.put(self.share, "songs/stage/loved/song.m4a", opened=12),
            self.put(self.share, "music/playing.m4a", opened=1),
            self.put(self.data, "heard/song.beats.json", made=20, opened=20),
        ]
        for name in ("song.m4a", "vocals.wav", "parts/drums.wav"):
            self.put(self.data, "recordings/mix/" + name)
        for name in ("b.glb", "b.preview.png"):
            self.put(self.data, "materials/" + name)
        self.put(self.share, "songs/stage/forgotten/track.wav")
        self.put(self.share, "images/old.webp")
        result = self.tidy()
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        self.assertEqual(
            result.stdout.splitlines(),
            [
                "materials: 2 files deleted, 0.0 MB freed",
                "recordings: 3 files deleted, 0.0 MB freed",
                "heard: 0 files deleted, 0.0 MB freed",
                "images: 1 files deleted, 0.0 MB freed",
                "music: 0 files deleted, 0.0 MB freed",
                "stage: 1 files deleted, 0.0 MB freed",
            ],
        )
        for file in kept:
            self.assertEqual(file.read_bytes(), b"fixture")
        self.assertFalse((self.data / "recordings/mix").exists())
        self.assertFalse((self.share / "songs/stage/forgotten").exists())
        self.assertFalse((self.data / "materials/b.glb").exists())
        self.assertFalse((self.data / "materials/b.preview.png").exists())
        self.assertFalse((self.share / "images/old.webp").exists())

    def test_a_linked_root_or_invalid_invocation_cannot_remove_its_contents(self):
        safe = self.put(self.home, "elsewhere/kept.m4a")
        old = self.put(self.data, "materials/stale.png")
        self.assertEqual(self.tidy("extra").returncode, 2)
        self.assertTrue(old.is_file())
        (self.data / "recordings").symlink_to(safe.parent, target_is_directory=True)
        result = self.tidy()
        self.assertEqual(result.returncode, 1)
        self.assertIn("recordings", result.stderr)
        self.assertEqual(safe.read_bytes(), b"fixture")
