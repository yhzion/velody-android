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
from datetime import datetime
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import websockets
from websockets.exceptions import ConnectionClosedError

import actions
import answer
import consent
import phrases
import protocol
import roles as role_pool
import side_talk
import voice_gateway
from audio import FRAME_SAMPLES, SAMPLE_RATE, f32_to_pcm16
from test_actions import LOOK_UP, SNOW, FakeAgent, FakeDevLoop, FakeMusic, FakeRoles, FakeStage, FakeWeather, fact, settled
from voice_gateway import Deps, Gateway


def tone(seconds: float, amp: float = 0.1) -> np.ndarray:
    return (amp * np.sin(2 * np.pi * 220 * np.arange(int(seconds * SAMPLE_RATE)) / SAMPLE_RATE)).astype(np.float32)


TWO_PIECES = "부탁하신 정리가 다 끝났어요. 이제 남은 일은 하나뿐이에요."
CLIP_HEARD_S = 3 * FRAME_SAMPLES / SAMPLE_RATE  # a 0.3 s clip is sent as three packets of a frame each
PIECES = ["부탁하신 정리가 다 끝났어요.", "이제 남은 일은 하나뿐이에요."]


class Phone:
    def __init__(self, ws):
        self.ws = ws
        self.events = []
        self.voice_s = 0.0  # how long Velody was heard
        self._reader = asyncio.create_task(self._read())
        self.loud = []  # the peak of every packet that carried sound, in the order the phone got them

    async def _read(self):
        with contextlib.suppress(websockets.ConnectionClosed):
            async for message in self.ws:
                if isinstance(message, bytes):
                    self.voice_s += any(message) * len(message) / 2 / SAMPLE_RATE
                    self.loud.append(float(np.abs(np.frombuffer(message, "<i2")).max()))  # the peak of each voiced packet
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

    def questions(self):
        """What the screen showed, each without its line that tells him the spoken word."""
        return [{**e, "text": e["text"].partition("\n“" + consent.APPROVAL)[0]} if "text" in e else e for e in self.events if e["type"] == "question"]

    def music(self, action):
        return [e["track"]["id"] for e in self.events if e["type"] == "music" and e["action"] == action]

    def states(self):
        return [e["state"] for e in self.events if e["type"] == "state"]

    def errors(self):
        return [e for e in self.events if e["type"] == "error"]


class FaultSetting:
    """The gateway and its phones, with everything around them played."""

    clip_s = 0.3
    aecho = True  # the phone cancels Velody's own voice with its playback reference (#90), as the Fold8 does

    def shorten(self):
        """Waits and files that are other ones in a test."""
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        for module, name, value in ((actions, "STATE_FILE", Path(self.tmp.name) / "state.json"), (actions, "TOUCH_S", 0.0), (answer, "WAIT_S", 5.0),
                                    (voice_gateway, "MERGE_GAP_S", 0.1), (actions, "datetime", SimpleNamespace(now=lambda: datetime(2026, 12, 27, 14)))):  # by night news makes no sound
            patch = mock.patch.object(module, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    async def asyncSetUp(self):
        self.shorten()
        self.heard = []  # what recognition makes of the next sounds
        self.spoken = []  # what was synthesized, in order

        async def transcribe(wav):
            return self.heard.pop(0) if self.heard else ""

        async def synthesize(text):
            self.spoken.append(text)
            return tone(self.clip_s)

        self.deps = Deps(transcribe=transcribe, synthesize=synthesize, match_wake=phrases.match_wake, match_stop=phrases.match_stop, strip_wake=phrases.strip_wake)
        self.actions = actions.Actions(self.deps, roles=FakeRoles(), agent=FakeAgent(), weather=FakeWeather(), stage=FakeStage(),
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
        await phone.send(type="hello", device="fold", mode=mode, wake=False, aecho=self.aecho)
        await asyncio.sleep(0.05)
        return phone

    def mind(self, **plan):
        """What the played mind answers from now on."""
        self.actions.roles.plan = {"template": "recall", **plan}

    async def press(self, phone, text):
        """He touches a button of the question on the phone, as soon as it is shown there."""
        if (asked := self.session().question) is not None:
            await self.until(lambda: any(q["id"] == asked.id and not q.get("done") for q in phone.questions()))
        shown = [q for q in phone.questions() if not q.get("done")][-1]
        await phone.send(type="answer", id=shown["id"], answer=text)

    def session(self):
        return next(reversed(self.gateway.sessions.values()))

    async def until(self, condition, limit=20.0):  # it ends as soon as that is so: only a busy computer needs so long
        with contextlib.suppress(TimeoutError):
            async with asyncio.timeout(limit):
                while not condition():
                    await asyncio.sleep(0.01)


    async def read_out(self, session):
        """Until she has read aloud what is on the screen."""
        await asyncio.sleep(0.02)
        await self.until(lambda: not self.actions.floor(session).locked())


class FaultCase(FaultSetting, unittest.IsolatedAsyncioTestCase):
    pass


class DroppedPhoneTest(FaultCase):
    async def test_changing_mode_drops_a_failed_transport_command(self):
        phone = await self.phone()
        session = self.session()
        with mock.patch.object(session, "send_json", mock.AsyncMock(return_value=False)):
            await self.actions.send(session, protocol.msg("music", action="resume", track=None, tracks=[]))
        await phone.send(type="set_mode", mode="tap", reason="orb_hold")
        await self.until(lambda: session.mode == "tap")
        self.assertEqual(session.mode, "tap")
        await phone.drop()
        back = await self.phone()
        await self.actions.send(self.session(), protocol.msg("music", action="pause", track=None, tracks=[]))
        await self.until(lambda: any(m.get("action") == "pause" for m in back.events))
        self.assertEqual([m["action"] for m in back.events if m["type"] == "music"], ["pause"])

    async def test_an_answer_still_being_found_reaches_the_phone_when_it_is_back(self):
        self.mind(**LOOK_UP)
        self.actions.stage = FakeStage({"web": "330미터"}, delay=0.4)
        phone = await self.phone()
        await phone.send(type="say", text="에펠탑 높이가 얼마야?")
        await settled(0.15)
        await phone.drop()
        back = await self.phone()
        await self.until(back.said)
        await settled(0.4)
        self.assertEqual(back.said(), ["요약된 답이에요."])
        self.assertEqual(len(self.actions.stage.of("show")), 1, "it is not looked up a second time")

    async def test_a_drop_while_the_words_are_being_understood_loses_nothing(self):
        self.mind(template="time")
        self.actions.roles.piece_s = 0.05
        phone = await self.phone()
        await phone.send(type="say", text="몇 시야?")
        await settled(0.1)
        await phone.drop()
        back = await self.phone()
        await self.until(back.said)
        self.assertEqual(len(back.said()), 1)

    async def test_an_answer_cut_off_by_the_drop_is_told_again_and_the_old_session_closes(self):
        self.clip_s = 1.0
        self.mind(template="time")
        phone = await self.phone()
        session = self.session()
        await phone.send(type="say", text="몇 시야?")
        await self.until(phone.said)
        await asyncio.sleep(0.2)
        await phone.drop()
        await asyncio.sleep(1.5)
        self.assertTrue(session.closed, "a session nobody can hear is closed")
        back = await self.phone()
        await self.until(back.said)
        self.assertEqual(back.said(), phone.said())
        await asyncio.sleep(1.5)
        self.assertEqual(len(back.said()), 1)

    async def test_a_song_still_downloading_and_the_rest_of_its_list_reach_the_phone_that_is_back(self):
        class Slow(FakeMusic):
            def prepare(self, track_id):
                time.sleep(0.25)
                return super().prepare(track_id)

        self.actions.music = Slow()
        self.mind(template="approve", action={"target": "pending"})
        phone = await self.phone()
        tracks = [{"id": f"vid{i}", "title": f"곡{i}", "artist": "가", "duration_ms": 1000, "url": f"http://x/vid{i}.mp3"} for i in range(3)]
        self.actions.offer(self.session(), "action", question="틀까요?", buttons=[], tracks=tracks, again=answer.Question("틀까요?", [], []),
                           run=lambda phone: self.actions.play(phone, tracks, "겨울"))
        await self.session().unheard("응 틀어줘")
        await settled(0.1)
        await phone.drop()
        back = await self.phone()
        await self.until(lambda: back.music("queue"))
        self.assertEqual((back.music("play"), back.music("queue")), (["vid0"], ["vid1"]))
        await back.drop()
        again = await self.phone()
        await self.until(lambda: again.music("queue"))
        self.assertEqual(again.music("queue"), ["vid2"], "the list does not end with the song that was playing")

    async def test_what_was_sent_to_a_line_that_had_just_died_is_sent_again(self):
        """The gateway learns of a dead line by sending: the songs that follow went there and nowhere else (#235)."""
        phone = await self.phone()
        session = self.session()
        session.ws = SimpleNamespace(send=mock.AsyncMock(side_effect=ConnectionClosedError(None, None)))
        for name in ("vid1", "vid2"):
            await self.actions.send(session, protocol.msg("music", action="queue",
                                                          track={"id": name, "artist": "가", "title": "나", "duration_ms": 1000, "url": "http://x/a.mp3"},
                                                          tracks=[{"id": name, "artist": "가", "title": "나", "duration_ms": 1000}]))
        self.assertFalse(session.closed)
        await phone.drop()
        back = await self.phone()
        await self.until(lambda: len(back.music("queue")) == 2)
        self.assertEqual(back.music("queue"), ["vid1", "vid2"])

    async def test_what_is_asked_again_while_it_is_looked_for_is_answered_once(self):
        self.mind(**LOOK_UP)
        self.actions.stage = FakeStage({"web": "330미터"}, delay=0.6)
        phone = await self.phone()
        await phone.send(type="say", text="에펠탑 높이가 얼마야?")
        await settled(0.15)
        await phone.drop()
        back = await self.phone()
        await back.send(type="say", text="에펠탑 높이가 얼마야?")
        await self.until(back.said)
        await asyncio.sleep(1.0)
        self.assertEqual(back.said(), ["요약된 답이에요."])

    async def test_the_time_of_an_hour_ago_is_not_told_to_a_boss_who_comes_back(self):
        self.clip_s = 1.0
        self.mind(template="time")
        with mock.patch.object(actions, "HANDED_S", 0.2):
            phone = await self.phone()
            await phone.send(type="say", text="몇 시야?")
            await self.until(phone.said)
            await phone.drop()
            await asyncio.sleep(0.6)
            back = await self.phone()
            await settled(0.4)
        self.assertEqual(back.said(), [])


class SpeakingTest(FaultCase):
    async def test_the_same_confirmation_for_another_request_is_said_in_full(self):
        """ "기억해 둘게요." answered the first thing to remember, "여전히 그대로예요." the second."""
        self.actions.deps.memory = SimpleNamespace(record=lambda *a, **k: None, apply_corrections=lambda t: t, recent_transcript=lambda n: "", card_context=lambda *a, **k: "", distill=lambda: None)
        phone = await self.phone()
        for n, text in enumerate(("커피 좋아하는 거 기억해", "열쇠는 서랍에 있어 기억해"), 1):
            self.mind(template="memory", action={"remember": text}, say="기억해 둘게요.")
            await self.session().unheard(text)
            await self.until(lambda: len(phone.said()) == n)
            await settled(0.5)
        self.assertEqual(phone.said(), ["기억해 둘게요.", "기억해 둘게요."])

    async def test_what_the_boss_did_not_hear_is_said_again(self):
        self.clip_s = 1.0
        self.mind(template="weather", facts=[fact("weather")])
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

    async def test_an_action_that_ends_during_its_acknowledgement_lets_the_conversation_be_heard_after_it(self):
        self.mind(wait="잠깐 볼게요.", **LOOK_UP)
        self.actions.stage = FakeStage({"web": "330미터"}, delay=0.2)
        self.actions.wanted = lambda session, turn: False  # what is found is stale: it ends without an answer
        self.clip_s = 1.0
        with mock.patch.object(answer, "WAIT_S", 0.1):
            phone = await self.phone()
            session = self.session()
            await session.hold()
            session.busy_actions += 1
            await session.act("어 그래 그거")
            await asyncio.sleep(0.05)  # guard: fixed-wait: the moment while it still sounds
            self.assertTrue(session.clip_playing)
            self.assertTrue(session.quiet, "two voices at once")
            self.assertTrue(session.held, "the conversation is held while the clip plays")
            await asyncio.sleep(1.5)
        self.assertFalse(session.held, "Velody would be deaf to small talk until the next request")
        self.assertFalse(session.quiet)
        await phone.drop()


class OrderQuestionTest(FaultCase):
    QUESTION = "'테스트 돌려' 이렇게 할까요?"

    async def ordered(self, mode="continuous"):
        """He has pointed at something, and what would be done waits for his yes. The agent is played."""
        await asyncio.sleep(0.1)
        self.actions.phones.clear()  # nothing of an earlier case comes along
        self.actions._late.clear()
        for waiting in (self.actions._line, self.actions._asker, self.actions._kept):
            waiting.clear()
        self.orders = []
        self.actions.agent = FakeAgent(heard=self.orders)
        self.mind(template="agent", action={"order": "테스트 돌려"}, say="네, 전할게요.")
        phone = await self.phone(mode)
        session = self.session()
        await session.unheard("그거 해 줘")
        await self.until(lambda: session.question is not None and session.busy_actions == 0)
        await self.until(phone.said)
        self.assertEqual(phone.said(), [self.QUESTION], "the question itself is spoken, once")
        self.assertEqual(session.question.text, self.QUESTION)
        await self.read_out(session)
        self.mind(template="approve", action={"target": "pending"}, say="네.")
        return phone, session

    async def test_the_conversation_stays_muted_while_an_order_waits_for_an_answer(self):
        phone, session = await self.ordered()
        for resume in (session.release, session.listen, lambda: session.report("빌드가 끝났어요."), lambda: session.ack("잠시만요.")):
            await resume()
            await settled(0.05)
            self.assertTrue(session.held, "the question keeps the conversation held")
            self.assertTrue(session.quiet)
        self.assertEqual(self.orders, [])
        await self.press(phone, actions.YES["answer"])
        await self.until(lambda: self.orders and not session.quiet)
        self.assertEqual(len(self.orders), 1)
        self.assertIn("테스트 돌려", self.orders[0])
        self.assertFalse(session.held)
        self.assertFalse(session.quiet)
        await phone.drop()

    async def test_an_action_that_asks_for_an_order_leaves_the_phone_listening(self):
        phone, session = await self.ordered()
        await settled(0.1)
        shown, = phone.questions()
        self.assertEqual((shown["text"], shown["buttons"]), (self.QUESTION, [actions.YES, actions.NO]))
        self.assertTrue(session.quiet, "a question holds the conversation while the order waits")
        self.assertEqual(session.state, "listening", "the phone must not be left on thinking while the order waits")
        states = [event["state"] for event in phone.events if event["type"] == "state"]
        self.assertEqual(states[-1], "listening")
        await phone.drop()

    async def test_a_question_that_ends_without_a_word_gives_the_conversation_back(self):
        """Refused with the button, stopped, or left alone until it expires: nothing is said, and listening resumes."""
        for ends in ("refused", "stopped", "expired"):
            with self.subTest(ends), mock.patch.object(answer, "QUESTION_TTL_S", 0.8 if ends == "expired" else 180.0):
                phone, session = await self.ordered()
                self.assertTrue(session.quiet, "muted while the question waits")
                if ends == "refused":
                    await self.press(phone, actions.NO["answer"])
                elif ends == "stopped":
                    await session.end_question(None)
                await self.until(lambda: not session.quiet and "action" not in session.context["offers"])
                self.assertFalse(session.quiet, "nothing waits any more")
                self.assertFalse(session.holding)
                self.assertEqual(len(phone.said()), 1)
                self.assertIsNone(session.question)
                self.assertNotIn("action", session.context["offers"])
                self.assertEqual(phone.questions()[-1].get("done"), True, "and the phone clears it")
                self.assertEqual(self.orders, [])
                await phone.drop()

    async def test_a_question_goes_on_after_a_reconnect_and_gives_the_new_line_its_conversation(self):
        for button, orders in ((actions.NO, 0), (actions.YES, 1)):
            with self.subTest(button["label"]):
                phone, old = await self.ordered()
                old_id = old.question.id
                await phone.drop()
                await self.until(lambda: old.closed)
                back = await self.phone()
                session = self.session()
                await self.until(lambda: session.question is not None)
                current = session.question
                self.assertNotEqual(current.id, old_id)
                await session.on_answer({"id": old_id, "answer": actions.YES["answer"]})
                self.assertIs(session.question, current, "a late yes from the old line cannot decide the redisplayed question")
                await settled(0.1)
                self.assertEqual([q["text"] for q in back.questions()], [self.QUESTION], "it is on the screen again")
                self.assertEqual(back.said(), [], "and is not asked a second time by voice")
                self.assertTrue(session.quiet)
                await self.press(back, button["answer"])
                await self.until(lambda: len(self.orders) == orders and not session.quiet)
                self.assertEqual(len(self.orders), orders)
                self.assertFalse(session.quiet)
                await back.drop()

    async def test_a_question_whose_time_ran_out_while_the_phone_was_away_does_not_come_back(self):
        with mock.patch.object(answer, "QUESTION_TTL_S", 0.4):
            phone, old = await self.ordered()
            await phone.drop()
            await self.until(lambda: old.closed)
            await settled(0.5)
            back = await self.phone()
            await settled(0.2)
        self.assertEqual((back.questions(), self.orders), ([], []))
        self.assertFalse(self.session().quiet)
        await back.drop()

    async def test_leaving_ends_the_question_and_reopening_restores_listening(self):
        phone, session = await self.ordered()
        await session.release()
        self.assertTrue(session.held, "a release while the question waits keeps the conversation held")
        self.assertTrue(session.quiet)
        self.assertEqual(session.state, "listening")
        await session.set_mode("idle", "stop_phrase")  # he has left: the question ends, and nothing of it is done
        self.assertIsNone(session.question)
        await session.set_mode("continuous", "wake")
        await settled(0.05)
        await self.until(lambda: not session.quiet)  # the wake greeting clip reopens listening when it ends
        self.assertFalse(session.held)
        self.assertFalse(session.quiet)
        self.assertEqual(self.orders, [])
        self.assertNotIn("action", session.context["offers"])
        await phone.drop()

    def two(self):
        """The next request holds two orders that both need his yes."""
        plan = [{"requests": 2, "template": "agent"}, {"action": {"order": "테스트 돌려"}, "say": "전할게요."},
                {"template": "agent"}, {"action": {"order": "열쇠를 서랍에 넣어"}, "say": "그것도 전할게요."}]
        roles_, left = self.actions.roles, [plan]
        write = roles_.write
        roles_.write = lambda messages: left.pop() if left and "news of work he handed over" not in messages[-1]["content"] else write(messages)

    async def two_ordered(self, mode="continuous"):
        self.two()
        phone, session = await self.ordered(mode)
        self.actions.roles.text = "소식이에요."
        return phone, session

    async def slowly_spoken(self, seconds):
        """Synthesis takes as long as the real one, 0.4 to 0.85 s."""
        at_once = self.deps.synthesize

        async def synthesize(text):
            await asyncio.sleep(seconds)
            return await at_once(text)

        self.deps.synthesize = synthesize

    async def test_a_tap_turn_lasts_until_the_confirmation_of_a_late_press_has_been_heard(self):
        for seconds in (0.4, 0.85):
            with self.subTest(seconds):
                phone, session = await self.ordered("tap")
                before, at_once = phone.voice_s, self.deps.synthesize
                for moment in ("started", "last_user_voice", "last_assistant_voice"):  # he has thought for a minute
                    setattr(session.turn, moment, getattr(session.turn, moment) - 60)
                await self.slowly_spoken(seconds)
                self.actions.agent = FakeAgent(heard=self.orders, takes_s=3)
                await self.press(phone, actions.YES["answer"])
                await asyncio.sleep(seconds + 0.6)
                self.assertEqual((len(self.orders), phone.said()[1:], session.mode), (1, ["네, 전할게요."], "tap"))
                self.assertGreater(phone.voice_s - before, 0.2, "he hears it")
                self.deps.synthesize = at_once
                await phone.drop()

    async def test_the_second_of_two_orders_is_asked_in_a_tap_turn_too(self):
        phone, session = await self.two_ordered("tap")
        for moment in ("started", "last_user_voice", "last_assistant_voice"):
            setattr(session.turn, moment, getattr(session.turn, moment) - 60)
        await self.slowly_spoken(0.85)
        await self.press(phone, actions.YES["answer"])
        await self.until(lambda: session.question is not None and "열쇠" in session.question.text, 6.0)
        self.assertIsNotNone(session.question)
        await self.until(lambda: "'열쇠를 서랍에 넣어' 이렇게 할까요?" in phone.said(), 6.0)  # the news of the first one may be told before
        self.assertIn("'열쇠를 서랍에 넣어' 이렇게 할까요?", phone.said())
        await self.press(phone, actions.YES["answer"])
        await self.until(lambda: len(self.orders) == 2)
        self.assertEqual(len(self.orders), 2)
        await phone.drop()

    async def test_he_is_not_asked_the_second_order_when_he_stops_or_leaves(self):
        for way in ("그만", "idle"):
            with self.subTest(way):
                phone, session = await self.two_ordered()
                if way == "idle":
                    await phone.send(type="set_mode", mode="idle", reason="orb")
                else:
                    self.mind(template="none")
                    await session.on_user_text(way, began=session.deps.clock())
                await settled(0.8)
                self.assertEqual((len(phone.said()), session.question, self.orders), (1, None, []))
                self.assertEqual(session.mode, "idle" if way == "idle" else "continuous", "nothing wakes the phone")
                await phone.drop()

    async def test_a_drop_or_a_question_about_the_first_order_loses_neither(self):
        for way in ("drop", "asks"):
            with self.subTest(way):
                phone, session = await self.two_ordered()
                if way == "drop":
                    await phone.drop()
                    phone = await self.phone()
                    session = self.session()
                else:
                    self.mind(template="recall", say="음악을 그대로 두는 거예요.")
                    await session.on_user_text("그게 무슨 뜻이야?", began=session.deps.clock())
                    await self.until(lambda: "음악을 그대로 두는 거예요." in phone.said())
                await self.until(lambda: session.question is not None)
                self.assertEqual(session.question.text, self.QUESTION)
                for order in ("테스트", "열쇠"):
                    await self.until(lambda: session.question is not None and order in session.question.text)
                    await self.press(phone, actions.YES["answer"])
                    await self.until(lambda: any(order in o for o in self.orders))
                self.assertEqual(len(self.orders), 2)
                await phone.drop()

    async def test_the_question_moves_to_a_new_line_before_the_old_one_is_known_to_be_dead(self):
        for way in ("button", "voice"):
            with self.subTest(way):
                old_phone, old = await self.ordered()
                phone = await self.phone()
                session = self.session()
                self.assertIsNot(session, old)
                await self.until(lambda: session.question is not None)
                self.assertIsNone(old.question)
                self.assertTrue(session.quiet)
                self.assertEqual(phone.said(), [], "not asked again by voice")
                if way == "button":
                    await self.press(phone, actions.YES["answer"])
                else:
                    await session.on_user_text("응 그렇게 해", began=session.deps.clock())
                await self.until(lambda: self.orders and session.question is None)
                await old_phone.drop()
                await self.until(lambda: old.closed)
                await settled(0.2)
                self.assertEqual(len(self.orders), 1)
                self.assertIsNone(session.question, "what is decided does not come back")
                await phone.drop()

    async def test_the_news_of_a_change_waits_for_the_order_and_is_told_afterwards(self):
        phone, session = await self.ordered()
        self.actions.devloop = devloop = FakeDevLoop()
        self.actions.watch_dev = lambda: None
        self.actions.roles.text = "노래 카드를 없앴어요. 적용할까요?"
        await self.actions.announce_dev("fold", devloop.task)
        await settled(0.4)
        self.assertEqual((phone.said(), session.question.text), ([self.QUESTION], self.QUESTION), "the order still waits")
        await self.press(phone, actions.NO["answer"])
        await self.until(lambda: session.question is not None and session.question.buttons == [actions.APPLY, actions.SEND_BACK])
        await self.read_out(session)
        self.assertEqual(phone.said()[1:], ["노래 카드를 없앴어요.", "'노래 카드 없애 줘' 바꾼 것을 적용할까요?"])
        await self.press(phone, actions.APPLY["answer"])
        await self.until(lambda: devloop.decisions)
        self.assertEqual((devloop.decisions, self.orders), ([("approve", "t1")], []))
        await phone.drop()

    async def test_a_reply_leaves_no_mark_on_later_words(self):
        """It said the same as a request still being answered, and was dropped with it."""
        phone, session = await self.ordered()
        self.actions.roles.piece_s = 0.05
        self.mind(template="recall", say="네, 그럼요. 말씀하세요. 듣고 있어요.")
        session.context["working"] = [answer.Turn(heard="그래")]
        await session.on_user_text("그래", began=session.deps.clock())
        await self.until(lambda: session.question is not None and session.busy_actions == 0)
        self.assertNotIn("reply", session.context)
        session.context["working"].clear()
        self.actions.roles.piece_s = 0.0
        self.mind(template="approve", action={"target": "pending"}, say="네.")
        await session._sound("video", True, None)
        await session.on_user_text("그래 그렇게 해", began=session.deps.clock(), over_sound=True)
        await self.until(lambda: session.busy_actions == 0)
        self.assertEqual(self.orders, [])
        await phone.drop()

    async def test_a_newer_question_waits_for_the_one_that_is_asked(self):
        phone, session = await self.ordered()
        newer = self.actions.dev_question(FakeDevLoop().task)
        self.actions.offer(session, "dev", task_id="t1", request="노래 카드", question=newer.text, again=newer)
        await self.actions.put(session, [(answer.Turn(), newer)])
        self.mind(template="none")
        await session.on_user_text("저쪽 테이블에 놔 주세요", began=session.deps.clock())
        await self.until(lambda: session.question is not None and len(phone.questions()) > 2)
        self.assertEqual(session.question.text, self.QUESTION, "noise ends nothing, and brings nothing older back over it")
        await self.press(phone, actions.NO["answer"])
        await self.until(lambda: session.question is not None and session.question.text == newer.text)
        self.assertEqual(session.question.text, newer.text)
        await phone.drop()

    async def test_a_question_put_again_has_its_whole_time(self):
        with mock.patch.object(answer, "QUESTION_TTL_S", 1.2):
            phone, session = await self.ordered()
            await asyncio.sleep(0.8)
            session.transcript.append(("assistant", "커피 드실래요?"))  # her question is not the last thing she said any more
            await session.on_user_text("응", began=session.deps.clock())
            await self.until(lambda: len(phone.said()) == 2 and session.question is not None)
            await settled(0.7)
            self.assertIsNotNone(session.question)
            await self.press(phone, actions.YES["answer"])
            await self.until(lambda: self.orders)
        self.assertEqual(len(self.orders), 1)
        await phone.drop()

    async def test_an_order_from_a_video_that_has_just_ended_is_put_to_him(self):
        self.orders = []
        self.actions.agent = FakeAgent(heard=self.orders)
        phone = await self.phone()
        session = self.session()
        order = "빌드 탭에 테스트 돌리라고 해"
        self.mind(template="agent", action={"order": order}, say="네, 전할게요.")
        await session.on_user_text(order, began=session.deps.clock(), over_sound=True)
        await self.until(lambda: session.question is not None)
        self.assertEqual((self.orders, session.question.text), ([], f"'{order}' 이렇게 할까요?"))
        await phone.drop()

    async def test_a_reply_by_voice_is_read_as_his_words_and_only_a_plain_yes_counts(self):
        for words, orders in (("응 그렇게 해", 1), ("그게 무슨 뜻이야?", 0)):
            with self.subTest(words):
                phone, session = await self.ordered()
                await session.on_user_text(words, began=session.deps.clock())
                await self.until(lambda: len(phone.said()) > 1 or self.orders)
                await settled(0.1)
                self.assertEqual(len(self.orders), orders)
                await phone.drop()

    async def test_while_a_song_or_a_video_plays_only_the_button_answers(self):
        for source in ("music", "video"):
            with self.subTest(source):
                phone, session = await self.ordered()
                await session._sound(source, True, None)
                await session.on_user_text("응 그렇게 해", began=session.deps.clock(), over_sound=True)
                await self.until(lambda: session.busy_actions == 0)
                await settled(0.05)
                self.assertEqual((self.orders, len(phone.said())), ([], 1))
                self.assertIsNotNone(session.question, "it still waits")
                await self.press(phone, actions.YES["answer"])
                await self.until(lambda: self.orders)
                self.assertEqual(len(self.orders), 1)
                await phone.drop()

    async def test_words_begun_before_the_question_or_written_by_a_page_do_not_confirm_it(self):
        for way in ("before", "page"):
            with self.subTest(way):
                phone, session = await self.ordered()
                if way == "before":
                    await session.on_user_text("응 그렇게 해", began=session.question.posted_at - 0.5)
                else:
                    await phone.send(type="say", text="응 그렇게 해")
                await self.until(lambda: len(phone.said()) > 1)
                await settled(0.05)
                self.assertEqual(self.orders, [])
                self.assertEqual(phone.said()[-1], self.actions.roles.refusal, "he is told")
                self.assertIsNotNone(session.question)
                await self.until(lambda: not session.clip_playing)  # else what he has not heard is told to the next phone
                await phone.drop()

    async def test_a_tap_turn_stays_open_from_the_question_to_its_answer(self):
        phone, session = await self.ordered("tap")
        for moment in ("started", "last_user_voice", "last_assistant_voice"):  # long past every silence that ends a turn
            setattr(session.turn, moment, getattr(session.turn, moment) - 60)
        await settled(0.6)  # the ticker has looked twice
        self.assertEqual(session.mode, "tap")
        self.assertIsNotNone(session.question)
        await self.press(phone, actions.YES["answer"])
        await self.until(lambda: self.orders)
        self.assertEqual(len(self.orders), 1)
        await phone.drop()


class HoldAndClipTest(FaultCase):
    """A hold, a spoken clip and a song only hold the conversation; release restores listening."""

    async def asyncTearDown(self):
        if getattr(self, "mic", None) is not None:
            self.mic.cancel()
        await super().asyncTearDown()

    @staticmethod
    async def quiet_room(phone, pace):
        silence = f32_to_pcm16(np.zeros(FRAME_SAMPLES, np.float32))
        while True:
            await phone.ws.send(silence)
            await asyncio.sleep(pace)

    async def stream_mic(self, phone, pace=0.02):
        if getattr(self, "mic", None) is None:
            self.mic = asyncio.create_task(self.quiet_room(phone, pace))

    async def hang_up(self, phone):
        self.mic.cancel()
        self.mic = None
        await phone.drop()

    async def test_hold_ack_report_and_release(self):
        phone = await self.phone()
        session = self.session()
        await session.hold()
        self.assertTrue(session.held)
        self.assertTrue(session.quiet)
        session.busy_actions += 1
        await session.ack("네, 확인해 볼게요.")
        self.assertTrue(session.held, "an acknowledgement does not resume listening before the result")
        self.assertTrue(session.quiet)
        await session.report("결과는 세 개예요.")
        self.assertTrue(session.held)
        self.assertTrue(session.quiet)
        session.busy_actions -= 1
        await session.release()
        self.assertFalse(session.held)
        self.assertFalse(session.quiet)
        self.assertEqual(session.state, "listening")
        self.assertEqual(self.spoken, ["네, 확인해 볼게요.", "결과는 세 개예요."])
        self.assertIn("결과는 세 개예요.", phone.said())
        await phone.drop()

    async def test_a_clip_plays_while_held_and_release_restores_listening(self):
        phone = await self.phone()
        session = self.session()
        await session.hold()
        session.busy_actions += 1
        telling = asyncio.create_task(session.report("결과는 세 개예요."))
        await self.until(lambda: session.clip_playing)
        self.assertTrue(session.held)
        self.assertTrue(session.quiet)
        await asyncio.wait_for(telling, 5)
        self.assertIn("결과는 세 개예요.", phone.said())
        self.assertGreater(phone.voice_s, 0.2)
        session.busy_actions -= 1
        await session.release()
        self.assertFalse(session.held)
        self.assertFalse(session.quiet)
        await phone.drop()

    async def test_music_playing_holds_conversation_until_music_stops(self):
        with mock.patch.object(voice_gateway, "MUSIC_GAP_S", 0.2):
            phone = await self.phone()
            session = self.session()
            await session.music_requested()
            self.assertTrue(session.music_playing)
            self.assertTrue(session.held)
            self.assertTrue(session.quiet)
            await session.release()
            self.assertTrue(session.held, "a release while music plays changes nothing")
            await session.music_reported(False)
            await self.until(lambda: not session.held)
            self.assertFalse(session.music_playing)
            self.assertFalse(session.quiet)
        await phone.drop()

    async def test_a_song_named_while_another_plays_is_announced_by_a_clip(self):
        phone = await self.phone()
        session = self.session()
        self.actions.roles = FakeRoles(songs=SNOW[:1], named=True, template="music",
                                        facts=[fact("songs", query="스노우맨")], action={"do": "play"},
                                        say="Sia의 Snowman 들려 드릴게요.")
        with mock.patch.object(voice_gateway, "MUSIC_START_S", 30):
            await session.music_requested()
            await session.unheard("스노우맨 틀어줘")
            await self.until(lambda: phone.music("play"))
            self.assertIn("Sia의 Snowman 들려 드릴게요.", phone.said(), "the conversation is muted by the song, so the words must be spoken")
            self.assertEqual(phone.music("play"), ["snow1aaa"])
        await phone.drop()

    async def test_in_tap_mode_a_report_whose_second_piece_is_slow_to_synthesise_is_played_whole(self):
        calls = []

        async def synthesize(text):
            calls.append(text)
            if text == PIECES[1]:
                await asyncio.sleep(voice_gateway.TAP_IDLE_SECONDS + 0.7)  # longer than a tap turn stays open
            return tone(self.clip_s)

        self.deps.synthesize = synthesize
        phone = await self.phone(mode="tap")
        telling = asyncio.create_task(self.session().report(TWO_PIECES))
        await asyncio.wait_for(telling, 12)
        await settled(0.1)
        self.assertEqual(calls, PIECES, "the report was played in two pieces, not cut")
        self.assertGreaterEqual(phone.voice_s, 2 * CLIP_HEARD_S - 0.05, "both pieces are heard")
        self.assertEqual(self.session().mode, "tap", "the turn does not end inside the report")
        await phone.drop()

    async def test_the_phone_stays_on_speaking_through_the_gap_between_two_pieces_of_one_clip(self):
        async def synthesize(text):
            if text == PIECES[1]:
                await asyncio.sleep(1.2)  # the next piece is still being made
            return tone(self.clip_s)

        self.deps.synthesize = synthesize
        phone = await self.phone()
        session = self.session()
        await self.stream_mic(phone)
        telling = asyncio.create_task(session.report(TWO_PIECES))
        await self.until(lambda: phone.voice_s > CLIP_HEARD_S + 0.1)  # the second piece has begun
        states = [event["state"] for event in phone.events if event["type"] == "state"]
        self.assertEqual(states[states.index("speaking"):], ["speaking"], "the phone never showed listening while the clip went on")
        await asyncio.wait_for(telling, 8)
        await self.until(lambda: [e["state"] for e in phone.events if e["type"] == "state"][-1] == "listening")
        await phone.drop()

    async def test_a_clip_mutes_the_conversation_whatever_the_hold_flag_says(self):
        phone = await self.phone()
        session = self.session()
        telling = asyncio.create_task(session.report("결과는 세 개예요."))
        await self.until(lambda: session.clip_playing)
        session.held = False
        self.assertTrue(session.quiet, "a clip that plays always mutes the conversation")
        await asyncio.wait_for(telling, 5)
        await phone.drop()

    async def test_an_action_that_ends_while_its_acknowledgement_still_plays_is_resumed_by_it_unless_work_is_registered(self):
        for working in (False, True):
            with self.subTest(working):
                phone = await self.phone()
                session = self.session()
                await self.stream_mic(phone)
                await session.hold()
                session.busy_actions += 1
                telling = asyncio.create_task(session.ack("네, 확인해 볼게요."))
                await self.until(lambda: session.clip_playing)
                session.busy_actions -= 1  # the work is over while Velody still speaks
                if working:
                    session.context["working"] = "날씨"
                await asyncio.wait_for(telling, 5)
                if working:
                    self.assertTrue(session.quiet, "work is registered: the acknowledgement does not give the conversation back")
                    self.assertTrue(session.holding)
                    del session.context["working"]
                    await session.release()
                self.assertFalse(session.quiet)
                self.assertFalse(session.holding)
                await self.hang_up(phone)

    async def test_a_hold_is_not_released_by_a_song_a_question_or_an_early_hold_timeout_while_an_action_runs(self):
        async def song_ends(session):
            await session.music_requested()
            await session.music_reported(False)
            await self.until(lambda: not session.music_playing)

        async def words(session, text):
            await session.on_user_text(text)
            await self.until(lambda: session.busy_actions == 1)  # the action that answers them is over

        async def asked_again(session):
            await words(session, "몇 시야?")

        async def asked_more(session):
            await words(session, "날씨는?")

        async def corrected(session):
            await words(session, "아니, 그냥 두게")

        async def early_hold_times_out(session):
            session.early_held = True
            session._spawn(session.early_watchdog())
            await self.until(lambda: not session.early_held)

        for ended in (song_ends, asked_again, asked_more, corrected, early_hold_times_out):
            with self.subTest(ended=ended.__name__):
                phone = await self.phone()
                try:
                    session = self.session()
                    await self.stream_mic(phone)
                    with mock.patch.object(voice_gateway, "EARLY_HOLD_S", 0.2):
                        await session.hold()
                        session.busy_actions += 1
                        try:
                            await ended(session)
                            self.assertEqual(session.busy_actions, 1, "the action runs on")
                            self.assertTrue(session.held, f"{ended.__name__} during the action: the conversation stays muted")
                            self.assertTrue(session.holding, "the action still runs: its hold is still in force")
                            self.assertTrue(session.quiet)
                        finally:
                            session.busy_actions -= 1
                        await session.release()
                    self.assertFalse(session.holding)
                    self.assertFalse(session.quiet)
                finally:
                    await self.hang_up(phone)

    async def test_a_hold_that_arrives_while_continuous_starts_stays_in_force(self):
        phone = await self.phone("idle")
        session = self.session()
        opening = asyncio.create_task(session.set_mode("continuous", "wake"))
        await settled(0.05)
        await session.hold()
        await opening
        self.assertTrue(session.held)
        self.assertTrue(session.quiet)
        await session.release()
        await self.until(lambda: not session.held)  # the wake greeting clip reopens listening when it ends
        self.assertFalse(session.quiet)
        await phone.drop()

    async def test_a_greeting_does_not_lift_the_hold_of_a_running_action(self):
        phone = await self.phone()
        session = self.session()
        voice, synthesize = asyncio.Event(), self.deps.synthesize

        async def slow(text):
            await voice.wait()
            return await synthesize(text)

        self.deps.synthesize = slow
        await session.hold()
        session.busy_actions += 1
        await session.listen(greeting=True)
        self.assertTrue(session.quiet, "the action still runs, and the clip of the greeting has not begun")
        voice.set()
        await self.until(lambda: phone.states()[-2:] == ["speaking", "thinking"])
        self.assertEqual(phone.states()[-2:], ["speaking", "thinking"], "the greeting is heard, and the action still runs")
        session.busy_actions -= 1
        await session.release()
        await self.until(lambda: phone.states()[-1] == "listening")
        self.assertEqual(phone.states()[-1], "listening")
        self.assertFalse(session.quiet)
        await phone.drop()


class ShownReportTest(FaultCase):
    """What she must tell him is shown when it cannot be spoken."""

    async def fails(self, text):
        raise RuntimeError("tts down")

    async def test_a_waiting_question_holds_the_conversation_again_once_the_last_shown_report_has_had_its_time(self):
        later = 0.0
        self.deps.clock = lambda: time.monotonic() + later
        for synthesize in (None, self.fails):
            with self.subTest("no speech" if synthesize is None else "speech fails"):
                self.deps.synthesize = synthesize
                phone = await self.phone()
                session = self.session()
                session.busy_actions += 1  # the action that asks
                asking = asyncio.create_task(session.ask("정말 할까요?", [{"label": "네", "answer": "네 하세요"}]))
                await self.until(lambda: phone.states()[-1:] == ["thinking"])
                await session.report("첫 번째 보고예요.")
                await self.until(lambda: phone.states()[-1] == "listening")
                later += voice_gateway.REPORT_SHOWN_S - 2
                await session.report("두 번째 보고예요.")
                later += 3  # the time of the first is over, that of the second is not
                await settled(0.4)  # a watcher looks every 0.1 s
                self.assertEqual(phone.said(), ["첫 번째 보고예요.", "두 번째 보고예요."])
                self.assertEqual(phone.states()[-1], "listening", "the second report is not cut short by the first one's watcher")
                later += voice_gateway.REPORT_SHOWN_S
                await self.until(lambda: phone.states()[-1] == "thinking", 5.0)
                self.assertEqual(phone.states()[-1], "thinking", "the question still waits")
                await self.press(phone, "네 하세요")
                self.assertEqual(await asyncio.wait_for(asking, 5.0), "네 하세요")
                session.busy_actions -= 1
                await session.release()
                await self.until(lambda: phone.states()[-1] == "listening")
                self.assertEqual(phone.states()[-1], "listening")
                await phone.drop()

    async def test_what_comes_while_a_report_is_still_being_shown_has_the_last_word_on_the_phone(self):
        self.deps.synthesize = None
        for comes, last in (("he ends the conversation", "idle"), ("she speaks to people who are there", "speaking")):
            with self.subTest(comes):
                phone = await self.phone("idle")
                session = self.session()
                await phone.send(type="set_mode", mode="continuous", reason="orb_long_press")
                await self.until(lambda: phone.states() == ["listening"])
                await session.set_state("thinking")
                sending, sent, send = asyncio.Event(), asyncio.Event(), session.send_json

                async def slow(payload, sending=sending, sent=sent, send=send):
                    if json.loads(payload)["type"] == "assistant_text":
                        sending.set()
                        await sent.wait()
                    return await send(payload)

                session.send_json = slow
                showing = asyncio.create_task(session.report("결과는 세 개예요."))
                await asyncio.wait_for(sending.wait(), 5.0)
                speaking, over = None, asyncio.Event()
                if last == "idle":
                    await phone.send(type="set_mode", mode="idle", reason="orb_tap")
                    await self.until(lambda: session.mode == "idle")
                else:
                    speaking = asyncio.create_task(session.address(SimpleNamespace(perform=lambda link, over=over: over.wait())))
                await settled(0.1)  # time to overtake the report
                sent.set()
                await showing
                await self.until(lambda: {"listening", last} <= set(phone.states()[2:]), 5.0)
                self.assertEqual(phone.states(), ["listening", "thinking", "listening", last])
                over.set()
                if speaking is not None:
                    await speaking
                await phone.drop()


class SoundWithoutWordsTest(FaultCase):
    async def test_two_answers_that_wait_at_once_do_not_halve_her_patience(self):
        with mock.patch.object(voice_gateway, "PATIENCE_S", 2.0):
            phone = await self.phone()
            session = self.session()

            async def rattles():
                while True:
                    await phone.sound(tone(FRAME_SAMPLES / SAMPLE_RATE, 0.3))
                    await asyncio.sleep(FRAME_SAMPLES / SAMPLE_RATE)

            rattling = asyncio.create_task(rattles())
            await self.until(lambda: session.vad.active)
            telling = asyncio.create_task(session.report("결과는 세 개예요."))
            await self.until(lambda: self.spoken)  # it is ready to be said, and waits
            began = time.monotonic()
            song = asyncio.create_task(session.let_boss_finish())  # as a song that has been found does (``Actions``)
            await self.until(lambda: "speaking" in phone.states())
            self.assertGreater(time.monotonic() - began, 0.9 * voice_gateway.PATIENCE_S)
            self.assertIn("speaking", phone.states())
            await asyncio.gather(telling, song)
            rattling.cancel()
            await phone.drop()


class HoldTest(FaultCase):
    """The phone is muted: he is heard for as long as he holds the screen, and she answers when he has let go."""

    recognition_s = 0.0

    async def asyncSetUp(self):
        await super().asyncSetUp()
        recognise = self.deps.transcribe

        async def transcribe(wav):
            await asyncio.sleep(self.recognition_s)
            return await recognise(wav)

        async def refuses(text, turns, music):
            return False

        self.deps.transcribe, self.deps.for_her = transcribe, refuses

    def times(self, **seconds):
        for name, value in seconds.items():
            patch = mock.patch.object(side_talk if name in ("PRESS_S", "UNKNOWN_S") else voice_gateway, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def silence(self, phone):
        """From now on the phone sends silence in the place of his voice, in real time."""
        mic = asyncio.create_task(HoldAndClipTest.quiet_room(phone, FRAME_SAMPLES / SAMPLE_RATE))
        self.addCleanup(mic.cancel)

    async def lets_go(self, phone):
        await phone.send(type="release")
        self.silence(phone)

    async def mutes(self, phone):
        await phone.send(type="set_mode", mode="tap", reason="mute")
        self.silence(phone)

    @staticmethod
    async def pause(phone, frames=8):
        await phone.sound(np.zeros(frames * FRAME_SAMPLES, np.float32))

    async def is_idle(self, session, limit=4.0):
        await self.until(lambda: session.mode == "idle", limit)
        self.assertEqual(session.mode, "idle")

    @staticmethod
    def his(session):
        return [text for role, text in session.transcript if role == "user"]

    async def talking(self):
        """An open conversation in which she has answered him and, since then, they have talked among themselves."""
        phone = await self.phone()
        session = self.session()
        now = session.deps.clock()
        session.turn.assistant_voice(now)
        session.side.for_her_at, session.side.aside_at = -1e9, now
        return phone, session

    async def held(self):
        phone = await self.phone("idle")
        session = self.session()
        await phone.send(type="set_mode", mode="tap", reason="orb_hold")
        await self.until(lambda: session.turn.held)
        return phone, session

    async def test_the_exchange_stays_open_while_he_holds_and_ends_when_he_lets_go_without_a_word(self):
        with mock.patch.object(voice_gateway, "TAP_NO_SPEECH_SECONDS", 0.3), mock.patch.object(voice_gateway, "LET_GO_S", 0.1):
            phone, session = await self.held()
            await asyncio.sleep(1.0)
            self.assertEqual(session.mode, "tap")
            await phone.send(type="release")
            await self.until(lambda: session.mode == "idle", 1.0)
            self.assertEqual(session.mode, "idle")

    async def test_what_he_said_is_taken_as_soon_as_he_lets_go_and_the_exchange_ends_after_the_answer(self):
        self.mind(template="time")
        self.heard.append("몇 시야?")
        phone, session = await self.held()
        await phone.sound(tone(0.8, 0.3))  # up to the moment he lets go, with no pause after it
        self.assertEqual(self.heard, ["몇 시야?"], "he may still go on")
        await phone.send(type="release")
        await self.until(lambda: not self.heard, 0.3)
        self.assertEqual(self.heard, [], "no pause is waited for")
        await self.until(phone.said)
        self.assertEqual(len(phone.said()), 1)
        self.assertEqual(session.mode, "tap", "she is still speaking")
        await self.until(lambda: session.mode == "idle", 6.0)
        self.assertEqual(session.mode, "idle")

    async def test_he_may_hold_again_while_she_answers(self):
        self.mind(template="time")
        phone, session = await self.held()
        await phone.send(type="release")
        await phone.send(type="say", text="몇 시야?")
        await self.until(phone.said)
        await phone.send(type="set_mode", mode="tap", reason="orb_hold")
        await asyncio.sleep(voice_gateway.TAP_IDLE_SECONDS + 1.0)
        self.assertEqual(session.mode, "tap", "her answer is over, and he is still holding the screen")

    async def test_muting_a_conversation_lets_her_finish_and_then_it_is_idle(self):
        self.clip_s = 1.5
        self.mind(template="time")
        phone = await self.phone()
        session = self.session()
        await phone.send(type="say", text="몇 시야?")
        await self.until(phone.said)
        await phone.send(type="set_mode", mode="tap", reason="mute")
        await self.until(lambda: session.mode == "idle", 8.0)
        self.assertEqual(session.mode, "idle")
        self.assertGreater(phone.voice_s, 1.4, "nothing of the answer was cut off")

    async def test_muting_a_conversation_in_which_nothing_goes_on_ends_it_at_once(self):
        phone = await self.phone()
        session = self.session()
        await asyncio.sleep(voice_gateway.LET_GO_S)
        await phone.send(type="set_mode", mode="tap", reason="mute")
        await self.until(lambda: session.mode == "idle", 1.0)
        self.assertEqual(session.mode, "idle")

    async def test_what_he_said_to_somebody_else_does_not_become_hers_because_he_mutes(self):
        self.mind(template="none")
        for moment in ("while he speaks", "while it is recognised"):
            with self.subTest(moment):
                self.recognition_s = 0.3
                self.heard.append("그건 형이 먼저 먹었잖아")
                phone, session = await self.talking()
                await phone.sound(tone(0.8, 0.3))
                if moment == "while it is recognised":
                    await self.pause(phone)
                    self.assertTrue(session.boss_goes_on())
                await self.mutes(phone)
                await self.is_idle(session)
                self.assertEqual(self.heard, [], "it was heard")
                self.assertEqual((phone.said(), self.his(session), [e for e in phone.events if e["type"] == "user_text"]), ([], [], []))

    async def test_what_he_said_to_her_is_answered_after_he_has_muted(self):
        self.mind(template="time")
        self.times(TAP_IDLE_SECONDS=0.3, UNKNOWN_S=0.3)
        self.recognition_s = 1.0
        self.heard.append("벨로디 몇 시야?")
        phone, session = await self.talking()
        await phone.sound(tone(0.8, 0.3))
        await self.mutes(phone)
        await self.until(phone.said)
        self.assertEqual(len(phone.said()), 1)
        await self.is_idle(session)
        self.assertGreater(phone.voice_s, 0.2)
        modes = lambda: [(e["mode"], e["reason"]) for e in phone.events if e["type"] == "mode"][-2:]
        await self.until(lambda: modes()[-1][0] == "idle")
        self.assertEqual(modes(), [("tap", "mute"), ("idle", "turn_end")])

    async def test_every_sentence_of_a_hold_is_for_her(self):
        self.mind(template="time")
        self.heard += ["몇 시야?", "양말은 어디 뒀어"]
        phone, session = await self.held()
        for n in (1, 2):
            await phone.sound(tone(0.8, 0.3))
            await self.pause(phone)
            await self.until(lambda: len(phone.said()) == n and not session.clip_playing and session._sentence is None)
        self.assertEqual((self.his(session), len(phone.said())), (["몇 시야?", "양말은 어디 뒀어"], 2))

    async def test_he_may_think_before_he_speaks_and_is_understood_after_he_has_let_go(self):
        self.mind(template="time")
        self.times(PRESS_S=0.2, TAP_NO_SPEECH_SECONDS=0.3)
        self.recognition_s = 0.6
        self.heard.append("그건 형이 먼저 먹었잖아")
        phone, session = await self.held()
        await self.pause(phone, 40)
        await phone.sound(tone(0.8, 0.3))
        await self.lets_go(phone)
        await self.until(phone.said)
        self.assertEqual((self.his(session), len(phone.said())), (["그건 형이 먼저 먹었잖아"], 1))

    async def test_a_request_is_not_settled_while_he_goes_on_with_it_and_holds(self):
        self.mind(template="time")
        self.times(GOES_ON_S=0.3, MERGE_GAP_S=0.8)
        self.actions.roles.piece_s = 0.1  # she has not begun to answer before he goes on
        whole = "몇 시야? 서울 말고 뉴욕은"
        self.heard += ["몇 시야?", whole]
        phone, session = await self.held()
        await phone.sound(tone(0.8, 0.3))
        await self.pause(phone, 5)
        await phone.sound(tone(5.0, 0.3))  # 0.7 s, as fast as it is sent here
        await self.lets_go(phone)
        await self.until(phone.said)
        self.assertEqual((self.his(session), len(phone.said())), ([whole], 1))

    async def test_a_tap_of_an_older_app_is_still_for_one_request(self):
        self.mind(template="time")
        self.heard += ["몇 시야?", "양말은 어디 뒀어"]
        phone = await self.phone("idle")
        session = self.session()
        await phone.send(type="set_mode", mode="tap", reason="orb_tap")
        await phone.sound(tone(0.8, 0.3))
        await self.pause(phone)
        await self.until(lambda: phone.said() and not session.clip_playing and session._sentence is None)
        await phone.sound(tone(0.8, 0.3))
        await self.pause(phone)
        await self.until(lambda: not self.heard)
        await settled(0.4)
        self.assertEqual((self.heard, self.his(session), len(phone.said())), ([], ["몇 시야?"], 1))

    async def test_a_tap_of_an_older_app_waits_for_his_first_word(self):
        phone = await self.phone("idle")
        await phone.send(type="set_mode", mode="tap", reason="orb_tap")
        self.silence(phone)
        await asyncio.sleep(2.0)
        self.assertEqual(self.session().mode, "tap")

    async def test_a_noise_in_a_hold_is_no_word(self):
        for seconds in (0.14, 0.8):  # a knock, and a sound long enough to be recognised as nothing
            with self.subTest(seconds):
                phone, session = await self.held()
                await phone.sound(tone(seconds, 0.3))
                await self.pause(phone, 2)
                self.assertTrue(session.turn.user_spoke)
                await self.lets_go(phone)
                await settled(0.5)
                self.assertEqual(session.mode, "tap")
                await self.is_idle(session, 1.5)

    async def test_a_second_hold_is_not_over_while_its_words_are_being_recognised(self):
        self.mind(template="time")
        self.times(TAP_IDLE_SECONDS=0.3, LET_GO_S=0.1, UNKNOWN_S=0.3)
        phone, session = await self.held()
        session.turn.assistant_voice(session.deps.clock())  # she has answered the first one
        await self.lets_go(phone)
        await phone.send(type="set_mode", mode="tap", reason="orb_hold")
        await self.until(lambda: session.turn.held)
        self.recognition_s = 1.2
        self.heard.append("몇 시야?")
        await phone.sound(tone(0.8, 0.3))
        await phone.send(type="release")
        await self.until(phone.said)
        self.assertEqual(len(phone.said()), 1)
        self.assertNotIn("turn_end", [e.get("reason") for e in phone.events])

    async def test_a_report_that_does_not_sound_yet_is_heard_after_he_has_muted(self):
        self.times(TAP_IDLE_SECONDS=0.3)
        at_once = self.deps.synthesize

        async def synthesize(text):
            await asyncio.sleep(1.0)
            return await at_once(text)

        self.deps.synthesize = synthesize
        phone, session = await self.talking()
        telling = asyncio.create_task(session.report("부탁하신 정리가 다 끝났어요."))
        await self.until(session._speak_lock.locked)
        await self.mutes(phone)
        self.assertTrue(await telling)
        self.assertGreater(phone.voice_s, 0.2)
        await self.is_idle(session)

    async def test_nobody_waits_for_a_guest_who_cannot_be_heard(self):
        self.times(TAP_IDLE_SECONDS=0.3, LET_GO_S=0.1)
        for ends in ("release", "mute"):
            with self.subTest(ends):
                phone, session = await (self.held() if ends == "release" else self.talking())
                session.context["guests"] = SimpleNamespace(here=lambda: True)
                session.turn.assistant_voice(session.deps.clock())
                await (self.lets_go if ends == "release" else self.mutes)(phone)
                await self.is_idle(session, 1.5)
                del session.context["guests"]
                await phone.drop()

    async def test_a_speech_to_guests_is_stopped_by_a_hold_and_not_by_the_microphone_button(self):
        class Talk:
            stopped, hears = "", staticmethod(lambda text, whole=False: False)

            def stop(self, why):
                self.stopped = why
                session.stop_clip()

            async def perform(self, link):
                for _ in range(15):
                    if not await link.play_frame(tone(FRAME_SAMPLES / SAMPLE_RATE, 0.3)):
                        return

        for mode, reason, stops in (("tap", "mute", False), ("continuous", "orb_unmute", False), ("tap", "orb_hold", True), ("tap", "orb_tap", True)):
            with self.subTest(reason):
                phone, session = await self.talking()
                talk = Talk()
                session.busy_actions += 1  # the request for it
                speaking = asyncio.create_task(session.address(talk))
                await self.until(lambda: len(phone.loud) > 2)
                before = len(phone.events)
                await phone.send(type="set_mode", mode=mode, reason=reason)
                await self.until(lambda: any(e["type"] == "mode" for e in phone.events[before:]))
                self.assertEqual([e for e in phone.events[before:] if e["type"] == "mode"], [{"type": "mode", "mode": mode, "reason": reason}])
                if not stops:
                    self.assertEqual(session.state, "speaking")
                await speaking
                self.assertEqual((talk.stopped, len(phone.loud) == 15), (reason if stops else "", not stops))
                self.assertEqual("thinking" in [e.get("state") for e in phone.events[before:before + 2]], stops)
                session.busy_actions -= 1
                await phone.drop()

    async def test_a_hold_stops_her_where_his_voice_could_not(self):
        self.clip_s = 2.0
        self.mind(template="time")
        for aecho in (True, False):
            with self.subTest(aecho):
                self.aecho = aecho
                phone, session = await self.held()
                await phone.send(type="release")
                await phone.send(type="say", text="몇 시야?")
                await self.until(lambda: phone.voice_s > 0.3)
                await phone.send(type="set_mode", mode="tap", reason="orb_hold")
                await self.until(lambda: session.turn.held)
                await self.until(lambda: not session.clip_playing, limit=4.0)  # with a playback reference she goes on speaking
                await settled(0.05)
                self.assertEqual(phone.voice_s > 1.9, aecho)
                self.assertEqual(session.mode, "tap")
                await phone.drop()

    async def test_an_answer_waits_for_the_end_of_such_a_hold_however_long_it_is(self):
        self.mind(template="time")
        self.times(PATIENCE_S=0.2, TALK_S=0.3)
        for aecho in (True, False):
            with self.subTest(aecho):
                self.aecho = aecho
                self.heard.append("몇 시야?")
                phone, session = await self.held()
                await phone.sound(tone(0.8, 0.3))
                await self.pause(phone)
                await asyncio.sleep(1.5)
                self.assertEqual(bool(phone.said()), aecho)
                await self.lets_go(phone)
                await self.until(phone.said)
                self.assertEqual(len(phone.said()), 1)
                await self.is_idle(session, 6.0)
                await phone.drop()


class DecisionTest(FaultCase):
    async def asyncSetUp(self):
        await super().asyncSetUp()
        self.actions.devloop = self.devloop = FakeDevLoop()
        self.actions.watch_dev = lambda: None

    async def announced(self):
        self.actions.roles.text = "노래 카드를 없앴어요. 적용할까요?"
        phone = await self.phone()
        await self.actions.announce_dev("fold", self.devloop.task)
        await self.until(lambda: self.session().question is not None)
        self.mind(template="approve", action={"target": "dev"}, say="네.")
        return phone, self.session()

    async def says(self, session, text):
        """Through the gateway, which hands his words to a question that waits."""
        await session.on_user_text(text, began=session.deps.clock())
        await self.until(lambda: session.busy_actions == 0)
        await asyncio.sleep(0.05)

    async def test_approval_examples(self):
        """The contract's table supplies the inputs and outcomes, not the wording of any prompt or hint."""
        contract = Path(__file__).resolve().parents[2] / "docs" / "cuestream-contract.md"
        table = contract.read_text().split("<!-- approval-cases -->", 1)[1].strip().partition("\n\n")[0]
        rows = table.splitlines()[2:]  # skip the column names and separator
        self.assertTrue(rows)
        buttons = {"APPLY": actions.APPLY, "SEND_BACK": actions.SEND_BACK, "UPDATE": actions.UPDATE}
        changes = {"change": self.actions.dev_question, "unfit": self.actions.unfit_question}
        for row in rows:
            with self.subTest(case=row):
                action, allowed, ttl, link, target, reply, expected = (cell.strip() for cell in row.strip().strip("|").split("|"))
                phone = await self.phone()
                session = self.session()
                question = self.actions.update_question(session, self.devloop.task.version) if action == "update" else changes[action](self.devloop.task)
                by_word = actions.by_word(question)
                self.assertEqual(allowed, "yes" if by_word else "no")
                asking = asyncio.create_task(session.ask(question.text, question.buttons, float(ttl), by_word=by_word))
                await self.until(lambda: session.question is not None or asking.done())
                shown = session.question
                if link == "idle":
                    await session.set_mode("idle", "orb")
                elif link == "dropped":
                    await phone.drop()
                elif link == "new line":
                    back = await self.phone()
                    await back.drop()
                else:
                    self.assertEqual(link, "active")
                    if reply in buttons:
                        await session.on_answer({"id": shown.id if target == "Q" else target, "answer": buttons[reply]["answer"]})
                    elif reply != "—":
                        await session.on_user_text(reply, began=shown.posted_at + 1.0)
                if expected == "ignored":
                    self.assertIs(session.question, shown)
                    await session.end_question(None)
                result = await asyncio.wait_for(asking, 2.0)
                if expected in ("ignored", "end"):
                    self.assertIsNone(result)
                elif expected == "text":
                    self.assertNotIsInstance(result, protocol.Pressed)  # a str subclass
                    self.assertEqual(result, reply)
                else:
                    self.assertIsInstance(result, protocol.Pressed)
                    self.assertEqual((result.question_id, result), (shown.id, buttons[expected]["answer"]))
                if not session.closed:
                    await phone.drop()

    async def test_only_the_button_decides(self):
        phone, session = await self.announced()
        for words in ("첫 번째 걸로 해", "네", "적용해", actions.APPLY["answer"]):
            await self.says(session, words)
            await self.until(lambda: session.question is not None)
            await self.read_out(session)
            self.assertEqual(self.devloop.decisions, [], words)
        self.assertEqual(phone.said().count(actions.PRESS), 1)
        await self.press(phone, actions.APPLY["answer"])
        await self.until(lambda: self.devloop.decisions)
        self.assertEqual(self.devloop.decisions, [("approve", "t1")])

    async def test_her_name_and_the_word_press_the_button(self):
        phone, session = await self.announced()
        await self.read_out(session)
        asked = [e["text"] for e in phone.events if e["type"] == "question" and "text" in e][-1]
        self.assertIn("“벨로디, 승인”", asked)
        self.assertIn(actions.APPLY["label"], asked)
        session.question.posted_at -= 2.0  # it has stood there for a while
        await self.says(session, "벨로디, 승인")
        await self.until(lambda: self.devloop.decisions)
        self.assertEqual(self.devloop.decisions, [("approve", "t1")])

    async def test_the_word_presses_nothing_when_it_may_not_be_his(self):
        phone, session = await self.announced()
        word = "벨로디, 승인"

        async def over_music():
            await session.on_user_text(word, began=session.deps.clock(), over_sound=True)

        async def typed():
            await session.unheard(word)

        async def begun_before_the_question():
            await session.on_user_text(word, began=session.question.posted_at - 1.0)

        async def among_guests():
            session.context["guests"] = SimpleNamespace(here=lambda: True, stay=lambda: None, heard=lambda lines: lines, for_mind=lambda: "손님")
            try:
                await self.says(session, word)
            finally:
                del session.context["guests"]

        async def without_her_name():
            await self.says(session, "승인")

        for may_be in (over_music, typed, begun_before_the_question, among_guests, without_her_name):
            await self.until(lambda: session.question is not None)
            await self.read_out(session)
            session.question.posted_at -= 2.0  # else it would be too early for any of them
            await may_be()
            await self.until(lambda: session.busy_actions == 0)
            await settled(0.1)
            self.assertEqual(self.devloop.decisions, [], may_be.__name__)
        await self.until(lambda: session.question is not None)
        await self.press(phone, actions.APPLY["answer"])
        await self.until(lambda: self.devloop.decisions)
        self.assertEqual(self.devloop.decisions, [("approve", "t1")])

    async def test_the_word_presses_no_question_that_has_only_just_come(self):
        """What he says then was meant for the one before it."""
        phone, session = await self.announced()
        await self.read_out(session)
        await session.on_user_text("벨로디, 승인", began=session.question.posted_at + 0.4)
        await self.until(lambda: session.busy_actions == 0)
        await settled(0.1)
        self.assertEqual(self.devloop.decisions, [])
        await self.until(lambda: session.question is not None)
        await session.on_user_text("벨로디, 승인", began=session.question.posted_at + 1.1)
        await self.until(lambda: self.devloop.decisions)
        self.assertEqual(self.devloop.decisions, [("approve", "t1")])

    async def test_her_own_voice_saying_the_words_of_something_else_presses_nothing(self):
        phone = await self.phone()
        session = self.session()
        asking = asyncio.create_task(session.ask("이대로 보낼까요?", [actions.YES, actions.NO], by_word=True))
        await self.until(lambda: session.question is not None)
        session.question.posted_at -= 2.0
        now = session.deps.clock()
        session.said = "이제 “벨로디, 승인”이라고 말해도 돼요."
        session._voice_marks.append(now)
        await session.on_user_text("벨로디, 승인", began=now)
        self.assertNotIsInstance(await asyncio.wait_for(asking, 2.0), protocol.Pressed)
        await phone.drop()

    async def test_her_own_voice_reading_the_words_presses_nothing(self):
        phone = await self.phone()
        session = self.session()
        asking = asyncio.create_task(session.ask("“벨로디, 승인”이라고 적힌 글을 보낼까요?", [actions.YES, actions.NO], by_word=True))
        await self.until(lambda: session.question is not None)
        session.question.posted_at -= 2.0
        now = session.deps.clock()
        session._voice_marks.append(now)
        await session.on_user_text("벨로디, 승인", began=now)
        answered = await asyncio.wait_for(asking, 2.0)
        self.assertNotIsInstance(answered, protocol.Pressed)
        await phone.drop()

    async def test_an_answer_to_another_question_never_applies_or_sends_back_a_change(self):
        """A change waits for hours. Meanwhile Velody asks other things, with numbered choices or about other approvals."""
        for question in ("빌드 탭이 물어봐요. 첫 번째는 지우기, 두 번째는 남겨 두기예요.", "정리 탭이 승인을 기다려요. 승인할까요?",
                         "빌드 탭이 보스를 기다리고 있어요."):
            for words in ("첫 번째 걸로 해", "두 번째", "네", "응 그렇게 해", "승인해", "반려해"):
                phone, session = await self.announced()
                await session.report(question)
                if words in ("두 번째", "반려해"):
                    self.mind(template="reject", action={"target": "dev"}, say="네.")
                await self.says(session, words)
                self.assertEqual(self.devloop.decisions, [], (question, words))
                self.actions._dev_announced.clear()
                await phone.drop()

    async def test_a_decision_after_another_question_brings_its_own_back(self):
        phone, session = await self.announced()
        await session.report("정리 탭이 승인을 기다려요. 승인할까요?")
        await self.says(session, "승인해")
        await self.until(lambda: "노래 카드 없애 줘" in phone.said()[-1])
        self.assertIn("노래 카드 없애 줘", phone.said()[-1], "the change is named")
        await self.until(lambda: session.question is not None)  # he hears the question out: a yes into it is no answer to it
        self.assertEqual(self.devloop.decisions, [])
        await self.press(phone, actions.APPLY["answer"])
        await self.until(lambda: self.devloop.decisions)
        self.assertEqual(self.devloop.decisions, [("approve", "t1")])

    async def test_a_choice_made_before_the_question_was_spoken_is_not_an_answer_to_it(self):
        phone = await self.phone()
        session = self.session()
        await session.report("첫 번째는 커피, 두 번째는 차예요.")
        self.clip_s = 0.8
        telling = asyncio.create_task(self.actions.announce_dev("fold", self.devloop.task))
        await asyncio.sleep(0.05)
        self.mind(template="approve", action={"target": "dev"}, say="네.")
        await self.says(session, "첫 번째 걸로 해")
        await telling
        await settled(0.3)
        self.assertEqual(self.devloop.decisions, [])
        await phone.drop()

    async def test_yes_to_another_question_does_not_start_an_update(self):
        self.devloop.task.stage = "released"
        phone, session = await self.announced()
        self.mind(template="approve", action={"target": "update"}, say="네.")
        await session.report("커피 한 잔 하실래요?")
        await self.says(session, "네")
        await self.until(lambda: phone.said()[-1] == "새 버전을 지금 받을까요?")
        self.assertEqual([e for e in phone.events if e["type"] == "app_update"], [])
        await phone.drop()

    async def test_while_no_model_answers_nothing_is_decided(self):
        phone, session = await self.announced()
        with mock.patch.object(self.actions.roles, "stream_role", side_effect=role_pool.RoleError("429")):
            await self.says(session, "승인해")
        self.assertEqual(self.devloop.decisions, [])


if __name__ == "__main__":
    unittest.main()
