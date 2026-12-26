"""The point choreography of a song, learned from a video: all dancers here are invented, and so is their movement."""
import asyncio
import base64
import contextlib
import importlib.util
import json
import socket
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

import numpy as np
from test_stage_sandbox import StageTest

import choreo
import dance_judge
import dance_sync
import motion
import performance
import point_dance
import skeleton

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("learn_dances", ROOT / "tools/dance/learn.py")
learn = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(learn)

TRACK = {"id": "abc_123", "title": "Made Up Song (Official Audio)", "artist": "Nobody"}
BEAT = 0.5


def beats(seconds: float = 96.0) -> dict:
    b = [round(i * BEAT, 3) for i in range(int(seconds / BEAT))]
    return {"beats": b, "downbeats": list(range(0, len(b), 4)), "tempo": 120, "fps": 10, "duration": seconds, "sections": [0.0, 16.0, 32.0, 48.0, 64.0, 80.0],
            "energy": [0.8 if 32 <= i / 10 < 48 or 64 <= i / 10 < 80 else 0.4 for i in range(int(seconds * 10))]}


LINES = [{"n": 0, "t": 17.0, "text": "a verse of its own"}, {"n": 1, "t": 32.4, "text": "made up song made up song"}, {"n": 2, "t": 40.4, "text": "and round we go"},
         {"n": 3, "t": 49.0, "text": "another verse here"}, {"n": 4, "t": 64.4, "text": "made up song made up song"}, {"n": 5, "t": 72.4, "text": "and round we go"}]


def invented(seconds: float = 96.0) -> dict:
    """Somebody who shuffles about, never twice the same, and in both hooks throws the arms in a figure of eight counts."""
    t = np.arange(0, seconds, 1 / skeleton.FPS)
    n = len(t)
    turns = np.zeros((n, len(skeleton.JOINTS), 3))
    j = {name: i for i, name in enumerate(skeleton.JOINTS)}
    drift = np.random.default_rng(3).normal(size=(6, 9)).T
    slow = lambda k: sum(np.sin(t * (0.31 + 0.17 * i) + drift[k, i] * 3) * 0.16 for i in range(6))  # noqa: E731
    down_l, down_r = 1.25 + slow(0), 1.25 + slow(1)
    hook = ((t >= 32) & (t < 48)) | ((t >= 64) & (t < 80))
    c = (t / BEAT) % 8
    down_l = np.where(hook & (t % 32 < 4), 0.2 + 1.5 * np.cos(np.pi * c / 2), down_l)
    down_r = np.where(hook & (t % 32 < 4), 0.1 + 1.4 * np.sin(np.pi * c / 2), down_r)
    turns[:, j["shoulderL"], 2], turns[:, j["shoulderR"], 2] = down_l, -down_r
    turns[:, j["elbowL"], 2] = 0.4 + slow(2)
    turns[:, j["hipL"], 2], turns[:, j["hipR"], 2] = -0.1, 0.1
    way = np.column_stack([slow(3) * 0.3, np.full(n, 0.86), np.zeros(n)])
    return {"t": t, "turns": turns, "way": way, "hands": np.zeros((n, 12)), "sure": np.full(n, 0.9), "lengths": {}}


def filmed(body: dict, mirrored: bool = False) -> dict:
    """What a camera sees of that body, as the watcher tells it: 133 points in pixels."""
    at = skeleton.places(body["turns"], body["way"])
    n, k = len(body["t"]), 300.0
    xy, z, score = np.zeros((n, 133, 2)), np.zeros((n, 133)), np.full((n, 133), 0.8)
    at |= {"earL": at["head"] + [-0.07, 0, 0], "earR": at["head"] + [0.07, 0, 0], "handL": at["wristL"], "handR": at["wristR"]}
    for name, i in skeleton.P.items():
        p = at[name]
        xy[:, i], z[:, i] = np.column_stack([640 + p[:, 0] * k, 600 - p[:, 1] * k]), -p[:, 2]
    if mirrored:
        xy[..., 0] = 1280 - xy[..., 0]
        for a, b in ((3, 4), (5, 6), (7, 8), (9, 10), (11, 12), (13, 14), (15, 16), (17, 20), (91, 112)):
            for v in (xy, z):
                v[:, [a, b]] = v[:, [b, a]]
    return {"t": body["t"].copy(), "xy": xy, "z": z, "score": score, "box": np.tile([500.0, 50, 780, 640], (n, 1)), "who": np.zeros(n, int), "size": np.array((720, 1280))}


class Dances(StageTest):
    def setUp(self) -> None:
        super().setUp()
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        patch = mock.patch.object(point_dance, "DANCES", self.folder)
        patch.start()
        self.addCleanup(patch.stop)
        point_dance._ahead.clear()

    def keep(self, track: dict = TRACK, sound: str = "AAAA:12", **about) -> Path:
        body, b = invented(), beats()
        at, _ = point_dance.grid(b)
        rows = point_dance.phrases(body, at, LINES, track["title"], 8, point_dance.hooks(b, LINES)[:2])
        told = {"name": "Arm Eight", "says": "", "sure": 7, "by": "test", "long": 8, "hands": ["soft", "vee"], "hands_sure": [0.1, 0.9], **about}
        head = {"song": {"id": track["id"], "title": track["title"], "artist": track["artist"], "seconds": 96}, "source": {}, "dancers": 5, "lengths": {},
                "parts": point_dance._parts(body, rows[0], told, at, point_dance.Song(Path("x"), b, LINES), track["title"])}
        skeleton.write(file := point_dance._file(track["id"]), head, sound, body["t"], body["way"], body["turns"], body["hands"], body["sure"])
        return file


class SkeletonTest(Dances):
    def test_the_body_of_a_dancer_is_found_again_from_a_picture_or_its_mirror(self) -> None:
        real = invented(12.0)
        want = skeleton.places(real["turns"], real["way"])
        for mirrored in (False, True):
            seen = filmed(real, mirrored)
            got = skeleton.body(skeleton.turned(seen) if mirrored else seen)
            at = skeleton.places(got["turns"], got["way"], got["lengths"])
            for joint in ("elbowL", "elbowR", "wristL", "wristR", "kneeL", "ankleR"):
                far = np.linalg.norm(((at[joint] - at["pelvis"]) - (want[joint] - want["pelvis"]))[5:-5, :2], axis=1)
                self.assertLess(np.percentile(far, 90), 0.09, f"{joint}, mirrored {mirrored}")

    def test_a_file_is_whole_or_not_there(self) -> None:
        file = self.keep()
        head, body = skeleton.read(file)
        first = json.loads(file.read_text().splitlines()[0])
        self.assertEqual((first["version"], first["fps"], first["song"]["id"], list(first["joints"])[:2]), (1, 30, "abc_123", ["pelvis", "spine"]))
        self.assertEqual(first["parts"][0]["name"], "Arm Eight")
        np.testing.assert_allclose(body["turns"], invented()["turns"], atol=0.001)
        with mock.patch.object(Path, "replace", side_effect=OSError("disk full")), self.assertRaises(OSError):
            self.keep({**TRACK, "id": "other"})
        self.assertIsNone(skeleton.head_of(self.folder / "other.jsonl"))
        file.write_text(file.read_text().replace('"version": 1', '"version": 99', 1))
        self.assertIsNone(skeleton.read(file))


class PointTest(Dances):
    def test_the_point_is_what_comes_back_in_every_hook(self) -> None:
        b = beats()
        at, _ = point_dance.grid(b)
        rows = point_dance.phrases(invented(), at, LINES, TRACK["title"], 8, point_dance.hooks(b, LINES)[:2])
        self.assertIn(at[rows[0].count], (32.0, 64.0))
        self.assertEqual(sorted([rows[0].count, *rows[0].again]), [64, 128])

    def test_what_people_watch_again_outweighs_what_merely_repeats(self) -> None:
        b = beats()
        at, _ = point_dance.grid(b)
        t = np.arange(0, 96, 0.5)
        rows = point_dance.phrases(invented(), at, LINES, "", 8, (), (t, np.exp(-((t - 20) / 3) ** 2)))
        self.assertAlmostEqual(at[rows[0].count], 20.0, delta=2.1)

    def test_the_eights_are_counted_from_where_the_part_begins(self) -> None:
        b = beats()
        at, _ = point_dance.grid(b)
        t = np.arange(0, 96, 0.5)
        flat = (t, np.full(len(t), 0.5))
        for begins, step in ((32.0, 0), (34.0, 4)):
            rows = point_dance.phrases(invented(), at, [], "", 8, (), flat, [0.0, begins])
            inside = [p for p in rows if at[p.count] >= begins]
            worth = {k: np.mean([p.worth for p in inside if p.count % 8 == k]) for k in (0, 4)}
            self.assertGreater(worth[step], worth[4 - step], begins)

    def test_the_rows_to_choose_from_show_different_things(self) -> None:
        row = lambda count, *again: point_dance.Phrase(count, list(again), 1.0, 0.5, 0.9)  # noqa: E731
        got = point_dance._apart([row(64, 128), row(68), row(60), row(128, 64), row(80), row(88), row(84)])
        self.assertEqual([p.count for p in got], [64, 80, 88])

    def test_a_phrase_that_never_comes_back_is_not_the_point_while_others_do(self) -> None:
        at = np.arange(0, 100, 0.5)
        lines = [{"n": 0, "t": 10.0, "text": "only once"}, {"n": 1, "t": 20.0, "text": "Hook, hook!"}, {"n": 2, "t": 60.0, "text": "hook hook"}]
        once, sung, danced = (point_dance.Phrase(c, again, 1.0, 0.5, 0.9) for c, again in ((20, []), (40, []), (80, [160])))
        self.assertEqual(point_dance._returning([once, sung, danced], at, lines), [sung, danced])
        self.assertEqual(point_dance._returning([once], at, lines), [once])

    def test_two_of_three_looks_decide(self) -> None:
        rows = [point_dance.Phrase(c, [], 1.0, 0.5, 0.9, worth=9 - c / 16) for c in (16, 32, 64)]
        said = ["ROW: 1\nSURE: 9\nNAME: a wave", "ROW: 3\nSURE: 6\nNAME: Arm Eight\nLONG: 16", "ROW: 3\nSURE: 7\nNAME: Arm Eight\nLONG: 8"]
        with mock.patch.object(point_dance, "_strips", return_value=b""):
            with mock.patch.object(dance_judge, "ask", side_effect=said):
                row, about = point_dance.choose(rows, np.arange(200.0), self.folder, 0.0, False, TRACK, "")
            self.assertEqual((row.count, about["name"], about["sure"], about["long"]), (64, "Arm Eight", 7, 8))
            row, about = point_dance.choose(rows, np.arange(200.0), self.folder, 0.0, False, TRACK, "")
        self.assertEqual((row.count, about["by"]), (16, "rule"), "the model is away")

    def test_the_same_words_with_another_dance_are_no_place_for_the_point(self) -> None:
        b = beats()
        lines = [*LINES, {"n": 6, "t": 0.4, "text": "made up song made up song"}]  # quietly, at the very beginning, while he shuffles about
        at, _ = point_dance.grid(b)
        body = invented()
        point = next(p for p in point_dance.phrases(body, at, lines, "") if p.count == 64)
        told = {"name": "x", "says": "", "sure": 7, "by": "test", "long": 8, "hands": ["soft", "soft"], "hands_sure": [0, 0]}

        def places(body: dict) -> list[float]:
            return [p["at"] for p in point_dance._parts(body, point, told, at, point_dance.Song(Path("x"), b, lines), "x")[0]["places"]]
        self.assertEqual(places(body), [32.0, 64.0])
        late = {k: v if k == "lengths" else v[body["t"] > 20] for k, v in body.items()}
        self.assertEqual(places(late), [0.0, 32.0, 64.0], "nobody saw what is danced there")

    def test_the_page_gets_the_move_at_every_place_of_this_recording(self) -> None:
        got = point_dance.move(self.keep(), beats(), track_id="abc_123")
        self.assertEqual((got["kind"], got["name"], got["counts"], got["at"], got["hands"]), ("real", "arm-eight", 8, [32.0, 64.0], ["soft", "vee"]))
        rows = motion.unpack(got["table"])
        self.assertEqual(rows.shape, (8 * got["keys"] + 1, motion.SIZE))
        arm = rows[:, 4 + 3 * motion.BONES.index("upperL") + 1]
        self.assertLess(arm.min(), -0.5, "the arm goes up")
        self.assertGreater(arm.max(), 0.5, "and down")
        whole, keys = got["full"], got["keys"]
        self.assertEqual((len(base64.b64decode(got["fingers"])), len(base64.b64decode(whole["fingers"]))), (len(rows) * 12, (whole["counts"] * keys + 1) * 12))
        self.assertLessEqual(whole["from"], 1)
        self.assertGreaterEqual(whole["counts"], 185, "from the first count to the last")
        self.assertEqual(whole["seen"], [[0, whole["counts"]]])
        self.assertEqual(motion.unpack(whole["table"]).shape, (whole["counts"] * keys + 1, motion.SIZE))

    def test_a_group_recording_still_plays_as_a_solo(self) -> None:
        file = self.keep({**TRACK, "artist": "A2O & A2O LITE"})
        self.assertEqual(point_dance.move(file, beats(), track_id="abc_123").get("dancers", 1), 1)

    def test_another_recording_of_the_song_has_the_same_dance_at_its_own_times(self) -> None:
        rng = np.random.default_rng(2)
        song = np.maximum(0, rng.normal(size=(9600, 24))).astype(np.float32)
        self.keep(sound=dance_sync.print_of(song))
        other = {"id": "zzz", "title": "Made up song", "artist": "NOBODY"}
        file = point_dance.known(other)
        self.assertEqual(file, point_dance._file("abc_123"))
        late = np.concatenate([np.zeros((round(4 * dance_sync.RATE / dance_sync.HOP), 24), np.float32), song])
        with mock.patch.object(dance_sync, "wave"), mock.patch.object(dance_sync, "bands", return_value=late):
            got = point_dance.move(file, beats(104), Path("a"), "zzz")
        self.assertEqual(got["at"], [36.0, 68.0])
        with mock.patch.object(dance_sync, "wave"), mock.patch.object(dance_sync, "bands", return_value=rng.normal(size=(9600, 24)).astype(np.float32)):
            self.assertIsNone(point_dance.move(file, beats(), Path("a"), "zzz"), "a remix is another dance")

    def with_points(self, **about) -> Path:
        """A dance with its points beside it: the first joint after the root of the left index bends more and more, all else is hidden."""
        file, body = self.keep(**about), invented()
        seen, t, start = filmed(body), body["t"], skeleton.P["handL"]
        seen["score"][:, 91:] = 0.1
        seen["score"][:, [start, *range(start + 5, start + 9)]] = 0.9
        way, at = np.full(len(t), -1.5), seen["xy"][:, start]
        for n, (long, turn) in enumerate(((200, 0), (90, 0), (80, 0.3 + t / 96 * 1.3), (70, 0))):
            way = way + turn
            at = at + long * np.column_stack([np.cos(way), np.sin(way)])
            seen["xy"][:, start + 5 + n] = at
        skeleton.write_points(file, [(0, 0.0, seen)])
        return file

    def bent(self, got: dict, one: int, at: np.ndarray, late: float = 0.0) -> None:
        """That the joints of a payload which begins at count `one` are those of the dancer at that moment."""
        rows = np.frombuffer(base64.b64decode(got["bends"]), np.uint8).reshape(-1, 2, 5, 3)
        self.assertEqual(len(rows), got["counts"] * got["keys"] + 1)
        t = np.interp(one + np.arange(len(rows)) / got["keys"], np.arange(len(at)), at) - late
        there = (t >= 0) & (t <= 95.9)
        want = (0.3 + t / 96 * 1.3 - motion.SLACK) / (motion.FOLDED[1, 1] - motion.SLACK) * 254
        self.assertLessEqual(np.abs(rows[there, 0, 1, 1] - want[there]).max(), 3)
        self.assertTrue((rows[t < -0.01] == motion.UNSEEN).all())
        self.assertFalse(rows[there][:, 0, 1, [0, 2]].any(), "the other joints of that finger are straight")
        rest = np.delete(rows[there].reshape(-1, 30), [3, 4, 5], 1)
        self.assertTrue((rest == motion.UNSEEN).all())

    def test_every_joint_of_a_finger_comes_with_the_point_and_with_the_whole_dance(self) -> None:
        at, _ = point_dance.grid(beats())
        plain = point_dance.move(self.keep(), beats(), track_id="abc_123")
        got = point_dance.move(self.with_points(), beats(), track_id="abc_123")
        self.bent(got, 64, at)
        self.bent(got["full"], got["full"]["from"], at)
        del got["bends"], got["full"]["bends"]
        self.assertEqual(got, plain, "all else is as it was")

    def test_the_joints_of_the_fingers_go_with_another_recording_too(self) -> None:
        song = np.zeros((9600, 24), np.float32)
        file, at = self.with_points(), point_dance.grid(beats(104))[0]
        with mock.patch.object(dance_sync, "wave"), mock.patch.object(dance_sync, "bands", return_value=song), mock.patch.object(dance_sync, "later", return_value=4.0):
            got = point_dance.move(file, beats(104), Path("a"), "zzz")
        self.bent(got, 72, at, 4.0)
        self.bent(got["full"], got["full"]["from"], at, 4.0)

    def test_a_dance_without_points_or_with_broken_ones_is_danced_as_before(self) -> None:
        plain = point_dance.move(self.keep(), beats(), track_id="abc_123")
        self.assertNotIn("bends", plain)
        self.assertNotIn("bends", plain["full"])
        kept = skeleton.keypoints(self.with_points())
        whole = kept.read_bytes()
        spoiled = bytearray(whole)
        spoiled[len(whole) // 2: len(whole) // 2 + 200] = bytes(200)
        for broken in (b"", b"nonsense", b"PK\x03\x04nonsense", whole[: len(whole) // 2], bytes(spoiled)):
            kept.write_bytes(broken)
            self.assertEqual(point_dance.move(point_dance._file("abc_123"), beats(), track_id="abc_123"), plain)
        with kept.open("wb") as f:
            np.savez(f, t=np.arange(9), xyz=np.zeros((9, 17, 3)), score=np.zeros((9, 17)))  # no hands, and nobody knows whose they are
        self.assertEqual(point_dance.move(point_dance._file("abc_123"), beats(), track_id="abc_123"), plain)

    def test_a_library_that_is_broken_costs_no_dance(self) -> None:
        body, b = invented(), beats()
        study = point_dance._Study({**TRACK, "members": 1}, self.folder, lambda *_: None, lambda: True)
        study.at, study.per = point_dance.grid(b)
        study.song, study.sound = point_dance.Song(Path("x"), b, LINES), np.zeros((9600, 24), np.float32)
        point = point_dance.phrases(body, study.at, LINES, "", 8, point_dance.hooks(b, LINES)[:2])[0]
        about = {"name": "Arm Eight", "says": "", "sure": 7, "by": "test", "long": 8, "hands": ["soft", "soft"], "hands_sure": [0, 0]}
        seen, there = [(point_dance.Video("v", "dance", "", 96, 1.0), filmed(body))], []

        def index(file: Path) -> None:
            there.append((file, skeleton.points(file) is not None))
            raise OSError("disk full")
        with mock.patch.object(point_dance.song_library, "index_dance", index):
            study.keep(seen, body, point, about, {"says": "unproven"}, False)
            self.assertEqual(there, [], "it is not done")
            study.keep(seen, body, point, about, {"says": "in time"}, True)
        file = point_dance._file("abc_123")
        self.assertEqual(there, [(file, True)])
        self.assertEqual(skeleton.head_of(file)["sync"], {"says": "in time"})

    def test_a_dance_is_known_by_the_other_names_in_the_title_of_its_video_and_no_other_song_is(self) -> None:
        def kept(title: str, artist: str, video: str) -> None:
            file = self.keep({"id": "k", "title": title, "artist": artist})
            head, *rest = file.read_text().splitlines(keepends=True)
            file.write_text(json.dumps({**json.loads(head), "source": {"title": video}}, ensure_ascii=False) + "\n" + "".join(rest))

        def known(title: str, artist: str) -> bool:
            return point_dance.known({"id": "z", "title": title, "artist": artist}) is not None
        kept("Night Bus (밤 버스)", "Nobodies", "[MIRRORED] Nobodies(노바디즈) - Night Bus 밤 버스 | Kim Dancer 1인 안무 거울모드")
        for title, artist in (("Night Bus", "노바디즈"), ("밤버스", "노바디즈"), ("밤 버스", "Nobodies"), ("Night Bus (Official Audio)", "Nobodies (노바디즈)"), ("Night Bus", "Somebody & Nobodies")):
            self.assertTrue(known(title, artist), (title, artist))
        for title, artist in (("Night Bus (Slow Remix)", "노바디즈"), ("Night Bus (Remix)", "Nobodies"), ("Night Bus (Cover)", "노바디즈"), ("Night Bus", "Kim Dancer"), ("Night Bus", "다른 가수"),
                              ("Night", "노바디즈"), ("Day Bus", "노바디즈")):
            self.assertFalse(known(title, artist), (title, artist))
        kept("Night Bus", "Nobodies", "이달의 가수 'Night Bus' Dance Practice")
        self.assertFalse(known("Night Bus", "이달의 가수"), "they dance to it, and have a recording of their own")

    def test_a_held_pose_makes_her_neither_late_nor_early(self) -> None:
        keys, n = motion.FINE, 12 * motion.FINE + 1
        way = np.zeros(n)
        for i in range(n):  # up and down again, a count to rest between two ways of a count
            c = i / keys % 4
            way[i] = 0.5 - 0.5 * np.cos(np.pi * min(c, 1)) if c < 2 else 0.5 + 0.5 * np.cos(np.pi * min(c - 2, 1))
        rows = way[:, None] * 40
        got = motion._hits(rows, rows, np.zeros(n), keys)
        self.assertGreater(np.abs(got - rows).max(), 1, "a pose is held")
        far = {d: np.abs(got[keys: -keys, 0] - np.roll(rows[:, 0], d)[keys: -keys]).mean() for d in range(-keys // 2, keys // 2 + 1)}
        self.assertLessEqual(abs(min(far, key=far.get)), 1, "keys that she is late")

    def test_a_hand_nobody_is_sure_of_is_relaxed(self) -> None:
        from PIL import Image
        for cs in range(100, 500, 10):
            for kind in (91, 112):
                Image.new("RGB", (112, 112)).save(self.folder / f"{cs:06d}-{kind}.png")
        for said, want in ((["UPPER: vee 8\nLOWER: point 7", "UPPER: vee 7\nLOWER: soft 6", "UPPER: vee 9\nLOWER: open 5"], ["vee", "soft"]),
                           (["UPPER: point 2\nLOWER: soft 5"] * 3, ["soft", "soft"]), (["nonsense"] * 3, ["soft", "soft"])):
            with mock.patch.object(dance_judge, "ask", side_effect=said):
                self.assertEqual(point_dance.hands_of(self.folder, np.array([1.0, 5.0]), False, "", "")[0], want)

    def test_videos_of_one_dancer_from_the_front_come_first_and_other_songs_not_at_all(self) -> None:
        rows = [{"id": n, "title": t, "duration": d, "view_count": v, "channel": "x"} for n, t, d, v in (
            ("mv", "Nobody 'Made Up Song' Official MV", 200, 90_000_000), ("solo", "Nobody - Made Up Song 1인 안무 거울모드", 180, 9000), ("group", "Nobody Made Up Song dance practice", 182, 2_000_000),
            ("how", "Made Up Song Nobody dance tutorial slowed", 180, 50_000), ("other", "Nobody - Different Song dance practice", 180, 1000), ("long", "Made Up Song Nobody 1 hour", 3600, 1000))]
        got = [v.id for v in point_dance._rank(rows, "Made Up Song", "Nobody", 185)]
        self.assertEqual(got[:2], ["solo", "group"])
        self.assertNotIn("other", got)
        self.assertNotIn("long", got)


class GivesWayTest(Dances):
    """The watcher shares its graphics card with the voice and the pictures."""

    def setUp(self) -> None:
        super().setUp()
        spec = importlib.util.spec_from_file_location("dance_watch_here", Path(point_dance.__file__).with_name("dance_watch.py"))
        self.watch = importlib.util.module_from_spec(spec)
        with mock.patch.dict(sys.modules, {} if importlib.util.find_spec("cv2") else {"cv2": mock.MagicMock()}):
            spec.loader.exec_module(self.watch)

    def test_somebody_who_speaks_is_heard_of_and_one_who_has_spoken_is_not(self) -> None:
        with socket.create_server(("127.0.0.1", 0)) as server:
            port = server.getsockname()[1]
            self.assertFalse(self.watch.spoken(port), "it only listens")
            with socket.create_connection(("127.0.0.1", port)), server.accept()[0]:
                self.assertTrue(self.watch.spoken(port))
            self.assertFalse(self.watch.spoken(port))

    def test_it_stands_still_while_the_card_is_needed_but_not_for_something_that_hangs(self) -> None:
        still, asked = threading.Event(), []

        class Over(Exception):
            pass

        def run(answers: list, most: float) -> list[bool]:
            seen, clock = [], iter(np.arange(0, 100, 1.0))
            answers = iter(answers)

            def ask():
                if asked:
                    seen.append(still.is_set())
                asked.append(1)
                try:
                    now = next(answers)
                except StopIteration:
                    raise Over from None
                if isinstance(now, Exception):
                    raise now
                return now
            asked.clear()
            with mock.patch.object(self.watch.time, "monotonic", lambda: next(clock)), mock.patch.object(self.watch.time, "sleep"), self.assertRaises(Over):
                self.watch.give_way(ask, 0.03, still, most)
            return seen
        self.assertEqual(run([False, True, True, False], 50), [True, False, False, True])
        self.assertEqual(run([True] * 6, 3.5)[-1], True, "it hangs")
        self.assertEqual(run([True, OSError("away")], 50), [False, True], "a server that is away needs nothing")


class StoppedTest(Dances):
    def test_a_song_that_was_left_is_not_put_down_as_broken(self) -> None:
        """The watcher is stopped when nobody waits for the dance any more; whoever writes to it just then finds a broken pipe."""
        for left, again in ((True, 0), (False, point_dance.BROKEN_S)):
            here = [True]

            def scout(track):
                here[0] = not left
                raise BrokenPipeError(32, "Broken pipe")

            with mock.patch.object(point_dance, "scout", scout), mock.patch.object(point_dance, "_broom"), self.assertRaises(point_dance.Unlearned) as caught:
                point_dance.learn(TRACK, mock.Mock(), wanted=lambda: here[0])
            self.assertEqual(caught.exception.again, again)


class FetchTest(unittest.TestCase):
    def fetched(self, offered: dict[bool, str]) -> tuple[list[list[str]], str]:
        """What yt-dlp is asked, and the file that comes of it. `offered`: what there is without (False) and with (True) the riddle solved."""
        asked = []
        with tempfile.TemporaryDirectory() as folder:
            def ytdlp(args, runner):
                asked.append(args)
                ext = offered.get("--no-js-runtimes" not in args)
                if not ext:
                    Path(folder, "vid.a.m4a.ytdl").write_text("left behind")
                    raise point_dance.music.MusicError("HTTP Error 403: Forbidden")
                Path(folder, f"vid.a.{ext}").write_text("sound")
            with mock.patch.object(point_dance.music, "_run_ytdlp", ytdlp):
                return asked, point_dance._fetch("vid", Path(folder), True).name

    def test_the_riddle_is_not_solved_for_what_is_there_without(self) -> None:
        asked, name = self.fetched({False: "m4a", True: "m4a"})
        self.assertEqual((len(asked), name), (1, "vid.a.m4a"))

    def test_what_is_refused_without_it_is_fetched_with_it_and_nothing_half_is_taken(self) -> None:
        asked, name = self.fetched({True: "webm"})
        self.assertEqual((len(asked), name), (2, "vid.a.webm"))
        with self.assertRaises(point_dance.music.MusicError):
            self.fetched({})

    def test_who_youtube_refuses_is_not_asked_the_long_way(self):
        """2026-12-25: a night went on asking YouTube for seven minutes after it had said "Sign in to confirm you're not a bot"."""
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(point_dance.music, "_run_ytdlp", side_effect=point_dance.music.SignInRequired("Sign in to confirm you’re not a bot")) as asked, \
                self.assertRaises(point_dance.music.SignInRequired):
            point_dance._fetch("vid", Path(folder), True)
        self.assertEqual(len(asked.call_args_list), 1)


class PreparedTest(Dances):
    def prepared(self, track: dict, learned=None) -> list[dict]:
        """What the page is told of her dance while a song is prepared; `learned` stands for the whole learning."""
        async def go() -> list[dict]:
            p = performance.Performance.__new__(performance.Performance)
            told: list[dict] = []
            p.track, p.sung, p.beats, p.lines, p.dance, p.point, p.pointed = track, None, beats(), LINES, {"styles": ["kpop"]}, None, False
            p.moment = 1
            p.concept = mock.Mock(sheet={})
            p.session = mock.Mock(send=mock.AsyncMock(side_effect=lambda m, of: told.append(m["plan"])))
            p.measured, p.heard, p.tasted = asyncio.Event(), asyncio.Event(), asyncio.Event()
            for e in (p.measured, p.heard, p.tasted):
                e.set()
            await p._tell_dance()
            await p._learn_dance()
            return told
        with mock.patch.object(point_dance, "learn", side_effect=learned), mock.patch.object(point_dance, "scout"):
            return asyncio.run(go())

    def test_nothing_counts_as_told_before_the_song_has_its_own_screen(self) -> None:
        """What is sent for no screen reaches nobody: a song that was told of too early would never get its music."""
        p = performance.Performance.__new__(performance.Performance)
        p.session, p.moment, p.told, p.telling = mock.Mock(send=mock.AsyncMock()), 0, {}, asyncio.Lock()
        asyncio.run(p._tell_all())
        self.assertEqual((p.told, p.session.send.await_count), ({}, 0))

    def test_a_made_up_move_until_the_real_one_is_known(self) -> None:
        def learned(track, song, step, ready, wanted):
            ready(self.keep())
        told = self.prepared({**TRACK, "path": "x", "video": {"title": "x"}, "taste": {"dance": 0.95}}, learned)
        self.assertEqual([p["point"]["kind"] for p in told], ["made", "real"])
        self.assertIn("text", told[0]["point"])

    def test_a_song_without_a_video_keeps_its_made_up_move_and_is_not_looked_for_again_tonight(self) -> None:
        song = {**TRACK, "path": "x", "video": {"title": "x"}, "taste": {"dance": 0.95}}
        told = self.prepared(song, point_dance.Unlearned("no video of its dance was found"))
        again = self.prepared(song, AssertionError("learned again"))
        self.assertEqual([p["point"] for p in told], [p["point"] for p in again])
        self.assertEqual(told[0]["point"]["kind"], "made")
        self.assertEqual(point_dance.not_yet(song), "no video of its dance was found")
        with mock.patch.object(time, "time", return_value=time.time() + point_dance.AGAIN_S + 1):
            self.assertIsNone(point_dance.not_yet(song))

    def test_a_ballad_has_no_point_and_nobody_looks_for_one(self) -> None:
        told = self.prepared({**TRACK, "path": "x", "video": {"title": "x"}, "taste": {"dance": 0.2, "genre": [["ballad", 0.7]]}}, AssertionError("learned"))
        self.assertEqual([p["point"] for p in told], [None])
        self.assertFalse((self.folder / "unlearned.json").exists())

    def test_the_dance_he_asks_to_see_is_learned_whatever_kind_of_song_it_is_and_whatever_came_of_it_before(self) -> None:
        song = {**TRACK, "path": "x", "video": {"title": "x"}, "taste": {"dance": 0.2, "genre": [["ballad", 0.7]]}}
        point_dance.failed(song, point_dance.Unlearned("no video of its dance was found"))
        other = {**song, "id": "other", "title": "another song"}
        point_dance.failed(other, point_dance.Unlearned("no video of its dance was found"))

        def learned(track, song, step, ready, wanted):
            ready(self.keep())
        with mock.patch.object(point_dance, "scout"), mock.patch.object(point_dance, "_asked", set()):
            self.assertEqual([point_dance.asked_for(song), point_dance.asked_for(song)], ["failed", "new"])
            self.assertIsNotNone(point_dance.not_yet(other), "he has not asked for that one")
            told = self.prepared(song, learned)
            self.assertEqual([p["point"]["kind"] for p in told], ["made", "real"])
            self.assertEqual(point_dance.asked_for(song), "known")

    def test_the_gateway_is_told_what_there_is_of_the_dance_he_asks_for(self) -> None:
        import director
        sent = []

        class Link:
            async def send(self, raw):
                sent.append(json.loads(raw))

            async def __aiter__(self):
                yield json.dumps({"type": "dance", "id": "m1", "track": TRACK})
        with mock.patch.object(point_dance, "scout") as scout, mock.patch.object(point_dance, "_asked", set()):
            asyncio.run(director.control_link(Link()))
        self.assertEqual(sent, [{"type": "facts", "id": "m1", "data": {"dance": "new"}}])
        scout.assert_called_once_with(TRACK, learning=False)

    def test_what_was_learned_is_there_at_once(self) -> None:
        self.keep()
        told = self.prepared({**TRACK, "path": "x", "video": {"title": "x"}, "taste": {"dance": 0.95}}, AssertionError("learned again"))
        self.assertEqual(told[-1]["point"]["kind"], "real")

    def test_leaving_the_song_ends_the_learning(self) -> None:
        ended = []

        def learned(track, song, step, ready, wanted):
            while wanted():
                time.sleep(0.01)
            ended.append(True)
            raise point_dance.Unlearned("given up", 0)

        async def go() -> None:
            async def heard():
                return point_dance.Song(Path("x"), beats(), LINES)

            async def follow() -> None:
                async for _ in point_dance.of(TRACK, heard):
                    pass
            task = asyncio.create_task(follow())
            await asyncio.sleep(0.2)
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)
            for _ in range(100):
                if ended:
                    return
                await asyncio.sleep(0.02)
        with mock.patch.object(point_dance, "learn", side_effect=learned), mock.patch.object(point_dance, "scout"), mock.patch.object(point_dance, "GRACE_S", 0.1):
            asyncio.run(go())
        self.assertTrue(ended)

    def follow(self, story, learned) -> None:
        """`story` gets a way to follow the dance of a song: it returns the task, and the names of what came."""
        async def go() -> None:
            async def heard():
                return point_dance.Song(Path("x"), beats(), LINES)

            def begin(track: dict, playing) -> tuple[asyncio.Task, list[str]]:
                got: list[str] = []

                async def follow() -> None:
                    async for point in point_dance.of(track, heard, playing):
                        got.append(point["name"])
                return asyncio.create_task(follow()), got
            await asyncio.wait_for(story(begin), 20)
        with mock.patch.object(point_dance, "learn", side_effect=learned), mock.patch.object(point_dance, "scout"):
            asyncio.run(go())

    def test_the_song_he_hears_goes_before_one_that_is_only_prepared(self) -> None:
        next_one, order = {**TRACK, "id": "next", "title": "Next One"}, []

        def learned(track, song, step, ready, wanted):
            order.append(track["id"])
            for _ in range(30 if track["id"] == "abc_123" else 100):
                if not wanted():
                    raise point_dance.Unlearned("given up", 0)
                time.sleep(0.01)
            ready(self.keep(track))

        async def story(begin) -> None:
            prepared, later = begin(next_one, lambda: False)
            await asyncio.sleep(0.3)
            played, now = begin(TRACK, lambda: True)
            await asyncio.gather(prepared, played)
            self.assertEqual((now, later), (["arm-eight"], ["arm-eight"]))
        self.follow(story, learned)
        self.assertEqual(order, ["next", "abc_123", "next"])
        self.assertIsNone(point_dance.not_yet(next_one), "making room is no failure")

    def test_a_song_that_is_begun_anew_goes_on_being_learned(self) -> None:
        calls = []

        def learned(track, song, step, ready, wanted):
            calls.append(track["id"])
            for _ in range(60):
                if not wanted():
                    raise point_dance.Unlearned("given up", 0)
                time.sleep(0.01)
            ready(self.keep(track))

        async def story(begin) -> None:
            first, _ = begin(TRACK, lambda: True)
            await asyncio.sleep(0.2)
            first.cancel()
            await asyncio.gather(first, return_exceptions=True)
            await asyncio.sleep(0.1)
            again, got = begin(TRACK, lambda: True)
            await again
            self.assertEqual(got, ["arm-eight"])
        self.follow(story, learned)
        self.assertEqual(calls, ["abc_123"])

    def test_without_its_beats_a_song_is_tried_again_the_next_time(self) -> None:
        async def go() -> None:
            async def heard():
                return point_dance.Song(Path("x"), {**beats(), "beats": []}, LINES)
            async for _ in point_dance.of(TRACK, heard):
                pass
        with mock.patch.object(point_dance, "learn", side_effect=AssertionError("learned")), mock.patch.object(point_dance, "scout"), self.assertRaises(point_dance.Unlearned):
            asyncio.run(go())
        self.assertIsNone(point_dance.not_yet(TRACK))

    def test_a_song_that_is_only_proposed_costs_no_search_of_the_web(self) -> None:
        with mock.patch.object(point_dance, "find", return_value=["v"]) as find, mock.patch.object(point_dance, "words", return_value="w") as words:
            videos, said = point_dance.scout(TRACK, learning=False)
            self.assertEqual((videos.result(5), said, words.call_count), (["v"], None, 0))
            videos, said = point_dance.scout(TRACK)
            self.assertEqual((videos.result(5), said.result(5)), (["v"], "w"))
            point_dance.scout(TRACK)
            self.assertEqual((find.call_count, words.call_count), (1, 1))

    def test_a_model_writes_the_point_with_limbs_or_none_is_taken(self) -> None:
        got = choreo.read("STYLES: kpop\nPOINT Phone Ring: 8 hit | 0 R.15,-.35,.4 | 4 L.8,-.5 <i> | hands soft claw\nHOOK: shoulder-pops", 2)["point"]
        self.assertEqual((got["name"], got["hands"], got["kind"]), ("phone ring", ["soft", "soft"], "made"))
        self.assertNotIn("<", got["text"])
        self.assertNotIn("hands", got["text"])
        self.assertNotIn("point", choreo.read("STYLES: kpop\nPOINT lean: 8 hit | 0 hips9,9 lean20", 2))


class AheadTest(Dances):
    def keep(self, *of, **about) -> Path:
        file = super().keep(*of, **about)
        skeleton.keypoints(file).touch()  # one that is done
        return file

    def ahead(self, wanted: list[dict], quiet=lambda: True, most: int = 9, videos: dict | None = None, **learned) -> tuple[dict, list[str]]:
        """`videos`: the titles that are found for a song; a dance practice when nothing is said of it."""
        tried = []
        point_dance._ahead.clear()  # every night is a process of its own

        def find(title, artist, seconds):
            return [point_dance.Video(n, n, "", 180, 2.0) for n in (videos or {}).get(title, ["Dance Practice"])]

        def one(track, song, wanted):
            tried.append(track["title"])
            if isinstance(why := learned.get(track["title"].replace(" ", "_")), Exception):
                raise why
            self.keep(track)

        async def hear(track, audio, quiet):
            return None
        with mock.patch.object(point_dance, "learn", side_effect=one), mock.patch.object(learn, "_hear", hear), mock.patch.object(learn, "_audio", contextlib.nullcontext), mock.patch.object(point_dance, "find", find), \
                mock.patch.object(learn, "_recording", lambda s: {**s, "id": s.get("id") or "rec-" + s["title"].replace(" ", "")}):
            return learn.run(wanted, most, quiet), tried

    def test_it_learns_what_it_does_not_know_and_says_what_failed(self) -> None:
        self.keep({"id": "k", "title": "Known", "artist": "A"})
        songs = [{"title": t, "artist": "A"} for t in ("Known", "New", "Broken", "New", "Other")]
        told, tried = self.ahead(songs, Broken=point_dance.Unlearned("no video of its dance was found"))
        self.assertEqual((tried, told["learned"], told["known"]), (["New", "Broken", "Other"], ["A - New", "A - Other"], 1))
        self.assertEqual(told["failed"], {"A - Broken": "no video of its dance was found"})
        told, tried = self.ahead(songs)
        self.assertEqual((tried, told["later"], told["known"]), ([], 1, 3), "what failed waits for its time")

    def test_it_gives_way_and_that_is_no_failure(self) -> None:
        calls = iter([True, True, False, False, False])
        told, tried = self.ahead([{"title": t, "artist": "A"} for t in ("One", "Two", "Three")], lambda: next(calls, False), Two=point_dance.Unlearned("the watcher is gone"))
        self.assertEqual((tried, told["stopped"]), (["One", "Two"], "he needs the machine"))
        self.assertFalse((self.folder / "unlearned.json").exists())

    def test_so_many_songs_and_no_more(self) -> None:
        told, tried = self.ahead([{"title": f"Song {i}", "artist": "A"} for i in range(5)], most=2)
        self.assertEqual((len(tried), told["stopped"]), (2, "2 songs are enough for one run"))

    def test_a_song_whose_dance_no_title_names_is_not_heard_and_does_not_count(self) -> None:
        songs = [{"title": t, "artist": "A"} for t in ("Sung", "Danced", "Played", "Other")]
        videos = {"Sung": ["A - Sung (Live)", "A - Sung Official Audio"], "Played": []}
        told, tried = self.ahead(songs, most=2, videos=videos)
        why = "no title of a video names a dance of it"
        self.assertEqual((tried, told["failed"], told["stopped"]), (["Danced", "Other"], {"A - Sung": why, "A - Played": why}, ""))
        self.assertEqual(point_dance.not_yet({"id": "z", "title": "Sung", "artist": "A"}), why)
        told, tried = self.ahead(songs)
        self.assertEqual((tried, told["later"]), ([], 2))
        with mock.patch.object(time, "time", return_value=time.time() + 14 * 86400 + 1):
            self.assertEqual(self.ahead(songs)[1], ["Sung", "Played"])

    def test_what_he_has_played_and_the_chart_take_turns(self):
        asked = []
        with mock.patch.object(learn, "played", lambda: ["p1", "p2", "p3"]), mock.patch.object(learn, "chart", lambda: ["c1"]), mock.patch.object(learn, "Quiet", lambda: lambda: True), \
                mock.patch.object(sys, "argv", ["learn.py", "--chart", "--played"]), mock.patch("builtins.print"), \
                mock.patch.object(learn, "run", lambda wanted, *_: asked.extend(wanted) or {"asked": 4, "known": 4, "later": 0, "learned": [], "failed": {}, "stopped": ""}):
            learn.main()
        self.assertEqual(asked, ["p1", "c1", "p2", "p3"])

    def test_the_second_chart_when_the_first_is_gone(self) -> None:
        page = '<div class="ellipsis rank01"><span><a href="#" title="x">Up &amp; Down</a></span></div><br><div class="ellipsis rank02"><a href="#">Nobody</a>'
        with mock.patch.object(learn, "_get", side_effect=lambda url: page if "melon" in url else (_ for _ in ()).throw(OSError("gone"))):
            self.assertEqual(learn.chart(), [{"title": "Up & Down", "artist": "Nobody"}])

    def test_the_chart_goes_by_rank_and_not_by_age(self) -> None:
        rows = [{"name": n, "artistName": "A", "releaseDate": d, "genres": [{"name": g}]} for n, d, g in (("Old", "2020-01-01", "음악"), ("Slow", "2099-01-01", "발라드"), ("New", "2099-01-01", "음악"))]
        with mock.patch.object(learn, "_get", return_value=json.dumps({"feed": {"results": rows}})):
            self.assertEqual([s["title"] for s in learn.chart()], ["Old", "New"])

    def test_a_gateway_that_is_away_has_nobody_to_serve(self) -> None:
        self.assertFalse(learn.busy())


if __name__ == "__main__":
    unittest.main()
