"""She dances: the choreography on the page (tools/stage/dancetest.mjs), and who chooses the dances for a song."""
import asyncio
import base64
import json
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from test_stage_sandbox import StageTest

import choreo
import model_choice
import models
import motion
import numpy as np
import skeleton
import songs

ROOT = Path(__file__).resolve().parents[2]

GOOD = """STYLES: disco, polka-dots, kpop
OWN star-catch: 4 hit | 0 hips-14,20 side-14 | 1 lift24 <b>hips0,0</b> B.5,-.9 | 3 hips12,4
OWN jelly: 4 hit | 0 hips9,9
HOOK: star-catch, saturday-point
S0: hip-bump, moonwalking-bear, two-step
S9: hustle
**FINAL:** star-catch"""
SECTIONS = [{"start": 0.0, "end": 20.0, "energy": 0.4, "lines": [0]}, {"start": 20.0, "end": 40.0, "energy": 0.8, "lines": []}]


class PageTest(unittest.TestCase):
    @unittest.skipUnless(shutil.which("node"), "needs node")
    def test_she_dances(self) -> None:
        run = subprocess.run(["node", "--no-warnings", str(ROOT / "tools/stage/dancetest.mjs")], capture_output=True, text=True, timeout=120)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)


class WholeDanceTest(unittest.TestCase):
    """What the page gets of a dance beside its point (motion.py)."""

    def setUp(self) -> None:
        self.at = np.arange(80) * 0.5
        t = np.arange(3.1, 33.0, 1 / skeleton.FPS)
        turns = np.zeros((len(t), len(skeleton.JOINTS), 3))
        turns[:, skeleton.JOINTS.index("shoulderL"), 2] = np.sin(t * np.pi)
        hands = np.ones((len(t), 12))
        hands[:, 1] = np.abs(np.sin(t))  # the left index
        self.body = {"t": t, "sure": np.ones(len(t)), "way": np.tile([0, 0.9, 0], (len(t), 1)), "turns": turns, "hands": hands}

    def test_all_of_it_on_the_counts_and_where_the_dancer_was_seen(self) -> None:
        t = self.body["t"]
        for a, z in ((10.0, 10.5), (15.0, 18.0), (20.0, 21.5)):  # one count, six, and three with one before them
            self.body["sure"][(t >= a) & (t < z)] = 0
            self.body["turns"][(t >= a) & (t < z)] = 3
        self.body["sure"][(t >= 18.0) & (t < 21.5)] = np.where(t[(t >= 18.0) & (t < 21.5)] < 19.0, 1, 0)
        first, rows, seen = motion.whole(self.body, None, self.at)
        self.assertEqual(first, 7)
        self.assertEqual(rows.shape, (58 * motion.FINE + 1, motion.SIZE))
        self.assertEqual(seen, [[0, 23], [36, 58]], "a blink is bridged, and two counts alone are no dance")
        there = motion.her(self.body, None, self.at, first + 2, 8)
        arm = 4 + 3 * motion.BONES.index("upperL")
        self.assertLess(np.abs(there[:, arm:arm + 3] - rows[2 * motion.FINE: 10 * motion.FINE + 1, arm:arm + 3]).mean(), 0.05, "the same dance as in its phrases")
        self.body["sure"][:] = 0
        self.assertEqual(motion.whole(self.body, None, self.at)[2], [])

    def test_the_fingers_lie_on_the_same_keys(self) -> None:
        got = motion.fingers(self.body, self.at, 10, 16)
        self.assertEqual((got.shape, got.dtype), ((16 * motion.FINE + 1, 2, 6), np.uint8))
        want = np.abs(np.sin(np.interp(10 + np.arange(len(got)) / motion.FINE, np.arange(80), self.at))) * 9
        self.assertLessEqual(np.abs(got[:, 0, 1] - want).max(), 0.6)
        self.assertTrue((got[:, 1] == 9).all())
        self.assertEqual(base64.b64decode(motion.pack_fingers(got)), got.tobytes())


class ChoiceTest(StageTest):
    def setUp(self) -> None:
        super().setUp()
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        patch = mock.patch.object(songs, "HEARD", Path(folder.name))
        patch.start()
        self.addCleanup(patch.stop)

    def plan(self, answers: dict, track: dict | None = None) -> tuple[dict, list[str]]:
        asked = []

        def model(name, system, user, on_text, stop, limit, effort=None):
            asked.append(name)
            if isinstance(answers.get(name), Exception):
                raise answers[name]
            on_text(answers.get(name, ""))
        with mock.patch.object(models, "stream_model", model):
            return asyncio.run(choreo.plan(track or {"id": "x", "title": "Song"}, SECTIONS, {0: "la la"}, {})), asked

    def test_only_what_she_knows_is_taken_from_a_model(self) -> None:
        got = choreo.read(GOOD, 2)
        self.assertEqual(got["styles"], ["disco", "kpop"])
        self.assertEqual(list(got["own"]), ["star-catch"], "jelly is hers already")
        self.assertNotIn("<", got["own"]["star-catch"])
        self.assertEqual(got["hook"], ["star-catch", "saturday-point"])
        self.assertEqual(got["sections"], {"0": ["hip-bump", "two-step"]})
        self.assertEqual(got["final"], "star-catch")

    def test_a_song_keeps_its_choreography(self) -> None:
        first, asked = self.plan({model_choice.chosen("dance"): GOOD})
        self.assertEqual(asked, [model_choice.chosen("dance")])
        again, asked = self.plan({})
        self.assertEqual((again, asked), (first, []))

    def test_without_a_model_the_kind_of_music_decides(self) -> None:
        track = {"id": "y", "title": "Nobody", "taste": {"genre": [["latin", 0.8]], "style": [["deep house", 0.1], ["bachata", 0.7]]}}
        got, asked = self.plan({m: OSError("gone") for m in model_choice.pool("dance")}, track)
        self.assertEqual(asked, model_choice.pool("dance"))
        self.assertEqual(got["styles"][0], "bachata")
        self.assertEqual(choreo.by_rule({"title": "Billie Jean", "artist": "Michael Jackson"})["styles"][0], "moonwalk")
        self.assertEqual(choreo.by_rule({"title": "Song", "artist": "Nobody"}), {}, "then the tempo decides, on the page")

    def test_every_dance_that_a_kind_of_music_names_exists(self) -> None:
        named = {s for styles in choreo.SUITS.values() for s in styles} | {s for _, styles in choreo.KNOWN_FOR for s in styles}
        self.assertLessEqual(named, set(choreo.repertoire()))
        self.assertIn("heart-point", choreo.names(["kpop"]))
        self.assertIn("moonwalk-real", choreo.names(["moonwalk"]), "a recorded one")
        self.assertIn("macarena 8 ", choreo._told())
        json.dumps(choreo.repertoire())


if __name__ == "__main__":
    unittest.main()
