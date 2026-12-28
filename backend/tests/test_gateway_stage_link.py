import asyncio
import json
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import websockets

import stage_link
from stage_link import StageLink
from waits import settled


class Stage:
    """A stage server that writes down what it is told and says what the test wants."""

    def __init__(self):
        self.heard = []
        self.lines = []
        self.server = None
        self.port = 0

    async def up(self):
        self.server = await websockets.serve(self.line, "127.0.0.1", self.port)
        self.port = self.server.sockets[0].getsockname()[1]

    async def down(self):
        self.server.close()
        await self.server.wait_closed()

    async def line(self, ws):
        self.lines.append(ws)
        async for raw in ws:
            self.heard.append(json.loads(raw))

    async def say(self, **message):
        await self.lines[-1].send(json.dumps(message))


async def until(condition):
    async with asyncio.timeout(3):
        while not condition():
            await asyncio.sleep(0.005)


class StageLinkTest(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        retry = mock.patch.object(stage_link, "RETRY_S", 0.02)
        retry.start()
        self.addCleanup(retry.stop)
        self.stage = Stage()
        await self.stage.up()
        self.songs, self.asks = [], []

        async def on_song(device, track):
            self.songs.append((device, track))

        self.link = StageLink(f"ws://127.0.0.1:{self.stage.port}/control", on_song=on_song,
                              on_next=lambda device, asks: self.asks.append((device, asks)))
        self.link.start()
        await until(lambda: self.link.connected)

    async def asyncTearDown(self):
        await self.link.close()
        await self.stage.down()

    async def test_disconnected_stage_drops_old_playback_and_settles_evicted_lookups(self):
        link = StageLink("")
        with mock.patch.object(stage_link, "MAX_OUTBOX", 2):
            first = link.show("fold", "old", look_up=True)
            link.perform("fold", {"id": "old", "artist": "가", "title": "나", "duration_ms": 1000, "lyrics": [], "path": "p", "url": "u"})
            link.queue("fold", [])
            self.assertIsNone(await asyncio.wait_for(link.looked_up(first, 2), 0.5))
            link.clear("fold")
            sent = []
            async def send(raw):
                sent.append(json.loads(raw)["type"])
            writer = asyncio.create_task(link._write(mock.Mock(send=send)))
            try:
                await until(lambda: "clear" in sent)
                self.assertEqual(sent, ["queue", "clear"])
            finally:
                writer.cancel()
                await asyncio.gather(writer, return_exceptions=True)

    async def test_messages_have_the_shape_of_the_contract(self):
        moment = self.link.show("fold", "날씨 어때?", data={"temp": 3}, choices=[{"label": "가", "say": "나"}],
                                location={"lat": 1.0, "lon": 2.0, "accuracy": 30})
        self.link.facts(moment, {"more": 1})
        self.link.perform("fold", {"id": "a", "artist": "가", "title": "나", "duration_ms": 1000, "lyrics": [], "path": "p", "url": "u"})
        self.link.prepare("fold", {"id": "b", "artist": "가", "title": "다", "duration_ms": 1000, "lyrics": [], "path": "p", "url": "u"})
        self.link.clear("fold")
        await until(lambda: len(self.stage.heard) == 5)
        self.assertEqual(self.stage.heard, [
            {"type": "show", "id": moment, "device": "fold", "ask": "날씨 어때?", "data": {"temp": 3}, "look_up": False,
             "choices": [{"label": "가", "say": "나"}], "optional": False, "location": {"lat": 1.0, "lon": 2.0}, "private": False, "guests": False},
            {"type": "facts", "id": moment, "data": {"more": 1}, "private": False},
            {"type": "perform", "device": "fold", "track": {"id": "a", "artist": "가", "title": "나", "duration_ms": 1000, "lyrics": [], "path": "p", "url": "u"}},
            {"type": "prepare", "device": "fold", "track": {"id": "b", "artist": "가", "title": "다", "duration_ms": 1000, "lyrics": [], "path": "p", "url": "u"}},
            {"type": "clear", "device": "fold", "anew": False, "song": False}])

    async def test_outside_uses_a_neighbourhood_or_forgets_it(self):
        self.link.outside("fold", {"lat": 37.23451, "lon": 127.01239, "accuracy": 8})
        self.link.outside("fold", None)
        await until(lambda: len(self.stage.heard) == 2)
        self.assertEqual([m["location"] for m in self.stage.heard], [{"lat": 37.23, "lon": 127.01}, None])

    async def test_the_queue_is_the_whole_list_each_time(self):
        pill = {"id": "a", "t": "새 메일", "s": "wait", "p": True}
        self.link.queue("fold", [pill])
        self.link.queue("fold", [])
        await until(lambda: len(self.stage.heard) == 2)
        self.assertEqual(self.stage.heard, [{"type": "queue", "device": "fold", "jobs": [pill]}, {"type": "queue", "device": "fold", "jobs": []}])

    async def test_the_first_line_is_told_like_one_that_comes_back(self):
        """What was asked for before the line opened may have grown stale (``FRESH_S``). On 2026-12-25 a job that ran while the gateway began showed no pill: the stale list never arrived, and nobody asked again."""
        await self.stage.down()
        await until(lambda: not self.link.connected)
        back = mock.Mock()
        link = StageLink(f"ws://127.0.0.1:{self.stage.port}/control", on_back=back)
        link.start()
        link.queue("fold", [{"id": "a", "t": "새 메일", "s": "run", "p": True}])
        try:
            with mock.patch.object(stage_link, "FRESH_S", 0.05):
                await settled(0.2)  # the list grew stale while there was no line
                await self.stage.up()
                await until(lambda: back.called)
            back.assert_called_once_with()  # so what still stands is asked for again
            self.assertEqual([m["type"] for m in self.stage.heard], [], "the stale list itself is not shown")
        finally:
            await link.close()

    async def test_a_wish_comes_back_with_what_cannot_be_done(self):
        asked = asyncio.create_task(self.link.wish("fold", {"letters": "larger"}, 2.0))
        await until(lambda: self.stage.heard)
        sent = self.stage.heard[-1]
        self.assertEqual(sent, {"type": "wish", "id": sent["id"], "device": "fold", "wish": {"letters": "larger"}})
        await self.stage.say(type="facts", id=sent["id"], data={"cannot": ["더 키울 수 없다"]})
        self.assertEqual(await asked, ["더 키울 수 없다"])
        self.assertIsNone(await self.link.wish("fold", {"letters": "larger"}, 0.05), "nobody has answered")

    async def test_facts_come_back_to_whoever_asked_even_after_the_first_limit(self):
        moment = self.link.show("fold", "에펠탑 높이", look_up=True)
        self.assertIsNone(await self.link.looked_up(moment, 0.05))
        await self.stage.say(type="facts", id=moment, data={"height": 330}, empty=False)
        self.assertEqual(await self.link.looked_up(moment, 1.0), {"height": 330})
        nothing = self.link.show("fold", "없는 것", look_up=True)
        await self.stage.say(type="facts", id=nothing, data={}, empty=True)
        self.assertEqual(await self.link.looked_up(nothing, 1.0), {}, "found nothing is not the same as no answer")

    async def test_the_stage_tells_what_it_knows_of_a_dance_and_nobody_waits_for_a_silent_one(self):
        track = {"id": "a", "title": "연애의 조건", "artist": "베스티", "duration_ms": 197000, "url": "http://x"}
        asked = asyncio.create_task(self.link.dance(track, 1.0))
        await until(lambda: self.stage.heard)
        wanted = self.stage.heard[0]
        self.assertEqual((wanted["type"], wanted["track"]), ("dance", {k: track[k] for k in ("id", "title", "artist", "duration_ms")}))
        await self.stage.say(type="facts", id=wanted["id"], data={"dance": "new"})
        self.assertEqual(await asked, "new")
        self.assertEqual(await self.link.dance(track, 0.05), "")
        self.assertEqual(self.link._lookups, {})
        await self.stage.down()
        await until(lambda: not self.link.connected)
        self.assertEqual(await asyncio.wait_for(self.link.dance(track, 30), 1), "")

    async def test_songs_and_prepared_questions_are_passed_on(self):
        await self.stage.say(type="song", device="fold", track={"id": "s"})
        await self.stage.say(type="next", device="fold", asks=["내일은?"])
        await until(lambda: self.asks and self.songs)
        self.assertEqual((self.songs, self.asks), ([("fold", {"id": "s"})], [("fold", ["내일은?"])]))

    async def test_a_lost_line_frees_the_waiting_and_comes_back_by_itself(self):
        moment = self.link.show("fold", "환율", look_up=True)
        await until(lambda: self.stage.heard)
        waiting = asyncio.create_task(self.link.looked_up(moment, 30))
        back = self.link.on_back = mock.Mock()
        await self.stage.down()
        self.assertIsNone(await asyncio.wait_for(waiting, 2), "the stage forgot its work: look elsewhere at once")
        back.assert_not_called()
        self.assertIsNone(await asyncio.wait_for(self.link.looked_up(moment, 30), 1), "nothing can arrive any more")
        fresh = self.link.show("fold", "다시", look_up=True)
        await self.stage.up()
        await until(lambda: any(message.get("id") == fresh for message in self.stage.heard))
        back.assert_called_once_with()  # what still plays has to be staged again
        await self.stage.say(type="facts", id=fresh, data={"ok": 1})
        self.assertEqual(await self.link.looked_up(fresh, 1.0), {"ok": 1}, "asked while the stage was away, answered after")

    async def test_what_went_stale_while_the_stage_was_away_is_not_shown(self):
        await self.stage.down()
        await until(lambda: not self.link.connected)
        now = [1000.0]  # its own clock: how long the line takes to come back does not age what is asked meanwhile
        with mock.patch.object(stage_link, "time", SimpleNamespace(monotonic=lambda: now[0])):
            stale = self.link.show("fold", "옛 물음", look_up=True)
            now[0] += stage_link.FRESH_S + 1
            self.assertIsNone(await self.link.looked_up(stale, 2.0))
            await self.stage.up()
            self.link.show("fold", "새 물음")
            await until(lambda: self.stage.heard)
        self.assertEqual([message["ask"] for message in self.stage.heard], ["새 물음"])

    async def test_a_question_too_old_when_the_line_opens_does_not_keep_the_voice_waiting(self):
        """A stage that takes seconds to accept the line: the show is dropped, so its facts will never come."""
        opened = asyncio.Event()
        url = f"ws://127.0.0.1:{self.stage.port}/control"

        class Slow:
            def __init__(self, *a, **k):
                pass

            async def __aenter__(self):
                await opened.wait()
                self.ws = await websockets.connect(url)
                return self.ws

            async def __aexit__(self, *exc):
                await self.ws.close()

        link = StageLink("", connect=Slow)
        link.start()
        with mock.patch.object(stage_link, "FRESH_S", 0.05):
            stale = link.show("fold", "옛 물음", look_up=True)
            await settled(0.1)
            opened.set()
            await until(lambda: link.connected)
            await settled(0.05)
            self.assertIsNone(await asyncio.wait_for(link.looked_up(stale, 30), 1), "it was never asked")
        await link.close()


if __name__ == "__main__":
    unittest.main()
