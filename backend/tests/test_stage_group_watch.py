"""Who is who in a group, where a video is cut and what its camera did: all people, pictures and movements here are invented numbers."""
import importlib.util
import math
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import numpy as np
from test_stage_sandbox import STAGE, StageTest

import group_watch

SIZE = (720, 1280)
SMALL = (360, 640)
WORN = np.eye(192, dtype=np.float32)


def watcher():
    """dance_watch.py as a module, also where there is no OpenCV: who is who needs none."""
    spec = importlib.util.spec_from_file_location("dance_watch_group", STAGE / "dance_watch.py")
    module = importlib.util.module_from_spec(spec)
    with mock.patch.dict(sys.modules, {} if importlib.util.find_spec("cv2") else {"cv2": mock.MagicMock()}):
        spec.loader.exec_module(module)
    return module


def field(across: int = 8, down: int = 6) -> np.ndarray:
    x, y = np.meshgrid((np.arange(across) + 0.5) * SMALL[1] / across, (np.arange(down) + 0.5) * SMALL[0] / down)
    return np.stack([x.ravel(), y.ravel()], 1)


def filmed(a: np.ndarray, dx: float, dy: float, grown: float = 0.0, turned: float = 0.0) -> np.ndarray:
    """Where points go: around the middle first, then along."""
    half = np.array(SMALL[::-1]) / 2
    x, y = ((a - half) * math.exp(grown)).T
    return np.stack([x * math.cos(turned) - y * math.sin(turned), x * math.sin(turned) + y * math.cos(turned)], 1) + half + [dx * SMALL[1], dy * SMALL[0]]


class LensTest(unittest.TestCase):
    def test_a_pan_a_zoom_and_a_turn_are_told_apart(self) -> None:
        a = field()
        flow, score = group_watch.lens(a, filmed(a, 0.01, -0.008, 0.012, 0.02), SMALL)
        np.testing.assert_allclose(flow, [0.01, -0.008, 0.012, 0.02], atol=1e-6)
        self.assertGreater(score, 0.9)

    def test_a_wall_of_lights_with_more_points_than_all_the_rest_does_not_move_the_camera(self) -> None:
        a, rng = field(), np.random.default_rng(1)
        wall = rng.uniform([170, 130], [470, 230], (200, 2))  # two of the twelve fields
        flow, score = group_watch.lens(np.concatenate([a, wall]), np.concatenate([a, wall + [9, 0]]), SMALL)
        np.testing.assert_allclose(flow, 0, atol=1e-6)
        self.assertGreater(score, 0.6)

    def test_where_the_picture_says_two_things_or_nothing_the_camera_is_unsure(self) -> None:
        a, rng = field(), np.random.default_rng(2)
        halves = a + np.where(a[:, :1] < SMALL[1] / 2, 9.0, 0.0) * [1, 0]
        self.assertLess(group_watch.lens(a, halves, SMALL)[1], 0.5)
        for name, one, other in (("bare", a[:0], a[:0]), ("few", a[:5], a[:5]), ("lost", a, np.full(a.shape, np.nan)), ("glitter", a, a + rng.normal(0, 12, a.shape)),
                                 ("one corner", a[:1] + rng.uniform(0, 70, (30, 2)), None)):
            with self.subTest(name):
                flow, score = group_watch.lens(one, one if other is None else other, SMALL)
                self.assertEqual((flow.tolist(), score), ([0.0] * 4, 0.0))

    def test_people_who_stay_while_all_behind_them_slides_make_it_unsure(self) -> None:
        standing = np.array([[300.0, 200, 420, 650], [800, 200, 920, 650]])
        flow, sure = np.zeros((7, 4)), np.ones(7)
        flow[1:, 0] = -0.01
        slid = lambda n: standing - np.array([1, 0, 1, 0]) * 0.01 * SIZE[1] * n  # noqa: E731
        shot = np.zeros(7, int)
        screen = group_watch.doubted([(n, standing, []) for n in (0, 3, 6)], shot, flow, sure, SIZE)
        self.assertLess(screen[1:].max(), 0.5)
        pan = group_watch.doubted([(n, slid(n), []) for n in (0, 3, 6)], shot, flow, sure, SIZE)
        np.testing.assert_array_equal(pan, sure)


class ShotsTest(unittest.TestCase):
    def setUp(self) -> None:
        rng = np.random.default_rng(3)
        self.a, self.b, self.c = (rng.uniform(20, 230, (18, 32, 3)) for _ in range(3))

    def told(self, pictures: list, sure: float = 0.0) -> tuple[list[int], np.ndarray]:
        noise = np.random.default_rng(4).normal(0, 2, (len(pictures), 18, 32, 3))
        shot, melting = group_watch.shots(np.clip(np.stack(pictures) + noise, 0, 255).astype(np.uint8), np.full(len(pictures), sure))
        return (np.flatnonzero(np.diff(shot)) + 1).tolist(), melting

    def test_a_cut_is_where_it_is_and_a_flash_is_none(self) -> None:
        self.assertEqual(self.told([self.a] * 20 + [self.b] * 20 + [self.c] * 20)[0], [20, 40])
        self.assertEqual(self.told([self.a] * 20 + [self.b] * 3 + [self.a] * 20)[0], [])
        self.assertEqual(self.told([self.a])[0], [])
        self.assertEqual(self.told([self.a] * 20 + [self.b] * 20, sure=0.9)[0], [], "the same place is still there: a light went on")

    def test_two_shots_that_melt_into_each_other_are_two(self) -> None:
        cuts, melting = self.told([self.a] * 25 + [self.a + (self.b - self.a) * i / 13 for i in range(1, 13)] + [self.b] * 25)
        self.assertEqual(len(cuts), 1)
        self.assertAlmostEqual(cuts[0], 31, delta=2)
        self.assertTrue(melting[27:35].all())
        self.assertFalse(melting[:10].any() or melting[-10:].any())


class WaysTest(StageTest):
    def setUp(self) -> None:
        super().setUp()
        self.eye = watcher()

    def followed(self, people: list, looks: int, cut: int | None = None, flow: np.ndarray | None = None) -> dict[int, dict[int, float]]:
        """`people`: look -> middle in pixels, or None while hidden; all are dressed alike. Picture -> track -> middle."""
        count = 3 * looks
        shot = (np.arange(count) >= (count if cut is None else cut)).astype(np.int32)
        seen = []
        for i in range(looks):
            there = [x for p in people if (x := p(i)) is not None]
            seen.append((3 * i, np.array([[x - 60, 200, x + 60, 650] for x in there], float).reshape(-1, 4), [WORN[0]] * len(there)))
        still = flow is None
        who = group_watch.ways(self.eye, seen, shot, np.zeros((count, 4)) if still else flow, np.zeros(count) if still else np.ones(count), SIZE)
        return {n: {track: float(box[0] + box[2]) / 2 for track, box in there} for n, there in who.items()}

    def at(self, who: dict, n: int, x: float) -> int:
        track, there = min(who[n].items(), key=lambda one: abs(one[1] - x))
        self.assertAlmostEqual(there, x, delta=5)
        return track

    def test_two_who_pass_each_other_stay_who_they_are(self) -> None:
        one, other = lambda i: 300 + 20 * i, lambda i: 980 - 20 * i
        who = self.followed([one, lambda i: None if 16 <= i <= 18 else other(i)], 35)
        self.assertEqual(self.at(who, 0, 300), self.at(who, 102, 980))
        self.assertEqual(self.at(who, 0, 980), self.at(who, 102, 300))
        self.assertEqual(len(who[51]), 1, "nobody is made up while hidden")

    def test_whoever_was_long_behind_somebody_dressed_alike_is_somebody_new_and_so_is_the_other(self) -> None:
        def one(i):
            return 300 + 20 * min(i, 17) if i < 24 else 690 + 20 * (i - 24)

        def other(i):
            return 980 - 20 * i if i < 16 else None if i < 24 else 590 - 20 * (i - 24)
        who = self.followed([one, other], 35)
        self.assertFalse(set(who[30]) & set(who[90]))
        self.assertEqual((len(who[30]), len(who[90])), (2, 2))

    def test_nobody_is_the_same_after_a_cut_though_all_stand_where_somebody_stood(self) -> None:
        who = self.followed([lambda i: 400, lambda i: 800], 20, cut=31)
        self.assertEqual([len(who[n]) for n in (0, 30, 31, 59)], [2, 2, 2, 2])
        self.assertFalse(set(who[30]) & set(who[31]))
        self.assertEqual(set().union(*who.values()), {1, 2, 3, 4})

    def test_a_pan_does_not_make_one_the_neighbour(self) -> None:
        flow = np.zeros((36, 4))
        flow[16:19, 0] = 0.1  # by exactly the room between the two
        who = self.followed([lambda i: 300 + (i > 5) * 384, lambda i: 684 + (i > 5) * 384], 12, flow=flow)
        self.assertEqual(self.at(who, 0, 300), self.at(who, 35, 684))
        self.assertEqual(self.at(who, 0, 684), self.at(who, 35, 1068))

    def test_what_is_seen_once_is_nobody_and_a_gap_stays_a_gap(self) -> None:
        who = self.followed([lambda i: None if 10 <= i <= 12 else 400, lambda i: 900 if i == 5 else None], 20)
        self.assertEqual(sorted(set(range(60)) - set(who)), list(range(29, 38)))
        self.assertEqual(set().union(*who.values()), {1})


def pose(x: float, y: float) -> np.ndarray:
    turn = np.arange(133) * 2 * np.pi / 17
    return np.stack([x + 40 * np.cos(turn), y + 180 * np.sin(turn)], 1)


class MeasuredTest(StageTest):
    def setUp(self) -> None:
        super().setUp()
        self.eye = watcher()

    def test_one_body_read_for_two_boxes_belongs_to_the_one_it_fits(self) -> None:
        boxes = np.array([[150.0, 100, 270, 590], [100, 100, 220, 600], [700, 100, 820, 600]])
        xy = np.stack([pose(160, 350), pose(160, 350), pose(760, 350)])
        _, own = group_watch.measured(self.eye, xy, np.full((3, 133), 0.8), boxes, SIZE)
        self.assertEqual(own.tolist(), [False, True, True])

    def test_what_is_unclear_or_outside_or_a_face_is_no_measurement(self) -> None:
        boxes = np.array([[100.0, 100, 220, 600], [700, 100, 820, 600]])
        xy, score = np.stack([pose(160, 350), pose(760, 350)]), np.full((2, 133), 0.8)
        xy[0, 3], score[0, 4], score[1] = [-5, 300], 0.29, 0.1
        got, own = group_watch.measured(self.eye, xy, score, boxes, SIZE)
        self.assertEqual(own.tolist(), [True, False])
        self.assertEqual(got[0, [3, 4]].tolist(), [0, 0])
        self.assertFalse(got[:, 23:91].any())
        self.assertAlmostEqual(got[0, 0], 0.8)


def box(kind: bytes, *inside: bytes) -> bytes:
    return (8 + sum(map(len, inside))).to_bytes(4, "big") + kind + b"".join(inside)


HERE = box(b"url ", b"\0\0\0\1")  # the pictures lie in this very file


def film(*lies: bytes) -> bytes:
    """An mp4 without a picture; `lies`: where it says that they are."""
    table = box(b"dref", bytes(4), len(lies).to_bytes(4, "big"), *lies)
    return box(b"ftyp", b"isom", bytes(4)) + box(b"moov", box(b"trak", box(b"mdia", box(b"minf", box(b"dinf", table)))))


class GroupTest(StageTest):
    def setUp(self) -> None:
        super().setUp()
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def test_a_video_becomes_a_file_of_plain_numbers(self) -> None:
        rng = np.random.default_rng(5)
        t = np.cumsum(rng.uniform(0.03, 0.04, 30))  # the pictures do not come evenly
        boxes = np.array([[300.0, 200, 420, 650], [800, 200, 920, 650]])
        scenes = rng.integers(20, 230, (2, 18, 32, 3)).astype(np.uint8)

        def pictures(cap, a, b, step, wanted=lambda n: True):
            for n in range(30):
                if wanted(n):
                    yield n, t[n], np.full((*SIZE, 3), n, np.uint8)

        def background(one, other, boxes):
            a = field()
            return a, np.full(a.shape, np.nan) if other[0, 0] == 15 else a + [1, 0]
        eye = SimpleNamespace(**{**vars(watcher()), "pace": lambda cap: 1, "pictures": pictures, "lower": lambda picture: (picture, 1.0), "boxes_in": lambda small, people: boxes,
                                 "colours": lambda small, box: WORN[0], "cut_out": lambda small, box, body: (np.zeros((4, 4, 3)), group_watch.middle(box), 1.0), "fed": lambda cut: cut,
                                 "read_body": lambda answer, corner, k, body: (pose(*corner), np.zeros(133), np.full(133, 0.8)), "read_hands": mock.Mock()})
        video, out = self.folder / "clip.mp4", self.folder / "kept" / "clip.npz"
        video.write_bytes(film(HERE))
        glance = lambda picture: (scenes[int(picture[0, 0, 0] >= 15)], np.full(SMALL, picture[0, 0, 0]))  # noqa: E731
        with mock.patch.dict(sys.modules, {"cv2": mock.MagicMock()}), mock.patch.object(group_watch, "glance", glance), \
                mock.patch.object(group_watch, "background", background), ThreadPoolExecutor(2) as pool:
            told = group_watch.watch_group(eye, str(video), str(out), None, mock.Mock(), None, pool)
        self.assertEqual({k: told[k] for k in ("file", "frames", "shots", "tracks", "rows", "crowded")},
                         {"file": str(out), "frames": 30, "shots": 2, "tracks": 4, "rows": 60, "crowded": 0})
        with np.load(out, allow_pickle=False) as f:
            got = dict(f)
        self.assertEqual({k: v.shape for k, v in got.items()}, {
            "t": (30,), "size": (2,), "shot": (30,), "flow": (30, 4), "camera_score": (30,), "frame": (60,), "track": (60,),
            "xy": (60, 133, 2), "z": (60, 133), "score": (60, 133), "box": (60, 4)})
        np.testing.assert_array_equal(got["t"], t)
        self.assertEqual(got["size"].tolist(), list(SIZE))
        self.assertEqual(got["shot"].tolist(), [0] * 15 + [1] * 15)
        self.assertEqual(np.flatnonzero(got["camera_score"] == 0).tolist(), [0, 15], "nothing leads into the first picture of a shot")
        np.testing.assert_allclose(got["flow"][[1, 14, 16], 0], 1 / SMALL[1], atol=1e-6)
        self.assertFalse(set(got["track"][got["frame"] < 15]) & set(got["track"][got["frame"] >= 15]))
        self.assertEqual([(p.name, p.stat().st_mode & 0o777) for p in out.parent.iterdir()], [("clip.npz", 0o600)])

    def test_an_address_is_no_video(self) -> None:
        with mock.patch.dict(sys.modules, {"cv2": (cv2 := mock.MagicMock())}), self.assertRaises(ValueError):
            group_watch.watch_group(SimpleNamespace(), "https://example.invalid/clip.mp4", str(self.folder / "x.npz"), None, None, None, None)
        cv2.VideoCapture.assert_not_called()

    def test_what_leads_to_other_files_is_no_video_whatever_its_name(self) -> None:
        elsewhere = b"file:///elsewhere.mp4\0"
        cases = {"empty": b"", "playlist": b"#EXTM3U\n#EXTINF:9,\nhttps://example.invalid/1.ts\n", "list": b"ffconcat version 1.0\nfile other.mp4\n",
                 "address": film(box(b"url ", bytes(4) + elsewhere)), "neighbour": film(HERE, box(b"alis", bytes(4) + elsewhere)),
                 "films": box(b"ftyp", b"qt  ") + box(b"moov", box(b"rmra")), "packed": box(b"moov", box(b"cmov")),
                 "half": film(HERE)[:-1], "no film": box(b"ftyp", b"isom")}
        out = self.folder / "x.npz"
        for name, content in cases.items():
            video = self.folder / "clip.mp4"
            video.write_bytes(content)
            with self.subTest(name), mock.patch.dict(sys.modules, {"cv2": (cv2 := mock.MagicMock())}):
                with self.assertRaises(ValueError):
                    group_watch.watch_group(SimpleNamespace(), str(video), str(out), None, None, None, None)
                cv2.VideoCapture.assert_not_called()
        self.assertFalse(out.exists())

    def test_a_link_is_no_video(self) -> None:
        (self.folder / "clip.mp4").write_bytes(film(HERE))
        (link := self.folder / "link.mp4").symlink_to(self.folder / "clip.mp4")
        with mock.patch.dict(sys.modules, {"cv2": (cv2 := mock.MagicMock())}), self.assertRaises(ValueError):
            group_watch.watch_group(SimpleNamespace(), str(link), str(self.folder / "x.npz"), None, None, None, None)
        cv2.VideoCapture.assert_not_called()

    def test_whole_videos_of_every_kind_are_taken(self) -> None:
        large = (1).to_bytes(4, "big") + b"mdat" + (24).to_bytes(8, "big") + bytes(8)  # its length is told in eight bytes
        to_the_end = bytes(4) + b"mdat" + bytes(30)
        for name, content in {"mp4": film(HERE), "mov": large + film(box(b"alis", HERE[8:])), "open end": film(HERE) + to_the_end,
                              "mkv": b"\x1aE\xdf\xa3\x8b\x42\x82\x88matroska", "webm": b"\x1aE\xdf\xa3\x87\x42\x82\x84webm"}.items():
            (video := self.folder / "clip").write_bytes(content)
            with self.subTest(name), video.open("rb") as f:
                group_watch.contained(f)

    def test_a_file_is_handed_over_whole_or_not_at_all(self) -> None:
        target, outside = self.folder / "clip.npz", self.folder / "outside"
        target.write_bytes(b"old")
        outside.write_bytes(b"mine")
        (part := self.folder / "clip.npz.part").symlink_to(outside)
        with self.assertRaises(RuntimeError), group_watch.handed_over(target) as f:
            f.write(b"ha")
            raise RuntimeError("broken")
        self.assertEqual((target.read_bytes(), part.is_symlink() or part.exists()), (b"old", False))
        target.unlink()
        target.symlink_to(outside)
        with group_watch.handed_over(target) as f:
            f.write(b"new")
        self.assertEqual((target.read_bytes(), target.is_symlink(), outside.read_bytes()), (b"new", False, b"mine"))

    def test_a_folder_that_is_a_link_gets_nothing(self) -> None:
        (real := self.folder / "real").mkdir()
        (link := self.folder / "link").symlink_to(real)
        with self.assertRaises(OSError), group_watch.handed_over(link / "clip.npz"):
            self.fail("there is nothing to write into")
        self.assertEqual(list(real.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
