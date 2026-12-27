"""The stage's part of the way: what a page is told of it, also when it comes back, and the streets it may fetch."""
import asyncio
import gzip
import json
import unittest
from unittest import mock

from test_stage_sandbox import HOME, TOKEN, director
from test_stage_walls import Page, SessionCase
from websockets.datastructures import Headers
from websockets.http11 import Request
from websockets.server import ServerProtocol

import basemap

ROUTE = {"line": [[127.0, 37.5], [127.0, 37.6]], "to": {"name": "서울역", "lat": 37.6, "lon": 127.0}, "walk": False, "length": 11100, "seconds": 900,
         "steps": [{"at": 11100, "icon": "arrive", "label": "도착", "road": "", "point": [127.0, 37.6]}]}
AT = {"lat": 37.55, "lon": 127.0, "heading": 0, "speed": 8.0, "along": 5500, "left_m": 5600, "left_s": 450, "step": 0, "to_step": 5600}


class Control:
    def __init__(self, *messages):
        self.messages = [json.dumps(m) for m in messages]

    async def __aiter__(self):
        for m in self.messages:
            yield m
            await asyncio.sleep(0)
        await self.gone.wait()

    async def send(self, text):
        pass


class WayTest(SessionCase):
    def test_a_page_is_told_of_the_way_and_finds_it_again_until_it_ends(self):
        async def day():
            page, back, late = Page(), Page(), Page()
            s = self.session(page)
            line = Control(*({"type": "navigation", "device": "fold", **m} for m in ({"route": ROUTE}, {"at": AT})))
            line.gone = asyncio.Event()
            with mock.patch.dict(director.SESSIONS, {"fold": s}, clear=True):
                link = asyncio.create_task(director.control_link(line))
                await asyncio.sleep(0.05)
                await s.table.arrive(back)
                line.gone.set()  # the gateway is gone, and whatever it guided with it
                await link
                await asyncio.sleep(0.05)
                await s.table.arrive(late)
            return page.got, back.got, late.got

        told, again, after = asyncio.run(day())
        ways = [m for m in told if m["type"] == "navigation"]
        self.assertEqual(ways, [{"type": "navigation", "route": ROUTE}, {"type": "navigation", "at": AT}, {"type": "navigation", "off": True}])
        self.assertEqual(again, [{"type": "navigation", "route": ROUTE, "at": AT}])
        self.assertEqual(after, [])

    def test_where_he_is_without_a_way_is_nothing(self):
        async def day():
            page = Page()
            s = self.session(page)
            s.table.navigation({"at": AT})
            s.table.navigation({"off": True})
            await asyncio.sleep(0.05)
            return page.got

        self.assertEqual(asyncio.run(day()), [])


class StreetsTest(unittest.TestCase):
    def get(self, path: str, cookie: str = f"velody={TOKEN}"):
        connection = mock.Mock(remote_address=("10.0.0.9", 50000), respond=ServerProtocol().reject)
        request = Request(path, Headers({"Host": "10.0.0.1:8122", "Cookie": cookie, "Accept-Encoding": "gzip"}))
        return asyncio.run(director.process_request(connection, request))

    def test_the_streets_come_through_the_stage(self):
        with mock.patch.object(basemap, "fetch", return_value=b"tile" * 100) as fetch:
            answer = self.get("/ofm/planet/20261220_080001_pt/14/13970/6345.pbf")
        self.assertEqual(fetch.call_args.args[0], "https://tiles.openfreemap.org/planet/20261220_080001_pt/14/13970/6345.pbf")
        self.assertEqual((answer.status_code, answer.headers["Content-Type"], answer.headers["Content-Encoding"]), (200, "application/x-protobuf", "gzip"))
        self.assertEqual(gzip.decompress(answer.body), b"tile" * 100)
        self.assertIn("max-age=604800", answer.headers["Cache-Control"])

    def test_letters_and_the_index_of_the_streets_come_too(self):
        with mock.patch.object(basemap, "fetch", return_value=b"{}") as fetch:
            self.assertEqual(self.get("/ofm/fonts/Noto%20Sans%20Regular/44032-44287.pbf").status_code, 200)
            self.assertEqual(self.get("/ofm/planet").headers["Cache-Control"], "private, max-age=3600")
            self.assertEqual(self.get("/ofm/styles/dark").headers["Content-Type"], "application/json")
        self.assertEqual(fetch.call_args_list[0].args[0], "https://tiles.openfreemap.org/fonts/Noto Sans Regular/44032-44287.pbf")

    def test_nothing_else_is_fetched(self):
        with mock.patch.object(basemap, "fetch") as fetch:
            for path in ("/ofm/sprites/../secret.json", "/ofm/https://elsewhere/x", "/ofm/planet/../../x.pbf", "/ofm/"):
                with self.subTest(path):
                    self.assertEqual(self.get(path).status_code, 404)
            self.assertEqual(self.get("/ofm/planet", cookie="").status_code, 403)
        fetch.assert_not_called()

    def test_streets_that_do_not_come_are_not_made_up(self):
        with mock.patch.object(basemap, "fetch", side_effect=OSError("away")):
            self.assertEqual(self.get("/ofm/planet").status_code, 502)


if __name__ == "__main__":
    unittest.main()
