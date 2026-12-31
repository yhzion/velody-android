"""She dances: the choreography on the page (tools/stage/dancetest.mjs), and who chooses the dances for a song."""
import asyncio
import base64
import json
import shutil
import subprocess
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


class BendsTest(unittest.TestCase):
    """Every joint of every finger, from the points of a hand (motion.bends())."""

    def setUp(self) -> None:
        self.t = np.arange(60) / skeleton.FPS

    def points(self, turns: np.ndarray, **other) -> dict:
        """Hands whose joints are turned by so many radians: (pictures, 2, 5, 3)."""
        n, xyz = len(turns), np.zeros((len(turns), 133, 3))
        for h, s in enumerate("LR"):
            start = skeleton.P[f"hand{s}"]
            xyz[:, start] = [200 + 300 * h, 400, 0]
            for f in range(5):
                way, at = np.full(n, -2.2 + 0.3 * f), xyz[:, start, :2]
                for bone, long in enumerate((40, 16, 12, 10)):
                    way = way + (turns[:, h, f, bone - 1] if bone else 0)
                    at = at + long * np.column_stack([np.cos(way), np.sin(way)])
                    xyz[:, start + 1 + 4 * f + bone, :2] = at
        return {"t": self.t[:n], "xyz": xyz, "score": np.full((n, 133), 0.9), "who": np.zeros(n, np.int16), "video": np.zeros(n, np.uint8), **other}

    def told(self, turn: float, finger: int, joint: int) -> float:
        return (turn - motion.SLACK) / (motion.FOLDED[finger, joint] - motion.SLACK) * 254

    def test_every_joint_bends_by_itself_between_the_pictures_too(self) -> None:
        turns = np.zeros((60, 2, 5, 3))
        turns[:, 0, 1, 1] = np.linspace(0.4, 1.4, 60)
        turns[:, 1, 3, 0], turns[:, 1, 4, 2] = -0.8, 3
        times = np.linspace(self.t[0], self.t[-1], 101)
        got = motion.bends(self.points(turns), times)
        self.assertEqual((got.shape, got.dtype), ((101, 2, 5, 3), np.uint8))
        want = [self.told(v, 1, 1) for v in np.interp(times, self.t, turns[:, 0, 1, 1])]
        self.assertLessEqual(np.abs(got[:, 0, 1, 1] - want).max(), 1)
        self.assertLessEqual(np.abs(got[:, 1, 3, 0] - self.told(0.8, 3, 0)).max(), 1, "to whichever side")
        self.assertTrue((got[:, 1, 4, 2] == 254).all())
        got[:, 0, 1, 1] = got[:, 1, 3, 0] = got[:, 1, 4, 2] = 0
        self.assertFalse(got.any(), "all others are straight")

    def test_what_is_hidden_takes_nothing_from_what_is_seen(self) -> None:
        points, left, right = self.points(np.full((60, 2, 5, 3), 0.7)), skeleton.P["handL"], skeleton.P["handR"]
        points["score"][:, left + 5: left + 9] = 0.1  # the index
        points["xyz"][:, left + 12] = points["xyz"][:, left + 11]  # the tip of the middle finger lies on the joint before it
        points["xyz"][:, left + 16] = np.nan  # that of the ring finger is nowhere
        points["score"][:, right] = 0.1  # a wrist
        want = np.zeros((2, 5, 3), bool)
        want[0, 1], want[0, 2:4, 2], want[1, :, 0] = True, True, True
        got = motion.bends(points, self.t)
        np.testing.assert_array_equal(got == motion.UNSEEN, np.broadcast_to(want, got.shape))
        whole = motion.bends(self.points(np.full((60, 2, 5, 3), 0.7)), self.t)
        np.testing.assert_array_equal(got[:, ~want], whole[:, ~want])

    def test_nothing_is_made_up_over_a_gap_or_between_two_who_dance(self) -> None:
        turns = np.full((60, 2, 5, 3), 0.3)
        turns[30:] = 0.8
        other = np.arange(60) >= 30
        before, after = (motion.bends(self.points(np.full((60, 2, 5, 3), v)), self.t[:1])[0] for v in (0.3, 0.8))
        seam = np.array([self.t[29], (self.t[29] + self.t[30]) / 2, self.t[30]])
        for name, more in (("who", {"who": other * 1}), ("video", {"video": other * 1}), ("gap", {"t": self.t + other * 0.5})):
            with self.subTest(name):
                got = motion.bends(self.points(turns, **more), seam + ([0, 0.25, 0.5] if name == "gap" else 0))
                np.testing.assert_array_equal(got, [before, np.full((2, 5, 3), motion.UNSEEN), after])
        points = self.points(np.full((60, 2, 5, 3), 0.8))
        points["score"][10:13] = points["score"][20:40] = 0.1
        got = motion.bends(points, np.r_[-1, self.t, 9])
        unseen = np.r_[True, (np.arange(60) >= 20) & (np.arange(60) < 40), True]
        np.testing.assert_array_equal((got == motion.UNSEEN).all((1, 2, 3)), unseen, "a blink is bridged")
        self.assertEqual((got == motion.UNSEEN).any((1, 2, 3)).tolist(), unseen.tolist())

    def test_one_wrong_picture_leaves_no_trace(self) -> None:
        turns = np.full((60, 2, 5, 3), 0.5)
        turns[30] = 0.9
        got = motion.bends(self.points(turns), self.t)
        self.assertLessEqual(np.ptp(got.astype(int), 0).max(), 1)

    def test_points_that_are_broken_tell_nothing(self) -> None:
        good = self.points(np.zeros((60, 2, 5, 3)))
        broken = [None, {}, {k: v for k, v in good.items() if k != "who"}, {**good, "t": good["t"][::-1]}, {**good, "t": good["t"][:-1]}, {**good, "xyz": good["xyz"][:, :91]},
                  {**good, "score": np.array("no")}, {k: v[:0] for k, v in good.items()}]
        for points in broken:
            got = motion.bends(points, self.t)
            self.assertEqual((got.shape, set(got.ravel().tolist())), ((60, 2, 5, 3), {motion.UNSEEN}))


class ChoiceTest(StageTest):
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

    def test_every_play_gets_a_choreography_of_its_own(self) -> None:
        for said, hook in ((GOOD, "star-catch"), (GOOD.replace("star-catch", "moon-catch"), "moon-catch")):
            got, asked = self.plan({model_choice.chosen("dance"): said})
            self.assertEqual((asked, got["hook"][0]), ([model_choice.chosen("dance")], hook))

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
        self.assertIn("heart-point", choreo.repertoire()["kpop"]["moves"])
        self.assertIn("moonwalk-real", choreo.repertoire()["moonwalk"]["moves"], "a recorded one")
        self.assertIn("macarena 8 ", choreo._told())
        json.dumps(choreo.repertoire())


if __name__ == "__main__":
    unittest.main()
