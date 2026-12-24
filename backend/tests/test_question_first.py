"""An order that is put to him, on a real phone link: its buttons are there from her first word on, and his answer silences her."""

import asyncio
import sys
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import actions
from test_actions import FakeAgent
from test_gateway_faults import FaultCase, tone

ORDER, FINAL = "빌드 탭에 테스트 돌리라고 해", "빌드 탭에 로그 지우라고 해"


class QuestionFirstTest(FaultCase):
    clip_s = 2.0

    async def asked(self, order, mode="continuous"):
        """Until she reads it aloud."""
        self.actions.agent = FakeAgent(takes_s=60)
        phone = await self.phone(mode)
        session = self.session()
        turn = actions.Turn(turns=[], heard=order, words="", ask=order)
        question = self.actions.own(session, turn, order, self.run_it, "order")
        self.done = []
        self.putting = asyncio.create_task(self.actions.put(session, [(turn, question)]))
        await self.until(lambda: phone.voice_s > 0.2)
        return phone, session

    async def run_it(self, phone, order, agreed, proof=None):
        self.done.append(order)

    def kinds(self, phone):
        return [e["type"] for e in phone.events if e["type"] in ("question", "assistant_text")]

    async def pressed(self, mode):
        phone, session = await self.asked(FINAL, mode)
        self.assertEqual(self.kinds(phone), ["question", "assistant_text"], "it is on the screen before her first word")
        began = time.monotonic()
        await self.press(phone, actions.YES["answer"])
        await self.until(lambda: self.done and not session.clip_playing)
        self.assertLess(time.monotonic() - began, 0.4)
        self.assertEqual(self.done, [FINAL])
        await asyncio.sleep(0.5)
        self.assertEqual(phone.said(), [f"'{FINAL}' 이렇게 할까요?", actions.answer.AGREED], "she reads it once")

    async def test_a_press_silences_her_and_counts(self):
        await self.pressed("continuous")

    async def test_a_press_after_a_tap_silences_her_and_counts(self):
        await self.pressed("tap")

    async def says_yes(self, order):
        phone, session = await self.asked(order)
        self.mind(template="approve", action={"target": "pending"}, say="네, 그렇게 할게요.")
        self.heard = ["응"]
        sound = asyncio.create_task(phone.sound(tone(0.6, 0.3)))
        await self.until(lambda: not session.clip_playing, 1.0)
        self.assertFalse(session.clip_playing, "she is silent as soon as he speaks")
        await sound
        await phone.sound(tone(1.2, 0.0))
        return phone, session

    async def test_a_yes_by_voice_silences_her_and_counts(self):
        phone, session = await self.says_yes(ORDER)
        await self.until(lambda: self.done)
        self.assertEqual((self.done, session.question), ([ORDER], None))
        self.assertEqual(phone.said().count(f"'{ORDER}' 이렇게 할까요?"), 1)

    async def test_a_yes_by_voice_does_nothing_that_cannot_be_undone(self):
        phone, session = await self.says_yes(FINAL)
        await self.until(lambda: actions.PRESS in phone.said())
        self.assertEqual(self.done, [])
        await self.press(phone, actions.YES["answer"])
        await self.until(lambda: self.done)
        self.assertEqual(self.done, [FINAL])
        self.assertEqual(phone.said().count(f"'{FINAL}' 이렇게 할까요?"), 1)

    async def test_a_phone_at_rest_is_asked_too(self):
        phone, session = await self.asked(ORDER, "idle")
        self.assertIsNotNone(session.question)
        self.assertEqual(session.mode, "tap", "her voice has opened the conversation")
        await self.press(phone, actions.YES["answer"])
        await self.until(lambda: self.done)
        self.assertEqual(self.done, [ORDER])

    async def test_a_line_that_drops_while_she_reads_loses_nothing(self):
        phone, _ = await self.asked(ORDER)
        await phone.drop()
        back = await self.phone()
        await self.until(back.questions)
        await self.press(back, actions.YES["answer"])
        await self.until(lambda: self.done)
        self.assertEqual(self.done, [ORDER])


if __name__ == "__main__":
    unittest.main()
