"""The camera on the way: what the service finds in a picture, placed around him, followed from picture to picture, and told to the page."""

import asyncio
import json
import struct
import sys
import unittest
from pathlib import Path
from unittest import mock

import numpy as np
from test_stage_walls import Page, SessionCase

import eyes

sys.path.append(str(Path(__file__).resolve().parents[2] / "tools" / "eyes"))
import reading

ROUTE = {
    "line": [[127.0, 37.5], [127.0, 37.6]],
    "to": {"name": "서울역", "lat": 37.6, "lon": 127.0},
    "walk": False,
    "length": 11100,
    "seconds": 900,
    "steps": [{"at": 11100, "icon": "arrive", "label": "도착", "road": "", "point": [127.0, 37.6]}],
}


def found(kind: str, u: float, depth: float, wide: float = 100.0, top: float = 200.0, bottom: float = 300.0, score: float = 0.9, **more) -> dict:
    return {"kind": kind, "score": score, "box": [u - wide / 2, top, u + wide / 2, bottom], "depth": depth, **more}


def seen(*objects, lanes=()) -> dict:
    return {"size": [640, 480], "objects": list(objects), "lanes": list(lanes), "thumb": "dGh1bWI="}


MADE = {"columns": 2, "rows": 1, "focal": 1.6, "down": [0.0, 1.0, 0.0], "height": 1.4, "depth": "AAAAAA==", "picture": "cGljdHVyZQ=="}  # his surroundings, as the reality view makes them


class PlaceTest(unittest.TestCase):
    def test_a_pixel_and_its_depth_become_metres_beside_and_ahead(self):
        objects, lanes = eyes.place(seen(found("car", 480, 20), found("traffic_light", 320, 40, light="red"), lanes=[[[120, 400, 8], [220, 330, 16]]]), 400)
        self.assertEqual([(o["kind"], o["x"], o["z"]) for o in objects], [("car", 8.0, 20), ("traffic_light", 0.0, 40)])
        self.assertEqual(objects[1]["light"], "red")
        self.assertEqual(lanes, [[[-4.0, 8], [-4.0, 16]]])

    def test_what_is_too_far_or_too_near_to_tell_is_left_out(self):
        objects, _ = eyes.place(seen(found("car", 320, 200), found("car", 320, 0.3)), 400)
        self.assertEqual(objects, [])

    def test_the_bonnet_of_his_own_car_is_no_car_before_him(self):
        """As the camera behind the windscreen has it, upright and lying; one that fills the way close before him is still there."""
        for size, bonnet, close in (([480, 640], [1, 478, 480, 635], [20, 210, 470, 630]), ([640, 480], [0, 400, 640, 478], [40, 120, 600, 475])):
            picture = {**seen(found("car", 0, 3.2) | {"box": bonnet}, found("bus", 0, 4) | {"box": close}), "size": size}
            self.assertEqual([(o["kind"], o["z"]) for o in eyes.place(picture, 460)[0]], [("bus", 4)])

    def test_one_thing_seen_as_two_kinds_of_vehicle_is_the_surer_one(self):
        objects, _ = eyes.place(seen(found("truck", 320, 15, score=0.6), found("car", 320, 15, score=0.8)), 400)
        self.assertEqual([o["kind"] for o in objects], ["car"])

    def test_a_rider_and_his_cycle_are_one(self):
        objects, _ = eyes.place(seen(found("person", 320, 10, top=150, bottom=300), found("bicycle", 322, 10.5, top=230, bottom=320)), 400)
        self.assertEqual([(o["kind"], o.get("rider")) for o in objects], [("bicycle", True)])


class TracksTest(unittest.TestCase):
    def car(self, x, z):
        return {"kind": "car", "x": x, "z": z}

    def test_a_thing_keeps_its_name_from_picture_to_picture_and_moves_smoothly(self):
        tracks = eyes.Tracks()
        first = tracks.update([self.car(0, 20), self.car(3.5, 30)], 0.0, 0.0)
        later = tracks.update([self.car(3.5, 29), self.car(0, 21)], 0.15, 0.0)
        self.assertEqual({t["id"] for t in later}, {t["id"] for t in first})
        near = next(t for t in later if t["x"] == 0)
        self.assertEqual(near["id"], next(t["id"] for t in first if t["x"] == 0))
        self.assertTrue(20 < near["z"] < 21)

    def test_a_thing_missed_for_a_moment_stays_and_then_goes(self):
        tracks = eyes.Tracks()
        tracks.update([self.car(0, 20)], 0.0, 0.0)
        self.assertEqual(len(tracks.update([], 0.4, 0.0)), 1)
        self.assertEqual(tracks.update([], 1.5, 0.0), [])

    def test_a_car_that_comes_toward_him_faces_him(self):
        tracks = eyes.Tracks()
        for n in range(10):  # 10 m/s for him, and the gap shrinks by 20 m/s: it drives at 10 m/s toward him
            oncoming = tracks.update([self.car(-3.5, 60 - 3 * n)], 0.15 * n, 10.0)
        self.assertEqual(oncoming[0]["facing"], 180)
        still = eyes.Tracks()
        for n in range(10):  # a parked car comes nearer as fast as he drives
            parked = still.update([self.car(3.5, 60 - 1.5 * n)], 0.15 * n, 10.0)
        self.assertEqual(parked[0].get("facing", 0), 0)


class LineTest(SessionCase):
    AT = {"lat": 37.5, "lon": 127.0, "heading": 0, "speed": 3.0, "along": 0, "left_m": 11100, "left_s": 900, "step": 0, "to_step": 11100}

    class Phone:
        def __init__(self, frames):
            self.frames = frames

        async def __aiter__(self):
            for frame in self.frames:
                yield frame
                await asyncio.sleep(0.05)
            await asyncio.sleep(0.1)

    def frame(self, focal=400, turn=90):
        head = json.dumps({"focal": focal, "turn": turn}).encode()
        return struct.pack(">I", len(head)) + head + b"jpeg"

    def scenes(self, *frames, way=True, fixed=True, ask=None, surface=None, page=None, shown_to_nobody=False):
        async def day():
            shown = page or Page()
            s = self.s = self.session(shown)
            if way:
                s.table.navigation({"route": ROUTE})
            if way and fixed:
                s.table.navigation({"at": self.AT})
            if shown_to_nobody:
                s.pages.clear()
            self.surface = surface or mock.Mock(side_effect=OSError("not installed"))
            with mock.patch.object(eyes, "ask", ask or mock.Mock(return_value=seen(found("car", 320, 15)))) as asked, mock.patch.object(eyes, "surface", self.surface):
                await eyes.link(self.Phone(list(frames)), s)
            await asyncio.sleep(0.05)
            return [m["scene"] for m in shown.got if m["type"] == "navigation" and "scene" in m], asked

        return asyncio.run(day())

    def test_what_the_camera_sees_on_a_way_is_told_the_page(self):
        scenes, asked = self.scenes(self.frame(), self.frame())
        self.assertEqual(asked.call_args.args, (b"jpeg", 90))
        self.assertEqual([(o["kind"], o["z"]) for o in scenes[-1]["objects"]], [("car", 15)])
        self.assertNotIn("thumb", scenes[-1])  # the camera's own picture is not put on his screen

    def test_without_a_way_nothing_is_looked_at(self):
        scenes, asked = self.scenes(self.frame(), way=False)
        self.assertEqual((scenes, asked.called), ([], False))

    def test_with_no_page_to_show_them_on_his_surroundings_are_not_made(self):
        self.scenes(self.frame(), self.frame(), shown_to_nobody=True)
        self.surface.assert_not_called()

    def test_a_service_that_is_away_is_said_once(self):
        scenes, _ = self.scenes(self.frame(), self.frame(), self.frame(), ask=mock.Mock(side_effect=OSError("refused")))
        self.assertEqual(scenes, [{"away": True}])

    def test_his_surroundings_go_to_the_page_and_no_more_often_than_it_takes_them(self):
        made = dict(MADE)
        scenes, asked = self.scenes(self.frame(), self.frame(), self.frame(), surface=mock.Mock(return_value=made))
        self.assertEqual(self.surface.call_args_list, [mock.call(b"jpeg", 90, 400.0)])
        self.assertEqual([m for m in scenes if "surface" in m], [{"surface": {**made, "at": self.AT}}])
        self.assertEqual(sum("objects" in m for m in scenes), 3)

    def test_his_surroundings_are_placed_where_he_was_when_the_camera_saw_them(self):
        def drives_on(*_):
            self.s.table.way = {**self.s.table.way, "at": {**self.AT, "lon": 127.001, "heading": 90}}
            return dict(MADE)

        scenes, _ = self.scenes(self.frame(), surface=mock.Mock(side_effect=drives_on))
        self.assertEqual([m["surface"]["at"] for m in scenes if "surface" in m], [self.AT])

    def test_before_the_phone_has_said_where_it_is_no_surroundings_are_made(self):
        self.scenes(self.frame(), self.frame(), fixed=False)
        self.surface.assert_not_called()

    def test_a_line_that_has_not_taken_his_surroundings_gets_no_more(self):
        made = dict(MADE)

        class Slow(Page):
            async def send(self, text: str) -> None:
                if "surface" in text:
                    await asyncio.sleep(1)
                await super().send(text)

        with mock.patch.object(eyes, "SURFACE_S", 0):
            self.scenes(self.frame(), self.frame(), self.frame(), self.frame(), surface=mock.Mock(return_value=made), page=Slow())
        self.assertEqual(self.surface.call_count, 1)

    def test_without_the_reality_view_the_way_goes_on_as_before(self):
        scenes, _ = self.scenes(self.frame(), self.frame())
        self.assertEqual(self.surface.call_count, 1)
        self.assertEqual([sorted(m) for m in scenes], [["lanes", "objects"]] * 2)

    def test_a_broken_frame_is_passed_over(self):
        scenes, _ = self.scenes(b"\x00\x00\x00\x09{}", self.frame())
        self.assertEqual(len(scenes), 1)


class ReadingTest(unittest.TestCase):
    def test_lane_lines_are_followed_up_the_picture(self):
        mask = np.zeros((480, 640), bool)
        for v in range(250, 480):
            left, right = 320 - (v - 200), 320 + (v - 200)
            mask[v, max(0, left - 3) : left + 3] = True
            mask[v, right - 3 : min(640, right + 3)] = True
        lines = reading.lane_lines(mask)
        self.assertEqual(len(lines), 2)
        for line in lines:
            self.assertGreater(len(line), 6)
            self.assertTrue(all(abs(abs(u - 320) - (v - 200)) < 8 for u, v in line))

    def test_the_lamp_that_burns_tells_the_colour(self):
        for colour, rgb in (("red", (250, 30, 20)), ("yellow", (255, 190, 0)), ("green", (20, 240, 180))):
            picture = np.full((60, 24, 3), 30, np.uint8)
            picture[5:15, 7:17] = rgb
            self.assertEqual(reading.light_colour(picture), colour)
        self.assertEqual(reading.light_colour(np.full((60, 24, 3), 90, np.uint8)), "")


if __name__ == "__main__":
    unittest.main()
