"""What a made-up camera did, and how a made-up dancer stands in the picture: two things that must never be taken for each other."""
import contextlib
import io
import json
import unittest
from pathlib import Path

import numpy as np

import test_stage_formation as floor
from test_stage_editions import SONG, STAGE, manifest
from test_stage_song_library import ID, SECONDS, LibraryCase, fill, track

import formation
import skeleton
import stage_shots

P = skeleton.P
WIDE, HIGH = 1280, 720
PICTURES = 180
HEIGHTS = {"nose": .93, "ear": .94, "shoulder": .814, "elbow": .644, "wrist": .499, "hip": .523, "knee": .281, "ankle": .045}  # of the joints, in standing heights


def link(shot: int, a: int, z: int, **more) -> dict:
    return {"shot": shot, "from": a, "till": z, "how": "calibrated", "rms": 0.0, "contacts": 6, "why": None, **more}


def filmed(azimuth, geometry: list[dict], **more) -> dict:
    """An answer of formation.recover() for the ninety frames of the manifest, of which only the azimuth changes."""
    rail = np.column_stack([np.broadcast_to(azimuth, 90), np.full(90, 10.0), np.zeros(90), np.full(90, 6.0)])
    known = np.isfinite(rail).all(1)
    camera = {"source": "tv", "rail": rail, "aim": np.where(known[:, None], [0, .5, 0], np.nan), "observed": known}
    return {"fps": 30, "frames": 90, "edition": STAGE, "camera": camera, "sources": [{"id": "tv", "kind": "broadcast", "geometry": geometry}], "conflicts": [], "blockers": [], **more}


class CameraTest(LibraryCase):
    def setUp(self) -> None:
        super().setUp()
        self.m = manifest()

    def kinds(self, recovered: dict, every: bool = False) -> list[str]:
        stage_shots.record(self.m, recovered)
        return [w["kind"] for w in stage_shots.camera(SONG, STAGE, every)]

    def test_a_turn_and_a_cut_are_told_with_their_time_and_source(self) -> None:
        way = np.where(np.arange(90) < 45, np.interp(np.arange(90), [10, 30], [0, 20]), 60)
        stage_shots.record(self.m, filmed(way, [link(1, 0, 45), link(2, 45, 90)]))
        turn, cut = stage_shots.camera(SONG, STAGE)
        self.assertEqual((turn["kind"], turn["basis"], turn["source"], turn["type"], turn["confidence"]), ("azimuth", "camera", "tv", "broadcast", 1.0))
        self.assertAlmostEqual(turn["from"], 11, delta=1)
        self.assertAlmostEqual(turn["till"], 30, delta=1)
        self.assertAlmostEqual(turn["video_from"], turn["from"] / 30 + 1.5, places=3)
        self.assertEqual((cut["kind"], cut["from"], cut["till"], cut["before"]["azimuth"], cut["after"]["azimuth"]), ("cut", 45, 46, 20, 60))

    def test_a_rail_that_is_reckoned_anew_or_passes_behind_the_stage_is_no_movement(self) -> None:
        anew = np.where(np.arange(90) < 45, 0, 30)
        self.assertEqual(self.kinds(filmed(anew, [link(1, 0, 45), link(1, 45, 90)]), every=True), [])
        behind = np.where(np.arange(90) % 2, 179.5, -179.5)
        self.assertEqual(self.kinds(filmed(behind, [link(1, 0, 90)]), every=True), [])

    def test_there_and_back_are_two_movements(self) -> None:
        way = np.interp(np.arange(90), [10, 40, 80], [0, 20, 0])
        self.assertEqual(self.kinds(filmed(way, [link(1, 0, 90)])), ["azimuth", "azimuth"])

    def test_a_camera_that_is_not_known_is_not_active_but_its_cut_is(self) -> None:
        unknown = [link(shot, a, z, how=None, rms=None, contacts=0, why="missing_calibration") for shot, a, z in ((1, 0, 45), (2, 45, 90))]
        lost = filmed(0, unknown, camera=None, blockers=[{"scope": "camera", "id": "tv", "from": 0, "till": 90, "why": "missing_calibration"}])
        told = stage_shots.record(self.m, lost)
        self.assertEqual([(w["kind"], w["active"], w["why"], w["before"], w["after"]) for w in told],
                         [("unknown", False, "missing_calibration", None, None), ("cut", True, None, None, None)])
        self.assertEqual([w["kind"] for w in stage_shots.camera(SONG, STAGE)], ["cut"])

    def test_a_cut_behind_a_hole_has_no_time(self) -> None:
        self.assertEqual(self.kinds(filmed(0, [link(1, 0, 40), link(2, 50, 90)]), every=True), [])

    def test_what_is_disputed_or_of_an_unproven_source_is_not_active(self) -> None:
        way, one = np.linspace(0, 30, 90), [link(1, 0, 90)]
        quarrel = {"kind": "position", "source": "hall", "against": "tv", "members": ["a"], "from": 40, "till": 50, "settled": False}
        self.assertEqual(self.kinds(filmed(way, one, conflicts=[{**quarrel, "settled": True}])), ["azimuth"])
        self.assertEqual([w["why"] for w in stage_shots.record(self.m, filmed(way, one, conflicts=[quarrel]))], ["conflict"])
        self.assertEqual([w["why"] for w in stage_shots.record(self.m, filmed(way, [link(1, 0, 90, rms=formation.MISFIT)]))], ["unsure"])
        self.m["sources"][0]["status"] = "discovered"
        self.assertEqual([(w["active"], w["why"]) for w in stage_shots.record(self.m, filmed(way, one))], [(False, "source")])
        self.assertEqual(stage_shots.camera(SONG, STAGE), [], "what was recorded before is gone")

    def test_another_clock_performance_or_source_is_refused(self) -> None:
        stage_shots.record(self.m, filmed(np.linspace(0, 30, 90), [link(1, 0, 90)]))
        other = filmed(0, [link(1, 0, 90)])
        other["camera"]["source"] = "nobody"
        for wrong in (filmed(0, [], frames=91), filmed(0, [], edition="second"), other):
            with self.assertRaises(ValueError):
                stage_shots.record(self.m, wrong)
        self.assertEqual([w["kind"] for w in stage_shots.camera(SONG, STAGE)], ["azimuth"])

    def test_what_formation_has_measured(self) -> None:
        members, spots, n = list("abcd"), [(-1.5, -.3), (-.5, .5), (.5, -.5), (1.5, .3)], floor.N
        cast = [floor.dancer([(0, *spot)], i)[1] for i, spot in enumerate(spots, 1)]
        still = floor.look((1.2, 1.9, 5.2), (.1, .5, 0), 38)
        cameras = [floor.look((-1.2, 1.9, 5.2), (-.1 + .6 * i / 69, .5, 0), 40) for i in range(70)] + [still] * (n - 70)
        people = [(i + 10 * k, points, *span) for k, span in enumerate(((0, 70), (70, n)), 1) for i, points in enumerate(cast, 1)]
        live = floor.source("tv", "broadcast", floor.film(cameras, people, shot=(np.arange(n) >= 70).astype(int)), {t: members[t % 10 - 1] for t, *_ in people})
        hall = floor.wide([(i, points, 0, n) for i, points in enumerate(cast, 1)], dict(enumerate(members, 1)))
        self.m["recording"].update(frames=n, duration_ms=4000)
        stage_shots.record(self.m, formation.recover([hall, live], members, n))
        told = {w["kind"]: w for w in stage_shots.camera(SONG, STAGE)}
        self.assertEqual(told["cut"]["from"], 70)
        self.assertLessEqual(told["aim_x"]["till"], 70)
        self.assertGreater(told["aim_x"]["after"]["aim"][0], told["aim_x"]["before"]["aim"][0])
        self.assertNotIn("unknown", told)


class FramingTest(LibraryCase):
    def write(self, size=.4, across=0.0, score=.9, legs=.9, who=0, video=1) -> Path:
        """Six seconds of a dancer who stands upright, each value one or one a picture. The phrase is from the second to the fourth second."""
        size, across, score, legs, who, video = (np.broadcast_to(v, PICTURES) for v in (size, across, score, legs, who, video))
        t, tall = np.arange(PICTURES) / 30, size * HIGH
        xy, sure = np.zeros((PICTURES, 133, 2)), np.repeat(score[:, None], 133, 1)
        for name, i in P.items():
            joint, side = (name[:-1], {"L": -1, "R": 1}[name[-1]]) if name != "nose" else (name, 0)
            xy[:, i] = np.stack([(across + .5) * WIDE + side * .08 * tall, .95 * HIGH - HEIGHTS.get(joint, 0) * tall], 1)
            if joint in ("knee", "ankle"):
                sure[:, i] = np.minimum(score, legs)
        videos = [{"id": "first", "offset": 5.0, "mirrored": False}, {"id": "second", "offset": 2.5, "mirrored": True}]
        head = {"song": {"id": ID, "title": "Paper Boats", "artist": "Test Choir", "seconds": SECONDS}, "videos": videos,
                "parts": [{"name": "row", "counts": 4, "places": [{"at": 2.0, "why": "seen"}, {"at": 40.0, "why": "sung"}]}]}
        file = self.folder / f"{ID}.jsonl"
        skeleton.write(file, head, "", t, np.zeros((PICTURES, 3)), np.zeros((PICTURES, len(skeleton.JOINTS), 3)), np.zeros((PICTURES, 12)), np.ones(PICTURES))
        windows = []
        for v in np.unique(video):
            there = video == v
            box = np.stack([(across + .4) * WIDE, .95 * HIGH - tall, (across + .6) * WIDE, np.full(PICTURES, .95 * HIGH)], 1)
            windows.append((int(v), videos[v]["offset"], {"t": t[there] + videos[v]["offset"], "xy": xy[there], "z": np.zeros((there.sum(), 133)), "score": sure[there],
                                                          "box": box[there], "who": who[there], "size": np.array([HIGH, WIDE])}))
        skeleton.write_points(file, windows)
        return file

    def after(self, picture: int, before, then) -> np.ndarray:
        return np.where(np.arange(PICTURES) < picture, before, then)

    def test_a_sudden_change_is_told_as_framing_with_its_video_and_never_as_a_camera(self) -> None:
        found = stage_shots.framing(self.write(size=self.after(90, .4, .8)))
        self.assertEqual((found["state"], found["refused"], len(found["windows"])), ("sampled", {}, 1))
        window, = stage_shots.subject(track())
        self.assertEqual([window], found["windows"])
        self.assertEqual((window["basis"], window["kind"], window["sudden"], window["video"], window["mirrored"]), ("subject-framing", "size", True, "second", True))
        self.assertAlmostEqual(window["end"], 3.0, delta=.04)
        self.assertAlmostEqual(window["video_till"], window["end"] + 2.5, places=3)
        self.assertAlmostEqual(window["before"]["size"], .4, delta=.02)
        self.assertAlmostEqual(window["after"]["size"], .8, delta=.02)
        self.assertEqual(stage_shots.camera(ID, STAGE, every=True), [])
        for word in ("broadcast", "camera"):
            self.assertNotIn(word, json.dumps(found))

    def test_a_slow_way_through_the_picture_and_legs_that_leave_it(self) -> None:
        window, = stage_shots.framing(self.write(across=np.interp(np.arange(PICTURES), [70, 110], [-.2, .2])))["windows"]
        self.assertEqual((window["kind"], window["sudden"]), ("across", False))
        self.assertLess(window["before"]["across"], window["after"]["across"])
        window, = stage_shots.framing(self.write(legs=self.after(90, .9, 0)))["windows"]
        self.assertEqual((window["kind"], window["before"]["crop"], window["after"]["crop"]), ("crop", "full", "hips"))

    def test_only_what_lies_around_a_phrase_that_was_seen_is_sampled(self) -> None:
        found = stage_shots.framing(self.write(size=self.after(12, .4, .8)))
        self.assertEqual((found["state"], found["windows"], found["refused"]), ("sampled", [], {}))

    def test_a_phrase_with_somebody_else_a_hole_or_poor_points_is_refused(self) -> None:
        size, steps = self.after(100, .4, .8), np.arange(PICTURES)
        for why, wrong in (("conflict", {"who": self.after(90, 0, 1)}), ("conflict", {"video": self.after(90, 0, 1)}), ("gap", {"who": np.where((steps >= 80) & (steps < 95), -1, 0)}),
                           ("gap", {"who": np.where(steps >= 105, -1, 0)}), ("unsure", {"score": .4})):
            with self.subTest(why, by=list(wrong)):
                found = stage_shots.framing(self.write(size=size, **wrong))
                self.assertEqual((found["windows"], found["refused"]), ([], {why: 1}))

    def test_windows_count_only_for_the_dance_they_were_sampled_from(self) -> None:
        file = self.write(size=self.after(90, .4, .8))
        self.assertEqual([stage_shots.framing(file)["state"] for _ in range(2)], ["sampled", "unchanged"])
        self.write(across=self.after(90, 0, .3))
        self.assertEqual(stage_shots.subject(track()), [])
        self.assertEqual([w["kind"] for w in stage_shots.framing(file)["windows"]], ["across"])
        self.assertEqual([w["kind"] for w in stage_shots.subject(track())], ["across"])
        skeleton.keypoints(file).write_bytes(b"")
        for _ in range(2):
            self.assertEqual(stage_shots.framing(file), {"state": "no points", "windows": [], "refused": {}})
        self.assertEqual(stage_shots.subject(track()), [])

    def test_the_tool_samples_when_told_and_skips_what_it_has(self) -> None:
        self.write(size=self.after(90, .4, .8))

        def run(*args: str) -> dict:
            with contextlib.redirect_stdout(io.StringIO()):
                return fill.main(["--dances", str(self.folder), *args])
        self.assertNotIn("framing", run())
        self.assertEqual([run("--framing")["framing"] for _ in range(2)],
                         [{"dances": {state: 1}, "windows": 1, "refused phrases": {}} for state in ("sampled", "unchanged")])


if __name__ == "__main__":
    unittest.main()
