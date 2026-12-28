"""The gateway as a whole when things go wrong: a phone that drops, models that refuse, noise, late answers.

A real phone link, the real gateway and the real action lane; only ears, voice, models and the stage are played.
"""

import asyncio
import base64
import contextlib
import io
import json
import math
import sys
import tempfile
import time
import unittest
import wave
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
from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, Frame, HaruSession, f32_to_pcm16
from test_actions import LOOK_UP, SNOW, FakeAgent, FakeDevLoop, FakeMusic, FakeRoles, FakeStage, FakeWeather, fact, settled
from voice_gateway import Deps, Gateway


def tone(seconds: float, amp: float = 0.1) -> np.ndarray:
    return (amp * np.sin(2 * np.pi * 220 * np.arange(int(seconds * SAMPLE_RATE)) / SAMPLE_RATE)).astype(np.float32)


TWO_PIECES = "부탁하신 정리가 다 끝났어요. 이제 남은 일은 하나뿐이에요."
CLIP_HEARD_S = 3 * FRAME_SAMPLES / SAMPLE_RATE  # a 0.3 s clip is sent as three packets of a frame each
PIECES = ["부탁하신 정리가 다 끝났어요.", "이제 남은 일은 하나뿐이에요."]


class HaruStandIn:
    """The Haru server, played: it refuses the handshake while ``refusing`` is set; once it accepts a link it says
    ``session.created`` and answers every frame it is sent with one of its own, voiced while ``talking`` is set.
    ``drop`` closes the links it has, as a server that restarts does."""

    def __init__(self, refusing=True):
        self.refusing, self.talking, self.links = refusing, False, []

    async def handler(self, ws):
        self.links.append(ws)
        try:
            await ws.send(json.dumps({"type": "session.created"}))
            async for message in ws:
                if json.loads(message).get("type") == "input_audio_buffer.append":
                    audio = tone(FRAME_SAMPLES / SAMPLE_RATE, 0.3) if self.talking else np.zeros(FRAME_SAMPLES, np.float32)
                    await ws.send(json.dumps({"type": "response.output_audio.delta", "delta": base64.b64encode(f32_to_pcm16(audio)).decode()}))
        except websockets.ConnectionClosed:  # the server restarted it (``drop``)
            pass
        finally:
            self.links.remove(ws)

    async def drop(self):
        for ws in list(self.links):
            await ws.close(code=1012, reason="restart")

    def process_request(self, connection, request):
        if self.refusing:
            return connection.respond(503, "full\n")


def reference_voice():
    """A 16-bit 24 kHz WAV, as the reference voice the real HaruSession is opened with."""
    buffer = io.BytesIO()
    with wave.open(buffer, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SAMPLE_RATE)
        w.writeframes(f32_to_pcm16(tone(0.1)))
    return buffer.getvalue()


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
        Haru.open_now = 0
        self.shorten()
        self.heard = []  # what recognition makes of the next sounds
        self.spoken = []  # what was synthesized, in order

        async def transcribe(wav):
            return self.heard.pop(0) if self.heard else ""

        async def synthesize(text):
            self.spoken.append(text)
            return tone(self.clip_s)

        self.deps = Deps(haru_factory=Haru, reference_wav=lambda: b"", transcribe=transcribe, synthesize=synthesize,
                         match_wake=phrases.match_wake, match_stop=phrases.match_stop, strip_wake=phrases.strip_wake)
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

    async def test_an_answer_cut_off_by_the_drop_is_told_again_and_leaves_no_conversation_open(self):
        self.clip_s = 1.0
        self.mind(template="time")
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

    async def test_what_the_silent_conversation_thinks_is_not_shown_as_velody_s_words(self):
        """Live on 2026-12-22: "네 반가" stood on the screen after a report, and nobody had said it."""
        async def thinks(haru, frame):
            return Frame(np.zeros(FRAME_SAMPLES, np.float32), "반가", 1)

        with mock.patch.object(Haru, "step", thinks):
            phone = await self.phone()
            await self.session().report("다 됐어요.")
            await phone.sound(np.zeros(SAMPLE_RATE // 2, np.float32))
            self.assertEqual(phone.said(), ["다 됐어요."])

    async def test_an_action_that_ends_during_its_acknowledgement_lets_the_conversation_be_heard_after_it(self):
        self.mind(wait="잠깐 볼게요.", **LOOK_UP)
        self.actions.stage = FakeStage({"web": "330미터"}, delay=0.2)
        self.actions.wanted = lambda session, turn: False  # what is found is stale: it ends without an answer
        self.clip_s = 1.0
        with mock.patch.object(answer, "WAIT_S", 0.1):
            phone = await self.phone()
            session = self.session()
            first = session.haru
            await session.hold_haru()
            session.busy_actions += 1
            await session.act("어 그래 그거")
            await asyncio.sleep(0.05)  # guard: fixed-wait: the moment while it still sounds
            self.assertTrue(session.clip_playing)
            self.assertTrue(session.quiet, "two voices at once")
            self.assertIs(session.haru, first, "the conversation is muted while the clip plays, not closed")
            self.assertFalse(first.closed)
            await asyncio.sleep(1.5)
        self.assertIs(session.haru, first, "Velody would be deaf to small talk until the next request")
        self.assertFalse(session.quiet)
        self.assertEqual(Haru.open_now, 1, "the same conversation goes on after the clip")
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
        first = session.haru
        self.assertIsNotNone(first)
        for resume in (session.release_haru, session.open_haru, lambda: session.report("빌드가 끝났어요."), lambda: session.ack("잠시만요.")):
            await resume()
            await settled(0.05)
            self.assertTrue(session.quiet, "Haru would talk over the question while the order waits")
            self.assertIs(session.haru, first, "the conversation is muted, not closed")
            self.assertEqual(Haru.open_now, 1)
        self.assertEqual(self.orders, [])
        await self.press(phone, actions.YES["answer"])
        await self.until(lambda: self.orders and not session.quiet)
        self.assertEqual(len(self.orders), 1)
        self.assertIn("테스트 돌려", self.orders[0])
        self.assertIs(session.haru, first)
        self.assertFalse(session.quiet)
        self.assertEqual(Haru.open_now, 1)
        await phone.drop()

    async def test_an_action_that_asks_for_an_order_leaves_the_phone_listening(self):
        phone, session = await self.ordered()
        await settled(0.1)
        shown, = phone.questions()
        self.assertEqual((shown["text"], shown["buttons"]), (self.QUESTION, [actions.YES, actions.NO]))
        self.assertTrue(session.quiet, "Haru would talk over the answer while the order waits")
        self.assertEqual(Haru.open_now, 1)
        self.assertEqual(session.state, "listening", "the phone must not be left on thinking while the order waits")
        states = [event["state"] for event in phone.events if event["type"] == "state"]
        self.assertEqual(states[-1], "listening")
        await phone.drop()

    async def test_a_question_that_ends_without_a_word_gives_the_conversation_back(self):
        """Refused with the button, stopped, or left alone until it expires: nothing is said, and Haru must be heard again."""
        for ends in ("refused", "stopped", "expired"):
            with self.subTest(ends), mock.patch.object(answer, "QUESTION_TTL_S", 0.8 if ends == "expired" else 180.0):
                phone, session = await self.ordered()
                first = session.haru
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
                self.assertIs(session.haru, first)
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
                await self.until(lambda: len(self.orders) == orders and session.haru is not None and not session.quiet)
                self.assertEqual(len(self.orders), orders)
                self.assertIsNotNone(session.haru)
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

    async def test_direct_opens_do_not_unmute_the_conversation_while_an_order_waits_for_an_answer(self):
        phone, session = await self.ordered()
        first = session.haru
        await session.open_haru()
        self.assertIs(session.haru, first, "a direct open neither closes nor doubles the conversation")
        self.assertTrue(session.quiet)
        self.assertEqual((session.state, Haru.open_now), ("listening", 1))
        await session.set_mode("idle", "stop_phrase")  # he has left: the question ends, and nothing of it is done
        self.assertIsNone(session.question)
        self.assertEqual(Haru.open_now, 0)
        await session.set_mode("continuous", "wake")
        await settled(0.05)
        self.assertIsNotNone(session.haru, "with the question gone the conversation opens again")
        self.assertFalse(session.quiet)
        self.assertEqual((Haru.open_now, self.orders), (1, []))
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

    async def test_a_failed_step_rebuilds_the_conversation_muted_while_the_order_waits(self):
        phone, session = await self.ordered()
        first, step = session.haru, Haru.step

        async def fails_once(haru, frame):
            if haru is first:
                raise voice_gateway.HaruError("engine", "the speech model dropped a frame")
            return await step(haru, frame)

        with mock.patch.object(Haru, "step", fails_once):
            for _ in range(40):
                await phone.sound(np.zeros(FRAME_SAMPLES, np.float32))
                if first.closed and session.haru not in (None, first):
                    break
            await settled(0.1)
            self.assertTrue(first.closed)
            self.assertIsNotNone(session.haru, "a waiting question does not leave the conversation closed")
            self.assertIsNot(session.haru, first)
            self.assertTrue(session.quiet, "and Haru does not talk over it")
            self.assertEqual(Haru.open_now, 1)
            self.assertIsNotNone(session.question)
            await self.press(phone, actions.YES["answer"])
            await self.until(lambda: self.orders and not session.quiet)
        self.assertEqual(len(self.orders), 1)
        await phone.drop()

    async def test_a_conversation_rebuilt_behind_the_lock_stays_muted_under_a_question(self):
        phone, session = await self.ordered()
        await session.haru_lock.acquire()
        haru, session.haru = session.haru, None
        opening = asyncio.create_task(session.open_haru())
        await settled(0.05)
        session.haru, session.held = haru, False  # the rollover has just finished
        session.haru_lock.release()
        await opening
        self.assertTrue(session.quiet, "Haru does not talk over the question")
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


class OneSessionTest(FaultCase):
    """One Haru session for the whole conversation (#87): a hold, a clip, a song only mute it."""

    HARU_PEAK = 0.3 * 32768  # the played Haru speaks at 0.3, clips at 0.1

    async def asyncTearDown(self):
        if getattr(self, "mic", None) is not None:
            self.mic.cancel()
        await super().asyncTearDown()

    @staticmethod
    async def talks(haru, frame):
        haru.index += 1
        if haru.index % 11 >= 6:  # like speech: a sentence, then a pause before the next one
            return Frame(np.zeros(FRAME_SAMPLES, np.float32), "", haru.index)
        return Frame(tone(FRAME_SAMPLES / SAMPLE_RATE, 0.3), "네", haru.index)

    def haru_heard(self, phone, since):
        """The number of voiced packets from Haru the phone got after packet ``since``."""
        return sum(1 for peak in phone.loud[since:] if peak > self.HARU_PEAK / 2)

    async def hears_haru_again(self, phone, session):
        """Haru is in turn again: the phone must get its voice."""
        since = len(phone.loud)
        await self.stream_mic(phone)
        session._haru_voice_at = session.invited_at = session.deps.clock()
        await self.until(lambda: self.haru_heard(phone, since) >= 3)
        self.assertGreaterEqual(self.haru_heard(phone, since), 3, "the phone must hear Haru again")
        return since

    async def test_one_haru_session_lasts_over_a_hold_a_clip_and_the_release(self):
        phone = await self.phone()
        session = self.session()
        first = session.haru
        self.clip_s = 0.6
        with mock.patch.object(Haru, "step", self.talks):
            await self.hears_haru_again(phone, session)
            await session.hold_haru()
            before = len(phone.loud)
            session.busy_actions += 1
            try:
                await session.ack("네, 확인해 볼게요.")
                self.assertIs(session.haru, first, "a hold mutes the conversation, it does not close it")
                self.assertFalse(first.closed)
                self.assertTrue(session.quiet, "the acknowledgement must not resume the conversation before the result")
                self.assertEqual(self.haru_heard(phone, before), 0, "Haru is not heard while the action runs")
            finally:
                session.busy_actions -= 1
            await session.release_haru()
            await self.hears_haru_again(phone, session)
            self.assertIs(session.haru, first)
            telling = asyncio.create_task(session.report("결과는 세 개예요."))
            await self.until(lambda: session.clip_playing)
            await asyncio.sleep(0.05)
            during = len(phone.loud)
            while session.clip_playing:
                self.assertEqual(self.haru_heard(phone, during), 0, "Haru is not heard while the clip plays")
                await settled(0.02)
            await asyncio.wait_for(telling, 5)
            await self.hears_haru_again(phone, session)
        self.assertFalse(session.quiet)
        self.assertEqual(Haru.open_now, 1, "hold, clips and release keep the one session")
        await phone.drop()

    async def test_haru_s_output_is_dropped_while_a_clip_plays_so_two_voices_never_overlap(self):
        phone = await self.phone()
        session = self.session()
        first = session.haru
        self.clip_s = 1.0
        with mock.patch.object(Haru, "step", self.talks):
            await self.hears_haru_again(phone, session)
            talking = session.haru.index
            telling = asyncio.create_task(session.report("결과는 세 개예요."))
            await self.until(lambda: session.clip_playing)
            await asyncio.sleep(0.1)
            during = len(phone.loud)
            while session.clip_playing:
                self.assertEqual(self.haru_heard(phone, during), 0, "the phone hears the clip alone")
                await settled(0.05)
            self.assertGreater(session.haru.index, talking + 5, "Haru went on being stepped while muted")
            clip = [i for i, peak in enumerate(phone.loud) if 0 < peak <= self.HARU_PEAK / 2]
            self.assertTrue(clip, "the clip reached the phone")
            later = [i for i, peak in enumerate(phone.loud) if peak > self.HARU_PEAK / 2 and min(clip) < i < max(clip)]
            self.assertEqual(later, [], "no Haru voice between the clip's first and last packet")
            await asyncio.wait_for(telling, 5)
            since = await self.hears_haru_again(phone, session)
            self.assertGreater(since, max(clip), "Haru is heard again only once the clip has ended")
        self.assertIs(session.haru, first)
        self.assertFalse(session.quiet)
        self.assertEqual(Haru.open_now, 1, "the clip did not rebuild the session")
        await phone.drop()

    async def test_music_playing_mutes_the_conversation_and_music_stopping_unmutes_it(self):
        phone = await self.phone()
        session = self.session()
        first = session.haru
        with mock.patch.object(Haru, "step", self.talks), mock.patch.object(voice_gateway, "MUSIC_GAP_S", 0.2):
            await self.hears_haru_again(phone, session)
            await session.music_requested()
            self.assertTrue(session.music_playing)
            self.assertTrue(session.quiet, "the song must not be answered")
            self.assertIs(session.haru, first, "music mutes the conversation, it does not close it")
            self.assertFalse(first.closed)
            await session.music_reported(True)
            before = len(phone.loud)
            await settled(0.5)
            self.assertEqual(self.haru_heard(phone, before), 0, "Haru is not heard while the song plays")
            await session.release_haru()
            self.assertTrue(session.quiet, "a release while the song plays changes nothing")
            await session.music_reported(False)
            await self.hears_haru_again(phone, session)
            self.assertFalse(session.music_playing)
        self.assertIs(session.haru, first)
        self.assertFalse(session.quiet)
        self.assertEqual(Haru.open_now, 1, "the song did not rebuild the session")
        await phone.drop()

    # ---- review round one of PR #93: what happened when the mute lifted or a session was rebuilt

    class Voice:
        """A played Haru that can be told to talk on without a pause (``guess``) or to be silent (``still``).
        Otherwise it says a sentence and pauses, like ``talks``. ``silent_run`` counts its silent frames in a row."""

        def __init__(self, pause: int = 5):
            self.guess, self.still, self.silent_run = False, False, 99
            self.pause = pause  # silent frames after each six-frame sentence
            self.fail_now = False
            voice = self

            async def step(haru, frame):
                haru.index += 1
                if voice.fail_now:
                    voice.fail_now = False
                    raise RuntimeError("the speech model dropped a frame")
                voiced = not voice.still and (voice.guess or haru.index % (6 + voice.pause) < 6)
                voice.silent_run = 0 if voiced else voice.silent_run + 1
                if not voiced:
                    return Frame(np.zeros(FRAME_SAMPLES, np.float32), "", haru.index)
                return Frame(tone(FRAME_SAMPLES / SAMPLE_RATE, 0.3), "추측" if voice.guess else "네", haru.index)

            self.step = step

    async def stream_mic(self, phone, pace=0.02):
        """The phone goes on streaming its microphone, silence as in a quiet room; Haru moves only while it does.
        ``pace`` is the seconds it takes to send one frame: ``FRAME_SECONDS`` is real time."""
        if getattr(self, "mic", None) is None:
            self.mic = asyncio.create_task(self.quiet_room(phone, pace))

    @staticmethod
    async def quiet_room(phone, pace):
        silence = f32_to_pcm16(np.zeros(FRAME_SAMPLES, np.float32))
        while True:
            await phone.ws.send(silence)
            await asyncio.sleep(pace)

    async def boss_speaks(self, session, seconds=0.6):
        """An utterance of the boss's reaches recognition (what it makes of them is ``heard``)."""
        session.turn.user_voice(session.deps.clock())  # as the microphone level does while he speaks
        session.enqueue_segment(tone(seconds, 0.3))
        await asyncio.sleep(0)

    async def hang_up(self, phone):
        """Between two phones of one test: the old one takes its microphone stream with it."""
        self.mic.cancel()
        self.mic = None
        await phone.drop()

    async def wait_frames(self, haru, count):
        end = haru.index + count
        await self.until(lambda: haru.index >= end)

    # ---- review round two of PR #93: after an acknowledgement, when synthesis fails, and overlapping rebuilds

    @staticmethod
    def recording_opens(opens):
        """A ``Haru.open`` that notes what each session was opened for."""
        async def open(haru, card, ref, speak_first=False):
            Haru.open_now += 1
            opens.append((speak_first, card))
        return open

    async def test_haru_s_answer_begun_after_a_clip_is_heard_only_once_the_boss_speaks_again(self):
        """The clip answered what the boss asked a moment ago. Haru, which begins its own answer as the mute
        lifts (0.6 s sentences with 0.4 s pauses), is not heard on the strength of words that are answered."""
        phone = await self.phone()
        session = self.session()
        first = session.haru
        voice = self.Voice(pause=4)
        self.clip_s = 1.5
        with mock.patch.object(Haru, "step", voice.step):
            await self.stream_mic(phone, pace=voice_gateway.FRAME_SECONDS)
            await self.hears_haru_again(phone, session)
            voice.still = True  # Haru has said its piece: the clip does not wait for it
            await session.hold_haru()
            session.busy_actions += 1
            await session.ack("부탁하신 정리는 다 됐어요.")
            session.busy_actions -= 1
            session.invited_at = session.deps.clock()  # his question was recognised just before the clip answered it
            voice.still = False  # Haru starts to answer that question as the mute lifts
            await session.release_haru()
            shown = phone.said()
            before = len(phone.loud)
            lifted = time.monotonic()
            while time.monotonic() - lifted < 8:
                self.assertEqual(self.haru_heard(phone, before), 0, "the clip answered the boss: Haru's answer to the same words is not heard after it")
                await settled(0.2)
            self.assertEqual(phone.said()[len(shown):], [], "nor shown")
            self.heard.append("몇 시야?")  # he asks something else: recognising it invites Haru again
            await self.boss_speaks(session)
            await self.until(lambda: self.haru_heard(phone, before) >= 3)
            self.assertGreaterEqual(self.haru_heard(phone, before), 3, "the phone must hear Haru's answer to the new question")
        self.assertIs(session.haru, first, "the same conversation goes on")
        self.assertEqual(Haru.open_now, 1)
        await phone.drop()

    async def test_a_rebuild_after_a_spoken_acknowledgement_keeps_the_conversation_muted_while_the_action_runs(self):
        for rebuild in ("rollover", "failed step"):
            with self.subTest(rebuild):
                phone = await self.phone()
                session = self.session()
                first = session.haru
                voice = self.Voice()
                with mock.patch.object(Haru, "step", voice.step):
                    await self.hears_haru_again(phone, session)
                    await session.hold_haru()
                    session.busy_actions += 1
                    try:
                        await session.ack("네, 확인해 볼게요.")
                        session.invited_at = session.deps.clock()  # his question would be answered at once, were the conversation not muted
                        rollover = mock.patch.object(voice_gateway, "ROLLOVER_FRAMES", first.index + 3)
                        if rebuild == "rollover":
                            rollover.start()
                        else:
                            voice.fail_now = True
                        try:
                            await self.until(lambda: session.haru is not first)
                        finally:
                            rollover.stop()
                        before = len(phone.loud)
                        await self.wait_frames(session.haru, 8)
                        self.assertTrue(first.closed, "the conversation was rebuilt")
                        self.assertTrue(session.held, "the action still runs: the new session must stay muted")
                        self.assertTrue(session.quiet)
                        self.assertEqual(self.haru_heard(phone, before), 0, "Haru is not heard while the action runs")
                    finally:
                        session.busy_actions -= 1
                    await session.release_haru()
                    await self.hears_haru_again(phone, session)
                self.assertEqual(Haru.open_now, 1, "one conversation is open afterwards")
                await self.hang_up(phone)

    async def test_an_action_that_ends_while_its_acknowledgement_still_plays_is_resumed_by_it_unless_work_is_registered(self):
        for working in (False, True):
            with self.subTest(working):
                phone = await self.phone()
                session = self.session()
                first = session.haru
                with mock.patch.object(Haru, "step", self.talks):
                    await self.hears_haru_again(phone, session)
                    await session.hold_haru()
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
                        await session.release_haru()
                    await self.hears_haru_again(phone, session)
                self.assertFalse(session.quiet)
                self.assertFalse(session.holding)
                self.assertIs(session.haru, first)
                self.assertEqual(Haru.open_now, 1)
                await self.hang_up(phone)

    async def test_no_rollover_fires_while_a_clip_plays_and_one_fires_after_it(self):
        phone = await self.phone()
        session = self.session()
        first = session.haru
        self.clip_s = 1.5
        with mock.patch.object(Haru, "step", self.talks):
            await self.hears_haru_again(phone, session)
            await session.hold_haru()
            session.busy_actions += 1
            telling = asyncio.create_task(session.ack("네, 확인해 볼게요."))
            await self.until(lambda: session.clip_playing)
            rollover = mock.patch.object(voice_gateway, "ROLLOVER_FRAMES", first.index + 3)
            rollover.start()
            try:
                await self.wait_frames(first, 8)
                self.assertTrue(session.clip_playing)
                self.assertIs(session.haru, first, "the clip is still being spoken: its words belong to this conversation")
                self.assertFalse(first.closed)
                self.assertEqual([e["state"] for e in phone.events if e["type"] == "state"][-1], "speaking", "the phone does not show listening while Velody speaks")
                await asyncio.wait_for(telling, 8)
                await self.until(lambda: session.haru is not first)
                self.assertTrue(first.closed, "the rollover waits for the clip, then moves the conversation")
            finally:
                rollover.stop()
                session.busy_actions -= 1
            await session.release_haru()
            await self.hears_haru_again(phone, session)
        self.assertEqual(Haru.open_now, 1)
        await phone.drop()

    async def test_a_clip_that_ends_while_a_rollover_is_still_opening_opens_no_third_session(self):
        made, opened = [], []
        original = Haru.open

        async def slow_open(haru, card, ref, speak_first=False):
            await asyncio.sleep(0.8)  # the open outlasts the clip
            opened.append(haru)
            await original(haru, card, ref, speak_first)

        self.deps.haru_factory = lambda: made.append(Haru()) or made[-1]
        self.clip_s = 0.3
        with mock.patch.object(Haru, "open", slow_open), mock.patch.object(Haru, "step", self.talks):
            phone = await self.phone()
            session = self.session()
            await self.hears_haru_again(phone, session)
            first = session.haru
            await session.hold_haru()
            session.busy_actions += 1
            rollover = mock.patch.object(voice_gateway, "ROLLOVER_FRAMES", first.index + 3)
            rollover.start()
            try:
                await self.until(lambda: session.haru is None and len(made) == 2)
            finally:
                rollover.stop()  # one rollover: the session it opens must not roll over in its turn
            self.assertEqual(opened, [first], "the rollover's session is still being opened")
            telling = asyncio.create_task(session.ack("네, 확인해 볼게요."))
            await self.until(lambda: session.clip_playing)
            session.busy_actions -= 1  # the action is over while Velody still speaks
            await asyncio.wait_for(telling, 5)
            self.assertIsNone(session.haru, "the clip is over, the open is not")
            await self.until(lambda: session.haru is not None)
            await settled(0.1)
            self.assertEqual(len(made), 2, "the rollover's session serves the conversation after the clip; nothing opened another")
            self.assertEqual(opened, [first, made[1]])
            self.assertFalse(made[1].closed, "the session that answers is alive")
            self.assertIs(session.haru, made[1])
            await session.release_haru()
            await self.hears_haru_again(phone, session)
            self.assertEqual(len(made), 2)
        self.assertFalse(session.quiet)
        self.assertEqual(Haru.open_now, 1)
        await phone.drop()

    async def test_a_greeting_is_muted_while_an_action_holds(self):
        phone = await self.phone()
        session = self.session()
        with mock.patch.object(Haru, "step", self.talks), \
                mock.patch.object(Haru, "open", self.recording_opens([])):
            await self.hears_haru_again(phone, session)
            first = session.haru
            await session.hold_haru()
            session.busy_actions += 1
            try:
                await session.open_haru(greeting=True)
                self.assertIsNot(session.haru, first)
                before = len(phone.loud)
                await self.wait_frames(session.haru, 8)
                self.assertTrue(session.held, "the action still runs: even a greeting must not be heard over its work")
                self.assertTrue(session.quiet)
                self.assertEqual(self.haru_heard(phone, before), 0)
            finally:
                session.busy_actions -= 1
            await session.release_haru()
            await self.hears_haru_again(phone, session)
        self.assertEqual(Haru.open_now, 1)
        await phone.drop()

    async def test_an_answer_the_synthesizer_cannot_speak_is_heard_from_haru_during_a_hold(self):
        seen = []

        async def down(text):
            raise RuntimeError("tts down")

        async def answer(session, text):
            await session.hold_haru()
            voice.still = False  # the answer: sentences with pauses
            await session.report("세 시예요.")
            seen.append((session.held, session._hushed, session.quiet))

        self.deps.synthesize, self.deps.on_user_text = down, answer
        phone = await self.phone(mode="tap")
        session = self.session()
        first = session.haru
        voice = self.Voice()
        with mock.patch.object(Haru, "step", voice.step), mock.patch.object(Haru, "open", self.recording_opens(opens := [])):
            voice.still = True  # what the tap opened says nothing that could be mistaken for an answer
            await self.stream_mic(phone)
            before = len(phone.loud)
            self.heard.append("몇 시야?")
            await self.boss_speaks(session)
            voice.still = False
            await self.until(lambda: seen and self.haru_heard(phone, before) >= 3)
            self.assertEqual(seen, [(False, False, False)], "the session that speaks the answer is not muted")
            self.assertEqual(opens[-1][0], True, "it is asked to speak first")
            self.assertIn("세 시예요.", opens[-1][1])
            self.assertTrue(first.closed)
            self.assertGreaterEqual(self.haru_heard(phone, before), 3, "the answer reaches the phone")
        self.assertEqual(Haru.open_now, 1)
        self.assertEqual(self.spoken, [])
        await phone.drop()

    async def test_the_rollover_keeps_the_mute_an_action_asked_for(self):
        phone = await self.phone()
        session = self.session()
        first = session.haru
        voice = self.Voice()
        with mock.patch.object(Haru, "step", voice.step):
            await self.hears_haru_again(phone, session)
            await session.hold_haru()
            session.busy_actions += 1
            try:
                with mock.patch.object(voice_gateway, "ROLLOVER_FRAMES", first.index + 3):
                    await self.until(lambda: session.haru is not first)
                before = len(phone.loud)
                await self.wait_frames(session.haru, 8)
                self.assertTrue(first.closed, "the conversation was moved to a fresh session")
                self.assertTrue(session.held, "the action still runs: the fresh session must stay muted")
                self.assertTrue(session.quiet)
                self.assertEqual(self.haru_heard(phone, before), 0, "Haru is not heard while the action runs")
            finally:
                session.busy_actions -= 1
            await session.release_haru()
            await self.hears_haru_again(phone, session)
        self.assertEqual(Haru.open_now, 1, "one conversation is open afterwards, and nothing else rebuilt the session")
        await phone.drop()

    async def test_a_failed_haru_step_keeps_the_mute_an_action_asked_for(self):
        phone = await self.phone()
        session = self.session()
        first = session.haru
        voice = self.Voice()
        with mock.patch.object(Haru, "step", voice.step):
            await self.hears_haru_again(phone, session)
            await session.hold_haru()
            session.busy_actions += 1
            try:
                voice.fail_now = True
                await self.until(lambda: session.haru is not first)
                before = len(phone.loud)
                await self.wait_frames(session.haru, 8)
                self.assertTrue(session.held, "the action still runs: the replacement session must stay muted")
                self.assertTrue(session.quiet)
                self.assertEqual(self.haru_heard(phone, before), 0, "Haru is not heard while the action runs")
            finally:
                session.busy_actions -= 1
            await session.release_haru()
            await self.hears_haru_again(phone, session)
        self.assertEqual(Haru.open_now, 1, "one conversation is open afterwards, and nothing else rebuilt the session")
        await phone.drop()

    async def test_a_hold_that_arrives_while_the_session_is_still_opening_stays_in_force(self):
        async def slow_open(haru, card, ref, speak_first=False):
            await asyncio.sleep(0.4)

        with mock.patch.object(Haru, "open", slow_open), mock.patch.object(voice_gateway, "MUSIC_START_S", 30), \
                mock.patch.object(voice_gateway, "MUSIC_GAP_S", 0.2):
            phone = await self.phone()
            session = self.session()
            await settled(0.1)
            self.assertIsNone(session.haru, "the conversation is still opening")
            await session.music_requested()
            await self.until(lambda: session.haru is not None)
            await asyncio.sleep(0.05)  # guard: fixed-wait: the moment while it still sounds
            self.assertTrue(session.music_playing)
            self.assertTrue(session.held, "the song started before the conversation was open: it must not be answered")
            self.assertTrue(session.quiet)
            await session.music_reported(False)
            await self.until(lambda: not session.quiet)
            self.assertIsNotNone(session.haru, "the song is over: the conversation is heard again")

            await session.set_mode("idle", "stop_phrase")
            opening = asyncio.create_task(session.set_mode("continuous", "wake"))
            await settled(0.1)
            await session.hold_haru()
            await opening
            self.assertTrue(session.held, "a fact check that began during the open must still have the conversation muted")
            self.assertTrue(session.quiet)
            await session.release_haru()
            self.assertFalse(session.quiet)
        await phone.drop()

    async def test_a_guess_haru_began_while_muted_is_not_heard_from_its_middle_once_the_mute_lifts(self):
        phone = await self.phone()
        session = self.session()
        first = session.haru
        voice = self.Voice()
        with mock.patch.object(Haru, "step", voice.step):
            await self.hears_haru_again(phone, session)
            session.invited_at = session.deps.clock()  # he asked for something a moment ago, so the guess is invited
            voice.guess = True  # Haru starts to guess while muted and goes on
            await session.hold_haru()
            shown = phone.said()
            session.busy_actions += 1
            await self.wait_frames(first, 10)
            session.busy_actions -= 1
            await session.release_haru()
            before = len(phone.loud)
            await self.wait_frames(first, 8)
            self.assertEqual(self.haru_heard(phone, before), 0, "the boss must not hear the guess from its middle")
            self.assertEqual(phone.said(), shown, "nor read it")
            voice.guess = False  # Haru pauses
            await self.until(lambda: voice.silent_run >= 5)
            await self.hears_haru_again(phone, session)
        self.assertIs(session.haru, first, "the same conversation goes on")
        self.assertEqual(Haru.open_now, 1)
        await phone.drop()

    async def test_haru_voice_withheld_before_a_clip_is_not_played_nor_shown_after_it(self):
        voice = self.Voice(pause=4)  # Haru's pause is just long enough for it to be heard again at once
        voice.guess = True  # Haru talks although nobody asked; its voice waits for recognition to find words
        with mock.patch.object(Haru, "step", voice.step):
            phone = await self.phone()
            session = self.session()
            first = session.haru
            await phone.sound(tone(0.6, 0.3))  # a sound without words: the microphone is open, so Haru's voice is withheld
            await self.until(lambda: len(session._withheld) >= 3)
            await session.hold_haru()
            session.invited_at = session.deps.clock()  # his words were recognised just before the release
            session.busy_actions += 1
            await session.ack("네, 확인해 볼게요.")
            session.busy_actions -= 1
            await self.stream_mic(phone)
            await session.release_haru()
            before = len(phone.loud)
            await self.wait_frames(first, 8)
            self.assertEqual(self.haru_heard(phone, before), 0, "what was held back before the clip is not played after it")
            self.assertEqual(phone.said(), ["네, 확인해 볼게요."], "nor shown after the clip")
            voice.guess = False
            await self.until(lambda: voice.silent_run >= 4)  # Haru has paused: it may be heard again
            await self.wait_frames(first, 8)  # it pauses, then goes on with its guess
            self.assertEqual(self.haru_heard(phone, before), 0, "the clip answered the boss: Haru's guess is not let through after it")
            self.assertFalse(any("추측" in line for line in phone.said()), "the words held back before the clip are not shown after it")
        self.assertIs(session.haru, first)
        self.assertEqual(Haru.open_now, 1)
        await phone.drop()

    async def test_haru_s_words_are_recorded_before_the_clip_and_a_yes_still_answers_the_question(self):
        phone = await self.phone()
        session = self.session()
        voice = self.Voice()
        self.actions.roles = FakeRoles(template="agent", action={"order": "테스트 돌려"}, say="네, 전할게요.")
        with mock.patch.object(Haru, "step", voice.step):
            await self.hears_haru_again(phone, session)
            voice.still = True  # Haru has said its piece
            await self.until(lambda: voice.silent_run >= 1)
            await session.unheard("그거 해 줘")
            await self.until(lambda: session.question is not None and session.busy_actions == 0)
            await self.read_out(session)
        question = session.question.text
        self.assertEqual(phone.said()[-1], question)
        said = [line for role, line in session.transcript if role == "assistant"]
        self.assertEqual(said[-1], question, "Haru's words come first in the transcript, the question last")
        self.assertTrue(said[:-1] and all("네" in line for line in said[:-1]), "what Haru said is recorded too")
        await asyncio.sleep(1.5)  # long enough for the ticker to record whatever is still pending
        self.assertEqual(next(line for role, line in reversed(session.transcript) if role == "assistant"), question, "a bare yes must still answer the question just asked")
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
        self.assertTrue(session.quiet, "a clip that plays always mutes Haru")
        await asyncio.wait_for(telling, 5)
        await phone.drop()

    async def test_a_hold_records_haru_s_words_at_once(self):
        phone = await self.phone()
        session = self.session()
        voice = self.Voice()
        with mock.patch.object(Haru, "step", voice.step):
            await self.hears_haru_again(phone, session)
            self.assertEqual(session.transcript, [], "Haru's sentence is still being spoken")
            await session.hold_haru()
            self.assertEqual(session.transcript[-1][0], "assistant", "what Haru said is recorded before the action speaks")
            self.assertIn("네", session.transcript[-1][1])
            self.assertEqual(session.assistant_text, "")
        await phone.drop()

    async def test_a_report_spoken_by_haru_when_synthesis_fails_is_not_hushed_by_the_reopening(self):
        phone = await self.phone()
        session = self.session()
        first = session.haru

        async def one_sentence(haru, frame):  # the answer: one sentence as soon as the session is open, then silence
            haru.index += 1
            voiced = haru.index <= 6
            return Frame(tone(FRAME_SAMPLES / SAMPLE_RATE, 0.3) if voiced else np.zeros(FRAME_SAMPLES, np.float32), "네" if voiced else "", haru.index)

        async def down(text):
            raise RuntimeError("tts down")

        self.deps.synthesize = down
        with mock.patch.object(Haru, "step", one_sentence), mock.patch.object(Haru, "open", self.recording_opens(opens := [])):
            await self.hears_haru_again(phone, session)
            before = len(phone.loud)
            await session.report("결과는 세 개예요.")
            await self.wait_frames(session.haru, 6)
            self.assertEqual(self.haru_heard(phone, before), 6, "the answer is heard from its first frame")
            self.assertIn("결과는 세 개예요.", opens[-1][1])
            self.assertTrue(opens[-1][0])
            self.assertFalse(session.held)
            self.assertFalse(session._hushed)
        self.assertTrue(first.closed)
        self.assertEqual(Haru.open_now, 1)
        await phone.drop()

    # ---- review round three of PR #93: an open that fails another way, a hold kept by a running action

    async def rebuild_during(self, session, first, voice, rebuild):
        """The conversation is rebuilt by a rollover or by a failed step; the pump does it."""
        with mock.patch.object(voice_gateway, "ROLLOVER_FRAMES", first.index + 3) if rebuild == "rollover" else contextlib.nullcontext():
            if rebuild == "failed step":
                voice.fail_now = True
            await self.until(lambda: session.haru is not None and session.haru is not first)  # not while it is being closed
        self.assertIsNot(session.haru, first, "the conversation was rebuilt")

    async def assert_muted_until_the_action_releases(self, phone, session, first):
        """After the rebuild nothing of Haru reaches the phone while the action runs; its release lets it be heard."""
        before = len(phone.loud)
        await self.wait_frames(session.haru, 8)
        self.assertTrue(first.closed)
        self.assertTrue(session.holding, "the action still runs: its hold is still in force")
        self.assertTrue(session.held, "the new session must stay muted")
        self.assertTrue(session.quiet)
        self.assertEqual(self.haru_heard(phone, before), 0, "Haru is not heard while the action runs")
        session.busy_actions -= 1
        await session.release_haru()
        await self.hears_haru_again(phone, session)
        self.assertEqual(Haru.open_now, 1, "one conversation is open afterwards")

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
            for rebuild in ("rollover", "failed step"):
                with self.subTest(ended=ended.__name__, rebuild=rebuild):
                    phone = await self.phone()
                    try:
                        session = self.session()
                        first = session.haru
                        voice = self.Voice()
                        with mock.patch.object(Haru, "step", voice.step), mock.patch.object(voice_gateway, "EARLY_HOLD_S", 0.2):
                            await self.hears_haru_again(phone, session)
                            await session.hold_haru()
                            session.busy_actions += 1
                            try:
                                await ended(session)
                                self.assertEqual(session.busy_actions, 1, "the action runs on")
                                self.assertTrue(session.held, f"{ended.__name__} during the action: the conversation stays muted")
                                await self.rebuild_during(session, first, voice, rebuild)
                                await self.assert_muted_until_the_action_releases(phone, session, first)
                            finally:
                                session.busy_actions -= 1
                        self.assertFalse(session.holding)
                        self.assertFalse(session.quiet)
                    finally:
                        await self.hang_up(phone)

    async def test_no_rollover_fires_between_two_pieces_of_a_clip_however_late_the_second_piece_is(self):
        calls = []

        async def synthesize(text):
            calls.append(text)
            if text == PIECES[1]:
                await asyncio.sleep(2.6)  # longer than the lull that moves a conversation on
            return tone(self.clip_s)

        self.deps.synthesize = synthesize
        phone = await self.phone()
        session = self.session()
        first = session.haru
        with mock.patch.object(Haru, "step", self.talks), \
                mock.patch.object(voice_gateway, "ROLLOVER_FRAMES", first.index + 3):
            await self.hears_haru_again(phone, session)
            telling = asyncio.create_task(session.report(TWO_PIECES))
            clip_packets = lambda: sum(1 for peak in phone.loud if 0 < peak <= self.HARU_PEAK / 2)  # the clip's, not Haru's
            await self.until(lambda: clip_packets() >= 3)  # the first piece, three packets, has been heard
            await asyncio.sleep(0.5)  # in the gap  # guard: fixed-wait: the moment while it still sounds
            self.assertTrue(session.clip_playing, "the report is not over: its second piece is still being made")
            await self.until(lambda: clip_packets() >= 6)  # the second piece has begun
            shown = [event["state"] for event in phone.events if event["type"] == "state"]
        self.assertIs(session.haru, first, "the clip is one report: the conversation muted for it is kept through the gap")
        self.assertFalse(first.closed)
        self.assertEqual(Haru.open_now, 1)
        self.assertEqual(shown[shown.index("speaking"):], ["speaking"], "from the first piece to the second the phone showed nothing but speaking")
        await asyncio.wait_for(telling, 12)
        self.assertEqual(calls, PIECES, "the report was played in two pieces, not cut")
        await phone.drop()

    async def test_an_action_that_ends_while_the_old_session_is_still_closing_opens_no_third_session(self):
        made, opened = [], []
        original = Haru.open

        original_close = Haru.close
        async def slow_open(haru, card, ref, speak_first=False):
            await asyncio.sleep(0.3)
            opened.append(haru)
            await original(haru, card, ref, speak_first)

        self.deps.haru_factory = lambda: made.append(Haru()) or made[-1]
        closing = []

        async def closing_then(haru):  # the old session is still being closed when the action ends
            closing.append(haru)
            await asyncio.sleep(0.4)
            await original_close(haru)
        with mock.patch.object(Haru, "open", slow_open), mock.patch.object(Haru, "step", self.talks), \
                mock.patch.object(Haru, "close", closing_then):
            phone = await self.phone()
            session = self.session()
            await self.hears_haru_again(phone, session)
            first = session.haru
            await session.hold_haru()
            session.busy_actions += 1
            rollover = mock.patch.object(voice_gateway, "ROLLOVER_FRAMES", first.index + 3)
            rollover.start()
            try:
                await self.until(lambda: closing == [first] and not first.closed)
            finally:
                rollover.stop()
            self.assertFalse(first.closed, "the old session is still open: it is being closed")
            session.busy_actions -= 1  # the action is over while the old session is still closing
            await session.release_haru()
            await settled(0.8)
            self.assertEqual(len(made), 2, "nothing opened a third session")
            self.assertEqual(opened, made, "both were opened, no more")
            self.assertIs(session.haru, made[-1])
            self.assertFalse(session.haru.closed)
            self.assertFalse(session.quiet)
            self.assertFalse(session.held)
        self.assertEqual(Haru.open_now, 1)
        await phone.drop()

    async def test_an_open_that_fails_with_another_error_is_reported_and_haru_is_back_on_the_next_tap(self):
        self.mind(template="none")  # what he says needs no answer: an answered tap turn would end by itself
        for failure in ("a refused handshake", "a refused handshake at a rebuild", "a crash in the open"):
            with self.subTest(failure):
                played = []  # a played conversation whose open raises something of its own
                if failure == "a crash in the open":
                    opened = []
                    real_open = Haru.open

                    async def crash(haru, card, ref, speak_first=False):
                        if opened:  # the engine is fine again by the next tap
                            return await real_open(haru, card, ref, speak_first)
                        opened.append(haru)
                        raise RuntimeError("the engine crashed while starting")

                    played = [mock.patch.object(HaruSession, "open", crash), mock.patch.object(HaruSession, "step", self.talks)]
                    haru = None
                else:  # the real HaruSession against the stand-in server
                    haru = HaruStandIn(refusing=failure == "a refused handshake")
                    server = await websockets.serve(haru.handler, "127.0.0.1", 0, process_request=haru.process_request)
                    self.addAsyncCleanup(server.close)
                    port = server.sockets[0].getsockname()[1]
                    self.deps.haru_factory = lambda: HaruSession(f"ws://127.0.0.1:{port}/v1/realtime")
                    self.deps.reference_wav = reference_voice
                with contextlib.ExitStack() as stack:
                    for patch in played:
                        stack.enter_context(patch)
                    phone = await self.phone(mode="tap")
                    session = self.session()
                    if "rebuild" in failure:
                        await self.until(lambda: session.haru is not None)
                        await self.stream_mic(phone)  # the conversation is live, so its failure is seen at once
                        haru.refusing = True  # the server takes no new session from now on
                        await haru.drop()  # the one that is open fails
                        await self.until(lambda: session.haru is None)
                    else:
                        await settled(0.2)
                        self.assertIsNone(session.haru, "the conversation could not be opened")
                    await self.until(lambda: phone.errors())  # nothing else will tell the phone
                    self.assertEqual([e["code"] for e in phone.errors()], ["engine"], "the phone is told that the conversation did not open")
                    if haru is not None:
                        haru.refusing = False
                    await phone.send(type="set_mode", mode="tap", reason="tap")  # the boss taps again
                    await self.until(lambda: session.haru is not None)
                    self.assertIsNotNone(session.haru, "Haru is back on the next tap")
                    self.heard.append("몇 시야?")
                    minds = self.actions.roles.minds
                    before = len(minds)
                    await self.boss_speaks(session)
                    await self.until(lambda: len(minds) > before and session.busy_actions == 0)
                    await settled(0.2)
                    self.assertEqual(session.state, "listening", "the phone does not stay on thinking")
                    self.assertEqual(len(phone.errors()), 1, "nothing failed again")
                    if haru is not None:
                        await self.until(lambda: not session._hushed)  # the reopened conversation is in turn again
                        haru.talking = True
                    await self.hears_haru_again(phone, session)
                    await self.hang_up(phone)


class AnsweringHaru(Haru):
    """Says one answer to what she hears, ``begins`` frames after the last sound of it, and moves with the sound that comes in, as the real one does."""

    begins, says = 7, 12  # frames: she begins after 0.9 s

    def __init__(self):
        super().__init__()
        self.quiet = math.inf

    async def step(self, frame):
        self.index += 1
        self.quiet = 0 if np.abs(frame).max() > 0 else self.quiet + 1
        speaks = self.begins <= self.quiet < self.begins + self.says
        return Frame(tone(FRAME_SAMPLES / SAMPLE_RATE, 0.3) if speaks else np.zeros(FRAME_SAMPLES, np.float32), "네" if speaks else "", self.index)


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
        mic = asyncio.create_task(OneSessionTest.quiet_room(phone, FRAME_SAMPLES / SAMPLE_RATE))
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

    @staticmethod
    def her_frames(phone):
        return sum(peak > OneSessionTest.HARU_PEAK / 2 for peak in phone.loud)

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

    async def test_haru_is_heard_to_the_end_after_he_has_let_go(self):
        self.mind(template="chat")
        self.times(TAP_IDLE_SECONDS=0.5)
        self.deps.haru_factory = AnsweringHaru
        self.heard.append("오늘 좀 피곤하네")
        phone, session = await self.held()
        await phone.sound(tone(0.8, 0.3))
        await self.lets_go(phone)
        await self.is_idle(session, 6.0)
        self.assertEqual((self.her_frames(phone), self.spoken), (AnsweringHaru.says, []))

    async def test_an_answer_of_haru_s_that_has_not_begun_when_he_mutes_is_heard(self):
        self.mind(template="chat")
        self.times(TAP_IDLE_SECONDS=0.3)
        self.deps.haru_factory = AnsweringHaru
        self.heard.append("벨로디 오늘 좀 피곤하네")
        phone, session = await self.talking()
        with mock.patch.object(AnsweringHaru, "begins", 20):  # 2.7 s
            await phone.sound(tone(0.8, 0.3))
            await self.mutes(phone)
            await self.is_idle(session, 6.0)
        self.assertEqual(self.her_frames(phone), AnsweringHaru.says)

    async def test_haru_goes_on_when_he_mutes_in_the_middle_of_her_answer(self):
        self.mind(template="chat")
        self.times(TAP_IDLE_SECONDS=0.5)
        self.deps.haru_factory = AnsweringHaru
        self.recognition_s = 1.2  # she has begun before it is known what he said, so part of her answer waits
        self.heard.append("벨로디 오늘 좀 피곤하네")
        phone, session = await self.talking()
        haru = session.haru
        with mock.patch.object(AnsweringHaru, "begins", 3):
            await phone.sound(tone(0.8, 0.3))
            self.silence(phone)
            await self.until(lambda: session._waiting and self.her_frames(phone))
            self.assertTrue(session._waiting)
            await phone.send(type="set_mode", mode="tap", reason="mute")
            await self.until(lambda: session.turn.held is False)
            self.assertIs(session.haru, haru)
            await self.is_idle(session, 6.0)
        self.assertEqual(self.her_frames(phone), AnsweringHaru.says)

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
                await self.until(lambda: self.her_frames(phone) > 2)
                before = len(phone.events)
                await phone.send(type="set_mode", mode=mode, reason=reason)
                await self.until(lambda: any(e["type"] == "mode" for e in phone.events[before:]))
                self.assertEqual([e for e in phone.events[before:] if e["type"] == "mode"], [{"type": "mode", "mode": mode, "reason": reason}])
                if not stops:
                    self.assertEqual((session.haru, session.state), (None, "speaking"))
                await speaking
                self.assertEqual((talk.stopped, self.her_frames(phone) == 15), (reason if stops else "", not stops))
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
                session._waiting.append(Frame(tone(FRAME_SAMPLES / SAMPLE_RATE, 0.3), "네", 1))
                await phone.send(type="set_mode", mode="tap", reason="orb_hold")
                await self.until(lambda: session.turn.held)
                self.assertEqual(bool(session._waiting), aecho)
                await self.until(lambda: not session.clip_playing, limit=4.0)  # with a playback reference she goes on speaking
                await settled(0.05)
                self.assertEqual(phone.voice_s > 1.9, aecho)
                self.assertEqual(session.mode, "tap")
                await phone.drop()

    async def test_she_does_not_speak_into_a_hold_where_that_would_cost_his_words(self):
        """Without the playback reference what he says over her voice is dropped as her echo."""
        self.aecho = False
        self.mind(template="chat")
        self.deps.haru_factory = AnsweringHaru
        self.times(MERGE_GAP_S=0.2)
        self.heard += ["벨로디", "오늘 좀 피곤하네"]
        phone, session = await self.held()
        with mock.patch.object(AnsweringHaru, "begins", 3):  # as soon as he takes a breath
            await phone.sound(tone(0.8, 0.3))
            await self.pause(phone, 12)
            await phone.sound(tone(0.8, 0.3))
            await self.pause(phone, 12)
            await asyncio.sleep(voice_gateway.HARU_BEGINS_S + 0.5)
            self.assertEqual((self.heard, phone.voice_s, session.mode), ([], 0.0, "tap"), "all of it is heard, and she waits")
            await self.lets_go(phone)
            await self.until(lambda: phone.voice_s > 0.2)
        self.assertEqual(self.his(session)[-1].split()[-1], "피곤하네")
        self.assertGreater(phone.voice_s, 0.2, "and she answers when he has let go")
        await self.is_idle(session, 8.0)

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
