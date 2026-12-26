"""One premium recording a night: the recordings, the watcher and the answers here are all invented."""
import importlib.util
import json
import sqlite3
import sys
import tempfile
import threading
import time
import types
import unittest
from pathlib import Path
from unittest import mock

from test_stage_sandbox import StageTest

import point_dance
import premium_night

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("learn_premium", ROOT / "tools/dance/learn.py")
learn = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(learn)

DAY = 86400


def manifest(name: str) -> dict:
    return {"version": 1, "recording": {"id": name, "title": f"Song {name}", "artist": "Nobody", "duration_ms": None, "frames": None}, "edition": "made up",
            "roster": {"version": 1, "sources": [], "members": []},
            "sources": [{"id": s, "type": "wide", "status": "analysed", "where": f"file {s}", "origin": s} for s in ("one", "two")],
            "roles": [], "instrumental": [], "coverage": {k: [] for k in ("voice", "dance", "centre", "camera")}, "facts": []}


class Process:
    """What a guard needs to see of a process."""

    def __init__(self):
        self.gone = threading.Event()

    def poll(self):
        return 0 if self.gone.is_set() else None

    def kill(self):
        self.gone.set()

    def wait(self):
        self.gone.set()


class Child(Process):
    """The process of premium_night.answer(), without being one."""

    def __init__(self, command, **_):
        super().__init__()
        self.pid, self.kind = 2 ** 30, command[-1]

    def communicate(self, text):
        told = premium_night.answer(self.kind, text)
        self.gone.set()
        return told, None


class NightTest(StageTest):
    def setUp(self) -> None:
        super().setUp()
        place = tempfile.TemporaryDirectory()
        self.addCleanup(place.cleanup)
        self.root = Path(place.name)
        self.end = time.time() + 3600
        self.watched, self.prepared, self.asked = [], [], []
        self.state, self.model = "incomplete", "a model"
        self.group = lambda watcher, video, out: self.measured(out)
        test = self

        class Watcher:
            def __init__(self):
                self.process = Process()

            def _ask(self, what, answer):
                test.watched.append(Path(what["group"]["video"]).name)
                return test.group(self, **what[answer])

        def prepare(folder, request, archives):
            self.prepared.append((folder.name, sorted(archives), request))
            return {"state": self.state, "blockers": [{"stage": "recovery", "rule": "unseen", "what": "member a", "from": 3, "till": 9}], "conflicts": []}

        def propose(manifest, summary):
            self.asked.append(summary)
            return {"advisory": True, "findings": [{"id": "F1"}], "model": self.model}
        self.scout = types.SimpleNamespace(propose=propose, discover=mock.Mock(return_value=[{"id": "elsewhere"}]))
        for patch in (mock.patch.object(premium_night, "ROOT", self.root), mock.patch.object(premium_night, "LOOK_S", .005), mock.patch.object(premium_night, "WAIT_S", .005),
                      mock.patch.object(point_dance, "Watcher", Watcher), mock.patch("subprocess.Popen", Child),
                      mock.patch.dict(sys.modules, {"premium_build": types.SimpleNamespace(prepare=prepare), "premium_scout": self.scout})):
            patch.start()
            self.addCleanup(patch.stop)

    @staticmethod
    def measured(out: str) -> dict:
        Path(out).write_bytes(b"measured")
        return {"file": out, "frames": 9, "rows": 18}

    def hand_over(self, name: str, *sources: dict, **more) -> Path:
        folder = self.root / name
        folder.mkdir(exist_ok=True)
        for s in sources:
            if "video" in s and not (folder / s["video"]).exists():
                (folder / s["video"]).write_bytes(b"pictures")
        (folder / "request.json").write_text(json.dumps({"manifest": manifest(name), "sources": list(sources), **more}))
        return folder

    def night(self, number: int = 0, quiet=lambda: True) -> dict:
        return premium_night.night(quiet, self.end + number * DAY)

    def test_one_a_night_in_turns_and_nothing_twice(self) -> None:
        for name in "ab":
            self.hand_over(name, {"id": "one", "video": f"{name}.mp4"})
        self.assertEqual([self.night(n)["recording"] for n in (0, 0, 1, 2)], ["a", "", "b", ""])
        self.assertEqual((self.watched, len(self.prepared), len(self.asked)), (["a.mp4", "b.mp4"], 2, 2))
        self.assertEqual(self.asked[0]["blockers"], [{"scope": "member", "id": "a", "from": 3, "till": 9, "why": "unseen"}])

    def test_naming_the_dancers_does_not_measure_them_again(self) -> None:
        self.hand_over("a", {"id": "one", "video": "a.mp4"})
        self.night()
        self.hand_over("a", {"id": "one", "video": "a.mp4", "tracks": {"1": "somebody"}})
        self.assertEqual(self.night(1)["did"][0], "prepare")
        self.assertEqual((self.watched, len(self.prepared)), (["a.mp4"], 2))

    def test_sources_whose_names_differ_only_by_a_space_are_two(self) -> None:
        names, told = ("one", "one "), manifest("a")
        for source, name in zip(told["sources"], names):
            source |= {"id": name, "where": f"file {name!r}"}
        self.hand_over("a", *({"id": name, "video": f"{n}.mp4"} for n, name in enumerate(names)), manifest=told)

        def group(watcher, video, out):
            self.assertLessEqual(len(self.watched), 2, "one takes the place of the other, for ever")
            return self.measured(out)
        self.group = group
        self.assertEqual(self.night()["did"], ["measure one", "measure one ", "prepare", "propose"])
        self.assertEqual((self.watched, self.prepared[0][1]), (["0.mp4", "1.mp4"], list(names)))
        self.assertEqual(self.night(1)["recording"], "")

    def test_storage_that_fails_is_tried_again_but_not_for_ever(self) -> None:
        good = {"state": "candidate", "blockers": [], "conflicts": []}
        for name, broken in (("a", OSError("no space left")), ("b", sqlite3.OperationalError("database is locked"))):
            folder = self.hand_over(name, {"id": "one", "video": f"{name}.mp4"})
            with self.subTest(name), mock.patch.object(sys.modules["premium_build"], "prepare", side_effect=[broken, good]):
                told = self.night()
                self.assertEqual((told["failed"], told["state"]), (["prepare"], "incomplete"))
                told = self.night(1)
                self.assertEqual((told["did"], told["state"]), (["prepare"], "candidate"))
            (folder / "request.json").unlink()
            (self.root / "night.json").unlink()
        self.hand_over("c", {"id": "one", "video": "c.mp4"})
        with mock.patch.object(sys.modules["premium_build"], "prepare", side_effect=OSError("no space left")) as prepare:
            told = [self.night(n) for n in range(premium_night.TRIES + 1)]
        self.assertEqual((prepare.call_count, told[-1]["recording"]), (premium_night.TRIES, ""))

    def test_he_comes_first_and_that_is_no_failure(self) -> None:
        folder = self.hand_over("a", {"id": "one", "video": "a.mp4"})
        here = []  # what he does while the video is read

        def group(watcher, video, out):
            if len(self.watched) > 1:
                return self.measured(out)
            here.append("he talks")
            self.assertTrue(watcher.process.gone.wait(5), "the watcher has to go")
            raise point_dance.Unlearned("the watcher is gone", point_dance.BROKEN_S)

        def quiet():
            if here and here.pop():
                return False
            return True
        self.group = group
        told = self.night(quiet=quiet)
        self.assertEqual((self.watched, told["failed"], told["did"][0]), (["a.mp4"] * 2, [], "measure one"))
        self.assertEqual(json.loads((folder / "state.json").read_text())["steps"]["measure one"]["tries"], 0)

    def test_what_the_morning_broke_off_goes_on_in_the_same_night(self) -> None:
        self.hand_over("a", {"id": "one", "video": "a.mp4"}, {"id": "two", "video": "b.mp4"})
        self.hand_over("b", {"id": "one", "video": "c.mp4"})
        busy = []

        def group(watcher, video, out):
            busy.append(True)  # from now on he needs it until the morning
            return self.measured(out)
        self.group = group
        clock = time.time
        with mock.patch.object(premium_night.time, "time", lambda: clock() + (DAY if len(busy) == 1 else 0)):
            told = self.night(quiet=lambda: len(busy) != 1)
        self.assertEqual((told["did"], bool(told["stopped"])), (["measure one"], True))
        self.assertEqual(self.night()["recording"], "a")
        self.assertEqual(self.watched, ["a.mp4", "b.mp4"])

    def test_a_video_that_cannot_be_read_is_given_up_after_some_nights(self) -> None:
        self.hand_over("a", {"id": "one", "video": "a.mp4"})
        self.group = lambda watcher, video, out: {"file": None, "error": "this is no video"}
        told = [self.night(n) for n in range(premium_night.TRIES + 1)]
        self.assertEqual((len(self.watched), len(self.prepared), told[-1]["recording"]), (premium_night.TRIES, 1, ""))
        self.assertIn("one: this is no video", told[0]["missing"])

    def test_a_full_graphics_card_holds_up_only_the_videos(self) -> None:
        folder = self.hand_over("a", {"id": "one", "video": "a.mp4"}, {"id": "two", "archive": "two.npz"})
        (folder / "two.npz").write_bytes(b"measured")
        self.state = "candidate"
        with mock.patch.object(point_dance, "Watcher", side_effect=point_dance.Unlearned("no room on the graphics card", 0)):
            told = [self.night(n) for n in range(premium_night.TRIES + 1)][-1]
        self.assertEqual((told["failed"], told["state"]), (["measure one"], "incomplete"), "it is never given up, and no candidate without it")
        self.assertEqual([p[1] for p in self.prepared], [["two"]])
        self.night(9)
        self.assertEqual(self.prepared[-1][1], ["one", "two"])

    def test_nothing_outside_of_the_folder_is_opened(self) -> None:
        (self.root / "secret.mp4").write_bytes(b"pictures")
        for name, video in (("a", "../secret.mp4"), ("b", str(self.root / "secret.mp4")), ("c", "list.m3u8"), ("d", "link.mp4")):
            folder = self.hand_over(name, {"id": "one", "archive": "none.npz"})
            if name == "d":
                (folder / "link.mp4").symlink_to(self.root / "secret.mp4")
            (folder / "request.json").write_text(json.dumps({"manifest": manifest(name), "sources": [{"id": "one", "video": video}]}))
        self.hand_over("e", {"id": "one", "video": "e.mp4"})
        told = self.night()
        self.assertEqual((sorted(told["refused"]), told["recording"], self.watched), (list("abcd"), "e", ["e.mp4"]))

    def test_a_link_in_the_place_of_what_is_kept_here_is_refused(self) -> None:
        outside = self.root / ".elsewhere"
        outside.mkdir()
        for name, linked in (("a", "request.json"), ("b", "state.json"), ("c", "measured"), ("d", "prepared")):
            folder = self.hand_over(name, {"id": "one", "video": f"{name}.mp4"})
            there = outside / linked
            if linked == "request.json":
                (folder / linked).rename(there)
            elif linked == "state.json":
                there.write_text('{"last": "never"}')
            else:
                there.mkdir()
            (folder / linked).symlink_to(there)
        told = self.night()
        self.assertEqual((sorted(told["refused"]), told["recording"], self.watched), (list("abcd"), "", []))
        self.assertEqual((outside / "state.json").read_text(), '{"last": "never"}')
        self.assertEqual([*(outside / "measured").iterdir(), *(outside / "prepared").iterdir()], [])

    def test_a_link_inside_of_the_folder_does_not_hide_a_playlist(self) -> None:
        folder = self.hand_over("a", {"id": "one", "video": "a.mp4"})
        (folder / "a.mp4").unlink()
        (folder / "list.m3u8").write_text("#EXTM3U\n")
        (folder / "a.mp4").symlink_to("list.m3u8")
        self.assertEqual((list(self.night()["refused"]), self.watched), (["a"], []))

    def test_a_link_in_the_place_of_a_half_file_is_not_written_through(self) -> None:
        folder = self.hand_over("a", {"id": "one", "video": "a.mp4"})
        outside = self.root / "outside.txt"
        outside.write_text("mine")
        for name in ("state.json", "suggested.json"):
            (folder / f"{name}.part").symlink_to(outside)
        (self.root / "night.json.part").symlink_to(outside)
        self.assertEqual(self.night()["did"], ["measure one", "prepare", "propose"])
        self.assertEqual(outside.read_text(), "mine")
        self.assertEqual([p.name for p in self.root.rglob("*.part")], [])
        self.assertEqual((folder / "state.json").stat().st_mode & 0o777, 0o600)

    def test_nothing_is_done_where_the_root_is_a_link(self) -> None:
        real, link = self.root / "real", self.root / "link"
        real.mkdir()
        link.symlink_to(real)
        self.root = real
        self.hand_over("a", {"id": "one", "video": "a.mp4"}, discover=True)
        with mock.patch.object(premium_night, "ROOT", link):
            self.assertTrue(self.night()["stopped"])
            premium_night.discover(lambda: True, self.end)
        self.assertEqual(([p.name for p in real.iterdir()], self.watched), (["a"], []))
        self.scout.discover.assert_not_called()

    def test_a_measurement_that_is_only_claimed_is_a_failure(self) -> None:
        outside = self.root / "outside.npz"
        outside.write_bytes(b"of somebody else")
        for name, leave in (("a", lambda out: None), ("b", lambda out: Path(out).symlink_to(outside))):
            self.hand_over(name, {"id": "one", "video": f"{name}.mp4"})

            def group(watcher, video, out, leave=leave):
                leave(out)
                return {"file": out, "frames": 9}
            self.group = group
            with self.subTest(name):
                told = self.night(ord(name) - ord("a"))
                self.assertEqual((told["recording"], told["failed"]), (name, ["measure one"]))
                self.assertEqual(self.prepared[-1][:2], (name, []))

    def test_a_model_that_was_away_is_asked_again(self) -> None:
        folder = self.hand_over("a", {"id": "one", "video": "a.mp4"})
        self.model = None
        self.assertEqual(self.night()["failed"], ["propose"])
        self.assertTrue((folder / "suggested.json").exists(), "what was reckoned without it is kept")
        self.model = "a model"
        self.assertEqual(self.night(1)["did"], ["propose"])

    def test_the_word_of_the_ledger_is_not_kept_here(self) -> None:
        self.hand_over("a", {"id": "one", "video": "a.mp4"})
        self.state = "approved"
        self.assertEqual((self.night()["state"], self.asked), ("candidate", []))

    def test_the_web_is_asked_only_for_whom_that_was_wanted(self) -> None:
        self.hand_over("a", {"id": "one", "video": "a.mp4"}, discover="yes")
        folder = self.hand_over("b", {"id": "one", "video": "b.mp4"}, discover=True)
        before = (folder / "request.json").read_bytes()
        self.night()
        self.scout.discover.assert_not_called()
        for _ in range(2):
            premium_night.discover(lambda: True, self.end)
        self.scout.discover.assert_called_once()
        self.assertEqual(json.loads((folder / "discovered.json").read_text())["discover"], [{"id": "elsewhere"}])
        self.assertEqual((folder / "request.json").read_bytes(), before)

    def test_the_web_is_not_asked_after_the_time_for_it(self) -> None:
        folder = self.hand_over("a", {"id": "one", "video": "a.mp4"}, discover=True)
        premium_night.discover(lambda: True, time.time() - 1)
        self.scout.discover.assert_not_called()
        killed = threading.Event()

        def search(_):
            self.assertTrue(killed.wait(5), "it has to end with its time, not at the next look")
            raise OSError("killed")
        self.scout.discover.side_effect = search
        with mock.patch.object(premium_night, "LOOK_S", 60), mock.patch.object(premium_night.os, "killpg", lambda *_: killed.set()):
            premium_night.discover(lambda: True, time.time() + .2)
        self.scout.discover.assert_called_once()
        self.assertTrue(killed.is_set())
        self.assertFalse((folder / "state.json").exists(), "that is no failure")

    def test_the_dances_of_one_come_first_and_do_not_suffer(self) -> None:
        order = []

        def solo(*_):
            order.append("solo")
            return {"asked": 1, "known": 1, "later": 0, "learned": [], "failed": {}, "stopped": ""}

        def broken(quiet, end):
            order.append("premium")
            raise RuntimeError("broken")
        for args, wanted in ((["--until", "07:00"], ["solo", "premium"]), ([], ["solo"])):
            order.clear()
            with self.subTest(args), mock.patch.object(sys, "argv", ["learn.py", "A - B", *args]), mock.patch.object(learn, "Quiet", lambda: lambda: True), \
                    mock.patch.object(learn, "run", solo), mock.patch.object(premium_night, "night", broken), mock.patch.object(premium_night, "discover", side_effect=OSError("broken")), \
                    mock.patch("builtins.print") as said:
                learn.main()
            self.assertEqual(order, wanted)
            said.assert_called_once()

    def test_only_what_needs_no_web_goes_on_until_the_morning(self) -> None:
        for left, asked in ((3600, True), (-1, False)):
            end = time.time() + learn.music.REFUSED_S + left
            with self.subTest(left), mock.patch.object(sys, "argv", ["learn.py", "--until", "07:00"]), mock.patch.object(learn, "Quiet", lambda: lambda: True), \
                    mock.patch.object(learn, "deadline", lambda _: end), mock.patch.object(premium_night, "night", return_value={}) as night, \
                    mock.patch.object(premium_night, "discover") as discover, mock.patch("builtins.print"):
                learn.main()
            self.assertEqual([c.args[1] for c in discover.call_args_list], [end - learn.music.REFUSED_S] if asked else [])
            self.assertEqual(night.call_args.args[1], end)

    def test_a_long_list_of_dances_leaves_the_last_hours_to_premium(self) -> None:
        clock, tried, left = [time.time()], [], []
        end, song_s = clock[0] + 7 * 3600, 600

        def recording(song):
            tried.append(song["title"])
            clock[0] += song_s
            raise point_dance.Unlearned("no video of its dance was found", 14 * DAY)

        def pause(seconds):
            clock[0] += seconds

        def night(quiet, until):
            left.append(until - clock[0])
            return {}
        songs = [f"A - t{n}" for n in range(100)]
        with mock.patch.object(sys, "argv", ["learn.py", *songs, "--most", "300", "--until", "07:00"]), mock.patch.object(learn, "Quiet", lambda: lambda: True), \
                mock.patch.object(learn, "deadline", lambda _: end), mock.patch.object(learn.time, "time", lambda: clock[0]), mock.patch.object(learn.time, "sleep", pause), \
                mock.patch.object(learn, "_recording", recording), mock.patch.object(point_dance, "DANCES", self.root), mock.patch.object(point_dance, "known", lambda _: None), \
                mock.patch.object(point_dance, "not_yet", lambda _: None), mock.patch.object(point_dance, "failed", lambda *_: None), \
                mock.patch.object(learn.music, "refused", lambda: False), mock.patch.object(premium_night, "discover"), mock.patch.object(premium_night, "night", night), \
                mock.patch("builtins.print"):
            learn.main()
        self.assertTrue(0 < len(tried) < len(songs), len(tried))
        self.assertEqual(len(left), 1)
        self.assertGreater(left[0], learn.music.REFUSED_S - song_s, "only the song that was begun before may reach into them")


if __name__ == "__main__":
    unittest.main()
