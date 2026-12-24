"""What he asks for while a song plays. 2026-12-23: "한글 번역된 가사도 추가로 보여달라고 중간에 요청했는데, 들어먹지 않았어." """
import asyncio
import json
import threading
import time
from unittest import mock

from test_stage_late_lyrics import LENGTH, LateCase, checked, settle

import model_choice
import models
import performance
import songs
import wishes

SUNG = {0: ("I'm blinded by the lights", 5), 1: ("No, I can't sleep", 19), 2: ("마지막엔 우리말", 27), 3: ("I'm blinded by the lights!", 40), 4: ("Oh oh oh", 50)}
KOREAN = {0: "불빛에 눈이 멀 것 같아", 1: "난 잠들 수 없어", 3: "불빛에 눈이 부셔", 4: "-"}
LINES = [{"t_ms": t * 1000, "text": text} for text, t in SUNG.values()]


class WishCase(LateCase):
    def setUp(self) -> None:
        super().setUp()
        self.asked: list[tuple[str, str]] = []
        self.answer = dict(KOREAN)
        for patch in (mock.patch.object(wishes, "FILE", songs.HEARD.parent / "wishes.json"), mock.patch.object(wishes, "TRANSLATED", songs.HEARD.parent / "ko"),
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

    async def hear(self, audio, lines, partial=False, transcribe=True):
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
            performance.wish(session, True, None)
            await asyncio.sleep(0.05)
            await settle()
            self.assertIn("난 잠들 수 없어", self.cues(page, "l1-ko")[-1])
            self.assertEqual(self.cues(page, "l0-ko"), [], "what is past stays past")
            self.assertEqual(self.cues(page, "l2-ko"), [], "a Korean line needs none")
            self.assertIn("불빛에 눈이 부셔", self.cues(page, "l3-ko")[-1])
            self.assertEqual(p.korean[0], p.korean[3], "what is sung again reads the same again")
            self.assertEqual(self.cues(page, "l4-ko"), [], "nor do mere sounds")
            line, korean = (performance.box(performance.attr(self.cues(page, name)[-1], "place")) for name in ("l1", "l1-ko"))
            self.assertTrue(performance._apart(line, korean))
            self.assertLess(korean[3], line[3] / 2, "the original stays the main thing")
            self.assertEqual(performance.attr(self.cues(page, "l1-ko")[-1], "until"), performance.attr(self.cues(page, "l1")[-1], "until"))
            (_, prompt), = self.asked
            self.assertTrue(prompt.endswith("Give the lines 1, 3, 4, 0, in this order."), "one call, first what comes next")
            self.assertIn("2|마지막엔 우리말", prompt, "with the whole song in view")
            self.assertFalse(p.task.done())
        self.play(story)

    def test_it_holds_for_the_next_song_and_the_next_session_until_he_takes_it_back(self) -> None:
        async def first(session, page):
            await self.begin(session)
            performance.wish(session, True, None)
            await settle()

        async def later(session, page):
            await self.begin(session, name="second")
            await asyncio.sleep(0.05)
            await settle()
            self.assertTrue(self.cues(page, "l1-ko"))
            performance.wish(session, False, None)
            await settle()
            self.assertNotIn("<p", self.cues(page, "l1-ko")[-1], "it goes at once")
            self.assertNotIn("<p", self.cues(page, "l3-ko")[-1], "also what waits for its time on the page")

        async def last(session, page):
            await self.begin(session, name="third")
            self.assertEqual(self.cues(page, "l1-ko"), [])
        for story in (first, later, last):
            self.play(story)

    def test_a_song_is_translated_once(self) -> None:
        wishes.add("fold", translation=True)

        async def story(session, page):
            await self.begin(session)
            await asyncio.sleep(0.05)
            await settle()
            self.assertIn("난 잠들 수 없어", self.cues(page, "l1-ko")[-1])
        self.play(story)
        self.play(story)
        self.assertEqual(len(self.asked), 1)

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
            with mock.patch.object(models, "stream_model", speak), mock.patch.object(wishes, "RIVAL_S", 0.05), \
                    mock.patch.object(wishes, "TRANSLATED", songs.HEARD.parent / speak.__name__):
                began = time.monotonic()
                self.assertEqual(asyncio.run(collect())[0], (1, "난 잠들 수 없어"))
                self.assertLess(time.monotonic() - began, 2)
            self.assertEqual([model for model, _ in self.asked], [second])


class LooksTest(WishCase):
    def test_larger_letters_come_at_once_and_without_a_model(self) -> None:
        async def story(session, page):
            p = await self.begin(session)
            before, prompts = performance.box(performance.attr(self.cues(page, "l3")[-1], "place")), len(p.prompts)
            performance.wish(session, None, "글자 더 크게 해 줘")
            await settle()
            for name in ("l1", "l3"):  # on the screen, and still to come
                after = performance.box(performance.attr(self.cues(page, name)[-1], "place"))
                self.assertGreater(after[3], before[3] * 1.2)
            self.assertEqual(performance.attr(self.cues(page, "l3")[-1], "at"), performance.attr(self.cues(page, "l3")[0], "at"), "it takes the place of the other")
            self.assertEqual(len(p.prompts), prompts)
        self.play(story)

    def test_what_is_still_to_come_is_made_anew_and_what_is_on_the_screen_stays(self) -> None:
        async def story(session, page):
            p = await self.begin(session)
            performance.wish(session, None, "배경은 파란 바다로")
            before = {name: len(self.cues(page, name)) for name in ("l1", "l3")}
            count = len(p.prompts)
            await settle()
            made = {name for name, _ in p.prompts[count:]}
            self.assertIn("l3", made)
            self.assertNotIn("l1", made)
            self.assertEqual((len(self.cues(page, "l1")), len(self.cues(page, "l3"))), (before["l1"], before["l3"] + 1))
        self.play(story)

    def test_every_hand_hears_of_it(self) -> None:
        wishes.add("fold", text="글자는 노란색으로")
        prompts = []

        class Told(Exception):
            pass

        def stream(sid, model, prompt, *rest, **more):
            prompts.append(prompt)
            raise Told
        self.read.stop()

        async def story():
            p = performance.Performance(self.song(), {"device": "fold"}, "test/model")
            with mock.patch.object(performance, "Stream", stream), self.assertRaises(Told):
                await anext(p._read("l0", "Write this line.", 0, "test/model"))
            performance._forget(p)
        asyncio.run(story())
        self.assertRegex(prompts[0], r"(?s)Write this line\..*asked for this.*글자는 노란색으로")

    def test_a_line_that_is_not_made_anew_in_time_comes_as_it_was(self) -> None:
        async def story(session, page):
            p = await self.begin(session, at=20.0)
            old = p.pieces["l", 3]

            async def never(self, *args):
                await asyncio.sleep(60)
                yield ""
            with mock.patch.object(performance.Performance, "_read", never):
                performance.wish(session, None, "배경은 파란 바다로")
                await settle()
                self.assertIsNot(p.pieces["l", 3], old)
                performance.clock(session, {"id": "song", "t": 39.0, "playing": True})
                await settle()
                self.assertIs(p.pieces["l", 3], old)
                self.assertTrue(old.sent and old.written)
        self.play(story)

    def test_wishes_add_up_until_an_empty_one_takes_them_back(self) -> None:
        for text in ("글자 더 크게", "배경은 어둡게", "글자 좀 작게"):
            wanted = wishes.add("fold", text=text)
        self.assertEqual((wanted["looks"], round(wanted["size"], 2)), (["글자 더 크게", "배경은 어둡게", "글자 좀 작게"], 0.98))
        self.assertEqual(wishes.of("other")["looks"], [])
        self.assertEqual(wishes.add("fold", text=""), {"translation": False, "looks": [], "size": 1.0, "color": None})

    def test_the_colour_of_the_words_changes_at_once(self) -> None:
        async def story(session, page):
            p = await self.begin(session)
            prompts = len(p.prompts)
            performance.wish(session, None, "가사를 노란색으로 해 줘")
            await settle()
            for name in ("l1", "l3"):
                self.assertIn(".u{color:#ffe14d!important", self.cues(page, name)[-1])
            self.assertEqual(len(p.prompts), prompts)
        self.play(story)
        self.assertEqual(wishes.colored("배경은 파란 바다로, 글자는 분홍색"), "#ff8fc7")
        self.assertIsNone(wishes.colored("글자는 그대로, 배경은 파란색"))

    def test_only_a_wish_about_nothing_but_size_or_colour_needs_no_model(self) -> None:
        for text, only in (("글자 더 크게", True), ("가사 글씨 좀 작게 해줘", True), ("글자 크게 하고 노란색으로", True),
                           ("글씨 더 크게, 빨간색으로 바꿔 줘", True), ("가사를 둥글게", False), ("배경을 크게", False), ("더 신나게", False)):
            self.assertEqual(wishes.at_once(text), only, text)

    def test_the_gateways_message_reaches_the_performance(self) -> None:
        import director

        class Link:
            def __aiter__(self):
                return self.rows()

            async def rows(self):
                yield json.dumps({"type": "wish", "device": "fold", "translation": True, "text": "글자 더 크게"})
        asyncio.run(director.control_link(Link()))
        self.assertEqual(wishes.of("fold"), {"translation": True, "looks": ["글자 더 크게"], "size": 1.4, "color": None})
