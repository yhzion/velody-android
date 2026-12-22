"""The gateway as a whole when things go wrong: a phone that drops, models that refuse, noise, late answers.

A real phone link, the real gateway and the real action lane; only ears, voice, models and the stage are played.
"""

import asyncio
import contextlib
import json
import sys
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import websockets

import actions
import phrases
import router as real_router
import voice_gateway
from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, Frame, f32_to_pcm16
from test_actions import FakeDevLoop, FakeMusic, FakeRoles, FakeRouter, FakeStage, FakeWeather, Intent
from voice_gateway import Deps, Gateway


def tone(seconds: float, amp: float = 0.1) -> np.ndarray:
    return (amp * np.sin(2 * np.pi * 220 * np.arange(int(seconds * SAMPLE_RATE)) / SAMPLE_RATE)).astype(np.float32)


class Haru:
    """The conversation; counts how many are open."""

    open_now = 0

    def __init__(self):
        self.temperature, self.index, self.closed = 0.7, 0, False

    async def open(self, card, ref, speak_first=False):
        Haru.open_now += 1

    async def step(self, frame):
        self.index += 1
        return Frame(np.zeros(FRAME_SAMPLES, np.float32), "", self.index)

    async def close(self):
        Haru.open_now -= not self.closed
        self.closed = True


class Phone:
    def __init__(self, ws):
        self.ws = ws
        self.events = []
        self.voice_s = 0.0  # how long Velody was heard
        self._reader = asyncio.create_task(self._read())

    async def _read(self):
        with contextlib.suppress(websockets.ConnectionClosed):
            async for message in self.ws:
                if isinstance(message, bytes):
                    self.voice_s += any(message) * len(message) / 2 / SAMPLE_RATE
                else:
                    self.events.append(json.loads(message))

    async def send(self, **message):
        await self.ws.send(json.dumps(message))

    async def drop(self):
        """The network goes away: no goodbye, as every drop in the journal of 2026-12-22."""
        self.ws.transport.abort()
        await asyncio.sleep(0.02)

    async def sound(self, audio):
        for at in range(0, len(audio) - FRAME_SAMPLES + 1, FRAME_SAMPLES):
            await self.ws.send(f32_to_pcm16(audio[at:at + FRAME_SAMPLES]))
            await asyncio.sleep(0.02)

    def said(self):
        return [e["delta"].strip() for e in self.events if e["type"] == "assistant_text"]

    def music(self, action):
        return [e["track"]["id"] for e in self.events if e["type"] == "music" and e["action"] == action]


class FaultCase(unittest.IsolatedAsyncioTestCase):
    clip_s = 0.3

    async def asyncSetUp(self):
        Haru.open_now = 0
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        for module, name, value in ((actions, "STATE_FILE", Path(self.tmp.name) / "state.json"), (actions, "ACK_DELAY_S", 5.0),
                                    (actions, "JOIN_WAIT_S", 0.1), (voice_gateway, "MERGE_GAP_S", 0.1)):
            patch = mock.patch.object(module, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        self.heard = []  # what recognition makes of the next sounds
        self.spoken = []  # what was synthesized, in order

        async def transcribe(wav):
            return self.heard.pop(0) if self.heard else ""

        async def synthesize(text):
            self.spoken.append(text)
            return tone(self.clip_s)

        self.deps = Deps(haru_factory=Haru, reference_wav=lambda: b"", transcribe=transcribe, synthesize=synthesize,
                         match_wake=phrases.match_wake, match_stop=phrases.match_stop, strip_wake=phrases.strip_wake)
        self.actions = actions.Actions(self.deps, router=FakeRouter(), roles=FakeRoles(), weather=FakeWeather(), stage=FakeStage(),
                                       music=FakeMusic())
        self.deps.on_user_text, self.deps.on_control = self.actions.on_user_text, self.actions.on_control
        self.gateway = Gateway(self.deps, "secret")
        self.server = await websockets.serve(self.gateway.handler, "127.0.0.1", 0, process_request=self.gateway.process_request)

    async def asyncTearDown(self):
        self.server.close()
        await self.server.wait_closed()

    async def phone(self, mode="continuous"):
        port = self.server.sockets[0].getsockname()[1]
        phone = Phone(await websockets.connect(f"ws://127.0.0.1:{port}/v1/voice?token=secret"))
        await phone.send(type="hello", device="fold", mode=mode, wake=False)
        await asyncio.sleep(0.05)
        return phone

    def session(self):
        return next(reversed(self.gateway.sessions.values()))

    async def until(self, condition, limit=4.0):
        with contextlib.suppress(TimeoutError):
            async with asyncio.timeout(limit):
                while not condition():
                    await asyncio.sleep(0.01)


class DroppedPhoneTest(FaultCase):
    async def test_an_answer_still_being_found_reaches_the_phone_when_it_is_back(self):
        self.actions.router = FakeRouter(Intent("research", "에펠탑 높이가 얼마야?"))
        self.actions.stage = FakeStage({"web": "330미터"}, delay=0.4)
        phone = await self.phone()
        await phone.send(type="say", text="에펠탑 높이가 얼마야?")
        await asyncio.sleep(0.15)
        await phone.drop()
        back = await self.phone()
        await self.until(back.said)
        await asyncio.sleep(0.4)
        self.assertEqual(back.said(), ["요약된 답이에요."])
        self.assertEqual(len(self.actions.stage.of("show")), 1, "it is not looked up a second time")

    async def test_a_drop_while_the_words_are_being_understood_loses_nothing(self):
        class Slow(FakeRouter):
            def understand(self, text, ctx=None):
                time.sleep(0.3)
                return super().understand(text, ctx)

        self.actions.router = Slow(Intent("time"))
        phone = await self.phone()
        await phone.send(type="say", text="몇 시야?")
        await asyncio.sleep(0.1)
        await phone.drop()
        back = await self.phone()
        await self.until(back.said)
        self.assertEqual(len(back.said()), 1)

    async def test_an_answer_cut_off_by_the_drop_is_told_again_and_leaves_no_conversation_open(self):
        self.clip_s = 1.0
        self.actions.router = FakeRouter(Intent("time"))
        phone = await self.phone()
        await phone.send(type="say", text="몇 시야?")
        await self.until(phone.said)
        await asyncio.sleep(0.2)
        await phone.drop()
        await asyncio.sleep(1.5)
        self.assertEqual(Haru.open_now, 0, "a conversation nobody can hear stays open on the speech model for good")
        back = await self.phone()
        await self.until(back.said)
        self.assertEqual(back.said(), phone.said())
        await asyncio.sleep(1.5)
        self.assertEqual((len(back.said()), Haru.open_now), (1, 1))

    async def test_a_song_still_downloading_and_the_rest_of_its_list_reach_the_phone_that_is_back(self):
        class Slow(FakeMusic):
            def prepare(self, track_id):
                time.sleep(0.25)
                return super().prepare(track_id)

        self.actions.music = Slow()
        self.actions.router = FakeRouter(Intent("approve"))
        phone = await self.phone()
        self.actions.offer(self.session(), "music", tracks=[{"id": f"vid{i}", "title": f"곡{i}"} for i in range(3)], query="겨울")
        await self.session().unheard("응 틀어줘")
        await asyncio.sleep(0.1)
        await phone.drop()
        back = await self.phone()
        await self.until(lambda: back.music("queue"))
        self.assertEqual((back.music("play"), back.music("queue")), (["vid0"], ["vid1"]))
        await back.drop()
        again = await self.phone()
        await self.until(lambda: again.music("queue"))
        self.assertEqual(again.music("queue"), ["vid2"], "the list does not end with the song that was playing")

    async def test_what_is_asked_again_while_it_is_looked_for_is_answered_once(self):
        self.actions.router = FakeRouter(Intent("research", "에펠탑 높이가 얼마야?"))
        self.actions.stage = FakeStage({"web": "330미터"}, delay=0.6)
        phone = await self.phone()
        await phone.send(type="say", text="에펠탑 높이가 얼마야?")
        await asyncio.sleep(0.15)
        await phone.drop()
        back = await self.phone()
        await back.send(type="say", text="에펠탑 높이가 얼마야?")
        await self.until(back.said)
        await asyncio.sleep(1.0)
        self.assertEqual(back.said(), ["요약된 답이에요."])

    async def test_the_time_of_an_hour_ago_is_not_told_to_a_boss_who_comes_back(self):
        self.clip_s = 1.0
        self.actions.router = FakeRouter(Intent("time"))
        with mock.patch.object(actions, "HANDED_S", 0.2):
            phone = await self.phone()
            await phone.send(type="say", text="몇 시야?")
            await self.until(phone.said)
            await phone.drop()
            await asyncio.sleep(0.6)
            back = await self.phone()
            await asyncio.sleep(0.4)
        self.assertEqual(back.said(), [])


class SpeakingTest(FaultCase):
    async def test_the_same_confirmation_for_another_request_is_said_in_full(self):
        """"기억해 둘게요." answered the first thing to remember, "여전히 그대로예요." the second."""
        self.actions.deps.memory = SimpleNamespace(record=lambda *a, **k: None, apply_corrections=lambda t: t, recent_transcript=lambda n: "",
                                                   card_context=lambda *a, **k: "", distill=lambda: None)
        self.actions.router = real_router  # the played one would answer both with the first request
        phone = await self.phone()
        for n, text in enumerate(("커피 좋아하는 거 기억해", "열쇠는 서랍에 있어 기억해"), 1):
            await self.session().unheard(text)
            await self.until(lambda: len(phone.said()) == n)
            await asyncio.sleep(0.5)
        self.assertEqual(phone.said(), ["기억해 둘게요.", "기억해 둘게요."])

    async def test_what_the_boss_did_not_hear_is_not_called_unchanged(self):
        self.clip_s = 1.0
        self.actions.router = FakeRouter(Intent("weather"))
        self.actions.state["location"] = {"lat": 37.6, "lon": 127.0}
        phone = await self.phone()
        await phone.send(type="say", text="오늘 날씨 어때?")
        await self.until(phone.said)
        await asyncio.sleep(0.3)
        await phone.send(type="say", text="오늘 날씨 어때?")
        await self.until(lambda: len(phone.said()) > 1)
        self.assertEqual(phone.said()[1], phone.said()[0])

    async def test_a_noise_does_not_swallow_the_rest_of_an_answer_but_words_do(self):
        text = "서울은 지금 맑고 아주 추운 날씨예요. 내일은 오후부터 눈이 많이 내려요."
        for heard, whole in (("", True), ("잠깐만 기다려 봐", False)):
            self.clip_s = 0.9
            phone = await self.phone()
            session = self.session()
            self.heard = [heard]
            telling = asyncio.create_task(session.report(text))
            await self.until(lambda: session.clip_playing)
            await asyncio.sleep(0.45)
            await phone.sound(np.concatenate([tone(1.0, 0.3), np.zeros(SAMPLE_RATE, np.float32)]))
            await asyncio.wait_for(telling, 5)
            self.assertEqual(phone.voice_s > 1.7, whole, (heard, phone.voice_s))
            await phone.drop()

    async def test_what_the_silent_conversation_thinks_is_not_shown_as_velody_s_words(self):
        """Live on 2026-12-22: "네 반가" stood on the screen after a report, and nobody had said it."""
        async def thinks(haru, frame):
            return Frame(np.zeros(FRAME_SAMPLES, np.float32), "반가", 1)

        with mock.patch.object(Haru, "step", thinks):
            phone = await self.phone()
            await self.session().report("다 됐어요.")
            await phone.sound(np.zeros(SAMPLE_RATE // 2, np.float32))
            self.assertEqual(phone.said(), ["다 됐어요."])

    async def test_the_same_answer_to_two_requests_is_said_once(self):
        promise = "이건 조금 걸려요. 알아보고 말씀드릴게요."
        self.assertEqual(await self.actions.join([(Intent("research", "가"), promise), (Intent("research", "나"), promise)]), promise)

    async def test_an_action_that_ends_during_its_acknowledgement_opens_the_conversation_after_it(self):
        class Slow(FakeRouter):
            def understand(self, text, ctx=None):
                time.sleep(0.2)
                return super().understand(text, ctx)

        self.actions.router = Slow(Intent("none"))
        self.clip_s = 1.0
        with mock.patch.object(actions, "ACK_DELAY_S", 0.1):
            phone = await self.phone()
            session = self.session()
            await session.hold_haru()
            session.busy_actions += 1
            await session.act("어 그래 그거")
            await asyncio.sleep(0.05)
            self.assertTrue(session.clip_playing)
            self.assertIsNone(session.haru, "two voices at once")
            await asyncio.sleep(1.5)
        self.assertIsNotNone(session.haru, "Velody would be deaf to small talk until the next request")
        await phone.drop()


class OrderQuestionTest(FaultCase):
    async def test_the_conversation_stays_closed_while_an_order_waits_for_an_answer(self):
        phone = await self.phone()
        session = self.session()
        self.assertEqual(Haru.open_now, 1)
        question = "'음악 유지해' 이렇게 하면 될까요?"
        session.context.setdefault("offers", {})["order"] = {"question": question, "at": time.time()}
        await session.report(question)
        await asyncio.sleep(0.05)
        self.assertEqual(phone.said(), [question], "the question itself is still spoken")
        self.assertIsNone(session.haru)
        self.assertEqual(Haru.open_now, 0)
        await session.release_haru()
        self.assertIsNone(session.haru, "Haru would talk over the answer while the order waits")
        session.context["offers"].pop("order")
        await session.report("알겠어요.")
        await asyncio.sleep(0.05)
        self.assertIsNotNone(session.haru)
        self.assertEqual(Haru.open_now, 1)
        await phone.drop()

    async def test_an_action_that_asks_for_an_order_leaves_the_phone_listening(self):
        phone = await self.phone()
        session = self.session()
        self.actions.router = FakeRouter(Intent("rex_command", ask="음악 유지해"))
        await session.unheard("그거 해 줘")
        await self.until(lambda: phone.said() and session.busy_actions == 0)
        await asyncio.sleep(0.1)
        offer = session.context["offers"]["order"]
        self.assertEqual(phone.said(), [offer["question"]], "the question itself is still spoken")
        self.assertTrue(offer["question"].endswith("이렇게 하면 될까요?"))
        self.assertIsNone(session.haru)
        self.assertEqual(Haru.open_now, 0)
        self.assertEqual(session.state, "listening", "the phone must not be left on thinking while the order waits")
        states = [event["state"] for event in phone.events if event["type"] == "state"]
        self.assertEqual(states[-1], "listening")
        await phone.drop()

    async def test_direct_opens_do_not_reopen_the_conversation_while_an_order_waits_for_an_answer(self):
        phone = await self.phone()
        session = self.session()
        self.assertEqual(Haru.open_now, 1)
        question = "'음악 유지해' 이렇게 하면 될까요?"
        session.context.setdefault("offers", {})["order"] = {"question": question, "at": time.time()}
        await session.report(question)
        await asyncio.sleep(0.05)
        self.assertIsNone(session.haru)
        self.assertEqual(Haru.open_now, 0)
        await session.set_mode("idle", "stop_phrase")
        await session.set_mode("continuous", "wake")
        await asyncio.sleep(0.05)
        self.assertIsNone(session.haru, "a mode change must not reopen Haru while the order waits")
        self.assertEqual(Haru.open_now, 0)
        self.assertEqual(session.state, "listening", "the phone must stay listening while the order waits")
        states = [event["state"] for event in phone.events if event["type"] == "state"]
        self.assertEqual(states[-1], "listening")
        await session.open_haru()
        self.assertIsNone(session.haru, "a direct open must not reopen Haru while the order waits")
        self.assertEqual(Haru.open_now, 0)
        self.assertEqual(session.state, "listening")
        session.context["offers"].pop("order")
        await session.set_mode("idle", "stop_phrase")
        await session.set_mode("continuous", "wake")
        await asyncio.sleep(0.05)
        self.assertIsNotNone(session.haru, "with the order offer gone the conversation opens again")
        self.assertEqual(Haru.open_now, 1)
        await phone.drop()


class DecisionTest(FaultCase):
    async def asyncSetUp(self):
        await super().asyncSetUp()
        self.actions.devloop = self.devloop = FakeDevLoop()
        self.actions.router = real_router
        self.actions.watch_dev = lambda device: None
        down = mock.patch.object(real_router.roles, "call_role", side_effect=real_router.roles.RoleError("429"))
        down.start()
        self.addCleanup(down.stop)

    async def announced(self):
        phone = await self.phone()
        await self.actions.announce_dev("fold", self.devloop.task)
        return phone, self.session()

    async def test_the_choices_he_heard_decide(self):
        phone, session = await self.announced()
        await self.actions.on_user_text(session, "첫 번째 걸로 해")
        await asyncio.sleep(0.05)
        self.assertEqual(self.devloop.decisions, [("approve", "t1")])

    async def test_an_answer_to_another_question_never_applies_or_sends_back_a_change(self):
        """A change waits for hours. Meanwhile Velody asks other things, with numbered choices or about other approvals."""
        for question in ("빌드 탭이 물어봐요. 첫 번째는 지우기, 두 번째는 남겨 두기예요.", "정리 탭이 승인을 기다려요. 승인할까요?",
                         "빌드 탭이 보스를 기다리고 있어요."):
            for words in ("첫 번째 걸로 해", "두 번째", "네", "응 그렇게 해", "승인해", "반려해"):
                self.devloop.decisions.clear()
                phone, session = await self.announced()
                await session.report(question)
                await self.actions.on_user_text(session, words)
                await asyncio.sleep(0.05)
                self.assertEqual(self.devloop.decisions, [], (question, words))
                await phone.drop()

    async def test_a_decision_after_another_question_is_confirmed_once_and_then_counts(self):
        phone, session = await self.announced()
        await session.report("정리 탭이 승인을 기다려요. 승인할까요?")
        await self.actions.on_user_text(session, "승인해")
        self.assertIn("한 번 더", phone.said()[-1])
        await self.actions.on_user_text(session, "승인해")
        await asyncio.sleep(0.05)
        self.assertEqual(self.devloop.decisions, [("approve", "t1")])

    async def test_a_choice_made_before_the_question_was_spoken_is_not_an_answer_to_it(self):
        phone = await self.phone()
        session = self.session()
        await session.report("첫 번째는 커피, 두 번째는 차예요.")
        self.clip_s = 0.8
        telling = asyncio.create_task(self.actions.announce_dev("fold", self.devloop.task))
        await asyncio.sleep(0.05)
        await self.actions.on_user_text(session, "첫 번째 걸로 해")
        await telling
        self.assertEqual(self.devloop.decisions, [])
        await phone.drop()

    async def test_yes_to_another_question_does_not_start_an_update(self):
        self.devloop.task.stage = "released"
        phone, session = await self.announced()
        await session.report("커피 한 잔 하실래요?")
        await self.actions.on_user_text(session, "네")
        self.assertEqual([e for e in phone.events if e["type"] == "app_update"], [])


if __name__ == "__main__":
    unittest.main()
