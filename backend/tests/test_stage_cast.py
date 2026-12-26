"""The relay that hands the phone's screen and sound on to the slides, without opening any of it."""
import asyncio
import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "stage"))
import cast  # noqa: E402


def packet(kind: int, at: int, body: bytes = b"x") -> bytes:
    return bytes([kind]) + at.to_bytes(8, "big") + body


class Link:
    """A socket: what is put into `says` comes from the other end, `got` is what it was sent: bytes as they are, text as what it says."""

    def __init__(self, stuck: bool = False):
        self.says, self.got, self.gate, self.closed_with = asyncio.Queue(), [], asyncio.Event(), None
        if not stuck:
            self.gate.set()

    async def send(self, m) -> None:
        await self.gate.wait()  # a window that takes nothing holds its sender here
        self.got.append(m if isinstance(m, bytes) else json.loads(m))

    def free(self) -> None:
        self.gate.set()

    async def close(self, code: int = 1000, reason: str = "") -> None:
        self.closed_with = code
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

    async def sender(self, tool: bool = False) -> Link:
        link = Link()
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
        self.assertEqual([m for m in app.got if m["type"] in ("key", "clock")], [{"type": "key"}, {"type": "clock", "id": 7}])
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


class Standalone(unittest.IsolatedAsyncioTestCase):
    async def test_one_relay_belongs_to_one_device(self):
        self.assertIs(cast.cast("fold"), cast.cast("fold"))
        self.assertIsNot(cast.cast("fold"), cast.cast("other"))


if __name__ == "__main__":
    unittest.main()
