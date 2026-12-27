"""Bad days: helpers that are down, hang or answer rubbish, and a disk that is full."""
import asyncio
import contextlib
import errno
import io
import json
import tempfile
import threading
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from test_stage_sandbox import StageTest, common, cues, director, painter

import foresight
import lesson
import prompts
import streams
import vectors

SVG = '<svg xmlns="http://www.w3.org/2000/svg"><path d="M0 0"/></svg>'
FIGURE = '<cue id="a"><figure data-material="{}" data-as="vector" data-parts="fox"></figure></cue>'


class DrawingTest(StageTest):
    """What becomes of a picture that is to be redrawn."""

    def order(self, picture: str) -> Path:
        cue = cues.clean(FIGURE.format(picture))
        return common.MATERIALS / cue.split('data-drawing="')[1].split('"')[0]

    def over(self, drawing: Path) -> None:
        if work := vectors.job(drawing):
            with contextlib.suppress(Exception):
                work.result(10)
        vectors.drawers.submit(int).result(10)

    def answers(self, body: bytes) -> None:
        self.internet.side_effect = lambda *_, **__: io.BytesIO(body)

    def test_a_drawing_is_a_file_and_no_longer_in_memory(self) -> None:
        self.answers(SVG.encode())
        drawing = self.order("one.webp")
        self.over(drawing)
        self.assertEqual(drawing.read_text(), SVG)
        self.assertEqual(vectors.drawing, {})

    def test_after_a_failure_the_next_cue_tries_again(self) -> None:
        for name, trouble in {"service away": lambda: setattr(self.internet, "side_effect", OSError("refused")),
                              "error page": lambda: self.answers(b"<html>502</html>"), "nothing": lambda: self.answers(b""),
                              "half": lambda: self.answers(SVG[:40].encode())}.items():
            with self.subTest(name):
                trouble()
                drawing = self.order(f"{name.replace(' ', '-')}.webp")
                self.over(drawing)
                self.assertFalse(drawing.exists())
                self.assertIsNone(vectors.job(drawing))
                self.answers(SVG.encode())
                self.assertEqual(self.order(f"{name.replace(' ', '-')}.webp"), drawing)
                self.over(drawing)
                self.assertTrue(drawing.exists())

    def test_a_full_disk_leaves_the_picture_a_picture(self) -> None:
        self.answers(SVG.encode())
        with mock.patch.object(Path, "write_text", side_effect=OSError(errno.ENOSPC, "No space left on device")):
            self.assertIsNone(vectors.trace("full.webp"))
        self.assertEqual(vectors.trace("full.webp"), SVG)

    def test_a_service_that_hangs_does_not_hold_up_the_cues(self) -> None:
        free = threading.Event()
        self.addCleanup(free.set)
        self.internet.side_effect = lambda *_, **__: free.wait(10) and io.BytesIO(SVG.encode())
        drawings = [self.order(f"slow-{n}.webp") for n in range(8)]
        self.assertTrue(all(vectors.job(d) for d in drawings))
        free.set()
        for d in drawings:
            self.over(d)
        self.assertTrue(all(d.exists() for d in drawings))

    def test_a_picture_that_was_tidied_away_is_painted_again(self) -> None:
        with mock.patch.object(painter, "paint", side_effect=lambda key, *_: (common.MATERIALS / key).write_bytes(b"x")) as paint:
            for _ in range(2):
                key = cues.clean('<cue id="a"><figure data-picture="an owl"></figure></cue>').split('data-material="')[1].split('"')[0]
                painter.painting[key].result(10)
                (common.MATERIALS / key).unlink()
        self.assertEqual(paint.call_count, 2)


class Page:
    """The server's end of a socket. A gone one takes nothing any more and does not say so."""

    def __init__(self, gone: bool = False) -> None:
        self.got: list[dict] = []
        self.gone = gone
        self.transport = SimpleNamespace(abort=lambda: setattr(self, "cut", True))
        self.cut = False

    async def send(self, text: str) -> None:
        if self.gone and not self.cut:
            await asyncio.Event().wait()
        self.got.append(json.loads(text))


HELLO = {"w": 475, "h": 751}
DRAWN = ('<cue id="scene" op="scene" idea="i" lead="0 0 1 .4" palette="#111 #222" bg="#111"></cue>', '<cue id="lead"><h1>답</h1></cue>')


class SessionCase(StageTest):
    """A device whose models write DRAWN at once."""

    def setUp(self) -> None:
        super().setUp()

        async def speak(who):
            yield "".join(f'<cue op="hand" id="h{n}" place="0 .5 .5 .4">x</cue>' for n in range(40)) if who.id.endswith("-parts") else "".join(DRAWN)

        self.store = foresight.Store(common.DATA / "none.json")
        for patch in (mock.patch.object(streams.models, "speak", speak), mock.patch.object(streams, "system_text", lambda: ""), mock.patch.object(streams, "fonts", lambda: {"Jua": "display"}),
                      mock.patch.object(director, "store", lambda: self.store), mock.patch.object(director, "DEFAULT_MODEL", "fake/one"),
                      mock.patch.object(director, "CONTROLS", set())):
            patch.start()
            self.addCleanup(patch.stop)

    def session(self, page: Page) -> director.Session:
        s = director.Session("fold")
        s.pages.append(page)
        s.hello = HELLO
        return s


class SessionTest(SessionCase):
    def test_weather_is_per_device_and_never_replaces_a_song(self):
        async def day():
            page = Page()
            s = self.session(page)
            s.resting = False
            for code, wind, effect in [(61, 3, "rain"), (80, 1, "shower"), (95, 1, "thunder"), (71, 1, "snow"), (75, 14, "blizzard"), (82, 21, "squall")]:
                with mock.patch.object(foresight, "_weather", return_value={"weather_code": code, "wind_speed_10m": wind, "sunrise": 10, "sunset": 100}) as fetch:
                    s.outside({"lat": 37.1 + code / 100, "lon": 127.3})
                    await asyncio.sleep(0.03)
                    self.assertEqual(page.got[-1]["effect"], effect)
                    self.assertNotIn("lat", page.got[-1])
                    self.assertEqual(page.got[-1]["rise"], 10)
                    self.assertEqual(fetch.call_count, 1)
            s.outside(None)
            await s.sky_task
            self.assertFalse(page.got[-1]["effect"])
            self.assertEqual(s.board, {})
        asyncio.run(day())

    def test_two_screens_share_a_forecast_but_not_another_regions_world(self):
        async def day():
            a, b = {"lat": 1, "lon": 2}, {"lat": 3, "lon": 4}
            with mock.patch.object(foresight, "_weather", side_effect=[{"weather_code": 71}, OSError("offline")]) as fetch:
                both = await asyncio.gather(*(foresight.forecast(a, self.store) for _ in range(2)))
                self.assertEqual([foresight.effect(w) for w in both], ["snow", "snow"])
                self.assertEqual(fetch.call_count, 1)
                with mock.patch.object(foresight.time, "time", return_value=time.time() + 421):
                    self.assertFalse(await foresight.forecast(a, self.store))
                self.assertEqual(fetch.call_count, 2)
            world = foresight.World("snow", "farm", foresight.shape(HELLO), time.time(), list(DRAWN), foresight.region(a))
            self.store.worlds = [world]
            self.assertIs(self.store.world(HELLO, foresight.region(a)), world)
            self.assertIsNone(self.store.world(HELLO, foresight.region(b)))
            self.assertIsNone(self.store.world(HELLO))
        asyncio.run(day())

    def test_idle_light_tracks_the_local_sun_not_the_server_clock(self):
        weather = {"sunrise": 21600, "sunset": 64800}
        for hour, light in [(5, "night"), (6, "first light"), (12, "day"), (18, "last light"), (19, "night")]:
            now = foresight.datetime.fromtimestamp(hour * 3600, foresight.KST)
            self.assertEqual(foresight.describe(now, 1, 2, "", weather, [])["light"], light)

    def test_losing_permission_while_hidden_removes_the_old_sky_on_return(self):
        async def day():
            s = self.session(page := Page())
            await s.rest(foresight.World("rain", "city", 1, 0, list(DRAWN), "old-region"))
            s.hello = {**s.hello, "seen": False}
            s.outside(None)
            s.hello = HELLO
            s.refresh_sky()
            await s.sky_task
            self.assertEqual(page.got[-1]["type"], "clear")
            self.assertEqual(page.got[-2]["effect"], "")
            self.assertFalse(s.board)
            self.internet.assert_not_called()
        asyncio.run(day())

    def test_a_phone_that_is_gone_does_not_hold_up_the_answer_or_the_gateway(self) -> None:
        async def day() -> float:
            s = self.session(Page(gone=True))
            director.CONTROLS.add(Page(gone=True))
            t = time.monotonic()
            await s.tell({"type": "facts", "id": "w", "data": {}})
            await asyncio.wait_for(s.spawn(s.ask({"ask": "날씨", "data": {"t": 1}})), 5)
            return time.monotonic() - t
        with mock.patch.object(director, "LINE_S", 0.1):
            self.assertLess(asyncio.run(day()), 3)

    def test_a_full_disk_costs_the_recording_and_not_the_screen(self) -> None:
        async def day() -> list[dict]:
            page = Page()
            s = self.session(page)
            await s.spawn(s.ask({"ask": "날씨", "data": {"t": 1}}))
            return page.got
        for name, patch in {"cannot open": mock.patch.object(director, "RECORDINGS", common.DATA / "nowhere"),
                            "cannot write": mock.patch("builtins.open", lambda *_: io.TextIOWrapper(io.FileIO("/dev/full", "w")))}.items():
            with self.subTest(name), patch:
                got = asyncio.run(day())
                self.assertIn("lead", [cues.attr(m["xml"], "id") for m in got if m["type"] == "cue"])

    def test_what_was_learned_is_not_worth_an_answer(self) -> None:
        with mock.patch.object(Path, "write_text", side_effect=OSError(errno.ENOSPC, "No space left on device")):
            self.store.answered("날씨", {}, [])

    def test_a_question_that_is_overtaken_leaves_nothing_behind(self) -> None:
        async def slow(*_):
            await asyncio.sleep(5)

        async def looked_up(ask, *_):
            yield {"asked": ask, "fact": 1}

        async def day() -> tuple[set, list]:
            s = self.session(Page())
            gateway = Page()
            director.CONTROLS.add(gateway)
            s.spawn(s.ask({"id": "m1", "ask": "하나", "look_up": True}))
            await asyncio.sleep(0.05)
            s.leave()
            await asyncio.sleep(0.05)
            return set(s.tasks), [m["id"] for m in gateway.got]
        with mock.patch.object(foresight, "match", slow), mock.patch("lookup.look_up_stream", looked_up):
            self.assertEqual(asyncio.run(day()), (set(), ["m1"]))

    def test_what_stands_in_his_files_is_drawn_and_nothing_is_looked_up_from_it(self) -> None:
        """The report of a job was kept as the data at hand, from which the next look-up writes its search words."""
        async def day(private: bool) -> str:
            s = self.session(Page())
            asking = s.spawn(s.ask({"id": "m1", "ask": "계약서 읽어 줘", "data": {"state": "하는 중"}}))
            await asyncio.sleep(0.05)
            await s.more({"id": "m1", "data": {"result": "계좌 110-123"}, "private": private})
            await asyncio.wait_for(asking, 5)
            self.assertIn("110-123", str(s.answers[-1].data))
            return str([s.data, self.store.just])
        self.assertNotIn("110-123", asyncio.run(day(True)))
        self.assertIn("110-123", asyncio.run(day(False)))

    def test_every_entry_of_his_day_stands_on_the_screen(self) -> None:
        def entry(n: int, title: str) -> dict:
            return {"title": title, "place": "3층", "time": f"오전 {n}시", "clock": f"{n:02d}:00", "state": "지났다"}

        def day(name: str, *events: dict) -> dict:
            return {"day": name, "date": "2027-01-13", "weekday": "수요일", "events": list(events)}

        one = {"schedule": {"days": [day("오늘", entry(9, "제품 시연"), entry(10, "주간 회의"))]}}
        self.assertEqual(prompts.entries(one), ["09:00 제품 시연 (3층)", "10:00 주간 회의 (3층)"])
        week = {"schedule": {"days": [day("오늘", entry(9, "제품 시연"), entry(10, "주간 회의")), day("내일"), day("모레", entry(9, "교육"))]}}
        self.assertEqual(prompts.entries(week), ["오늘 수요일: 09:00 제품 시연, 10:00 주간 회의", "모레 수요일: 09:00 교육"])
        self.assertEqual(prompts.entries({"schedule": {"days": [day("오늘")]}}), [])
        asked = prompts.hand_prompt("오늘 일정", one, HELLO, [], "main", "0 .3 1 .5", "a clock")
        self.assertIn("09:00 제품 시연 (3층)", asked)
        self.assertNotIn("a clock", asked)

    def test_his_day_stands_there_before_anybody_has_drawn_it(self) -> None:
        """2026-12-24: she had told him his whole day before a hand had written the list; the list is exact already and waits for nobody."""
        events = [{"title": "제품 <b>시연</b>", "place": "3층", "clock": "09:00–10:00", "state": "지났다"}, {"title": "주간 회의", "clock": "14:00–15:00", "state": "아직 안 했다"}]
        asked: list[str] = []
        early: list[bool] = []
        pages: list[Page] = []

        async def speak(who):
            asked.append(name := who.id.split("-", 1)[1])
            if name == "open":
                await asyncio.sleep(0.3)
                early.append(any("주간 회의" in m.get("xml", "") for m in pages[-1].got))
            yield "".join(DRAWN)

        async def day(*days: list[dict]) -> list[str]:
            asked.clear()
            pages.append(page := Page())
            s = self.session(page)
            await asyncio.wait_for(s.spawn(s.ask({"ask": "오늘 일정", "data": {"schedule": {"days": [{"day": "오늘", "weekday": "수요일", "events": e} for e in days]}}, "private": True})), 5)
            return [m["xml"] for m in page.got if m["type"] == "cue" and cues.attr(m["xml"], "id") in ("main", "lead") and cues.attr(m["xml"], "op") != "hand"]

        with mock.patch.object(streams.models, "speak", speak):
            main, lead = asyncio.run(day(events))
            self.assertEqual([cues.attr(x, "id") for x in (main, lead)], ["main", "lead"])
            for words in ("09:00–10:00", "제품 &lt;b&gt;시연&lt;/b&gt;", "3층", "14:00–15:00", "주간 회의"):
                self.assertIn(words, main)
            self.assertEqual(early, [True], "the words above it are not waited for")
            self.assertNotIn("main", asked, "nobody writes it down once more")
            asyncio.run(day(events, events))
            self.assertIn("main", asked, "a week is composed by a hand")
        self.assertIn("stands right below", prompts.opening_prompt("오늘 일정", {"schedule": {"days": [{"events": events}]}}, HELLO))
        self.assertNotIn("stands right below", prompts.opening_prompt("날씨", {"t": 1}, HELLO))

    def test_what_a_model_calls_a_schedule_is_not_his_day(self) -> None:
        good = {"title": "회의", "clock": "09:00"}
        for named in ("내일 세 시 회의", ["회의"], {"회의": "세 시"}, {"days": "내일"}, {"days": ["내일"]}, {"days": [{"events": "회의"}]}, {"days": [{"events": [good, "회의"]}]},
                      {"days": [{"events": [{"title": "회의"}]}]}, {"days": [{"events": [good]}, "모레"]}, {"days": [{"events": [good]}, {"events": [good]}]}):
            with self.subTest(named):
                data = {"schedule": named}
                self.assertEqual((prompts.one_day(data), prompts.entries(data)), ([], []))
                self.assertIn("lead", prompts.opening_prompt("일정", data, HELLO))

    def test_a_day_with_more_than_there_is_room_for_says_how_many_are_left_out(self) -> None:
        events = [{"title": f"회의 {n}", "clock": f"{n:02d}:00", "state": "아직 안 했다"} for n in range(20)]
        cue = prompts.day_cue({"schedule": {"days": [{"events": events}]}}, "0 .3 1 .4", HELLO)  # 300 px
        shown = sum(f"회의 {n}<" in cue for n in range(20))
        self.assertGreater(shown, 8)
        self.assertIn(f"외 {20 - shown}개", cue)

    def test_what_a_model_calls_materials_is_no_picture(self) -> None:
        """2026-12-24: the mind had written the titles of videos into the data of its screen, and drawing them broke."""
        async def day() -> dict:
            s = self.session(Page())
            asking = s.spawn(s.ask({"id": "m1", "ask": "포인트 안무 알려 줘", "data": {"state": "찾는 중"}}))
            await asyncio.sleep(0.05)
            await s.more({"id": "m1", "data": {"materials": ["안무 연습 영상"], "result": "두 가지"}})
            await asyncio.wait_for(asking, 5)
            return s.answers[-1].data
        data = asyncio.run(day())
        self.assertEqual((data["result"], "materials" in data), ("두 가지", False))

    def test_what_stands_in_his_files_and_what_he_is_asked_is_not_recorded(self) -> None:
        def recorded() -> str:
            return "".join(path.read_text() for path in director.RECORDINGS.glob("*.jsonl"))

        async def day(private: bool) -> None:
            async def speak(who):
                yield "".join(DRAWN) + '<cue id="lead"><p>계좌 110-123</p></cue>'
            page = Page()
            s = self.session(page)
            with mock.patch.object(streams.models, "speak", speak):
                await asyncio.wait_for(s.spawn(s.ask({"id": "m1", "ask": "계약서", "data": {"result": "계좌 110-123"}, "private": private})), 5)
                await s.send({"type": "question", "id": "q", "text": "계좌 110-456로 보낼까요?", "buttons": []})
            self.assertIn("110-123", str(page.got))
            self.assertIn("110-456", str(page.got))
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(director, "RECORDINGS", Path(folder)):
            asyncio.run(day(True))
            self.assertNotIn("110-", recorded())
            asyncio.run(day(False))
            self.assertIn("110-123", recorded())
            self.assertNotIn("110-456", recorded())

    def test_without_a_screen_the_voice_still_gets_its_facts(self) -> None:
        async def day() -> list[dict]:
            gateway = Page()
            director.CONTROLS.add(gateway)
            await asyncio.wait_for(director.Session("fold").ask({"id": "m1", "ask": "하나", "look_up": True}), 5)
            return gateway.got
        with mock.patch.object(director, "PAGE_S", 0.05), mock.patch("lookup.look_up", lambda ask, *_: {"asked": ask, "fact": 1}):
            self.assertEqual(asyncio.run(day()), [{"type": "facts", "id": "m1", "data": {"asked": "하나", "fact": 1}, "empty": False}])

    def test_a_page_without_a_size_yet_is_not_measured(self) -> None:
        async def day() -> dict:
            async def says():
                yield json.dumps({"type": "hello", "w": 932, "h": 0})
            with mock.patch.dict(director.SESSIONS, clear=True):
                await director.page_link(says(), "new")
                return director.SESSIONS["new"].hello
        self.store.worlds = [foresight.World("k", "a", 0.0, 0.0, ["<cue>"])]
        self.assertEqual(asyncio.run(day()), {})

    def test_an_older_page_does_not_say_how_large_the_screen_is(self) -> None:
        old, new = Page(), Page()
        s = self.session(old)
        s.pages.append(new)
        asyncio.run(s.arrive(old, {"w": 10, "h": 10}))
        self.assertEqual(s.hello, HELLO)

    def test_a_page_from_before_a_restart_misses_nothing(self) -> None:
        async def day() -> list:
            page = Page()
            s = self.session(page)
            await s.send({"type": "moment"})
            await s.send({"type": "cue", "stream": "song", "xml": DRAWN[1]})
            page.got.clear()
            await s.arrive(page, {**HELLO, "have": {"song": 40, "q1": 14}})  # numbers of the server before this one
            return [m["type"] for m in page.got]
        self.assertEqual(asyncio.run(day()), ["moment", "cue"])

    def test_a_page_that_was_away_when_the_screen_was_cleared_clears_it(self) -> None:
        async def day() -> list:
            page = Page()
            s = self.session(page)
            await s.send({"type": "moment"})
            await s.send({"type": "cue", "stream": "q1", "xml": DRAWN[1]})
            had = {**HELLO, "have": dict(s.seqs), "moment": s.moment}
            s.pages.clear()
            await s.clear()
            s.pages.append(page)
            page.got.clear()
            await s.arrive(page, had)
            return [m["type"] for m in page.got]
        self.store.worlds = []
        self.assertEqual(asyncio.run(day())[0], "clear")

    def test_nothing_of_a_screen_that_is_over_reaches_the_next_one(self) -> None:
        """Her own world, a speech and a lesson are sent piece by piece, and a song may begin in between."""
        async def day(begin) -> list:
            page, s = Page(), None
            s = self.session(page)
            s.hello = HELLO
            passed, held = s._pass_on, asyncio.Event()

            async def slow(link, msg):
                if msg["type"] == "stream" and msg["id"] != "song":
                    await held.wait()
                await passed(link, msg)
            s._pass_on = slow
            older = asyncio.create_task(begin(s))
            await asyncio.sleep(0.01)
            s.leave()
            newer = asyncio.create_task(s.send({"type": "moment"}))
            await asyncio.sleep(0.01)
            held.set()
            await asyncio.gather(older, newer)
            last = max(i for i, m in enumerate(page.got) if m["type"] == "moment")
            self.assertGreater(last, 0)
            return page.got[last + 1:]

        async def lecture(s) -> None:
            one = lesson.Lecture(s, "q1", "m1")
            await one._takes_screen()
            await one._put(DRAWN[1])
        for begin in (lambda s: s.rest(foresight.World("k", "a", 0.0, 0.0, list(DRAWN))), lambda s: s.speech({"id": "s1", "to": "우리 팀", "occasion": "회식"}), lecture):
            self.assertEqual(asyncio.run(day(begin)), [])

    def test_a_late_light_leaves_velody_and_the_picture_room(self) -> None:
        async def speak(who):
            if who.id.endswith("-light"):
                await asyncio.sleep(30)
            if who.id.endswith("-open"):
                yield DRAWN[1]

        async def day(hello: dict) -> dict:
            a = streams.Answer("q1", "fake/one", "점심 뭐 먹을까?", {}, hello)
            run = asyncio.create_task(a.run())
            await asyncio.wait_for(a.told.wait(), 5)
            run.cancel()
            return a.taken
        with mock.patch.object(streams.models, "speak", speak), mock.patch.object(streams, "LIGHT_S", 0.05):
            for hello in (HELLO, {"w": 880, "h": 660}):
                with self.subTest(hello):
                    taken = asyncio.run(day(hello))
                    self.assertGreater(min(taken["velody"][2] * hello["w"], taken["velody"][3] * hello["h"]), 140)
                    boxes = [taken[n] for n in ("lead", "main", "velody")]
                    self.assertFalse(any(cues.touch(a, b) for i, a in enumerate(boxes) for b in boxes[:i]), taken)

    def test_no_model_can_raise_an_army_of_hands(self) -> None:
        async def day() -> int:
            a = streams.Answer("q1", "fake/one", "날씨", {"t": 1}, HELLO)
            await a.run()
            return len(a.hands)
        self.assertLessEqual(asyncio.run(day()), 7)


if __name__ == "__main__":
    unittest.main()
