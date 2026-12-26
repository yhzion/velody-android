"""The relay that hands the phone's screen and sound on to the slides, without opening any of it."""
import asyncio
import json
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from websockets.asyncio.client import connect

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "stage"))
import cast  # noqa: E402


def packet(kind: int, at: int, body: bytes = b"x") -> bytes:
    return bytes([kind]) + at.to_bytes(8, "big") + body


class Link:
    """A socket: what is put into `says` comes from the other end, `got` is what it was sent: bytes as they are, text as what it says."""

    def __init__(self, stuck: bool = False, dead: bool = False):
        self.says, self.got, self.gate, self.closed_with, self.dead, self.aborted = asyncio.Queue(), [], asyncio.Event(), None, dead, False
        self.transport = SimpleNamespace(abort=self.abort)
        if not stuck:
            self.gate.set()

    def abort(self) -> None:
        self.aborted = True

    async def send(self, m) -> None:
        await self.gate.wait()  # a window that takes nothing holds its sender here
        self.got.append(m if isinstance(m, bytes) else json.loads(m))

    def free(self) -> None:
        self.gate.set()

    async def close(self, code: int = 1000, reason: str = "") -> None:
        self.closed_with = code
        if self.dead:  # a socket whose other end is gone: the closing handshake is never answered
            await asyncio.Event().wait()
        await self.says.put(None)

    def __aiter__(self):
        return self

    async def __anext__(self):
        m = await self.says.get()
        if m is None:
            raise StopAsyncIteration
        return m

    def pictures(self) -> list[bytes]:
        return [m for m in self.got if isinstance(m, bytes) and m[0] in (2, 3)]

    def news(self, kind: str) -> list[dict]:
        return [m for m in self.got if isinstance(m, dict) and m["type"] == kind]


class Casting(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        self.tasks, self.there = [], []
        self.relay = cast.Cast(self.changed)

    async def asyncTearDown(self) -> None:
        for t in self.tasks:
            t.cancel()

    async def changed(self, there: bool) -> None:
        self.there.append(there)

    async def sender(self, tool: bool = False, dead: bool = False) -> Link:
        link = Link(dead=dead)
        self.tasks.append(asyncio.create_task(self.relay.send_side(link, tool)))
        await asyncio.sleep(0.02)
        return link

    async def receiver(self, stuck: bool = False) -> Link:
        link = Link(stuck)
        self.tasks.append(asyncio.create_task(self.relay.watch_side(link)))
        await asyncio.sleep(0.02)
        return link

    async def say(self, link: Link, m) -> None:
        await link.says.put(m if isinstance(m, bytes) else json.dumps(m))
        await asyncio.sleep(0.02)

    async def close(self, link: Link) -> None:
        await link.says.put(None)
        await asyncio.sleep(0.02)

    async def test_a_late_receiver_begins_with_the_settings_and_the_last_whole_picture(self):
        app = await self.sender()
        for p in (packet(1, 0), packet(4, 0), packet(2, 1), packet(3, 2), packet(2, 3), packet(3, 4), packet(5, 4)):
            await self.say(app, p)
        late = await self.receiver()
        self.assertEqual([m for m in late.got if isinstance(m, bytes)], [packet(1, 0), packet(4, 0), packet(2, 3), packet(3, 4), packet(5, 4)])

    async def test_the_app_is_wanted_while_somebody_receives_and_no_tool_sends(self):
        app = await self.sender()
        big = await self.receiver()
        tool = await self.sender(tool=True)
        await self.close(tool)
        await self.close(big)
        self.assertEqual([m["on"] for m in app.got if m["type"] == "wanted"], [False, True, False, True, False])

    async def test_only_the_newest_receiver_says_who_hears(self):
        app, first, second = await self.sender(), await self.receiver(), await self.receiver()
        await self.say(first, {"type": "hears", "on": True, "delayMs": 400})
        await self.say(second, {"type": "hears", "on": False, "delayMs": 450})
        self.assertEqual([m for m in app.got if m["type"] == "hears"], [{"type": "hears", "on": False, "delayMs": 450}])

    async def test_a_receiver_that_goes_leaves_the_sound_with_the_phone(self):
        app, big = await self.sender(), await self.receiver()
        await self.say(big, {"type": "hears", "on": True, "delayMs": 400})
        await self.close(big)
        self.assertEqual([m["on"] for m in app.got if m["type"] == "hears"], [True, False])

    async def test_what_the_app_sends_beside_the_tool_goes_nowhere(self):
        app, tool, big = await self.sender(), await self.sender(tool=True), await self.receiver()
        await self.say(app, packet(2, 1))
        await self.say(app, {"type": "state", "on": True})
        await self.say(tool, packet(2, 9))
        self.assertEqual([m for m in big.got if isinstance(m, bytes)], [packet(2, 9)])
        self.assertEqual(big.news("state"), [])

    async def test_a_receiver_that_takes_nothing_begins_anew_with_a_whole_picture(self):
        app, slow, quick = await self.sender(), await self.receiver(stuck=True), await self.receiver()
        for i in range(5):
            await self.say(app, packet(3, i, bytes(1_000_000)))
        await self.say(app, packet(2, 9))
        slow.free()
        await asyncio.sleep(0.05)
        self.assertEqual(slow.pictures()[-1], packet(2, 9))
        self.assertLess(len(slow.pictures()), 6)
        self.assertEqual(len(quick.pictures()), 6)

    async def test_a_late_receiver_learns_where_the_sound_is(self):
        app = await self.sender()
        await self.say(app, {"type": "state", "on": True})
        await self.say(app, {"type": "quiet", "on": True, "at": 7})
        self.assertEqual((await self.receiver()).got[:2], [{"type": "state", "on": True}, {"type": "quiet", "on": True, "at": 7}])

    async def test_a_sender_that_goes_is_off_and_forgotten(self):
        app, big = await self.sender(), await self.receiver()
        await self.say(app, {"type": "state", "on": True})
        await self.say(app, packet(2, 1))
        await self.close(app)
        self.assertEqual([m["on"] for m in big.got if isinstance(m, dict) and m["type"] == "state"][-1], False)
        self.assertEqual([m for m in (await self.receiver()).got if isinstance(m, bytes)], [])

    async def test_the_picture_that_a_slow_receiver_begins_with_is_preceded_by_the_settings(self):
        app, slow = await self.sender(), await self.receiver(stuck=True)
        await self.say(app, packet(1, 0))
        await self.say(app, packet(4, 0))
        for i in range(5):
            await self.say(app, packet(3, i, bytes(1_000_000)))
        await self.say(app, packet(2, 9))
        slow.free()
        await asyncio.sleep(0.05)
        kinds = [m[0] for m in slow.got if isinstance(m, bytes)]
        self.assertEqual(kinds[-3:], [1, 4, 2])

    async def test_the_picture_of_the_settings_reaches_a_receiver_that_has_missed_none(self):
        app, big = await self.sender(), await self.receiver()
        for p in (packet(1, 0), packet(4, 0), packet(2, 1), packet(3, 2), packet(5, 2)):
            await self.say(app, p)
        self.assertEqual([m for m in big.got if isinstance(m, bytes)], [packet(1, 0), packet(4, 0), packet(2, 1), packet(3, 2), packet(5, 2)])

    async def test_a_new_size_ends_the_pictures_of_the_old_one(self):
        app = await self.sender()
        for p in (packet(1, 0), packet(2, 1), packet(3, 2), packet(1, 3, b"y")):
            await self.say(app, p)
        self.assertEqual([m for m in (await self.receiver()).got if isinstance(m, bytes)], [packet(1, 3, b"y")])

    async def test_the_slides_are_there_as_long_as_one_receives(self):
        first, second = await self.receiver(), await self.receiver()
        await self.close(first)
        self.assertEqual((self.there, self.relay.wanted), ([True], True))
        await self.close(second)
        self.assertEqual((self.there, self.relay.wanted), ([True, False], False))

    async def test_what_the_slides_ask_reaches_the_phone_and_what_it_answers_reaches_them(self):
        app, big = await self.sender(), await self.receiver()
        for m in ({"type": "key"}, {"type": "clock", "id": 7}):
            await self.say(big, m)
        self.assertEqual([m for m in app.got if m["type"] in ("key", "clock")], [{"type": "key"}, {"type": "key"}, {"type": "clock", "id": 7}])  # the first is its own
        await self.say(app, {"type": "clock", "id": 7, "at": 123})
        self.assertEqual(big.news("clock"), [{"type": "clock", "id": 7, "at": 123}])

    async def test_nothing_else_is_handed_on(self):
        app, big = await self.sender(), await self.receiver()
        before = len(app.got)
        for m in ({"type": "count", "on": True}, {"type": "wanted", "on": False}, [1], "text", None):
            await self.say(big, m if m != "text" else "not json")
        await self.say(big, packet(2, 1))  # a receiver has no pictures to give
        await self.say(app, {"type": "count", "on": True})
        await self.say(app, "not json")
        await self.say(app, b"\x09short")
        await self.say(app, b"\x07" + bytes(12))
        self.assertEqual(len(app.got), before)
        self.assertEqual(big.got, [])
        await self.say(app, packet(2, 2))
        self.assertEqual(big.got, [packet(2, 2)])

    async def test_a_newer_app_takes_the_place_of_an_older_one(self):
        old, big = await self.sender(), await self.receiver()
        new = await self.sender()
        self.assertEqual(old.closed_with, 1000)
        await self.say(new, packet(2, 1))
        self.assertEqual([m for m in big.got if isinstance(m, bytes)], [packet(2, 1)])
        self.assertEqual([m["on"] for m in new.news("wanted")], [True])

    async def test_the_app_takes_over_when_the_tool_goes(self):
        app, tool, big = await self.sender(), await self.sender(tool=True), await self.receiver()
        await self.say(tool, {"type": "state", "on": True})
        await self.close(tool)
        self.assertEqual(big.news("state")[-1], {"type": "state", "on": False})
        await self.say(app, packet(2, 5))
        self.assertEqual([m for m in big.got if isinstance(m, bytes)], [packet(2, 5)])
        self.assertEqual([m["on"] for m in app.news("wanted")], [False, True])


    async def test_a_sender_that_returns_does_not_wait_for_the_dead_one_to_close(self):
        with mock.patch.object(cast, "CLOSE_S", 0.05):
            for tool in (False, True):
                relay = self.relay = cast.Cast(self.changed)
                old, big = await self.sender(tool, dead=True), await self.receiver()
                new = await self.sender(tool)
                self.assertEqual([m["on"] for m in new.news("wanted")], [True])  # at once, not when the old one has answered
                await self.say(new, packet(2, 1))
                self.assertEqual([m for m in big.got if isinstance(m, bytes)], [packet(2, 1)])
                self.assertEqual(old.closed_with, 1000)
                await asyncio.sleep(0.1)
                self.assertTrue(old.aborted)
                self.assertIs(relay.tool if tool else relay.app, relay.active)

    async def test_a_tool_that_comes_while_the_old_one_is_closing_keeps_what_it_sent(self):
        with mock.patch.object(cast, "CLOSE_S", 0.05):
            app, big = await self.sender(dead=True), await self.receiver()
            await self.sender()
            tool = await self.sender(tool=True)
            await self.say(tool, packet(1, 0))
            await asyncio.sleep(0.1)
            self.assertEqual([m for m in (await self.receiver()).got if isinstance(m, bytes)], [packet(1, 0)])

    async def test_receivers_that_stay_are_told_that_the_quiet_of_a_sender_that_goes_is_over(self):
        app, big = await self.sender(), await self.receiver()
        await self.say(app, {"type": "quiet", "on": True, "at": 7})
        tool = await self.sender(tool=True)
        self.assertEqual(big.news("quiet"), [{"type": "quiet", "on": True, "at": 7}, {"type": "quiet", "on": False, "at": 7}])
        self.assertEqual((await self.receiver()).news("quiet"), [])
        await self.say(tool, {"type": "quiet", "on": True, "at": 9})
        await self.close(tool)
        self.assertEqual(big.news("quiet")[-1], {"type": "quiet", "on": False, "at": 9})
        await self.say(app, {"type": "quiet", "on": False, "at": 11})
        await self.close(app)
        self.assertEqual(big.news("quiet")[-1], {"type": "quiet", "on": False, "at": 11})
        self.assertEqual(len(big.news("quiet")), 5)  # a quiet that was already over is not ended again

    async def test_a_receiver_that_returns_after_the_last_one_left_begins_with_what_is_live(self):
        app, big = await self.sender(), await self.receiver()
        for p in (packet(1, 0), packet(4, 0), packet(2, 1), packet(3, 2), packet(5, 2), {"type": "state", "on": True}, {"type": "quiet", "on": True, "at": 3}):
            await self.say(app, p)
        await self.close(big)
        await self.say(app, packet(2, 3))  # still on its way when the phone is told to hold
        await self.say(app, packet(5, 3))
        back = await self.receiver()
        self.assertEqual(back.got, [{"type": "state", "on": True}, {"type": "quiet", "on": True, "at": 3}, packet(1, 0), packet(4, 0)])
        await self.say(app, packet(2, 20))
        await self.say(app, packet(3, 21))
        self.assertEqual([m for m in back.got if isinstance(m, bytes)][2:], [packet(2, 20), packet(3, 21)])
        self.assertEqual([m for m in (await self.receiver()).got if isinstance(m, bytes)], [packet(1, 0), packet(4, 0), packet(2, 20), packet(3, 21)])

    async def test_a_whole_picture_that_would_overfill_the_line_is_where_the_receiver_begins_again(self):
        app, slow = await self.sender(), await self.receiver(stuck=True)
        await self.say(app, packet(1, 0))
        await self.say(app, packet(4, 0))
        for i in range(2):
            await self.say(app, packet(3, i, bytes(1_000_000)))
        await self.say(app, packet(2, 9, bytes(1_100_000)))
        await self.say(app, packet(3, 10))
        slow.free()
        await asyncio.sleep(0.05)
        kinds = [m[0] for m in slow.got if isinstance(m, bytes)]
        self.assertEqual(kinds[-4:], [1, 4, 2, 3])
        self.assertEqual(slow.pictures()[-2], packet(2, 9, bytes(1_100_000)))

    async def test_long_texts_are_not_handed_on_and_a_waiting_receiver_keeps_only_the_newest_state_and_quiet(self):
        app, slow = await self.sender(), await self.receiver(stuck=True)
        await self.say(app, packet(3, 0))  # on its way, so that every text below is waiting
        await self.say(app, {"type": "state", "on": True})
        await self.say(app, {"type": "quiet", "on": True, "at": 1})
        await self.say(app, {"type": "state", "on": False, "pad": "x" * 5000})
        await self.say(app, {"type": "state", "on": False})
        await self.say(app, {"type": "quiet", "on": False, "at": 2})
        await self.say(slow, {"type": "hears", "on": True, "pad": "x" * 5000})
        slow.free()
        await asyncio.sleep(0.05)
        self.assertEqual([m for m in slow.got if isinstance(m, dict)], [{"type": "state", "on": False}, {"type": "quiet", "on": False, "at": 2}])
        self.assertEqual([m for m in app.got if m["type"] == "hears"], [])

    async def test_a_waiting_receiver_keeps_few_answers_of_the_clock(self):
        app, slow = await self.sender(), await self.receiver(stuck=True)
        await self.say(app, packet(3, 0))
        for i in range(100):
            await app.says.put(json.dumps({"type": "clock", "id": i, "at": i}))
        slow.free()
        await asyncio.sleep(0.05)
        self.assertEqual([m["id"] for m in slow.news("clock")], list(range(100 - cast.CLOCKS, 100)))


    async def test_a_receiver_that_comes_while_the_phone_is_not_taking_texts_is_given_no_old_pictures(self):
        app, big = await self.sender(), await self.receiver()
        for p in (packet(1, 0), packet(2, 1), packet(5, 1)):
            await self.say(app, p)
        app.gate.clear()  # its write buffer is full: what is told it waits
        await self.close(big)
        back = await self.receiver()
        self.assertEqual([m for m in back.got if isinstance(m, bytes) and m[0] != 1], [])

    async def test_the_phone_is_asked_for_a_whole_picture_when_a_first_receiver_has_none(self):
        app = await self.sender()
        big = await self.receiver()
        self.assertEqual([m["type"] for m in app.got], ["wanted", "wanted", "key"])
        await self.say(app, packet(2, 1))
        await self.close(big)
        again = await self.receiver()
        self.assertEqual([m["type"] for m in app.got][-3:], ["wanted", "wanted", "key"])  # after a pause nothing is kept
        before = len(app.got)
        await self.receiver()
        await self.say(app, packet(2, 2))
        await self.receiver()
        self.assertEqual(len(app.got), before)  # not for a second one, nor for one that is given a picture
        self.assertTrue(again.got)

    async def test_a_receiver_that_begins_after_a_pause_gets_no_part_before_a_whole_picture(self):
        app, big = await self.sender(), await self.receiver()
        await self.say(app, packet(2, 1))
        await self.close(big)
        back = await self.receiver()
        await self.say(app, packet(3, 2))
        await self.say(app, packet(5, 2))
        await self.say(app, packet(2, 3))
        await self.say(app, packet(3, 4))
        self.assertEqual([m for m in back.got if isinstance(m, bytes)], [packet(5, 2), packet(2, 3), packet(3, 4)])

    async def test_a_sender_that_takes_over_while_somebody_receives_is_asked_for_a_whole_picture_first(self):
        old, big = await self.sender(), await self.receiver()
        await self.say(old, packet(2, 1))
        tool = await self.sender(tool=True)
        self.assertEqual([m["type"] for m in tool.got], ["wanted", "key"])
        await self.say(tool, packet(3, 5))
        await self.say(tool, packet(2, 6))
        await self.say(tool, packet(3, 7))
        self.assertEqual([m for m in big.got if isinstance(m, bytes)], [packet(2, 1), packet(2, 6), packet(3, 7)])

    async def test_a_slow_receiver_learns_that_the_sender_changed(self):
        app, slow = await self.sender(), await self.receiver(stuck=True)
        await self.say(app, packet(3, 0))
        await self.say(app, {"type": "state", "on": True})
        await self.close(app)
        new = await self.sender()
        await self.say(new, {"type": "state", "on": True})
        slow.free()
        await asyncio.sleep(0.05)
        self.assertEqual([m["on"] for m in slow.news("state")], [False, True])


class Compression(unittest.IsolatedAsyncioTestCase):
    async def test_the_relay_alone_does_not_deflate_what_a_client_offers_it(self):
        async with cast.server(0) as server:
            async with connect(f"ws://127.0.0.1:{server.sockets[0].getsockname()[1]}/cast?watch=fold") as ws:  # offers permessage-deflate by itself
                self.assertEqual(ws.protocol.extensions, [])


class Standalone(unittest.IsolatedAsyncioTestCase):
    async def test_one_relay_belongs_to_one_device(self):
        self.assertIs(cast.cast("fold"), cast.cast("fold"))
        self.assertIsNot(cast.cast("fold"), cast.cast("other"))


if __name__ == "__main__":
    unittest.main()
