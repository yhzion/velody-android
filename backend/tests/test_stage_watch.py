"""A big screen that shows what the phone shows, and has no say."""
import asyncio
import json
import sys
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "stage"))
import test_stage_sandbox  # noqa: E402, F401 (first: the stage gets an empty home and not the live one)
import director  # noqa: E402
from waits import settled


class Link:
    """A socket: what is put into `says` comes from the page, `got` is what it was sent."""

    def __init__(self):
        self.says, self.got = asyncio.Queue(), []

    async def send(self, line: str) -> None:
        self.got.append(json.loads(line))

    def __aiter__(self):
        return self

    async def __anext__(self) -> str:
        m = await self.says.get()
        if m is None:
            raise StopAsyncIteration
        return json.dumps(m)

    def kinds(self) -> list[str]:
        return [m["type"] for m in self.got]


HELLO = {"type": "hello", "w": 412, "h": 915, "dpr": 3, "have": {"rest": 1}, "moment": None, "seen": True, "app": True, "onair": True}
OFF = {**HELLO, "onair": False}


class CastLink(Link):
    """What a cast socket sends is binary or text, and so is what comes."""

    async def send(self, line) -> None:
        self.got.append(line if isinstance(line, bytes) else json.loads(line))

    async def __anext__(self):
        m = await self.says.get()
        if m is None:
            raise StopAsyncIteration
        return m if isinstance(m, bytes) else json.dumps(m)

    def kinds(self) -> list[str]:
        return [m["type"] for m in self.got if isinstance(m, dict)]


class Watching(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        director.SESSIONS.clear()
        self.phone, self.big, self.links = Link(), Link(), []
        self.open(director.page_link, self.phone)
        await self.tell(self.phone, HELLO)
        self.s = director.session("fold")

    async def asyncTearDown(self) -> None:
        for t in self.links:
            t.cancel()
        director.SESSIONS.clear()

    def open(self, link, ws) -> None:
        self.links.append(asyncio.create_task(link(ws, "fold")))

    async def tell(self, ws: Link, m) -> None:
        await ws.says.put(m)
        await asyncio.sleep(0.02)

    async def test_it_gets_what_stands_there_and_everything_after_it(self) -> None:
        await self.s.send({"type": "moment"})
        await self.s.send({"type": "cue", "stream": "q", "xml": '<cue id="a">one</cue>'})
        self.open(director.watch_link, self.big)
        await settled(0.02)
        self.assertEqual(self.big.kinds(), ["shape", "moment", "cue"])
        self.assertEqual((self.big.got[0]["w"], self.big.got[0]["h"], self.big.got[0]["here"]), (412, 915, True))
        await self.s.send({"type": "cue", "stream": "q", "xml": '<cue id="b">two</cue>'})
        await settled(0.02)
        self.assertEqual(self.big.got[-1], self.phone.got[-1])

    async def test_one_that_comes_back_leaves_what_it_had_shown(self) -> None:
        self.open(director.watch_link, self.big)
        await self.s.send({"type": "moment"})
        await self.s.send({"type": "cue", "stream": "q", "xml": '<cue id="a">one</cue>'})
        await self.tell(self.big, None)
        await self.s.send({"type": "clear"})
        again = Link()
        self.open(director.watch_link, again)
        await settled(0.02)
        self.assertEqual((again.kinds(), again.got[1]["id"]), (["shape", "clear"], self.s.moment))

    async def test_a_song_whose_stage_is_set_up_anew_is_so_there_too(self) -> None:
        self.open(director.watch_link, self.big)
        await self.s.send({"type": "moment"})
        await self.s.send({"type": "cue", "stream": "song", "xml": '<cue id="l1">la</cue>'})
        self.s.play = asyncio.create_task(asyncio.sleep(9))
        self.links.append(self.s.play)
        await settled(0.02)
        self.phone.got.clear()
        self.big.got.clear()
        await self.s.clear(song=True)
        await settled(0.02)
        self.assertEqual(self.big.kinds(), ["clear", "moment", "cue"])
        self.assertEqual(self.big.got, self.phone.got)

    async def test_a_question_chosen_there_is_a_touch_on_the_phone(self) -> None:
        self.open(director.watch_link, self.big)
        await self.tell(self.big, {"type": "say", "text": " 오늘 내 일정 알려 줘 "})
        self.assertEqual(self.phone.got[-1], {"type": "touched", "text": "오늘 내 일정 알려 줘"})
        before = len(self.phone.got)
        for m in ({"type": "say", "text": " "}, {"type": "say"}, {"type": "say", "text": "가" * 121}, {"type": "answer", "id": "q1", "answer": "yes"}, ["say"]):
            await self.tell(self.big, m)
        self.assertEqual(len(self.phone.got), before)
        await self.tell(self.phone, None)
        await self.tell(self.big, {"type": "say", "text": "오늘 내 일정 알려 줘"})  # nobody is there to be touched
        self.assertFalse(self.big.got[-1]["here"])

    async def test_it_has_no_other_say(self) -> None:
        self.open(director.watch_link, self.big)
        await self.tell(self.big, {**HELLO, "w": 1920, "h": 1080})
        await self.tell(self.big, {"type": "open", "ask": "x"})
        await self.tell(self.big, {"type": "cleared"})
        self.assertEqual(self.s.hello["w"], 412)
        self.assertEqual((self.s.pages, self.s.answers), ([self.phone], []))

    async def test_folding_and_what_the_app_knows_reach_it_only_while_it_watches(self) -> None:
        self.open(director.watch_link, self.big)
        await settled(0.02)
        self.assertEqual(self.phone.got[-1], {"type": "watched", "on": True})
        await self.tell(self.phone, {**HELLO, "w": 930, "h": 702})
        self.assertEqual([(m["w"], m["h"]) for m in self.big.got if m["type"] == "shape"][-1], (930, 702))
        await self.tell(self.phone, {"type": "show", "m": {"type": "voice", "state": "listening"}})
        self.assertEqual(self.big.got[-1], {"type": "phone", "m": {"type": "voice", "state": "listening"}})
        await self.tell(self.big, None)
        self.assertEqual(self.phone.got[-1], {"type": "watched", "on": False})
        self.assertFalse(self.s.watchers)

    async def test_a_phone_that_comes_back_is_told_and_the_big_screen_sees_it_go(self) -> None:
        self.open(director.watch_link, self.big)
        await self.tell(self.phone, None)
        self.assertFalse(self.big.got[-1]["here"])
        again = Link()
        self.open(director.page_link, again)
        await self.tell(again, HELLO)
        self.assertIn({"type": "watched", "on": True}, again.got)
        self.assertTrue(self.big.got[-1]["here"])

    async def test_what_the_phone_has_given_up_leaves_the_big_screen_too(self) -> None:
        self.open(director.watch_link, self.big)
        await self.s.send({"type": "moment"})
        await self.s.send({"type": "cue", "stream": "q", "xml": '<cue id="a">one</cue>'})
        await self.tell(self.phone, None)
        self.s.at = time.monotonic() - director.KEPT_S - 1  # an answer of long ago
        self.big.got.clear()
        again = Link()
        with mock.patch.object(director, "store", lambda: SimpleNamespace(world=lambda hello, area: None)):
            self.open(director.page_link, again)
            await self.tell(again, {**HELLO, "have": {}})
        self.assertEqual(self.big.kinds(), ["shape", "clear"])
        self.assertEqual(self.s.pages, [again])

    async def test_an_empty_name_is_never_the_phones_page(self) -> None:
        nameless = Link()
        nameless.request = SimpleNamespace(path="/ws?watch=")
        self.links.append(asyncio.create_task(director.ws_handler(nameless)))
        await settled(0.02)
        self.assertEqual(director.session("browser").pages, [])
        self.assertEqual(nameless.kinds(), ["shape", "clear"])

    async def test_off_the_air_nothing_of_the_phone_reaches_it(self) -> None:
        await self.tell(self.phone, OFF)
        await self.s.send({"type": "moment"})
        await self.s.send({"type": "cue", "stream": "q", "xml": '<cue id="a">one</cue>'})
        self.open(director.watch_link, self.big)
        await settled(0.02)
        await self.s.send({"type": "cue", "stream": "q", "xml": '<cue id="b">two</cue>'})
        await self.tell(self.phone, {"type": "show", "m": {"type": "voice", "state": "listening"}})
        before = len(self.phone.got)
        await self.tell(self.big, {"type": "say", "text": "오늘 내 일정 알려 줘"})  # nor does a touch there reach the phone
        self.assertEqual(self.big.kinds(), ["shape", "clear"])
        self.assertFalse(self.big.got[0]["here"])
        self.assertEqual(len(self.phone.got), before)

    async def test_his_switch_brings_the_screen_there_and_takes_it_away(self) -> None:
        await self.tell(self.phone, OFF)
        await self.s.send({"type": "moment"})
        await self.s.send({"type": "cue", "stream": "q", "xml": '<cue id="a">one</cue>'})
        self.open(director.watch_link, self.big)
        await settled(0.02)
        self.big.got.clear()
        await self.tell(self.phone, {"type": "onair", "on": True})
        self.assertEqual(self.big.kinds(), ["shape", "moment", "cue", "onair"])
        self.assertTrue(self.big.got[0]["here"])
        self.big.got.clear()
        await self.tell(self.phone, {"type": "onair", "on": True})  # said twice is one press
        await self.tell(self.phone, {"type": "onair", "on": False})
        await self.s.send({"type": "cue", "stream": "q", "xml": '<cue id="b">two</cue>'})
        await settled(0.02)
        self.assertEqual(self.big.kinds(), ["shape", "clear"])
        self.assertFalse(self.big.got[0]["here"])

    async def test_a_server_started_anew_learns_it_from_the_phone_without_turning_the_slides(self) -> None:
        director.SESSIONS.clear()
        self.open(director.watch_link, self.big)
        await settled(0.02)
        self.open(director.page_link, phone := Link())
        await self.tell(phone, HELLO)
        self.assertTrue([m for m in self.big.got if m["type"] == "shape"][-1]["here"])
        self.assertNotIn("onair", self.big.kinds())

    async def test_a_page_that_is_not_the_apps_does_not_touch_the_switch(self) -> None:
        self.open(director.page_link, browser := Link())
        await self.tell(browser, {**OFF, "app": False})
        self.assertTrue(self.s.on_air)

    async def test_a_browser_that_opens_the_same_screen_does_not_take_it_from_the_phone(self) -> None:
        async def app(ws, device):
            await director.page_link(ws, device, app=True)
        self.open(app, phone := Link())
        await self.tell(phone, HELLO)
        self.open(director.page_link, browser := Link())
        await self.tell(browser, {**OFF, "app": False, "w": 1446, "h": 1270})
        await self.s.send({"type": "moment"})
        self.assertEqual((phone.got[-1]["type"], self.s.hello["w"]), ("moment", 412))
        self.assertNotIn("moment", browser.kinds())
        await self.tell(phone, None)
        self.assertEqual((self.s.apps, self.s.pages[-1]), (0, browser))

    async def receive(self, link: Link, path: str = "/cast?watch=fold") -> None:
        link.request = SimpleNamespace(path=path)
        self.links.append(asyncio.create_task(director.ws_handler(link)))
        await asyncio.sleep(0.02)

    async def test_the_switch_reads_on_air_while_the_slides_receive(self) -> None:
        await self.receive(self.big)
        self.assertEqual(self.phone.got[-1], {"type": "watched", "on": True})
        self.assertEqual((self.s.cast.wanted, self.s.watchers, self.big.got), (True, set(), []))  # it is the cast that receives, no page that looks on
        await self.tell(self.big, None)
        self.assertEqual(self.phone.got[-1], {"type": "watched", "on": False})
        self.assertFalse(self.s.cast.wanted)

    async def test_the_three_addresses_of_a_cast_lead_to_the_app_the_tool_and_the_slides(self) -> None:
        app, tool, slides = CastLink(), CastLink(), CastLink()
        await self.receive(app, "/cast?device=fold")
        await self.receive(tool, "/cast?device=fold&tool=1")
        await self.receive(slides, "/cast?watch=fold")
        self.assertEqual([m["on"] for m in app.got if isinstance(m, dict) and m["type"] == "wanted"][-1], False)
        self.assertEqual([m["on"] for m in tool.got if isinstance(m, dict) and m["type"] == "wanted"][-1], True)
        await self.tell(app, b"\x02" + bytes(8) + b"app")
        await self.tell(tool, b"\x02" + bytes(8) + b"tool")
        self.assertEqual(slides.got, [b"\x02" + bytes(8) + b"tool"])
        self.assertEqual((self.s.cast.app is not None, self.s.cast.tool is not None), (True, True))

    async def test_a_page_that_comes_while_the_slides_receive_is_told_so(self) -> None:
        await self.receive(self.big)
        await self.tell(self.phone, None)
        again = Link()
        self.open(director.page_link, again)
        await self.tell(again, HELLO)
        self.assertIn({"type": "watched", "on": True}, again.got)
        await self.tell(self.big, None)
        self.assertEqual(again.got[-1], {"type": "watched", "on": False})

    async def test_slides_that_look_on_and_slides_that_receive_keep_the_switch_on_until_both_are_gone(self) -> None:
        await self.receive(self.big)
        self.open(director.watch_link, looking := Link())
        await settled(0.02)
        await self.tell(self.big, None)
        self.assertEqual(self.phone.got[-1], {"type": "watched", "on": True})
        await self.tell(looking, None)
        self.assertEqual(self.phone.got[-1], {"type": "watched", "on": False})

    async def test_a_cast_without_a_name_is_nobodys(self) -> None:
        for path in ("/cast", "/cast?device=", "/cast?watch="):
            nameless = Link()
            await self.receive(nameless, path)
            self.assertEqual(nameless.got, [], path)
        self.assertEqual(set(director.SESSIONS), {"fold"})

    async def test_a_big_screen_is_told_whether_he_looks_at_the_app(self) -> None:
        self.open(director.watch_link, self.big)
        await settled(0.02)
        self.assertTrue(self.big.got[0]["seen"])
        await self.tell(self.phone, {"type": "signal", "seen": False})
        self.assertEqual([self.big.got[-1][k] for k in ("type", "here", "seen")], ["shape", True, False])


if __name__ == "__main__":
    unittest.main()
