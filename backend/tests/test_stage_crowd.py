"""A busy day: questions that come together, songs in between, lines that break, and a phone that lies in a pocket all night."""
import asyncio
import contextlib
import json
import subprocess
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

    def test_a_page_that_is_opened_anew_in_a_song_gets_what_she_dances(self) -> None:
        async def day() -> list[str]:
            await self.s.send({"type": "moment"})
            await self.s.send({"type": "data", "key": "music", "value": {"id": "abc"}})
            await self.s.send({"type": "dance", "id": "abc", "plan": {"point": None}})
            page = Page()
            self.s.pages.append(page)
            await self.s.arrive(page, {**HELLO, "have": {}})
            return self.told(page)
        self.assertEqual(asyncio.run(day()), ["data", "dance"])

    def test_a_song_does_not_begin_over_the_lines_of_a_stage_that_is_gone(self) -> None:
        """Live, 2026-12-23: after a restart two lines of the song before stood over the next one."""
        async def night(have: dict) -> list[str]:
            page = Page()
            self.s = director.Session("fold")
            self.s.pages.append(page)
            await self.s.arrive(page, {**HELLO, "have": have, "moment": "of the old stage"})
            with mock.patch.object(performance, "perform", mock.AsyncMock()):
                for _ in range(2):
                    self.s.perform({"id": "abc"})
                    await asyncio.sleep(0.01)
            return self.told(page).count("clear")
        self.assertEqual((asyncio.run(night({"abc-l1": 4})), asyncio.run(night({}))), (1, 0))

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
        for patch in (mock.patch.object(performance.song_space, "write", mock.Mock(side_effect=OSError)), mock.patch.object(songs, "write_song", lambda *_: SONG),
                      mock.patch.object(songs.ear, "wake", mock.AsyncMock()), mock.patch.object(songs, "hear", hear),
                      mock.patch.object(performance, "CURTAIN_S", 0.1), mock.patch.object(director, "song_model", lambda: "fake/one")):
            patch.start()
            self.addCleanup(patch.stop)

    def sung(self, record, meanwhile=None, plays=False) -> tuple[list, director.Session]:
        async def day():
            s, gateway = self.session(Page()), Page()
            director.CONTROLS.add(gateway)
            with mock.patch.object(songs, "record", record):
                s._sing("비 노래")
                await asyncio.sleep(0.2)
                if meanwhile:
                    await s.spawn(s.ask(meanwhile))
                await asyncio.sleep(0.8)
                for _ in range(400 if plays else 0):  # a busy machine takes longer
                    if any(m["type"] == "play" for m in s.pages[0].got):
                        break
                    await asyncio.sleep(0.025)
            return [m["track"] and m["track"]["title"] for m in gateway.got if m["type"] == "song"], [m["type"] for m in s.pages[0].got]
        return asyncio.run(day())

    async def record(self, song, track):
        await asyncio.sleep(0.4)
        yield 3.0

    def test_a_question_meanwhile_is_answered_and_the_song_still_comes(self) -> None:
        told, page = self.sung(self.record, {"ask": "내일 날씨", "data": {"t": 1}}, plays=True)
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

        def call(model, system, user, on_text, stop, max_tokens=0, opened=None, taken=None, effort=None, **_):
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

    def fail_over(self, ranks: list[int], places: dict[str, int], resting: dict[str, float]) -> list[str]:
        """Who answers streams whose chosen model refuses them all in the same instant; every answer lasts until all have one."""
        heard: list[str | None] = [None] * len(ranks)

        async def call(model, system, user, on_text, stop, max_tokens=0, opened=None, taken=None, effort=None, **_):
            if model == "chosen/a":
                raise models.Refused(429, "busy")
            taken()
            on_text(model)
            await asyncio.Event().wait()

        async def played(function, *args, **named):
            return await function(*args, **named)

        async def one(n: int, rank: int) -> None:
            who = streams.Stream(f"s{n}", "chosen/a", "", system="x", rank=rank)
            async with contextlib.aclosing(models.speak(who)) as said:
                async for text in said:
                    if text:
                        heard[n] = text
                        await asyncio.Event().wait()

        async def day() -> None:
            crowd = [asyncio.create_task(one(n, rank)) for n, rank in enumerate(ranks)]
            for _ in range(200):  # turns of the loop, no time: whoever has no answer by then stands in a line
                await asyncio.sleep(0)
            for task in crowd:
                task.cancel()
            await asyncio.gather(*crowd, return_exceptions=True)
            self.assertEqual([len(g.inside) + len(g.waiting) for g in models._gates.values()], [0] * len(models._gates), "a place is never given back")
        with mock.patch.object(models, "stream_model", call), mock.patch.object(models.asyncio, "to_thread", played), mock.patch.object(models, "LIMITS", places), \
                mock.patch.object(models, "FALLBACKS", ("small/b", "wide/c")), mock.patch.object(models, "_gates", {}), mock.patch.object(models, "_resting", resting):
            asyncio.run(day())
        return [text or "waits" for text in heard]

    def test_who_finds_no_place_at_the_first_stand_in_goes_on_to_the_next(self) -> None:
        ahead, hands = models.AHEAD, models.HANDS
        away = {"wide/c": float("inf")}
        for ranks, places, resting, answered in (
            ([hands] * 5, {"small": 2, "wide": 16, "chosen": 16}, {}, ["small/b"] * 2 + ["wide/c"] * 3),
            ([hands] * 3, {"small": 2, "wide": 1, "chosen": 16}, {}, ["small/b"] * 2 + ["wide/c"]),
            ([hands] * 4, {"small": 2, "wide": 1, "chosen": 16}, {}, ["small/b"] * 2 + ["wide/c", "waits"]),  # nobody has a place: he waits for the first
            ([hands] * 3, {"small": 2, "wide": 16, "chosen": 16}, away, ["small/b"] * 2 + ["waits"]),  # one in trouble is no way out
            ([ahead] * 2, {"small": 2, "wide": 16, "chosen": 16}, {}, ["small/b", "wide/c"]),  # what is prepared ahead gets one of two places
            ([ahead, hands], {"small": 2, "wide": 16, "chosen": 16}, {}, ["small/b"] * 2),
        ):
            with self.subTest(ranks=ranks, places=places, resting=resting):
                self.assertEqual(self.fail_over(ranks, places, dict(resting)), answered)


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

    def test_the_late_end_of_an_older_question_leaves_the_newer_one(self) -> None:
        async def day():
            page = Page()
            self.s.pages.append(page)
            await self.s.arrive(page, HELLO)
            self.s.question({"id": "a", "text": "첫 질문", "buttons": self.BUTTONS})
            self.s.question({"id": "b", "text": "다른 질문", "buttons": self.BUTTONS})
            await asyncio.sleep(0.05)
            page.got.clear()
            self.s.question({"id": "a", "done": True})  # the gateway notices the phone link of the first one died
            await asyncio.sleep(0.05)
            sent, page.got = list(page.got), []
            await self.shows("q1", "lead")
            return sent, self.s.asked_now["id"], ("question", "b") in self.s.board
        sent, now, kept = asyncio.run(day())
        self.assertEqual((sent, now, kept), ([], "b", True), "the newer question waits on and stays on the board")

    def test_a_question_expires_on_its_own_when_the_gateway_is_gone(self) -> None:
        async def day():
            page = Page()
            self.s.pages.append(page)
            await self.s.arrive(page, HELLO)
            self.s.question({"id": "a", "text": "질문", "buttons": self.BUTTONS, "ttl_s": 0.05})
            await asyncio.sleep(0.02)
            early = [m["type"] for m in page.got]
            page.got.clear()
            await asyncio.sleep(0.1)  # the gateway that asked is gone and never says done
            late = list(page.got)
            page.got.clear()
            await self.shows("q1", "lead")
            after = [m["type"] for m in page.got]
            back = Page()
            self.s.pages.clear()
            self.s.pages.append(back)
            await self.s.arrive(back, HELLO)
            return early, late, after, [m["type"] for m in back.got], self.s.asked_now
        early, late, after, returned, now = asyncio.run(day())
        self.assertEqual(early, ["question"])
        self.assertEqual(late, [{"type": "question", "id": "a", "done": True}], "the page is told it is over")
        self.assertEqual(after, ["moment", "cue"])
        self.assertEqual((returned, now), (["cue"], None), "a page that comes back later gets the screen and no dead question")


    def test_the_end_of_an_unknown_question_changes_nothing_and_is_not_told(self) -> None:
        async def day():
            page = Page()
            self.s.pages.append(page)
            self.s.question({"id": "x", "done": True})
            await asyncio.sleep(0.05)
            return list(page.got), self.s.asked_now
        self.assertEqual(asyncio.run(day()), ([], None), "the page keeps whatever it has: the end names nothing it was asked")

class AskedPageTest(unittest.TestCase):
    """The page's own handling of a question (``ask`` in stage.js), run in node with the rest of the page faked."""

    HARNESS = """
const box = { hidden: true, chosen: false, style: {}, text: '', buttons: [], offsetHeight: 100,
  classes: new Set(),
  get chosen() { return box.classes.has('chosen'); },
  classList: { add(c) { box.classes.add(c); }, remove(c) { box.classes.delete(c); }, contains(c) { return box.classes.has(c); },
    toggle(c, on) { if (on) box.classes.add(c); else box.classes.delete(c); } },
  handlers: {}, addEventListener(name, fn) { box.handlers[name] = fn; },
  querySelector(s) { return s === 'p' ? { set textContent(t) { box.text = t; } } : { replaceChildren(...b) { box.buttons = b; } }; } };
const caption = { style: {}, lines: 1, get offsetHeight() { return Math.round(this.lines * 1.35 * (parseFloat(this.style.fontSize) || 24)); } }; // a line is 1.35 times its letters
const heardEl = { classes: new Set(['alone']), querySelector(s) { return s.includes(':not(.gone)') ? caption : null; },
  classList: { contains(c) { return heardEl.classes.has(c); }, add(c) { heardEl.classes.add(c); }, remove(c) { heardEl.classes.delete(c); } } };
const dockEl = { offsetHeight: 78 };
box.scrollHeight = 0; box.scrollTop = 0; box.clientHeight = 0;
box.addEventListener = (name, fn) => { box.handlers[name] = fn; pageListeners[name] = fn; };
const byId = (id) => (id === 'heard' ? heardEl : id === 'dock' ? dockEl : box);
const open = (r) => {};
const style = { values: {}, setProperty(k, v) { this.values[k] = v; }, getPropertyValue(k) { return this.values[k] || ''; }, removeProperty(k) { delete this.values[k]; } };
const document = { body: { style, classList: {
  add(c) { document.body.classes = [...new Set([...(document.body.classes || []), c])]; },
  remove(c) { document.body.classes = (document.body.classes || []).filter((x) => x !== c); },
  toggle(c, on) { on ? this.add(c) : this.remove(c); },
  contains(c) { return (document.body.classes || []).includes(c); } } } };
document.createElement = () => ({ dataset: {}, textContent: '', classList: { add() {}, remove() {} } });
const told = [];
const pageListeners = {};
globalThis.addEventListener = (name, fn) => { pageListeners[name] = fn; };
let resized = null; // the card's own size observer
globalThis.ResizeObserver = class { constructor(cb) { resized = cb; } observe() {} };
const APP = true;
const transport = null;
const tell = (m) => told.push(m);
let innerWidth = 411, innerHeight = 960;
let V = { safe: {} };
const calls = [];
const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const HUD_H = 44;
const dock = { offsetHeight: 78 };
const velodySvg = { setAttribute() {} };
const lesson = null; // no board: the card finds its own place
const subTasks = { place() {} }; // the pills of his sub-tasks have a file of their own (queue.js): here they only ask for room
"""
    CLICK = """
const press = (label) => { const b = box.buttons.find((x) => x.textContent === label); box.handlers.click({ target: { closest(s) { return s.includes('data-answer') ? b : null; } } }); };
"""

    def page(self, story: str):
        source = Path(__file__).resolve().parents[1] / "stage" / "web" / "stage.js"
        script = source.read_text()
        start = script.index("let question = null;")
        end = script.index("byId('question').addEventListener('click'")
        click_end = script.index("if (!APP) open({ ask: b.dataset.answer });", end)
        click_end = script.index("\n});", click_end) + 4
        resize = script[script.index("addEventListener('resize', "):]
        resize = resize[:resize.index("\n") + 1]
        scroll_listener = script[script.index("byId('question').addEventListener('scroll', "):]
        scroll_listener = scroll_listener[:scroll_listener.index("\n") + 1]
        measured = script[script.index("function measure() {"):]
        measured = measured[:measured.index("\n}\n") + 3]
        code = (self.HARNESS + measured + script[start:end] + "const refold = () => { measure(); calls.push('refold'); };\n"
                + script[end:click_end].replace("const box = byId('question');", "").replace("byId('question')", "box")
                + self.CLICK + resize + scroll_listener + "const ask2 = ask;\n" + story)
        out = subprocess.run(["node", "-e", code], capture_output=True, text=True)
        self.assertEqual(out.returncode, 0, out.stderr)
        return json.loads(out.stdout.strip().splitlines()[-1])

    def test_a_late_done_for_an_older_question_does_not_take_the_newer_one_off(self):
        state = self.page("ask({ id: 'a', text: 'q', buttons: [] }); ask({ id: 'b', text: 'q2', buttons: [] });"
                          " ask({ id: 'a', done: true });"
                          " console.log(JSON.stringify({ hidden: box.hidden, text: box.text }));"
                          " ask({ id: '', done: true });"
                          " console.log(JSON.stringify({ hidden: box.hidden, text: box.text }));")
        self.assertEqual(state, {"hidden": True, "text": "q2"})
        shown = self.page("ask({ id: 'b', text: 'q2', buttons: [] }); ask({ id: 'a', done: true });"
                          " console.log(JSON.stringify({ hidden: box.hidden, text: box.text }));")
        self.assertEqual(shown, {"hidden": False, "text": "q2"}, "the newer question stays")
        gone = self.page("ask({ id: 'b', text: 'q2', buttons: [] }); ask({ id: '', done: true });"
                         " console.log(JSON.stringify({ hidden: box.hidden }));")
        self.assertEqual(gone, {"hidden": True}, "the app's own end (no id) still takes it off")

    def test_a_tall_card_is_a_strip_above_the_gesture_area_never_over_velody_and_says_when_it_scrolls(self):
        """Fold8 cover, 475x751, five long answers: a quarter of the screen at most, over nothing of Velody's body."""
        state = self.page("innerWidth = 475; innerHeight = 751; box.clientHeight = 100; box.scrollHeight = 500; ask({ id: 'b', text: 'q', buttons: [] });"
                          " const tall = { top: box.style.top, maxHeight: box.style.maxHeight, more: box.classes.has('more'), lifted: Object.keys(style.values) };"
                          " box.scrollTop = 400; box.scrollHeight = 480; pageListeners.scroll(); const scrolled = box.classes.has('more');"
                          " innerWidth = 960; innerHeight = 411; box.offsetHeight = 500; box.scrollHeight = 500; pageListeners.resize();"
                          " const wide = { top: box.style.top, left: box.style.left, maxHeight: box.style.maxHeight, more: box.classes.has('more') };"
                          " box.offsetHeight = 120; resized();"
                          " console.log(JSON.stringify({ tall, scrolled, wide, after: box.style.top }));")
        tall, wide = state["tall"], state["wide"]
        orbBody = 751 * 0.46 + 475 * 0.13
        self.assertAlmostEqual(float(tall["maxHeight"][:-2]), 751 * 0.25, delta=0.01, msg="at most a quarter of the screen")
        self.assertGreaterEqual(float(tall["top"][:-2]) - 8, orbBody, "the strip stays below Velody's body")
        self.assertTrue(tall["more"], "what does not fit says so")
        self.assertFalse(state["scrolled"], "and stops saying it once he is at the end")
        self.assertEqual(tall["lifted"], [], "nothing of the caption or the follow-ups is moved for it: no CSS variable is set")
        self.assertEqual(float(wide["maxHeight"][:-2]), 411 - 92)
        self.assertGreaterEqual(float(wide["top"][:-2]), 84, "under the clock, the gear and the signs")
        self.assertEqual(float(state["after"][:-2]), 146, "placed again, centred, when its own height changes")

    def test_the_caption_does_not_change_for_a_question(self):
        """The caption stays exactly as without a question; a rule that moves or cuts it for the card is a defect."""
        sized = self.page("heardEl.classes.add('alone'); caption.lines = 4; innerWidth = 475; innerHeight = 751; box.offsetHeight = 500;"
                          " measure(); fitCaption(caption); const before = caption.style.fontSize;"
                          " ask({ id: 'b', text: 'q', buttons: [] }); const during = caption.style.fontSize; const vars = Object.keys(style.values);"
                          " caption.lines = 9; fitCaption(caption); const long = caption.style.fontSize;"
                          " ask({ id: 'b', done: true }); const after = caption.style.fontSize;"
                          " console.log(JSON.stringify({ before, during, long, after, vars }));")
        self.assertEqual(sized["before"], "36px")
        self.assertEqual(sized["during"], "36px", "the same size while a question waits")
        self.assertEqual(sized["after"], "16px", "and after it nothing puts it back for the card's sake either")
        self.assertEqual(sized["long"], "16px", "a long caption steps down as it always did, by its own rule")
        self.assertEqual(sized["vars"], [], "and no room is reserved for it")
        source = (Path(__file__).resolve().parents[1] / "stage" / "web" / "index.html").read_text()
        self.assertNotIn("body.asked #heard", source, "no rule touches the caption because a question is shown")
        self.assertNotIn("--heard-max", source)

    def test_the_card_takes_a_place_of_its_own_and_the_safe_area_gives_way(self):
        """Portrait: a strip above the gesture area; landscape: a column at the right, out of the screen's safe area."""
        places = self.page("innerWidth = 411; innerHeight = 960; ask({ id: 'b', text: 'q', buttons: [] });"
                           " const portrait = { box: { ...box.style }, safe: { ...V.safe }, vars: Object.keys(style.values) };"
                           " innerWidth = 960; innerHeight = 411; ask({ id: 'c', text: 'q', buttons: [] });"
                           " const land = { box: { ...box.style }, safe: { ...V.safe }, classes: document.body.classes };"
                           " ask({ id: 'c', done: true });"
                           " console.log(JSON.stringify({ portrait, land, after: { safe: { ...V.safe }, classes: document.body.classes }, calls }));")
        p, l, after = places["portrait"], places["land"], places["after"]
        orb_body = 960 * 0.46 + 411 * 0.13  # where the page's own Velody's body ends in portrait
        self.assertGreater(float(p["box"]["top"][:-2]), orb_body, "the card does not cover Velody")
        self.assertAlmostEqual(float(p["box"]["top"][:-2]) + 100, 960 - 120, delta=1, msg="above the app's mode switch")
        self.assertEqual(p["vars"], [], "the caption and the follow-ups stay where they are")
        self.assertEqual(p["safe"]["h"], 960 - 44 - 4 - 78, "the screen's safe area is main's")
        # landscape: a column at the right; Velody (centre x 480, radius 53) is not under it
        self.assertEqual(l["classes"], ["asked", "asked-side"])
        self.assertGreaterEqual(float(l["box"]["left"][:-2]), 960 - 300 - 12)
        self.assertEqual(l["safe"]["w"], 960 - 2 * 16 - (300 + 12))
        self.assertEqual(after, {"safe": {"x": 16, "y": 48, "w": 960 - 2 * 16, "h": 411 - 48 - 78}, "classes": []},
                         "and the safe area is whole again once it is gone")
        self.assertIn("refold", places["calls"])

    def test_the_card_takes_its_place_again_when_the_screen_turns_or_folds(self):
        turned = self.page("ask({ id: 'b', text: 'q', buttons: [] });"
                           " const before = { ...box.style };"
                           " innerWidth = 960; innerHeight = 411; pageListeners.resize();"
                           " const after = { ...box.style };"
                           " ask({ id: 'b', done: true }); innerWidth = 411; innerHeight = 960; pageListeners.resize();"
                           " console.log(JSON.stringify({ before, after, classes: document.body.classes }));")
        self.assertEqual(float(turned["before"]["top"][:-2]), 960 - 120 - 100)
        self.assertGreater(float(turned["after"]["left"][:-2]), 480 + 53, "on the wide screen it is the right column")
        self.assertEqual(float(turned["after"]["top"][:-2]), 156, "vertically centred, not off the screen")
        self.assertEqual(turned["classes"], [], "and with no question a turn just refolds")

    def test_the_card_is_solid_so_nothing_under_it_can_be_touched(self):
        source = (Path(__file__).resolve().parents[1] / "stage" / "web" / "index.html").read_text()
        card = source[source.index("#question {"):]
        card = card[:card.index("}")]
        self.assertIn("pointer-events: auto", card, "a touch on the card's empty part cannot reach a follow-up hidden under it")
        self.assertIn("overflow-y: auto", card, "and what does not fit scrolls")

    def test_the_same_question_told_twice_keeps_his_touch_and_sends_one_answer(self):
        told = self.page("ask({ id: 'b', text: 'q2', buttons: [{ label: 'Yes', answer: 'yes' }] }); press('Yes');"
                         " ask({ id: 'b', text: 'q2', buttons: [{ label: 'Yes', answer: 'yes' }] });"
                         " console.log(JSON.stringify({ told, chosen: box.chosen }));")
        self.assertEqual(told, {"told": [{"type": "answer", "id": "b", "answer": "yes"}], "chosen": True},
                         "the second telling neither undoes his touch nor asks him again")
