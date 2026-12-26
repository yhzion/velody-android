"""Whether a dance is in time, whom the watcher follows, which video is taken: all sounds, dancers and videos here are invented."""
import importlib.util
import json
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import Future
from pathlib import Path
from unittest import mock

import numpy as np
from test_stage_point_dance import LINES, TRACK, Dances, beats, filmed, invented
from test_stage_sandbox import StageTest

import dance_judge
import dance_sync
import point_dance
import skeleton

RUN, POPEN = subprocess.run, subprocess.Popen


class SoundTest(unittest.TestCase):
    def test_a_sound_lies_where_it_belongs_and_another_speed_nowhere(self) -> None:
        rng = np.random.default_rng(1)
        song = rng.normal(size=(6000, 24)).astype(np.float32)
        noisy = np.concatenate([rng.normal(size=(250, 24)), song + rng.normal(size=song.shape) * 0.8]).astype(np.float32)
        offset, match, spans = dance_sync.lay(noisy, song)
        self.assertAlmostEqual(offset, 250 * dance_sync.HOP / dance_sync.RATE, delta=0.02)
        self.assertGreater(match, 0.95)
        self.assertEqual(len(spans), 1)
        self.assertEqual(spans[0][0], 0.0)
        self.assertAlmostEqual(spans[0][1], 6000 * dance_sync.HOP / dance_sync.RATE, delta=0.02, msg="from the first second to the last")
        faster = song[(np.arange(5200) * 6000 / 5200).astype(int)]
        self.assertLess(dance_sync.lay(faster, song)[1], 0.3)
        cut = np.concatenate([song[:2000], song[4000:]])
        self.assertLess(dance_sync.lay(cut, song)[1], 0.75, "a video that leaves something out has only a part")

    def test_the_waves_tell_the_offset_finer_than_a_step_and_whether_the_two_part(self) -> None:
        rate = dance_sync.RATE
        song = np.random.default_rng(4).normal(size=60 * rate)
        at = np.arange(60 * rate, dtype=float)
        for late, slower in ((0.0123, 0.0), (-0.0077, 0.0008)):
            video = np.r_[np.zeros(2 * rate), np.interp(at * (1 - slower) - late * rate, at, song)]
            offset, drift, share = dance_sync.refined(video, song, 2.0, [[0.0, 58.0]])
            self.assertAlmostEqual(offset, 2.0 + late + slower * 29, delta=0.003)
            self.assertAlmostEqual(drift, slower * 50_000, delta=6)
            self.assertGreater(share, 0.8)
        other = np.random.default_rng(5).normal(size=62 * rate)
        self.assertEqual(dance_sync.refined(other, song, 2.0, [[0.0, 58.0]]), (2.0, 0.0, 0.0), "another recording proves nothing")


class DancerTest(unittest.TestCase):
    def test_two_who_dance_the_same_tell_who_is_late_and_who_is_a_mirror(self) -> None:
        one = invented(40.0)
        late = {**one, "t": one["t"] + 0.2}
        got = dance_sync.between(one, late)
        self.assertAlmostEqual(got["late_ms"], 200, delta=8)
        self.assertGreater(got["like"], 0.9)
        shown = skeleton.body(filmed(one, mirrored=True))
        got = dance_sync.between(one, {**shown, "t": one["t"]})
        self.assertGreater(got["unlike"], 0.8)
        self.assertLess(got["like"], 0.5)
        self.assertIsNone(dance_sync.between(one, {**one, "t": one["t"] + 100}), "never seen together")

    def test_what_the_music_says_is_read_from_where_a_dance_fits_best(self) -> None:
        places = np.random.default_rng(6).normal(size=601) * 0.1
        places[299:303] += [1, 2, 3, 2]
        self.assertEqual({k: v for k, v in dance_sync._judged(places).items() if k != "clear"}, {"late_ms": 20, "says": "in time"})
        self.assertEqual(dance_sync._judged(places, 10)["says"], "out of time")
        self.assertEqual(dance_sync._judged(np.zeros(601))["says"], "unclear")

    def test_the_kept_ear_hears_a_dance_against_its_music(self) -> None:
        sound = np.random.default_rng(7).normal(size=(9600, 23)).astype(np.float32)
        got = dance_sync.heard({**invented(), "lengths": None}, sound, beats())
        self.assertIn(got["says"], ("in time", "unclear", "out of time"))
        self.assertLessEqual(abs(got["late_ms"]), 340)


class JoinTest(unittest.TestCase):
    def test_she_goes_on_from_where_she_is_when_another_dancer_is_followed(self) -> None:
        one = invented(20.0)
        part = lambda a, z, aside: ((t := one["t"])[(t >= a) & (t < z)], {k: v if k == "lengths" else (v + [aside, 0, 0] if k == "way" else v)[(t >= a) & (t < z)] for k, v in one.items()})  # noqa: E731
        got = skeleton.joined([part(8, 20, 1.5), part(0, 10, 0.0)])  # two seconds were seen of both
        self.assertTrue((np.diff(got["t"]) > 0).all())
        self.assertLess(np.diff(got["t"]).max(), 0.2)
        step = np.abs(np.diff(got["way"][:, 0])) / np.diff(got["t"])
        self.assertLess(step.max(), 2.5, "a leap")
        self.assertAlmostEqual(got["way"][-1, 0] - one["way"][-1, 0], 1.5, places=2)


class CentreTest(StageTest):
    """The watcher's way of telling who is who, without a picture."""

    def setUp(self) -> None:
        super().setUp()
        spec = importlib.util.spec_from_file_location("dance_watch_centre", Path(point_dance.__file__).with_name("dance_watch.py"))
        self.watch = importlib.util.module_from_spec(spec)
        with mock.patch.dict(sys.modules, {} if importlib.util.find_spec("cv2") else {"cv2": mock.MagicMock()}):
            spec.loader.exec_module(self.watch)

    def followed(self, ways: list) -> tuple[np.ndarray, np.ndarray]:
        """`ways`: for every dancer look -> middle in shares of the picture, or None while hidden. Tells the middle of who is followed, and their number."""
        looks = []
        worn = np.eye(192, dtype=np.float32)
        for i in range(100):
            there = [(k, w(i)) for k, w in enumerate(ways) if w(i) is not None]
            looks.append((np.array([[x * 1280 - 60, 200, x * 1280 + 60, 650] for _, x in there]).reshape(-1, 4), [worn[k] for k, _ in there]))
        who, boxes = self.watch.centre(self.watch.follow(looks), looks, (720, 1280))
        return (boxes[:, 0] + boxes[:, 2]) / 2 / 1280, who

    def test_the_one_who_stays_in_the_centre_is_followed_and_one_who_only_passes_is_not(self) -> None:
        middle, who = self.followed([lambda i: 0.5, lambda i: 0.2, lambda i: 0.1 + 0.8 * i / 100])
        np.testing.assert_allclose(middle, 0.5, atol=0.02)
        self.assertEqual(len(set(who)), 1)

    def test_when_the_centre_changes_hands_she_goes_over_once(self) -> None:
        away = lambda a, b: lambda i: a + (b - a) * np.clip((i - 40) / 12, 0, 1)  # noqa: E731
        middle, who = self.followed([away(0.5, 0.15), away(0.15, 0.5), lambda i: 0.85])
        self.assertEqual(int((np.diff(who) != 0).sum()), 1)
        self.assertTrue(np.all(np.abs(middle[[0, 20, 38, 60, 99]] - 0.5) < 0.03), middle[[0, 20, 38, 60, 99]])

    def test_somebody_who_was_hidden_for_a_moment_is_still_the_same(self) -> None:
        _, who = self.followed([lambda i: None if 30 <= i < 35 else 0.5 + i * 0.001, lambda i: 0.2])
        self.assertEqual(len(set(who)), 1)

    def test_who_goes_with_whom_is_what_is_worth_most_together(self) -> None:
        rng = np.random.default_rng(8)
        from itertools import permutations
        for shape in ((3, 5), (5, 3), (4, 4)):
            worth = rng.random(shape)
            wide = worth if shape[0] <= shape[1] else worth.T
            best = max(sum(wide[i, j] for i, j in enumerate(p)) for p in permutations(range(wide.shape[1]), wide.shape[0]))
            self.assertAlmostEqual(sum(worth[i, j] for i, j in self.watch.pairs(worth)), best)


SEEN = {"cuts": 0, "shake": 0.1, "sharp": 20.0, "people": 1.0, "seen": 0.75, "whole": 1.0, "back": 0.05, "tall": 0.7, "size": [1280, 720]}


class JudgeTest(StageTest):
    def test_one_from_the_front_who_stands_free_is_worth_most_and_who_plays_an_instrument_nothing(self) -> None:
        points = lambda **other: dance_judge.measured(SEEN | other, 5, 1.0)  # noqa: E731
        self.assertGreater(points(), points(people=7.0))
        self.assertGreater(points(people=7.0, tall=0.5), points(back=0.95), "a lesson filmed from behind")
        self.assertGreater(points(), points(shake=4.0))
        self.assertEqual(dance_judge.unfit(SEEN | {"people": 7.0}), "", "a group will do")
        for bad in ({"whole": 0.43}, {"seen": 0.1}, {"cuts": 9}, {"shake": 20.0}):
            self.assertTrue(dance_judge.unfit(SEEN | bad), bad)

    def test_the_word_of_the_judge_is_read_and_without_one_the_measures_decide(self) -> None:
        said = "1: 4 | none | small and dark\n2: 9 | yes | one dancer, sharp\nORDER: 2, 1"
        with mock.patch.object(dance_judge, "ask", return_value=said):
            got = dance_judge.pick("x", [("a", ""), ("b", "")], [b"", b""])
        self.assertEqual([(g["score"], g["backwards"], g["place"]) for g in got], [(4, False, 1), (9, True, 0)])
        self.assertIsNone(dance_judge.pick("x", [("a", "")], [b""]), "nobody answers")

    def test_a_model_that_only_thought_has_said_nothing(self) -> None:
        answer = mock.MagicMock()
        answer.__enter__.return_value.read.return_value = json.dumps({"choices": [{"message": {"content": None, "reasoning": "hm"}}]}).encode()
        with mock.patch("urllib.request.urlopen", return_value=answer):
            self.assertEqual(dance_judge.ask("", ""), "")


class Eyes:
    """A watcher that sees `invented()` in every video, from second `from_` to `to` of the song, `late` seconds too late, in a mirror or not."""

    def __init__(self, videos: dict):
        self.videos, self.windows, self.process = videos, [], mock.Mock()

    def survey(self, asked):
        for _, _, sheet in asked:
            sheet.write_bytes(b"")
        return [SEEN for _ in asked]

    def read(self, video, windows, out):
        what = {"from": 0, "to": 96, "late": 0.0, "mirrored": False, **self.videos[video.stem.partition(".")[0]]}
        body = invented()
        out.mkdir(exist_ok=True)
        for a, z in windows:
            self.windows.append((video.name, a, z))
            there = (body["t"] + 5 >= a) & (body["t"] + 5 <= z) & (body["t"] >= what["from"]) & (body["t"] <= what["to"])
            moved = {k: v if k == "lengths" else v[there] for k, v in body.items()}
            if not there.any():
                yield {"file": None}
                continue
            seen = filmed(moved, what["mirrored"]) | {"t": moved["t"] + 5 + what["late"]}
            np.savez(file := out / f"{a:.2f}.npz", **seen)
            yield {"file": str(file), "dancer": [500, 50, 780, 640], "people": 1.0}


@unittest.skipUnless(shutil.which("sh"), "no shell")
class LearnTest(Dances):
    def learned(self, videos: dict, heard: str = "unclear", spans: dict | None = None):
        eyes = Eyes(videos)
        found = Future()
        found.set_result([point_dance.Video(n, f"{n} dance practice", "x", 100, 5.0 - i, match=1.0, offset=5.0, spans=(spans or {}).get(n, [[0.0, 96.0]])) for i, n in enumerate(videos)])
        words = Future()
        words.set_result("")

        def laid(study, videos, song):
            study.watcher, study.song, study.sound = eyes, song(), np.zeros((9600, 24), np.float32)
            return videos, None

        def fetch(video, folder, sound):
            (file := folder / f"{video}.v.mp4").write_bytes(b"pictures")
            return file
        self.program.side_effect = None
        eyes.close = lambda: None
        with mock.patch.object(point_dance, "scout", return_value=(found, words)), mock.patch.object(point_dance._Study, "laid", laid), mock.patch.object(point_dance, "_fetch", fetch), \
                mock.patch.object(dance_sync, "begins", return_value=0.0), mock.patch.object(point_dance, "_strips", return_value=b""), mock.patch.object(dance_judge, "ask", return_value=""), \
                mock.patch.object(dance_sync, "heard", return_value={"late_ms": 0, "clear": 0.0, "says": heard}):
            file = point_dance.learn({**TRACK, "members": 5}, lambda: point_dance.Song(Path("x"), beats(), LINES))
        return skeleton.read(file)[0], skeleton.points(file), eyes

    def test_what_one_video_lacks_comes_from_another_and_nothing_is_left_behind(self) -> None:
        head, points, _ = self.learned({"first": {"to": 70}, "second": {}})
        self.assertGreater(head["covers"], 0.98)
        self.assertEqual([v["id"] for v in head["videos"]], ["first", "second"])
        self.assertEqual((head["dancers"], head["sync"]["says"]), (5, "in time"))
        self.assertGreater(points["t"][-1], 94)
        self.assertEqual({int(v) for v in points["video"][points["t"] > 72]}, {1})
        self.assertEqual((points["xyz"].shape[1:], points["score"].dtype.kind, bool((np.diff(points["t"]) > 0).all())), ((133, 3), "f", True))
        self.assertEqual(sorted(f.name for f in self.folder.iterdir()), ["abc_123.jsonl", "abc_123.keypoints.npz"])

    def test_a_mirror_that_no_title_tells_of_is_turned_back(self) -> None:
        head, _, _ = self.learned({"first": {"to": 70}, "second": {"mirrored": True}})
        self.assertEqual([v["mirrored"] for v in head["videos"]], [False, True])
        kept, want = skeleton.read(point_dance._file("abc_123"))[1], invented()
        arm = skeleton.JOINTS.index("shoulderL")
        late = kept["t"] > 72
        np.testing.assert_allclose(kept["turns"][late, arm, 2], np.interp(kept["t"][late], want["t"], want["turns"][:, arm, 2]), atol=0.25)

    def test_a_video_whose_pictures_run_late_is_not_the_one(self) -> None:
        head, _, _ = self.learned({"late": {"late": 0.3}, "good": {}, "other": {}})
        self.assertEqual(head["source"]["title"], "good dance practice")
        with self.assertRaisesRegex(point_dance.Unlearned, "out of time"):
            self.learned({"alone": {}}, heard="out of time")
        self.assertEqual(head["sync"]["says"], "in time")

    def test_what_breaks_leaves_no_video(self) -> None:
        with mock.patch.object(Eyes, "read", side_effect=OSError("gone")), self.assertRaisesRegex(point_dance.Unlearned, "it broke"):
            self.learned({"first": {}})
        self.assertEqual(list(self.folder.iterdir()), [])

    def test_an_old_dance_stays_until_a_new_one_is_done(self) -> None:
        old = self.keep().read_bytes()
        with self.assertRaises(point_dance.Unlearned):
            self.learned({"alone": {}}, heard="out of time")
        self.assertEqual({f.name: f.read_bytes() for f in self.folder.iterdir()}, {"abc_123.jsonl": old})
        self.learned({"first": {}, "second": {}})
        self.assertNotEqual(point_dance._file("abc_123").read_bytes(), old)

    def test_a_dance_that_is_given_up_halfway_can_be_danced_but_is_not_done(self) -> None:
        with mock.patch.object(point_dance._Study, "completed", side_effect=OSError("gone")), self.assertRaises(point_dance.Unlearned):
            self.learned({"first": {}})
        self.assertEqual([f.name for f in self.folder.iterdir()], ["abc_123.jsonl"])
        self.assertIsNotNone(point_dance.move(point_dance._file("abc_123"), beats(), track_id="abc_123"))

    def test_nobody_has_to_live_for_the_videos_to_be_deleted(self) -> None:
        with tempfile.TemporaryDirectory() as home:
            (folder := Path(home, "f")).mkdir()
            (folder / "v.mp4").write_bytes(b"x")
            code = f"import sys, os, signal; import point_dance, pathlib; b = point_dance._broom(pathlib.Path({str(folder)!r})); os.kill(os.getpid(), signal.SIGKILL)"
            with mock.patch("subprocess.run", RUN), mock.patch("subprocess.Popen", POPEN):
                self.assertEqual(RUN([sys.executable, "-c", code], env={"HOME": home, "PATH": "/usr/bin:/bin", "PYTHONPATH": ":".join(filter(None, sys.path))}).returncode, -9)
            for _ in range(100):
                if not folder.exists():
                    break
                time.sleep(0.02)
            self.assertFalse(folder.exists())


if __name__ == "__main__":
    unittest.main()
