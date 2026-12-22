"""A busy day: questions that come together, songs in between, lines that break, and a phone that lies in a pocket all night."""
import asyncio
import json
import tempfile
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest import mock

from test_stage_sandbox import StageTest, cues, director
from test_stage_walls import DRAWN, HELLO, Page, SessionCase

import foresight
import models
import performance
import songs
import streams


class Slow(Page):
    async def send(self, text: str) -> None:
        await asyncio.sleep(0.01)
        await super().send(text)


class ReturnTest(StageTest):
    """The line of a page breaks and comes back."""

    def setUp(self) -> None:
        super().setUp()
        self.s = director.Session("fold")

    async def shows(self, stream: str, *ids: str) -> None:
        await self.s.send({"type": "moment"})
        for i in ids:
            await self.s.send({"type": "cue", "stream": stream, "xml": f'<cue id="{i}">x</cue>'})

    def told(self, page: Page) -> list[str]:
        return [cues.attr(m["xml"], "id") if m["type"] == "cue" else m["type"] for m in page.got]

    def test_a_screen_that_changed_meanwhile_takes_the_place_of_the_old_one(self) -> None:
        async def day() -> tuple[list, list]:
            await self.shows("q1", "lead")
            had = {**HELLO, "have": {"q1": self.s.seqs["q1"]}, "moment": self.s.moment}
            same, other = Page(), Page()
            self.s.pages.append(same)
            await self.s.arrive(same, had)
            self.s.pages.clear()
            await self.shows("q2", "lead")
            self.s.pages.append(other)
            await self.s.arrive(other, had)
            return self.told(same), self.told(other)
        self.assertEqual(asyncio.run(day()), ([], ["moment", "lead"]))

    def test_an_answer_of_last_night_does_not_greet_him_in_the_morning(self) -> None:
        async def morning(slept: float, line_kept: bool) -> list[str]:
            page = Page()
            self.s = director.session("fold")
            self.s.pages.append(page)
            await self.s.arrive(page, {**HELLO, "seen": True})
            self.s.resting = False
            await self.shows("q1", "lead")
            had = {**HELLO, "have": {"q1": self.s.seqs["q1"]}, "moment": self.s.moment}

            async def says(*messages):
                for m in messages:
                    yield director.json.dumps(m)
            self.s.pages.clear()
            await director.page_link(says({"type": "hello", **had}, {"type": "signal", "seen": False}), "fold")
            self.s.at -= slept
            page.got.clear()
            with mock.patch.object(Page, "__aiter__", lambda _: says({"type": "signal", "seen": True} if line_kept else {"type": "hello", **had, "seen": True}), create=True):
                await director.page_link(page, "fold")
            return self.told(page)
        with mock.patch.dict(director.SESSIONS, clear=True), mock.patch.object(director, "store", lambda: foresight.Store(director.DATA / "none.json")):
            for line_kept in (True, False):
                director.SESSIONS.clear()
                self.assertEqual(asyncio.run(morning(9 * 3600, line_kept)), ["clear"])
                director.SESSIONS.clear()
                self.assertEqual(asyncio.run(morning(60, line_kept)), [])

    def test_what_was_missed_never_comes_after_what_is_new(self) -> None:
        async def day() -> list[str]:
            await self.shows("q1", *"abcde")
            page = Slow()
            self.s.pages.append(page)
            back = asyncio.create_task(self.s.arrive(page, HELLO))
            await asyncio.sleep(0.025)
            await self.shows("q2", "lead")
            await back
            return self.told(page)
        self.assertEqual(asyncio.run(day()), [*"abcde", "moment", "lead"])

    def test_what_left_meanwhile_leaves_the_page_as_well(self) -> None:
        async def day() -> list[str]:
            await self.shows("q1", "lead", "kid")
            had = {**HELLO, "have": {"q1": self.s.seqs["q1"]}, "moment": self.s.moment}
            await self.s.send({"type": "cue", "stream": "q1", "xml": '<cue op="remove" id="kid"></cue>'})
            page = Page()
            self.s.pages.append(page)
            await self.s.arrive(page, had)
            return [cues.attr(m["xml"], "op") for m in page.got]
        self.assertEqual(asyncio.run(day()), ["remove"])


class TogetherTest(SessionCase):
    """What he asks while something else is still coming."""

    def test_a_prepared_answer_shares_the_screen_with_a_question_that_came_right_after(self) -> None:
        async def looked_up(ask, *_):
            await asyncio.sleep(0.05)
            yield {"asked": ask, "fact": 1}

        async def day() -> list[str]:
            page = Page()
            s = self.session(page)
            prepared = streams.Answer("p1", "fake/one", "하나", {"fact": 1}, HELLO, rank=models.AHEAD)
            await prepared.run()
            p = foresight.Prepared("w", "하나", 0.5, time.time() + 99, foresight.shape(HELLO), foresight.SEOUL, prepared)
            self.store.ready.append(p)

            async def judge(ask, *_):  # takes its second
                await asyncio.sleep(0.2)
                return p if ask == "하나" else None
            with mock.patch.object(foresight, "match", judge), mock.patch("lookup.look_up_stream", looked_up):
                one = s.spawn(s.ask({"id": "m1", "ask": "하나", "look_up": True}))
                await asyncio.sleep(0.05)
                await asyncio.gather(one, s.spawn(s.ask({"id": "m2", "ask": "둘", "look_up": True})))
            return [cues.attr(m["xml"], "place") for m in page.got if m["type"] == "cue" and cues.attr(m["xml"], "id") == "lead"]
        one, two = asyncio.run(day())
        self.assertFalse(cues.touch(cues.box(one), cues.box(two)), (one, two))

    def test_the_same_question_twice_takes_a_prepared_answer_once(self) -> None:
        async def day() -> list:
            p = foresight.Prepared("w", "하나", 0.5, time.time() + 99, foresight.shape(HELLO), foresight.SEOUL, streams.Answer("p1", "m", "하나", {}, HELLO))
            self.store.ready.append(p)

            async def judge(*_):
                await asyncio.sleep(0.05)
                return p

            async def take():
                async with self.store.answering("한 가지", HELLO) as found:
                    return found
            with mock.patch.object(foresight, "match", judge):
                return [found is p for found in await asyncio.gather(take(), take())]
        self.assertEqual(asyncio.run(day()), [True, False])

    def test_what_was_prepared_at_another_place_is_no_answer_here(self) -> None:
        async def day() -> list[dict]:
            s, gateway = self.session(Page()), Page()
            director.CONTROLS.add(gateway)
            for there, ask in ((37.5, "여기 날씨"), (36.3, "여기 온도")):
                old = streams.Answer("p1", "fake/one", ask, {"fact": "prepared"}, HELLO, rank=models.AHEAD)
                await old.run()
                self.store.ready.append(foresight.Prepared(ask, ask, 0.5, time.time() + 99, foresight.shape(HELLO), (there, 127.4), old))
                await s.spawn(s.ask({"id": ask, "ask": ask, "look_up": True, "location": {"lat": 36.3, "lon": 127.4}}))
            return [m["data"]["fact"] for m in gateway.got if m["type"] == "facts"]

        async def looked_up(*_):
            yield {"fact": "new"}
        with mock.patch("lookup.look_up_stream", looked_up):
            self.assertEqual(asyncio.run(day()), ["new", "prepared"])

    def test_a_word_in_passing_does_not_take_the_answer_away(self) -> None:
        async def slow(who):
            await asyncio.sleep(0.05 if who.id.endswith(("-light", "-open")) else 0.4)
            yield "".join(DRAWN)

        async def day() -> list[dict]:
            page = Page()
            s = self.session(page)
            asked = s.spawn(s.ask({"ask": "내일 날씨", "data": {"t": 1}}))
            await asyncio.sleep(0.4)
            await s.spawn(s.ask({"ask": "고마워", "optional": True}))
            await asked
            return page.got
        with mock.patch.object(streams.models, "speak", slow):
            got = asyncio.run(day())
        self.assertEqual([m["type"] for m in got].count("moment"), 1)
        self.assertEqual(got[-1]["state"], "end")

    def test_an_answer_that_nobody_could_draw_leaves_the_screen_as_it_is(self) -> None:
        async def refused(who):
            raise models.Refused(529, "overloaded")
            yield

        async def day() -> list[dict]:
            page = Page()
            s = self.session(page)
            with mock.patch.object(streams.models, "speak", refused), mock.patch.object(streams, "LIGHT_S", 0.05):
                await s.spawn(s.ask({"ask": "내일 날씨", "data": {"t": 1}}))
            return page.got
        self.assertEqual(asyncio.run(day()), [])


SONG = {"title": "비", "style": "ballad", "lyrics": "[Verse]\n비가 온다"}
BEATS = {"tempo": 60, "beats": [0, 1], "downbeats": [0], "sections": [0.0], "duration": 30.0, "fps": 1,
         **{k: [0.5] * 30 for k in ("rms", "energy", "bass", "mid", "high", "onset", "vocal")}}


class SongTest(SessionCase):
    """A new song takes a minute, and he goes on living meanwhile."""

    def setUp(self) -> None:
        super().setUp()

        async def hear(track):
            yield {"beats": BEATS, "lines": [{"n": 0, "t": 1.0, "end": 3.0, "text": "비가 온다", "chars": [1, 1.5, 2, 2.5]}]}
        for patch in (mock.patch.object(performance, "system_text", lambda: ""), mock.patch.object(songs, "write_song", lambda *_: SONG),
                      mock.patch.object(songs.ear, "wake", mock.AsyncMock()), mock.patch.object(songs, "hear", hear),
                      mock.patch.object(performance, "CURTAIN_S", 0.1)):
            patch.start()
            self.addCleanup(patch.stop)

    def sung(self, record, meanwhile=None) -> tuple[list, director.Session]:
        async def day():
            s, gateway = self.session(Page()), Page()
            director.CONTROLS.add(gateway)
            with mock.patch.object(songs, "record", record):
                s._sing("비 노래", "fake/one")
                await asyncio.sleep(0.2)
                if meanwhile:
                    await s.spawn(s.ask(meanwhile))
                await asyncio.sleep(0.8)
            return [m["track"] and m["track"]["title"] for m in gateway.got if m["type"] == "song"], [m["type"] for m in s.pages[0].got]
        return asyncio.run(day())

    async def record(self, song, track):
        await asyncio.sleep(0.4)
        yield 3.0

    def test_a_question_meanwhile_is_answered_and_the_song_still_comes(self) -> None:
        told, page = self.sung(self.record, {"ask": "내일 날씨", "data": {"t": 1}})
        self.assertEqual(told, ["비"])
        self.assertIn("play", page)

    def test_a_song_that_nobody_could_sing_is_not_announced_as_ready(self) -> None:
        async def refused(song, track):
            raise OSError("the singer is away")
            yield
        told, page = self.sung(refused)
        self.assertEqual(told, [None])
        self.assertNotIn("play", page)


class NightTest(StageTest):
    def test_nothing_is_prepared_for_a_phone_that_nobody_looks_at(self) -> None:
        made: list[str] = []

        async def ambient(*_):
            made.append("world")

        async def foresee(*_):
            made.append("answers")

        async def night() -> tuple[list, list]:
            page = Page()
            s = director.session("fold")
            store = foresight.Store(director.DATA / "none.json")
            said: asyncio.Queue = asyncio.Queue()

            class Line:
                async def __aiter__(self):
                    while True:
                        yield director.json.dumps(await said.get())
            line = Line()
            line.send = page.send
            with mock.patch.object(director, "store", lambda: store):
                life = [asyncio.create_task(director.page_link(line, "fold"))]
                said.put_nowait({"type": "hello", **HELLO})
                said.put_nowait({"type": "signal", "seen": False})
                await asyncio.sleep(0.05)
                life.append(asyncio.create_task(director.inner_life()))
                await asyncio.sleep(0.05)
                dark = made[:]
                said.put_nowait({"type": "signal", "seen": True})
                await asyncio.sleep(0.05)
                for task in life:
                    task.cancel()
                await asyncio.gather(*life, return_exceptions=True)
            self.assertFalse(s.pages)
            return dark, made
        with mock.patch.dict(director.SESSIONS, clear=True), mock.patch.object(foresight, "ambient", ambient), mock.patch.object(foresight, "foresee", foresee):
            dark, seen = asyncio.run(night())
        self.assertEqual((dark, seen), ([], ["world"]))


class Cut(BaseHTTPRequestHandler):
    """A model whose line breaks in the middle of a word."""
    protocol_version = "HTTP/1.1"

    def do_POST(self) -> None:
        self.rfile.read(int(self.headers["Content-Length"]))
        said = b'data: {"choices":[{"delta":{"content":"<cue id=\\"lead"}}]}\n\n'
        self.wfile.write(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n%x\r\n%s\r\n" % (len(said), said))
        self.close_connection = True

    def log_message(self, *_) -> None:
        pass


class SilentModelTest(StageTest):
    def test_a_line_that_breaks_in_the_middle_is_not_the_end_of_the_answer(self) -> None:
        with ThreadingHTTPServer(("127.0.0.1", 0), Cut) as server:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            said: list[str] = []
            with mock.patch.object(models, "CHAT_URL", f"http://127.0.0.1:{server.server_port}/"), self.assertRaises(OSError):
                models.stream_model("one/great", "", "", said.append, threading.Event())
            self.assertEqual(said, ['<cue id="lead'])
            server.shutdown()

    def test_who_stands_in_for_a_silent_model_does_not_wait_behind_it(self) -> None:
        """All places at a provider are held by streams of one model that has gone silent; the next one is of the same provider."""
        over = threading.Event()
        self.addCleanup(over.set)

        def call(model, system, user, on_text, stop, max_tokens=0, opened=None, taken=None, effort=None):
            taken()
            over.wait(20 if model == "one/great" else 0.01)
            on_text(model)

        async def first(n: int) -> str:
            who = streams.Stream(f"s{n}", "one/great", "", system="x")
            async for text in models.speak(who):
                if text:
                    return text
            return ""

        async def day() -> list[str]:
            try:
                async with asyncio.timeout(3):
                    return await asyncio.gather(*(first(n) for n in range(2)))
            finally:
                over.set()
        for patch in (mock.patch.object(models, "stream_model", call), mock.patch.object(models, "THINK_S", 0.1), mock.patch.object(models, "_gates", {}),
                      mock.patch.object(models, "LIMITS", {"one": 2}), mock.patch.object(models, "FALLBACKS", ("one/small",)), mock.patch.object(models, "_resting", {})):
            patch.start()
            self.addCleanup(patch.stop)
        self.assertEqual(asyncio.run(day()), ["one/small"] * 2)


class RecordingTest(StageTest):
    def test_a_recording_can_be_replayed_but_opens_no_door(self) -> None:
        s = director.Session("fold")
        with tempfile.TemporaryDirectory() as d, mock.patch.object(director, "RECORDINGS", Path(d)):
            s.record("music", "a/b")
            asyncio.run(s.send({"type": "data", "key": "music", "value": {"url": "http://h:1/songs/x/song.m3u8?token=s3cr-et_1", "title": "밤편지"}}))
            s.rec.close()
            text = next(Path(d).iterdir()).read_text()
        self.assertNotIn("s3cr-et_1", text)
        self.assertEqual(json.loads(text)["value"], {"url": "http://h:1/songs/x/song.m3u8?token=", "title": "밤편지"})
        self.assertIn("s3cr-et_1", s.board[("data", "music")]["value"]["url"])  # the page still gets the whole address


if __name__ == "__main__":
    unittest.main()


class AskedTest(ReturnTest):
    """A question with buttons (#86) is part of no one screen: it lies above every screen and reaches a page that comes back."""

    BUTTONS = [{"label": "네", "answer": "네 하세요"}, {"label": "아니요", "answer": "아니요 하지 마세요"}]

    def test_the_question_stays_above_every_new_screen_and_reaches_a_page_that_comes_back(self) -> None:
        async def day():
            first = Page()
            self.s.pages.append(first)
            await self.s.arrive(first, HELLO)
            self.s.question({"id": "a", "text": "정말 할까요?", "buttons": self.BUTTONS})
            await asyncio.sleep(0.05)
            asked = list(first.got)
            first.got.clear()
            await self.shows("q1", "lead")  # the answer to something else he asked meanwhile
            meanwhile = self.told(first)
            self.s.pages.clear()
            back = Page()
            self.s.pages.append(back)
            await self.s.arrive(back, HELLO)  # it comes back and knows nothing
            returned = self.told(back)
            self.s.question({"id": "a", "done": True})
            await asyncio.sleep(0.05)
            over = back.got[-1]
            back.got.clear()
            await self.shows("q2", "lead")
            after = self.told(back)
            return asked, meanwhile, returned, over, after
        asked, meanwhile, returned, over, after = asyncio.run(day())
        self.assertEqual(asked, [{"type": "question", "id": "a", "text": "정말 할까요?", "buttons": self.BUTTONS}])
        self.assertEqual(meanwhile, ["moment", "lead"], "a new screen does not put the question up again")
        self.assertEqual(returned, ["question", "lead"], "a page that comes back gets the question that still waits, then the screen")
        self.assertEqual(over, {"type": "question", "id": "a", "done": True})
        self.assertEqual(after, ["moment", "lead"], "and nothing of it once it is over")

    def test_a_newer_question_replaces_the_one_before(self) -> None:
        async def day():
            page = Page()
            self.s.pages.append(page)
            await self.s.arrive(page, HELLO)
            self.s.question({"id": "a", "text": "첫 질문", "buttons": self.BUTTONS})
            self.s.question({"id": "b", "text": "다른 질문", "buttons": []})
            await asyncio.sleep(0.05)
            sent, page.got = list(page.got), []
            await self.shows("q1", "lead")
            self.s.question({"id": "b", "done": True})
            await asyncio.sleep(0.05)
            still = [key for key in self.s.board if key[0] == "question"]
            return sent, page.got, still, self.s.asked_now
        sent, after, still, asked = asyncio.run(day())
        self.assertEqual([(m["id"], m.get("done")) for m in sent], [("a", None), ("b", None)], "the page hears both, the newer last")
        self.assertEqual([m["type"] for m in after], ["moment", "cue", "question"])
        self.assertEqual((still, asked), ([], None), "once it is over nothing of it is kept")

    def test_the_end_of_an_unknown_question_is_told_and_changes_nothing(self) -> None:
        async def day():
            page = Page()
            self.s.pages.append(page)
            self.s.question({"id": "x", "done": True})
            await asyncio.sleep(0.05)
            return list(page.got), self.s.asked_now
        self.assertEqual(asyncio.run(day()), ([{"type": "question", "id": "x", "done": True}], None))
