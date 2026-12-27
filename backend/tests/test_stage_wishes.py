"""What he asks for while a song plays. 2026-12-23: "한글 번역된 가사도 추가로 보여달라고 중간에 요청했는데, 들어먹지 않았어." """
import asyncio
import json
import tempfile
import threading
import time
from pathlib import Path
from unittest import mock

from test_stage_late_lyrics import LENGTH, LateCase, checked, settle, until

import director
import foresight
import model_choice
import models
import performance
import wishes

SUNG = {0: ("I'm blinded by the lights", 5), 1: ("No, I can't sleep", 19), 2: ("마지막엔 우리말", 27), 3: ("I'm blinded by the lights!", 40), 4: ("Oh oh oh", 50)}
KOREAN = {0: "불빛에 눈이 멀 것 같아", 1: "난 잠들 수 없어", 3: "불빛에 눈이 부셔", 4: "-"}
LINES = [{"t_ms": t * 1000, "text": text} for text, t in SUNG.values()]


class WishCase(LateCase):
    def setUp(self) -> None:
        super().setUp()
        self.asked: list[tuple[str, str]] = []
        self.answer = dict(KOREAN)
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        for patch in (mock.patch.object(wishes, "FILE", Path(folder.name) / "wishes.json"),
                      mock.patch.object(models, "stream_model", self.translator), mock.patch.dict(models._resting, clear=True)):
            patch.start()
            self.addCleanup(patch.stop)

    def translator(self, model, system, user, on_text, stop, limit) -> None:
        self.asked.append((model, user))
        numbers = [int(n) for n in user.rsplit("Give the lines ", 1)[1].split(", in this order")[0].split(", ")]
        for n in numbers:
            on_text(f"{n}|{self.answer[n]}\n")

    def song(self, name: str = "song", **more) -> dict:
        return self.track(name, lyrics=checked(LINES), **more)

    async def begin(self, session, at: float = 20.0, name: str = "song") -> performance.Performance:
        """The song is on, at a position between two lines, and all that is ready has been sent."""
        self.ear.hear = self.hear
        session.perform(self.song(name))
        await settle()
        performance.clock(session, {"id": name, "t": at, "playing": True})
        await settle()
        return performance._known[name]

    async def hear(self, audio, lines, partial=False, transcribe=True, agreed=False, settle=False):
        yield {"beats": {"tempo": 120, "beats": [0.0], "downbeats": [0], "downbeatPhase": 0, "sections": [0.0], "duration": float(LENGTH), "fps": 1,
                         **{k: [0.5] * LENGTH for k in ("rms", "energy", "bass", "mid", "high", "onset", "vocal")}}}
        yield {"lines": [{"n": n, "t": float(t), "end": t + 3.0, "text": text, "chars": [t + 0.1 * i for i in range(len(text.replace(" ", "")))]}
                         for n, (text, t) in SUNG.items()], "match": 0.5, "order": 1.6, "fits": True, "took": 1.0}

    @staticmethod
    def cues(page, name: str) -> list[str]:
        return [m["xml"] for m in page.got if m["type"] == "cue" and f'id="{name}"' in m["xml"]]


class TranslationTest(WishCase):
    def test_the_line_that_is_sung_and_those_that_follow_get_their_korean(self) -> None:
        async def story(session, page):
            p = await self.begin(session)
            self.assertEqual(self.cues(page, "l1-ko"), [])
            performance.wish(session, {"translation": True})
            await until(lambda: self.cues(page, "l1-ko"))
            await settle()
            self.assertIn("난 잠들 수 없어", self.cues(page, "l1-ko")[-1])
            self.assertEqual(self.cues(page, "l2-ko"), [], "a Korean line needs none")
            self.assertIn("불빛에 눈이 부셔", self.cues(page, "l3-ko")[-1])
            self.assertEqual(p.korean[0], p.korean[3], "what is sung again reads the same again")
            self.assertEqual(self.cues(page, "l4-ko"), [], "nor do mere sounds")
            self.assertEqual(performance.attr(self.cues(page, "l1-ko")[-1], "line"), "1", "the page puts it under its line")
            (_, prompt), = self.asked
            self.assertTrue(prompt.endswith("Give the lines 1, 3, 4, 0, in this order."), "one call, first what comes next")
            self.assertIn("2|마지막엔 우리말", prompt, "with the whole song in view")
            self.assertFalse(p.task.done())
        self.play(story)

    def test_it_holds_for_the_next_song_and_the_next_session_until_he_takes_it_back(self) -> None:
        async def first(session, page):
            await self.begin(session)
            performance.wish(session, {"translation": True})
            await settle()

        async def later(session, page):
            await self.begin(session, name="second")
            await until(lambda: self.cues(page, "l1-ko"))
            await settle()
            self.assertTrue(self.cues(page, "l1-ko"))
            performance.wish(session, {"translation": False})
            await settle()
            for name in ("l1-ko", "l3-ko"):
                self.assertEqual(performance.attr(self.cues(page, name)[-1], "op"), "remove", "it goes at once, also what is still to come")

        async def last(session, page):
            await self.begin(session, name="third")
            self.assertEqual(self.cues(page, "l1-ko"), [])
        for story in (first, later, last):
            self.play(story)

    def test_every_play_is_translated_anew_and_only_once(self) -> None:
        wishes.add("fold", {"translation": True})

        async def story(session, page):
            await self.begin(session)
            await until(lambda: self.cues(page, "l1-ko"))
            await settle()
            self.assertIn("난 잠들 수 없어", self.cues(page, "l1-ko")[-1])
        self.play(story)
        self.play(story)
        self.assertEqual(len(self.asked), 2)

    def test_a_translator_that_keeps_silent_or_fails_gets_a_rival(self) -> None:
        first, second = model_choice.pool("lyrics")[:2]
        over = threading.Event()
        self.addCleanup(over.set)

        def silent(model, *rest):
            over.wait(5) if model == first else self.translator(model, *rest)

        def broken(model, *rest):
            if model == first:
                raise OSError("gone")
            self.translator(model, *rest)

        async def collect():
            return [row async for row in wishes.translate(self.song(), {}, {n: text for n, (text, _) in SUNG.items()}, 1)]
        for speak in (silent, broken):
            self.asked.clear()
            with mock.patch.object(models, "stream_model", speak), mock.patch.object(wishes, "RIVAL_S", 0.05):
                began = time.monotonic()
                self.assertEqual(asyncio.run(collect())[0], (1, "난 잠들 수 없어"))
                self.assertLess(time.monotonic() - began, 2)
            self.assertEqual([model for model, _ in self.asked], [second])


class LooksTest(WishCase):
    def described(self) -> list[str]:
        """What the writers of the space were asked."""
        return [call.args[1] for call in self.writer.call_args_list if call.args[0] == performance.song_space.JOURNEY]

    def test_larger_letters_come_at_once_and_without_a_model(self) -> None:
        async def story(session, page):
            await self.begin(session)
            asked = len(self.described())
            performance.wish(session, {"letters": "larger"})
            await settle()
            self.assertAlmostEqual(page.space()[-1]["large"], 1.4)
            self.assertEqual(page.space()[-1]["scenes"][0], page.space()[0]["scenes"][0], "in the same place")
            self.assertGreaterEqual(len(self.described()), asked)
        self.play(story)

    def test_a_wish_for_the_looks_reaches_whoever_describes_the_space(self) -> None:
        async def story(session, page):
            await self.begin(session)
            await until(self.described)
            self.assertNotIn("파란 바다", self.described()[-1])
            performance.wish(session, {"text": "배경은 파란 바다로"})
            await until(lambda: "배경은 파란 바다로" in self.described()[-1])
            self.assertIn("배경은 파란 바다로", self.described()[-1])
        self.play(story)

    def test_wishes_add_up_until_one_sentence_takes_them_back(self) -> None:
        for wish in ({"letters": "larger"}, {"text": "배경은 어둡게", "color": "#ff8fc7"}, {"letters": "smaller", "translation": True}):
            wanted, cannot = wishes.add("fold", wish)
            self.assertEqual(cannot, [])
        self.assertEqual((wanted["looks"], round(wanted["size"], 2), wanted["color"], wanted["translation"]), (["배경은 어둡게"], 0.98, "#ff8fc7", True))
        self.assertEqual(wishes.of("other"), wishes.USUAL)
        self.assertEqual(wishes.add("fold", {"usual": True}), (wishes.USUAL, []))
        self.assertEqual(wishes.of("fold"), wishes.USUAL)

    def test_one_thing_as_usual_leaves_the_others(self) -> None:
        wishes.add("fold", {"letters": "larger", "color": "#ff8fc7", "translation": True, "text": "배경은 어둡게"})
        self.assertEqual(wishes.add("fold", {"letters": "usual"})[0], {"translation": True, "looks": ["배경은 어둡게"], "size": 1.0, "color": "#ff8fc7"})
        self.assertIsNone(wishes.add("fold", {"color": "usual"})[0]["color"])
        self.assertIs(wishes.add("fold", {"translation": "usual"})[0]["translation"], False)

    def test_what_is_the_largest_already_is_said_and_does_not_follow_him_for_ever(self) -> None:
        for letters, size, tried in (("larger", 1.9, [False, False, True, True]), ("smaller", 0.6, [False, False, True, True])):
            wishes.add("fold", {"usual": True})
            told = [bool(wishes.add("fold", {"letters": letters})[1]) for _ in range(4)]
            self.assertEqual(told, tried)
            self.assertEqual(wishes.of("fold")["size"], size)
            with mock.patch.object(wishes.time, "time", return_value=time.time() + wishes.TRIED_S + 1):
                self.assertEqual(wishes.of("fold")["size"], 1.0)
        wishes.add("fold", {"usual": True})
        wishes.add("fold", {"letters": "larger"})
        with mock.patch.object(wishes.time, "time", return_value=time.time() + wishes.TRIED_S + 1):
            self.assertEqual(wishes.of("fold")["size"], 1.4, "a size he has chosen stays")

    def test_what_stands_in_his_way_is_away_for_this_song_only(self) -> None:
        async def story(session, page):
            p = await self.begin(session)
            p.along = p.invited = {"from": 40.0}
            with mock.patch.object(session, "tell", mock.AsyncMock()) as gateway:
                self.assertEqual(performance.wish(session, {"away": ["velody"]}), [])
                await settle()
                self.assertEqual((page.space()[-1]["away"], p.along), (["velody"], None), "nor does she ask him to sing")
                gateway.assert_awaited_once_with({"type": "sing", "device": "fold", "track_id": ""})
                performance.wish(session, {"away": ["letters"]})
                performance.wish(session, {"back": ["velody"]})
                await settle()
                self.assertEqual(page.space()[-1]["away"], ["letters"])
            session.perform(self.song("second"))
            await settle()
            self.assertEqual(page.space()[-1]["away"], [])
            self.assertEqual(wishes.of("fold"), wishes.USUAL)
        self.play(story)

    def test_without_a_stage_he_hears_that_nothing_is_to_be_seen_of_it(self) -> None:
        async def story(session, page):
            self.assertTrue(performance.wish(session, {"away": ["velody"]}))
            self.assertEqual(session.away, {})
        self.play(story)

    def test_the_colour_of_the_words_changes_at_once(self) -> None:
        async def story(session, page):
            await self.begin(session)
            performance.wish(session, {"color": "#ffe14d"})
            coloured = lambda: [performance.attr(self.cues(page, name)[-1], "color") for name in ("l1", "l3")]
            await until(lambda: coloured() == ["#ffe14d"] * 2)
            self.assertEqual(coloured(), ["#ffe14d"] * 2)
        self.play(story)

    def test_the_gateways_message_reaches_the_performance_and_is_answered(self) -> None:
        said = []

        class Link:
            def __aiter__(self):
                return self.rows()

            async def rows(self):
                yield json.dumps({"type": "wish", "id": "w1", "device": "fold", "wish": {"translation": True, "letters": "larger"}})

            async def send(self, text):
                said.append(json.loads(text))
        with mock.patch.dict(director.SESSIONS, clear=True):
            asyncio.run(director.control_link(Link()))
        self.assertEqual(wishes.of("fold"), {"translation": True, "looks": [], "size": 1.4, "color": None})
        self.assertEqual((said[0]["type"], said[0]["id"], len(said[0]["data"]["cannot"])), ("facts", "w1", 1), "no song is on the stage")


class ClearTest(WishCase):
    """2026-12-24: he had the screen cleared, and what he had tried before was back with the next song."""

    @staticmethod
    async def ask_to_clear(session, song: bool) -> None:
        class Link:
            def __aiter__(self):
                return self.rows()

            async def rows(self):
                yield json.dumps({"type": "clear", "device": "fold", "anew": True, "song": song})
        with mock.patch.dict(director.SESSIONS, {"fold": session}):
            await director.control_link(Link())
        await settle()

    def test_the_stage_of_the_song_that_plays_is_set_up_anew(self) -> None:
        async def story(session, page):
            p = await self.begin(session)
            performance.wish(session, {"letters": "larger", "text": "배경은 어둡게", "away": ["velody"], "translation": True})
            await settle()
            page.got.clear()
            await self.ask_to_clear(session, True)
            self.assertEqual([m["type"] for m in page.got][:2], ["clear", "moment"])
            self.assertFalse(p.task.done(), "the song goes on")
            self.assertIs(session.play.done(), False)
            usual = lambda: (page.space()[-1]["large"], page.space()[-1]["away"])
            await until(lambda: usual() == (1.0, []))  # what stood before comes first, then what is new
            self.assertEqual(usual(), (1.0, []))
            self.assertTrue(page.known() and self.cues(page, "l3"), "with all its lines")
            self.assertEqual(wishes.of("fold"), {**wishes.USUAL, "translation": True})
        self.play(story)

    def test_without_music_the_song_goes_too(self) -> None:
        async def story(session, page):
            await self.begin(session)
            await self.ask_to_clear(session, False)
            self.assertEqual((page.got[-1]["type"], session.board, session.play), ("clear", {}, None))
        self.play(story)

    def test_a_song_that_begins_while_the_screen_is_cleared_is_not_covered_by_her_world(self) -> None:
        """2026-12-24: he cleared the screen and asked for a song at once; her resting world was drawn over its stage."""
        async def story(session, page):
            world = foresight.World("k", "a", 0.0, 0.0, ['<cue id="world" layer="back" place="full"><div></div></cue>'])
            session.world = lambda: world
            away = session.table.away

            async def meanwhile(*a, **k):
                session.perform(self.song("second"))
                return await away(*a, **k)
            session.table.away = meanwhile
            await session.clear()
            await settle()
            self.assertEqual([m for m in page.got if m.get("stream") == "rest"], [])
        self.play(story)

    def test_nothing_that_was_on_its_way_comes_after_it(self) -> None:
        async def story(session, page):
            p = await self.begin(session)
            await session.clear()
            page.got.clear()
            await p._send({"type": "cue", "stream": "song", "xml": '<cue id="l9">spät</cue>'})
            self.assertEqual((page.got, session.board), ([], {}))
        self.play(story)
