"""What he asks for while a song plays. 2026-12-23: "한글 번역된 가사도 추가로 보여달라고 중간에 요청했는데, 들어먹지 않았어." """
import asyncio
import json
import threading
import time
from unittest import mock

from test_stage_late_lyrics import LENGTH, LateCase, checked, settle, until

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
            performance.wish(session, True, None)
            await settle()

        async def later(session, page):
            await self.begin(session, name="second")
            await until(lambda: self.cues(page, "l1-ko"))
            await settle()
            self.assertTrue(self.cues(page, "l1-ko"))
            performance.wish(session, False, None)
            await settle()
            for name in ("l1-ko", "l3-ko"):
                self.assertEqual(performance.attr(self.cues(page, name)[-1], "op"), "remove", "it goes at once, also what is still to come")

        async def last(session, page):
            await self.begin(session, name="third")
            self.assertEqual(self.cues(page, "l1-ko"), [])
        for story in (first, later, last):
            self.play(story)

    def test_a_song_is_translated_once(self) -> None:
        wishes.add("fold", translation=True)

        async def story(session, page):
            await self.begin(session)
            await until(lambda: self.cues(page, "l1-ko"))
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
    def described(self) -> list[str]:
        """What the writers of the space were asked."""
        return [call.args[1] for call in self.writer.call_args_list if call.args[0] == performance.song_space.JOURNEY]

    def test_larger_letters_come_at_once_and_without_a_model(self) -> None:
        async def story(session, page):
            await self.begin(session)
            asked = len(self.described())
            performance.wish(session, None, "글자 더 크게 해 줘")
            await settle()
            self.assertAlmostEqual(page.space()[-1]["large"], 1.4)
            self.assertEqual(page.space()[-1]["scenes"][0], page.space()[0]["scenes"][0], "in the same place")
            self.assertGreaterEqual(len(self.described()), asked)
        self.play(story)

    def test_a_wish_for_the_looks_reaches_whoever_describes_the_space(self) -> None:
        async def story(session, page):
            await self.begin(session)
            self.assertNotIn("파란 바다", self.described()[-1])
            performance.wish(session, None, "배경은 파란 바다로")
            await settle()
            self.assertIn("배경은 파란 바다로", self.described()[-1])
        self.play(story)

    def test_wishes_add_up_until_an_empty_one_takes_them_back(self) -> None:
        for text in ("글자 더 크게", "배경은 어둡게", "글자 좀 작게"):
            wanted = wishes.add("fold", text=text)
        self.assertEqual((wanted["looks"], round(wanted["size"], 2)), (["글자 더 크게", "배경은 어둡게", "글자 좀 작게"], 0.98))
        self.assertEqual(wishes.of("other")["looks"], [])
        self.assertEqual(wishes.add("fold", text=""), {"translation": False, "looks": [], "size": 1.0, "color": None})

    def test_the_colour_of_the_words_changes_at_once(self) -> None:
        async def story(session, page):
            await self.begin(session)
            performance.wish(session, None, "가사를 노란색으로 해 줘")
            await settle()
            for name in ("l1", "l3"):
                self.assertEqual(performance.attr(self.cues(page, name)[-1], "color"), "#ffe14d")
        self.play(story)
        self.assertEqual(wishes.colored("배경은 파란 바다로, 글자는 분홍색"), "#ff8fc7")
        self.assertIsNone(wishes.colored("글자는 그대로, 배경은 파란색"))

    def test_the_gateways_message_reaches_the_performance(self) -> None:
        import director

        class Link:
            def __aiter__(self):
                return self.rows()

            async def rows(self):
                yield json.dumps({"type": "wish", "device": "fold", "translation": True, "text": "글자 더 크게"})
        asyncio.run(director.control_link(Link()))
        self.assertEqual(wishes.of("fold"), {"translation": True, "looks": ["글자 더 크게"], "size": 1.4, "color": None})
