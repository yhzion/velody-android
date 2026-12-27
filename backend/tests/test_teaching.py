"""Her voice in a lesson, on a real phone link with the real gateway: the stage hears of every sentence when it sounds."""

import asyncio
import unittest
from unittest import mock

from test_gateway_faults import FaultCase, tone

import handover
import teaching
from waits import settled

STEPS = [{"n": 10, "say": "여기 삼각형이 있어요."}, {"n": 20, "say": "넓이는 얼마일까요?", "ask": ["6", "12"]}, {"n": 30, "say": "그래서 6이에요."}]


class TeachingTest(FaultCase):
    async def asyncSetUp(self):
        await super().asyncSetUp()
        self.stage = self.actions.stage
        put_up = self.stage.begin

        def begin(moment):  # the board goes up as long as there is a stage
            put_up(moment)
            if self.stage.connected:
                self.actions.on_lesson({"type": "lesson", "id": moment, "began": True})

        self.stage.begin = begin
        for patch in (mock.patch.object(teaching, "SETTLES_S", 0.01), mock.patch.object(teaching, "BEGIN_S", 0.2)):
            patch.start()
            self.addCleanup(patch.stop)
        self.link = await self.phone()
        self.lesson = teaching.Teaching(self.actions, self.session())
        self.actions.lessons.append(self.lesson)
        self.addAsyncCleanup(self.link.drop)

    async def prepared(self, *steps):
        """The lesson as it is when the stage has sent it."""
        preparing = asyncio.create_task(self.lesson.prepare("삼각형의 넓이", "잠깐 준비할게요."))
        await self.until(lambda: self.lesson.moment)
        self.actions.on_lesson({"type": "lesson", "id": self.lesson.moment, "steps": list(steps)})
        self.assertEqual(await asyncio.wait_for(preparing, 3), "")

    async def ready(self, lesson, **more):
        await self.until(lambda: lesson.moment)
        self.actions.on_lesson({"type": "lesson", "id": lesson.moment, "key": "k1", "title": "넓이", "watched": True, "steps": [STEPS[0], STEPS[2]], **more})

    async def asks(self, **plan):
        """He asks for an explanation, as the mind reads it."""
        self.mind(template="explain", **plan)
        await self.link.send(type="say", text="삼각형 넓이 알려줘")

    def told(self):
        return [n for _, n, *_ in self.stage.of("saying")]

    async def test_the_board_hears_of_each_sentence_when_it_sounds_and_his_answer_is_taken_up(self):
        await self.prepared(*STEPS)
        playing = asyncio.create_task(self.lesson.play())
        await self.until(lambda: self.link.questions())
        self.assertEqual(self.told(), [10, 20], "nothing of the step after the question")
        await self.press(self.link, "12")
        await self.until(lambda: self.stage.of("answered"))
        self.assertEqual(self.stage.of("answered")[0][1:], (20, "12"))
        self.actions.on_lesson({"type": "lesson", "id": self.lesson.moment, "heard": 20, "verdict": "wrong", "steps": [{"n": 22, "say": "반으로 나눠 보세요."}]})
        await self.until(lambda: len([q for q in self.link.questions() if not q.get("done")]) == 2)
        await self.press(self.link, "6")
        await self.until(lambda: len(self.stage.of("answered")) == 2)
        self.actions.on_lesson({"type": "lesson", "id": self.lesson.moment, "heard": 20, "verdict": "right", "steps": [{"n": 21, "say": "맞아요, 6이에요."}]})
        await asyncio.wait_for(playing, 5)
        self.assertEqual(self.told(), [10, 20, 22, 21, 30])
        self.assertEqual(self.link.said(), ["여기 삼각형이 있어요.", "넓이는 얼마일까요?", "반으로 나눠 보세요.", "맞아요, 6이에요.", "그래서 6이에요."])

    async def test_nothing_is_muted_said_or_looked_up_before_his_sentence_is_over(self):
        self.stage.sent.clear()
        self.mind(template="explain", facts=[{"tool": "look_up", "args": {"question": "삼각형의 넓이"}}], wait="삼각형 넓이, 설명을 준비할게요.")
        handed = handover.Handed("삼각형 넓이 알려줘", 0.0)
        session = self.session()

        async def request():
            handed.enter()
            await self.actions.on_user_text(session, handed.text)
        for goes_on in (True, False):
            handed = handover.Handed("삼각형 넓이 알려줘", 0.0)
            asking = asyncio.create_task(request())
            await settled(0.3)
            self.assertEqual((self.link.said(), self.stage.sent), ([], []))
            if goes_on:
                handed.withdraw()
                await asyncio.wait({asking}, timeout=2)
                await settled(0.1)
                self.assertEqual((self.link.said(), self.stage.sent), ([], []), "he went on: it was never announced")
        handed.settle()
        await self.until(lambda: self.stage.of("teach") and self.link.said())
        self.assertEqual(self.link.said(), [f"삼각형 넓이, 설명을 준비할게요. {teaching.LASTS} {teaching.BUSY}"])
        self.assertEqual(self.stage.of("show"), [], "the stage looks it up for the lesson itself")
        asking.cancel()

    async def test_it_is_prepared_beside_the_talk_and_begins_when_he_has_only_waited(self):
        await self.asks(facts=[{"tool": "look_up", "args": {"question": "삼각형의 넓이"}}], wait="넓이, 설명을 준비할게요.")
        await self.until(lambda: self.link.said() and self.actions.lessons[-1].preparing)
        await self.until(lambda: not self.session().busy_actions)
        self.assertFalse(self.session().busy_actions, "the talk is open meanwhile")
        lesson = self.actions.lessons[-1]
        await self.until(lambda: not self.session()._speak_lock.locked())
        await self.ready(lesson)
        await self.until(lambda: self.told() == [10, 30])
        self.assertEqual(self.stage.of("begin"), [(lesson.moment,)])
        self.assertEqual(self.link.questions(), [])
        self.assertEqual(self.actions.state["lessons"][-1]["key"], "k1")

    async def test_when_he_has_talked_meanwhile_it_waits_for_a_touch(self):
        await self.asks(facts=[{"tool": "look_up", "args": {"question": "삼각형의 넓이"}}], wait="넓이, 설명을 준비할게요.")
        await self.until(lambda: self.link.said() and self.actions.lessons[-1].preparing)
        lesson = self.actions.lessons[-1]
        self.mind(template="time", say="세 시예요.")
        await self.link.send(type="say", text="지금 몇 시야?")
        await self.until(lambda: "세 시예요." in " ".join(self.link.said()))
        self.assertTrue(lesson.preparing, "another question is answered and does not end it")
        await self.ready(lesson)
        await self.until(lambda: self.link.questions())
        self.assertEqual(self.told(), [], "it does not start into his talk")
        await self.press(self.link, teaching.START["answer"])
        await self.until(lambda: self.told() == [10, 30])
        self.assertEqual(self.told(), [10, 30])

    async def test_a_lesson_he_has_had_begins_at_once_and_nobody_says_it_is_prepared(self):
        self.actions.state["lessons"] = [{"key": "k1", "title": "넓이", "ask": "삼각형의 넓이", "day": "2026-12-23"}]
        self.stage.sent.clear()
        await self.asks(kept=1)
        await self.until(lambda: self.stage.of("teach"))
        self.assertEqual(self.stage.of("teach")[0][3:], ("k1", ""))
        await self.ready(self.actions.lessons[-1])
        await self.until(lambda: len(self.link.said()) == 2)
        self.assertEqual(self.link.said(), [STEPS[0]["say"], STEPS[2]["say"]])

    async def test_a_lesson_the_stage_has_no_more_is_made_anew(self):
        self.actions.state["lessons"] = [{"key": "k1", "title": "넓이", "ask": "삼각형의 넓이", "day": "2026-12-23"}]
        self.stage.sent.clear()
        await self.asks(kept=1)
        await self.until(lambda: self.stage.of("teach"))
        self.actions.on_lesson({"type": "lesson", "id": self.actions.lessons[-1].moment, "gone": "k1"})
        await self.until(lambda: len(self.stage.of("teach")) == 2 and self.link.said())
        self.assertEqual(self.stage.of("teach")[1][1], "삼각형의 넓이")
        self.assertEqual(self.actions.state["lessons"], [])
        self.assertIn(teaching.LASTS, self.link.said()[0])

    async def test_in_another_way_is_a_new_lesson_that_knows_the_old_one(self):
        self.actions.state["lessons"] = [{"key": "k1", "title": "넓이", "ask": "삼각형의 넓이", "day": "2026-12-23"}]
        self.stage.sent.clear()
        await self.asks(kept=1, anew=True, facts=[{"tool": "look_up", "args": {"question": "삼각형의 넓이"}}], wait="다른 방식으로 준비할게요.")
        await self.until(lambda: self.stage.of("teach") and self.link.said())
        self.assertEqual(self.stage.of("teach")[0][3:], ("", "k1"))
        self.assertIn("다른 방식으로 준비할게요.", self.link.said()[0])

    async def test_she_says_how_far_it_is_but_not_into_his_talk(self):
        with mock.patch.object(teaching, "WORD_S", 0.1), mock.patch.object(teaching, "CALM_S", 0.0):
            preparing = asyncio.create_task(self.lesson.prepare("삼각형의 넓이", "준비할게요."))
            await self.until(lambda: self.lesson.moment)
            self.session().context["working"] = ["a request of his"]
            self.actions.on_lesson({"type": "lesson", "id": self.lesson.moment, "news": "writing", "say": "설명을 쓰고 있어요."})
            await asyncio.sleep(1.4)
            self.assertEqual(self.link.said(), [])
            self.session().context["working"] = []
            await self.until(lambda: self.link.said())
            await asyncio.sleep(2.2)
            self.assertEqual(self.link.said(), ["설명을 쓰고 있어요."], "once for each thing she does")
            preparing.cancel()

    async def test_when_he_speaks_into_it_she_stops_and_the_board_is_completed(self):
        self.clip_s = 2.0
        await self.prepared(STEPS[0], STEPS[2])
        playing = asyncio.create_task(self.lesson.play())
        await self.until(lambda: self.link.voice_s > 0.6)
        self.heard = ["잠깐만 기다려 봐"]
        await self.link.sound(tone(1.2, 0.3))
        await self.link.sound(tone(0.8, 0.0))
        await asyncio.wait_for(playing, 6)
        self.assertEqual(self.told(), [10], "the next step has not begun")
        self.assertEqual(len(self.stage.of("said")), 1)
        self.assertEqual(self.lesson.at, 0, "the step he spoke into is told again when he comes back")

    async def test_when_he_says_stop_to_the_question_she_does_not_go_on(self):
        await self.prepared(*STEPS)
        playing = asyncio.create_task(self.lesson.play())
        await self.until(lambda: self.link.questions())
        await self.link.send(type="say", text="그만")
        await self.session().end_question(None)
        await asyncio.wait_for(playing, 3)
        self.assertEqual(self.told(), [10, 20])

    async def test_without_the_stage_the_voice_goes_on(self):
        await self.prepared(*STEPS)
        self.stage.connected = False
        playing = asyncio.create_task(self.lesson.play())
        await self.until(lambda: self.link.questions())
        await self.press(self.link, "6")  # nobody takes it up
        await asyncio.wait_for(playing, 6)
        self.assertEqual(self.link.said()[-1], "그래서 6이에요.")

    async def test_without_a_stage_there_is_no_lesson_but_an_answer(self):
        self.stage.connected = False
        self.assertIsNone(await self.lesson.prepare("삼각형의 넓이", "잠깐 준비할게요."))

    async def test_without_synthesis_every_step_still_appears(self):
        async def down(text):
            raise RuntimeError("tts down")

        self.deps.synthesize = down
        await self.prepared(STEPS[0], STEPS[2])
        await asyncio.wait_for(self.lesson.play(), 8)
        self.assertEqual(self.told(), [10, 30])
        self.assertEqual(self.link.said(), [], "nobody says it in other words")

    async def test_he_stops_it_and_goes_on_where_it_was(self):
        self.clip_s = 1.0
        await self.prepared(STEPS[0], STEPS[2])
        playing = asyncio.create_task(self.lesson.play())
        await self.until(lambda: self.told() == [10])
        self.actions.on_lesson({"type": "steer", "id": self.lesson.moment, "do": "pause"})
        await asyncio.wait_for(playing, 3)
        await settled(0.15)
        self.assertEqual(self.told(), [10])
        self.actions.on_lesson({"type": "steer", "id": self.lesson.moment, "do": "pause"})
        await self.until(lambda: self.told() == [10, 10, 30])
        self.assertEqual(self.told(), [10, 10, 30])

    async def test_something_else_on_the_screen_ends_it(self):
        self.clip_s = 1.5
        await self.prepared(STEPS[0], STEPS[2])
        playing = asyncio.create_task(self.lesson.play())
        await self.until(lambda: self.told() == [10])
        self.actions.on_lesson({"type": "lesson", "id": self.lesson.moment, "dropped": True})
        await asyncio.wait_for(playing, 3)
        self.assertEqual(self.told(), [10])


if __name__ == "__main__":
    unittest.main()
