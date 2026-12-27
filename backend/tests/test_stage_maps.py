"""The true map behind an answer: where it is, that it is marked, and that nothing stands on the mark."""
import asyncio
import io
import re
import time
import unittest
from unittest import mock

from PIL import Image
from test_stage_lookup import Staged
from test_stage_sandbox import StageTest, common, cues, director, lookup
from test_stage_walls import DRAWN, HELLO, Page, SessionCase

import maps
import streams

SEOUL = {"lat": 37.5663, "lon": 126.9779}
MAP = {"key": "map-1.webp", "kind": "map", "of": "서울 중구 태평로1가", "source": maps.CREDIT}
SHOWN = {"map": {"of": MAP["of"], "source": maps.CREDIT}, "materials": [MAP]}


def tile(url: str, *_, **__) -> bytes:
    """A tile whose colour tells which one it is."""
    zoom, x, y = map(int, re.search(r"/(\d+)/(\d+)/(\d+)\.png$", url).groups())
    out = io.BytesIO()
    Image.new("RGB", (256, 256), (x % 8 * 32, y % 8 * 32, zoom)).save(out, "PNG")
    return out.getvalue()


class PaintTest(StageTest):
    def setUp(self) -> None:
        super().setUp()
        there = set(common.MATERIALS.iterdir())
        self.addCleanup(lambda: [f.unlink() for f in set(common.MATERIALS.iterdir()) - there])

    def test_the_place_is_in_the_middle_and_marked(self) -> None:
        with mock.patch.object(maps, "fetch", side_effect=tile):
            key = maps.paint(SEOUL["lat"], SEOUL["lon"], 16)
        picture = Image.open(common.MATERIALS / key).convert("RGB")
        middle = picture.width // 2
        red, _, blue = picture.getpixel((middle, middle))
        self.assertGreater(blue, red + 100)
        # City Hall lies in tile 16/55883/25379, at 0.62 of its width and 0.01 of its height
        for (dx, dy), (x, y) in {(60, 100): (55883, 25379), (-190, 100): (55882, 25379), (60, -100): (55883, 25378)}.items():
            seen = picture.getpixel((middle + dx, middle + dy))
            for got, true in zip(seen, (x % 8 * 32, y % 8 * 32)):
                self.assertAlmostEqual(got, true, delta=12, msg=f"{dx},{dy}: {seen}")

    def test_the_same_place_is_fetched_once(self) -> None:
        with mock.patch.object(maps, "fetch", side_effect=tile) as fetch:
            key = maps.paint(37.5, 127.0, 16)
            asked = fetch.call_count
            self.assertEqual(maps.paint(37.5, 127.0, 16), key)
            maps.paint(37.5001, 127.0, 16)  # a few steps on: the tiles are here
            self.assertEqual(fetch.call_count, asked)

    def test_a_map_with_holes_is_no_map(self) -> None:
        with mock.patch.object(maps, "fetch", side_effect=OSError("away")), self.assertRaises(OSError):
            maps.paint(35.1, 129.0, 16)
        self.assertEqual([f.name for f in common.MATERIALS.glob("map-*")], [])


class MapLookUpTest(Staged):
    def setUp(self) -> None:
        super().setUp()
        self.patch("place_name", lambda lat, lon: "서울 중구 태평로1가")
        paint = mock.patch.object(maps, "paint", return_value=MAP["key"])
        self.paint = paint.start()
        self.addCleanup(paint.stop)

    def look_up(self, ask: str = "배경화면을 지도로 띄워줘") -> dict:
        return lookup.look_up(ask, "some/model", None, SEOUL)

    def test_a_map_shows_where_he_is(self) -> None:
        self.plan = {"map": ""}
        data = self.look_up()
        self.assertEqual((data["map"], data["materials"]), (SHOWN["map"], [MAP]))
        self.assertEqual(self.paint.call_args.args[:2], (SEOUL["lat"], SEOUL["lon"]))
        self.assertNotIn("not_found", data)

    def test_another_place_can_be_meant(self) -> None:
        self.patch("find_place", lambda name: {"name": name, "lat": 35.1151, "lon": 129.0413})
        self.plan = {"map": "부산역"}
        self.assertEqual(self.look_up("부산역 지도 보여줘")["map"]["of"], "부산역")
        self.assertEqual(self.paint.call_args.args[:2], (35.1151, 129.0413))

    def test_a_new_map_takes_the_place_of_the_one_before(self) -> None:
        self.patch("find_place", lambda name: {"name": name, "lat": 35.1151, "lon": 129.0413})
        self.paint.return_value = "map-2.webp"
        self.plan = {"map": "부산역", "follows": True}
        have = {**SHOWN, "materials": [MAP, {"key": "tower.jpg", "kind": "photo", "of": "탑"}]}
        data = lookup.look_up("부산역은?", "some/model", have, SEOUL)
        self.assertEqual({m["key"] for m in data["materials"]}, {"tower.jpg", "map-2.webp"})

    def test_a_place_without_a_name_is_still_on_the_map(self) -> None:
        self.patch("place_name", mock.Mock(side_effect=OSError("away")))
        self.plan = {"map": ""}
        self.assertEqual(self.look_up()["materials"][0]["key"], MAP["key"])

    def test_a_map_that_does_not_come_is_said_to_be_missing(self) -> None:
        self.paint.side_effect = OSError("away")
        self.plan = {"map": ""}
        data = self.look_up()
        self.assertEqual(data["not_found"], ["지도"])
        self.assertNotIn("materials", data)
        self.assertTrue(director.known(data))  # so that the voice hears of it


class MapScreenTest(SessionCase):
    def drawn(self, data: dict, hello: dict = HELLO, late: dict | None = None) -> streams.Answer:
        async def day() -> streams.Answer:
            a = streams.Answer("q1", "fake/one", "배경화면을 지도로 띄워줘", data, hello)
            if late:
                async def come():
                    await a.told.wait()
                    a.see(late["materials"])
                a.coming = asyncio.create_task(come())
            await a.run()
            return a
        return asyncio.run(day())

    def test_the_map_is_the_whole_screen_and_nothing_stands_on_the_place(self) -> None:
        for hello in (HELLO, {"w": 932, "h": 704}):
            with self.subTest(hello):
                a = self.drawn(SHOWN, hello)
                world = a.now["world"]
                self.assertIn(f'data-material="{MAP["key"]}"', world)
                self.assertEqual((cues.attr(world, "layer"), cues.attr(world, "place")), ("back", "full"))
                self.assertIn(maps.CREDIT, "".join(a.now.values()))
                here = (0.4, 0.4, 0.2, 0.2)
                for name, cue in a.now.items():
                    if (place := cues.box(cues.attr(cue, "place"))) and place != cues.FULL:
                        self.assertFalse(cues.touch(place, here), (name, place))

    def test_no_painted_world_takes_the_place_of_the_true_map(self) -> None:
        scene = DRAWN[0].replace("<cue ", '<cue main="0 .4 1 .4" ') + '<cue op="hand" id="world">mist over hills</cue>'

        async def speak(who):
            if who.id.endswith("-world"):
                await asyncio.sleep(0.05)
                yield '<cue id="world"><svg></svg></cue>'
            else:
                yield scene + DRAWN[1]
        with mock.patch.object(streams.models, "speak", speak):
            for a in (self.drawn(SHOWN), self.drawn({"t": 1}, late=SHOWN)):
                self.assertIn(MAP["key"], a.now["world"])

    def test_where_he_is_is_never_answered_ahead_of_time(self) -> None:
        s = self.session(Page())
        with mock.patch.dict(director.SESSIONS, {"fold": s}, clear=True), mock.patch.object(lookup, "look_up", return_value=SHOWN):
            self.assertIsNone(asyncio.run(director.produce("내 위치가 어디야?", HELLO)))

    def test_no_map_is_fetched_for_a_question_that_is_only_guessed(self) -> None:
        """2026-12-27: 24 tiles around the phone were asked of a stranger's server for a guess, and thrown away."""
        s, painted = self.session(Page()), []
        s.location = {"lat": 37.5, "lon": 127.0}

        def paint(*where) -> str:
            painted.append(where)
            return MAP["key"]
        with mock.patch.dict(director.SESSIONS, {"fold": s}, clear=True), mock.patch.object(maps, "paint", paint), \
                mock.patch.object(lookup, "_warm", lambda location: None), mock.patch.object(lookup, "place_name", lambda *where: "서울"), \
                mock.patch.object(lookup.models, "stream_model", lambda model, system, user, on_text, stop, most: on_text('{"map": ""}')):
            self.assertIsNone(asyncio.run(director.produce("내 위치가 어디야?", HELLO)))
            self.assertEqual(painted, [])
            self.assertTrue(lookup.look_up("내 위치가 어디야?", "some/model", None, s.location)["map"], "asked, it is there")
            self.assertEqual(len(painted), 1)

    def test_it_is_on_the_screen_before_the_first_word(self) -> None:
        async def speak(who):
            if who.id.endswith("-open"):
                await asyncio.sleep(0.5)
            yield "".join(DRAWN)

        async def day() -> list[str]:
            page = Page()
            s = self.session(page)
            began = time.monotonic()
            asked = s.spawn(s.ask({"ask": "배경화면을 지도로 띄워줘", "data": SHOWN}))
            while not page.got and time.monotonic() - began < 3:
                await asyncio.sleep(0.01)
            await asyncio.sleep(0.05)
            seen = [cues.attr(m["xml"], "id") for m in page.got if m["type"] == "cue"]
            await asked
            return seen
        with mock.patch.object(streams.models, "speak", speak):
            seen = asyncio.run(day())
        self.assertIn("world", seen)
        self.assertNotIn("lead", seen)


if __name__ == "__main__":
    unittest.main()
