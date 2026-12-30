"""An order that is put to him, on a real phone link: its buttons are there when her voice begins with it, a press silences her, and words count once he
has heard it. Until 2026-12-24 a "응" to what she had said before ran an order that he had not heard."""

import asyncio
import sys
import time
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import numpy as np

import actions
import side_talk
import teaching
import voice_gateway
from test_actions import FakeAgent
from test_gateway_faults import FRAME_SAMPLES, SAMPLE_RATE, FaultCase, f32_to_pcm16, tone
from waits import settled

ORDER, FINAL = "빌드 탭에 테스트 돌리라고 해", "빌드 탭에 로그 지우라고 해"


def put(order):
    return f"'{order}' 이렇게 할까요?"


class QuestionFirstTest(FaultCase):
    clip_s = 2.0

    async def begin(self, mode="continuous"):
        self.actions.agent, self.done = FakeAgent(takes_s=60), []
        phone = await self.phone(mode)
        self.mind(template="approve", action={"target": "pending"}, say="네, 그렇게 할게요.")
        return phone, self.session()

    async def run_it(self, phone, order, agreed, proof=None):
        self.done.append(order)

    def puts(self, session, *orders):
        """The orders are put to him, one after the other."""
        turns = [actions.Turn(turns=[], heard=order, words="", ask=order) for order in orders]
        self.putting = asyncio.create_task(self.actions.put(session, [(turn, self.actions.own(session, turn, turn.ask, self.run_it, "order")) for turn in turns]))

    async def asked(self, order, mode="continuous"):
        """Until she reads it aloud."""
        phone, session = await self.begin(mode)
        self.puts(session, order)
        await self.until(lambda: phone.voice_s > 0.2)
        return phone, session

    async def says(self, phone, text):
        """At the pace of a microphone."""
        self.heard = [text]
        audio = np.concatenate([tone(0.6, 0.3), tone(1.4, 0.0)])
        for at in range(0, len(audio) - FRAME_SAMPLES + 1, FRAME_SAMPLES):
            await phone.ws.send(f32_to_pcm16(audio[at:at + FRAME_SAMPLES]))
            await asyncio.sleep(FRAME_SAMPLES / SAMPLE_RATE)

    def up(self, phone):
        return [e["text"] for e in phone.questions() if not e.get("done")]

    async def pressed(self, mode):
        phone, session = await self.asked(FINAL, mode)
        kinds = [e["type"] for e in phone.events if e["type"] in ("question", "assistant_text")]
        self.assertEqual(kinds, ["question", "assistant_text"], "it is on the screen before her first word")
        began = time.monotonic()
        await self.press(phone, actions.YES["answer"])
        await self.until(lambda: self.done and phone.said()[-1:] == [actions.answer.AGREED])  # said once her reading has been cut
        self.assertLess(time.monotonic() - began, 0.4)
        self.assertEqual(self.done, [FINAL])
        await asyncio.sleep(0.5)
        self.assertEqual(phone.said(), [put(FINAL), actions.answer.AGREED], "she reads it once")

    async def test_a_press_silences_her_and_counts(self):
        await self.pressed("continuous")

    async def test_a_press_after_a_tap_silences_her_and_counts(self):
        await self.pressed("tap")

    async def test_a_phone_at_rest_is_asked_too(self):
        phone, session = await self.asked(ORDER, "idle")
        self.assertIsNotNone(session.question)
        self.assertEqual(session.mode, "tap", "her voice has opened the conversation")
        await self.press(phone, actions.YES["answer"])
        await self.until(lambda: self.done)
        self.assertEqual(self.done, [ORDER])

    async def early(self, session, phone, order, words):
        """Words that are none to the order: she reads it to its end, and only his yes after that counts."""
        await self.says(phone, words)
        self.assertEqual(self.done, [])
        await self.until(lambda: not session.clip_playing and not self.actions.floor(session).locked(), 6.0)
        self.assertEqual((self.done, session.question and session.question.text, phone.said()[-1]), ([], put(order), put(order)))
        await self.says(phone, "응")
        await self.until(lambda: self.done or actions.PRESS in phone.said())
        self.assertEqual(self.done, [order] if order == ORDER else [])

    async def test_a_yes_to_her_last_sentence_is_none_to_the_order(self):
        for order, after in ((ORDER, 0.1), (ORDER, 0.9), (FINAL, 0.5)):
            with self.subTest(order=order, after=after):
                phone, session = await self.begin()
                await self.actions.tell(session, "내일은 오후에 비가 와요.")
                self.puts(session, order)
                await asyncio.sleep(after)
                await self.early(session, phone, order, "응")
                await self.until(lambda: not session.clip_playing and not self.actions.floor(session).locked(), 6.0)
                await session.end_question(None)
                await phone.drop()

    async def test_a_yes_into_another_answer_of_hers_is_none_to_the_order(self):
        phone, session = await self.begin()
        other = asyncio.create_task(self.actions.tell(session, "내일은 오후에 비가 와요."))
        await self.until(lambda: phone.voice_s > 0.4)
        self.puts(session, ORDER)
        await settled(0.3)
        self.assertEqual(self.up(phone), [], "it waits until she has her voice for it")
        await self.says(phone, "응")
        await other
        await self.until(lambda: self.up(phone) and not self.actions.floor(session).locked(), 8.0)
        self.assertEqual(self.done, [])

    async def test_her_own_voice_is_no_yes(self):
        phone, session = await self.asked(ORDER)
        await self.early(session, phone, ORDER, "해 이렇게")

    async def test_talk_in_the_room_that_cuts_her_makes_her_read_it_again(self):
        await self.talk_into_her_reading()

    def late_to_the_question(self):
        """His words may be on their way to the question for a while after his sentence is over."""
        end = voice_gateway.PhoneSession.end_question

        async def late(session, reply, question=None):
            if type(reply) is str:  # what he said, not a button he pressed
                await asyncio.sleep(0.5)
            await end(session, reply, question)

        return mock.patch.object(voice_gateway.PhoneSession, "end_question", late)

    async def test_room_talk_that_reaches_the_question_late_leaves_her_second_reading(self):
        with self.late_to_the_question():
            await self.talk_into_her_reading()

    async def test_room_talk_that_the_question_takes_late_leaves_her_second_reading(self):
        """The question has its answer before whoever asked it gets to it: she is not to begin in between either."""
        ask = voice_gateway.PhoneSession.ask

        async def late(session, *args, **kwargs):
            reply = await ask(session, *args, **kwargs)
            if type(reply) is str:
                await asyncio.sleep(0.5)
            return reply

        with mock.patch.object(voice_gateway.PhoneSession, "ask", late):
            await self.talk_into_her_reading()

    async def test_she_does_not_read_it_into_an_answer_on_its_way_while_others_talk(self):
        """In a tap, once others have been heard talking among themselves, she waits for no pause of theirs; but what may answer her she waits for."""
        with mock.patch.object(side_talk.SideTalk, "others_talk", new_callable=mock.PropertyMock, return_value=True), self.late_to_the_question():
            await self.talk_into_her_reading()

    async def talk_into_her_reading(self):
        phone, session = await self.asked(ORDER)
        self.mind(template="none")
        await self.says(phone, "양말은 거기 뒀잖아")
        await self.until(lambda: len(phone.said()) == 2 and not session.clip_playing and not self.actions.floor(session).locked(), 6.0)
        self.assertEqual((phone.said(), self.done), ([put(ORDER)] * 2, []))
        self.mind(template="approve", action={"target": "pending"}, say="네, 그렇게 할게요.")
        await self.says(phone, "응")
        await self.until(lambda: self.done)
        self.assertEqual(self.done, [ORDER])

    async def test_a_room_that_talks_on_does_not_make_her_read_it_for_ever(self):
        self.clip_s = 4.0
        phone, session = await self.asked(ORDER)
        self.mind(template="none")
        for _ in range(4):
            await self.says(phone, "양말은 거기 뒀잖아")
            await asyncio.sleep(1.0)
        self.assertEqual((phone.said(), self.done, session.question.text), ([put(ORDER)] * 2, [], put(ORDER)))
        await self.press(phone, actions.YES["answer"])
        await self.until(lambda: self.done)
        self.assertEqual(self.done, [ORDER])

    async def test_the_words_of_the_order_are_a_yes_once_she_has_been_silent_for_a_while(self):
        self.clip_s = 1.0
        phone, session = await self.asked(ORDER)
        await self.until(lambda: not self.actions.floor(session).locked())
        await asyncio.sleep(1.3)
        await self.says(phone, "해")
        await self.until(lambda: self.done)
        self.assertEqual(self.done, [ORDER])

    async def test_her_voice_that_comes_back_at_the_end_of_the_order_is_no_yes(self):
        self.clip_s = 1.0
        phone, session = await self.asked(ORDER)
        await self.until(lambda: not self.actions.floor(session).locked())
        await self.says(phone, "해")
        await settled(0.5)
        self.assertEqual((self.done, session.question and session.question.text, len(phone.said())), ([], put(ORDER), 1))

    async def test_a_late_second_touch_does_not_approve_the_next_order(self):
        with mock.patch.object(actions, "TOUCH_S", 0.7):
            phone, session = await self.begin()
            self.clip_s = 1.0
            self.puts(session, ORDER, FINAL)
            await self.until(lambda: phone.voice_s > 0.1)
            await asyncio.sleep(0.8)
            await self.press(phone, actions.YES["answer"])
            await self.until(lambda: put(FINAL) in self.up(phone))
            await asyncio.sleep(0.2)
            await self.press(phone, actions.YES["answer"])
            await asyncio.sleep(0.8)
            self.assertEqual((self.done, session.question.text), ([ORDER], put(FINAL)))
            await self.press(phone, actions.YES["answer"])
            await self.until(lambda: len(self.done) == 2)
        self.assertEqual(self.done, [ORDER, FINAL])

    async def test_a_line_that_drops_while_she_reads_loses_nothing(self):
        phone, _ = await self.asked(ORDER)
        await phone.drop()
        back = await self.phone()
        await self.until(back.questions)
        await self.press(back, actions.YES["answer"])
        await self.until(lambda: self.done)
        self.assertEqual(self.done, [ORDER])

    async def test_an_order_and_the_question_of_a_lesson_leave_each_other_alone(self):
        for when in (0.2, 2.6):  # before the lesson asks, and while it does
            with self.subTest(when=when):
                phone, session = await self.begin()
                self.clip_s = 1.0
                self.actions.stage.connected = False
                lesson = teaching.Teaching(self.actions, session)
                lesson.ask, lesson.moment = "피타고라스", "m1"
                lesson.steps = [{"n": 1, "say": "직각삼각형을 봐요."}, {"n": 2, "say": "빗변의 제곱은 얼마일까요?", "ask": ["25", "24"]}, {"n": 3, "say": "이제 마지막이에요."}]
                giving = asyncio.create_task(lesson.begin())
                await asyncio.sleep(when)
                self.puts(session, FINAL)
                await self.until(lambda: self.up(phone))
                await asyncio.sleep(1.0)  # he thinks
                self.assertEqual((self.up(phone), session.question.text), (["빗변의 제곱은 얼마일까요?"], "빗변의 제곱은 얼마일까요?"))
                await self.press(phone, "25")
                await giving
                self.assertEqual(lesson.at, 3)
                await self.until(lambda: put(FINAL) in phone.said(), 6.0)
                self.assertEqual(session.question.text, put(FINAL))
                await self.press(phone, actions.YES["answer"])
                await self.until(lambda: self.done)
                self.assertEqual(self.done, [FINAL])
                await asyncio.sleep(1.2)
                await phone.drop()


if __name__ == "__main__":
    unittest.main()
