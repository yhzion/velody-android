"""Her voice in a lesson, on a real phone link with the real gateway: the stage hears of every sentence when it sounds."""

import asyncio
import unittest

from test_gateway_faults import FaultCase, tone

import handover
import teaching

STEPS = [{"n": 10, "say": "여기 삼각형이 있어요."}, {"n": 20, "say": "넓이는 얼마일까요?", "ask": ["6", "12"]}, {"n": 30, "say": "그래서 6이에요."}]


class TeachingTest(FaultCase):
    async def asyncSetUp(self):
        await super().asyncSetUp()
        self.stage = self.actions.stage
        self.link = await self.phone()
        self.lesson = teaching.Teaching(self.actions, self.session())
        self.actions.lessons["fold"] = self.lesson
        self.addAsyncCleanup(self.link.drop)

    async def prepared(self, *steps):
        """The lesson as it is when the stage has sent it."""
        preparing = asyncio.create_task(self.lesson.prepare("삼각형의 넓이", "잠깐 준비할게요."))
        await self.until(lambda: self.lesson.moment)
        self.actions.on_lesson({"type": "lesson", "id": self.lesson.moment, "steps": list(steps)})
        self.assertEqual(await asyncio.wait_for(preparing, 3), "")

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
            await asyncio.sleep(0.3)
            self.assertEqual((self.link.said(), self.stage.sent), ([], []))
            if goes_on:
                handed.withdraw()
                await asyncio.wait({asking}, timeout=2)
                await asyncio.sleep(0.1)
                self.assertEqual((self.link.said(), self.stage.sent), ([], []), "he went on: it was never announced")
        handed.settle()
        await self.until(lambda: self.stage.of("teach") and self.link.said())
        self.assertEqual(self.link.said(), ["삼각형 넓이, 설명을 준비할게요."])
        self.assertEqual(self.stage.of("show"), [], "the stage looks it up for the lesson itself")
        asking.cancel()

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
        await asyncio.sleep(0.15)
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
