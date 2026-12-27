import asyncio
import json
import math
import sys
import unittest
from unittest import mock
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import websockets

import handover
import voice_gateway
from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, Frame, f32_to_pcm16
import phrases
from voice_gateway import Deps, Gateway, HearingGate, TurnClock, VadSegmenter, build_card, rms, without_velody_words


def tone(seconds: float, amp: float = 0.2) -> np.ndarray:
    t = np.arange(int(seconds * SAMPLE_RATE)) / SAMPLE_RATE
    return (amp * np.sin(2 * np.pi * 220 * t)).astype(np.float32)


def frames(audio: np.ndarray) -> list[np.ndarray]:
    n = len(audio) // FRAME_SAMPLES
    return [audio[i * FRAME_SAMPLES:(i + 1) * FRAME_SAMPLES] for i in range(n)]


class VadTest(unittest.TestCase):
    def test_silence_produces_nothing(self) -> None:
        vad = VadSegmenter()
        out = [s for f in frames(np.zeros(SAMPLE_RATE * 3, dtype=np.float32)) for s in vad.feed(f)]
        self.assertEqual(out, [])

    def test_burst_then_silence_is_one_utterance(self) -> None:
        vad = VadSegmenter()
        audio = np.concatenate([np.zeros(SAMPLE_RATE, np.float32), tone(1.2), np.zeros(SAMPLE_RATE, np.float32)])
        out = [s for f in frames(audio) for s in vad.feed(f)]
        self.assertEqual(len(out), 1)
        self.assertGreater(len(out[0]) / SAMPLE_RATE, 1.0)

    def test_flush_closes_open_utterance(self) -> None:
        vad = VadSegmenter()
        for f in frames(tone(1.0)):
            vad.feed(f)
        self.assertTrue(vad.active)
        seg = vad.flush()
        self.assertIsNotNone(seg)
        self.assertFalse(vad.active)

    def test_the_soft_beginning_of_a_word_is_kept_and_an_older_sound_is_not(self) -> None:
        vad = VadSegmenter()
        knock, quiet, soft, loud = (np.full(FRAME_SAMPLES, level, np.float32) for level in (0.2, 0.0, 0.005, 0.1))
        out = [s for f in [knock] + [quiet] * 10 + [soft] + [loud] * 8 + [quiet] * 6 for s in vad.feed(f)]
        self.assertEqual([round(float(rms(f)), 3) for f in frames(out[0])], [0.0, 0.0, 0.005] + [0.1] * 8)

    def test_a_click_after_silence_is_not_an_utterance(self) -> None:
        vad = VadSegmenter()
        audio = np.concatenate([np.zeros(SAMPLE_RATE, np.float32), tone(0.3), np.zeros(SAMPLE_RATE, np.float32)])
        self.assertEqual([s for f in frames(audio) for s in vad.feed(f)], [])

    def test_a_word_as_short_as_stop_is_an_utterance(self) -> None:
        """"멈춰" said alone is about 0.65 s of voice. When it took longer than that to begin, he was not heard and the music went on."""
        vad = VadSegmenter()
        quiet, voice = np.zeros(8 * FRAME_SAMPLES, np.float32), tone(5 * FRAME_SAMPLES / SAMPLE_RATE)  # whole frames, as the phone sends them
        out = [s for f in frames(np.concatenate([quiet, voice, quiet])) for s in vad.feed(f)]
        self.assertEqual(len(out), 1)

    def test_click_is_not_an_utterance(self) -> None:
        vad = VadSegmenter()
        audio = np.concatenate([tone(0.3), np.zeros(SAMPLE_RATE, np.float32)])
        out = [s for f in frames(audio) for s in vad.feed(f)]
        self.assertEqual(out, [])


class HearingGateTest(unittest.TestCase):
    def noise(self, db, seconds):
        rng = np.random.default_rng(5)
        return (rng.standard_normal(int(seconds * SAMPLE_RATE)) * 10 ** (db / 20)).astype(np.float32)

    def frames_of(self, stream):
        return [stream[i:i + FRAME_SAMPLES] for i in range(0, len(stream) - FRAME_SAMPLES + 1, FRAME_SAMPLES)]

    def test_silence_and_quiet_noise_reach_haru_as_true_zeros(self):
        gate = HearingGate()
        for frame in self.frames_of(self.noise(-50, 3)):
            out = gate.feed(frame)
            self.assertEqual(len(out), 1)
            self.assertEqual(float(np.abs(out[0]).max()), 0.0)

    def test_floor_measured_by_the_phone_applies_from_the_first_frame(self):
        gate = HearingGate()
        gate.set_floor(0.05)
        heard = [gate.feed(frame)[0] for frame in self.frames_of(self.noise(-25, 3))]
        self.assertTrue(all(float(np.abs(item).max()) == 0 for item in heard), "steady noise at the phone's floor is silence")
        gate.set_floor("bad")
        self.assertEqual(gate.floor, 0.05, "a malformed value leaves the floor alone")
        speech = self.frames_of(self.noise(-14, 0.3))
        self.assertGreater(sum(float(np.abs(gate.feed(frame)[0]).max()) for frame in speech), 0.0, "loud speech still opens it")

    def test_speech_that_starts_the_moment_the_session_opens_is_heard(self):
        gate = HearingGate()
        heard = []
        for frame in self.frames_of(self.noise(-18, 0.5)):
            heard += gate.feed(frame)
        self.assertTrue(all(float(np.abs(item).max()) > 0 for item in heard[1:]), "every speech frame reaches Haru")

    def test_speech_passes_with_its_onset(self):
        gate = HearingGate()
        for frame in self.frames_of(np.zeros(SAMPLE_RATE, np.float32)):
            gate.feed(frame)
        words = self.noise(-18, 1.0)
        heard = []
        for frame in self.frames_of(words):
            heard += gate.feed(frame)
        sent = np.concatenate(heard)
        self.assertGreaterEqual(len(sent), len(words) - 2 * FRAME_SAMPLES, "the onset must not be clipped")
        self.assertGreater(rms(sent), 0.05)

    def test_steady_loud_noise_is_cut_off_within_three_seconds_and_speech_still_opens_the_gate(self):
        gate = HearingGate()
        loud = self.frames_of(self.noise(-25, 6))
        voiced = [i * FRAME_SAMPLES / SAMPLE_RATE for i, frame in enumerate(loud) if float(np.abs(gate.feed(frame)[0]).max()) > 0]
        self.assertTrue(0.04 < gate.noise_floor() < 0.07, "the floor follows the steady noise")
        self.assertLess(max(voiced), 2.5, "noise must be silenced within a few seconds")
        speech = np.zeros(SAMPLE_RATE, np.float32)
        speech[1200:1200 + 9600] += self.noise(-12, 0.4)
        opened = any(float(np.abs(gate.feed(frame)[0]).max()) > 0 for frame in self.frames_of(speech))
        self.assertTrue(opened)

    def test_hang_time_keeps_the_gate_open_through_short_pauses(self):
        gate = HearingGate()
        stream = np.zeros(int(2.2 * SAMPLE_RATE), np.float32)
        stream[4800:9600] = self.noise(-15, 0.2)
        opened_at = None
        closed_at = None
        for i, frame in enumerate(self.frames_of(stream)):
            gate.feed(frame)
            if gate.is_open and opened_at is None:
                opened_at = i
            if not gate.is_open and opened_at is not None and closed_at is None:
                closed_at = i
        self.assertIsNotNone(opened_at)
        open_ms = (closed_at - opened_at) * FRAME_SAMPLES / SAMPLE_RATE * 1000
        self.assertGreaterEqual(open_ms, 750, "the gate stays open through the hang time after speech")
        self.assertLess(open_ms, 1400, "and shuts after the hang time")


class TurnClockTest(unittest.TestCase):
    def test_waits_for_speech_then_times_out(self) -> None:
        clock = TurnClock(started=0)
        self.assertFalse(clock.finished(5))
        self.assertTrue(clock.finished(11))

    def test_ends_after_answer_and_quiet(self) -> None:
        clock = TurnClock(started=0)
        clock.user_voice(1)
        clock.assistant_voice(3)
        self.assertFalse(clock.finished(4))
        self.assertTrue(clock.finished(6))

    def test_busy_action_holds_the_turn(self) -> None:
        clock = TurnClock(started=0)
        clock.user_voice(1)
        clock.assistant_voice(2)
        clock.busy = True
        self.assertFalse(clock.finished(30))

    def test_a_hold_keeps_the_turn_open_and_letting_go_without_a_word_ends_it(self) -> None:
        clock = TurnClock(started=0, held=True)
        self.assertFalse(clock.finished(60), "he may think as long as he likes")
        clock.held = False
        self.assertTrue(clock.finished(60))

    def test_letting_go_after_words_leaves_her_the_usual_time_to_answer(self) -> None:
        clock = TurnClock(started=0, held=True)
        clock.last_words = 2
        clock.held, clock.let_go_at = False, 3
        self.assertFalse(clock.finished(9))
        clock.assistant_voice(9)
        self.assertFalse(clock.finished(11))
        self.assertTrue(clock.finished(12))


class CardTest(unittest.TestCase):
    def test_card_respects_haru_limit_and_carries_report(self) -> None:
        card = build_card(boss_context="가" * 3000, transcript="보스: 안녕\n" * 600, report="세션은 세 개다")
        self.assertLessEqual(len(card), 4000)
        self.assertIn("세션은 세 개다", card)
        self.assertIn("[당신의 이름]\n벨로디", card)

    def test_earlier_sessions_keep_only_what_the_boss_asked(self) -> None:
        history = "보스: 겨울 노래 틀어줘\n벨로디: 6곡을 골라 봤어요.\n보스: 날씨 어때?\n벨로디: 대전은 맑고 영하 2도예요."
        fresh = build_card(transcript=history, past=True)
        ongoing = build_card(transcript=history)
        self.assertIn("보스: 겨울 노래 틀어줘", fresh)
        self.assertNotIn("겨울 노래", build_card(transcript=history, greeting=True, past=True), "a wake greeting carries no history")
        self.assertNotIn("영하 2도", fresh)
        self.assertIn("지금까지의 대화", ongoing)
        self.assertIn("보스: 날씨 어때?", ongoing)
        self.assertNotIn("6곡을 골라 봤어요", ongoing)
        self.assertNotIn("영하 2도", ongoing, "the conversation never re-reads Velody's own answers")

    def test_each_velody_answer_becomes_one_mark(self) -> None:
        history = ("이전 대화에서 잘린 조각\n보스: 작업 현황 보고해 줘\n벨로디: 네, 확인해 볼게요.\n"
                   "벨로디: 세 탭이 작업 중이에요.\n보고서는 두 줄이었어요.\n보스: 날씨 어때?\n"
                   "벨로디: 맑고 영하 2도예요.\n보스: 고마워")
        self.assertEqual(without_velody_words(history),
                         "보스: 작업 현황 보고해 줘\n벨로디: (대답함)\n보스: 날씨 어때?\n벨로디: (대답함)\n보스: 고마워")



class DepsTest(unittest.TestCase):
    def deps(self, haru_url: str) -> Deps:
        import actions
        with mock.patch.object(voice_gateway, "HARU_URL", haru_url), mock.patch.object(actions, "install"), mock.patch.dict(sys.modules, {"memory": mock.Mock(), "roles": mock.Mock()}):
            return voice_gateway.make_deps()

    def test_no_server_for_the_voice_conversation_is_no_conversation_to_open(self) -> None:
        self.assertIsNone(self.deps("").haru_factory, "a conversation that is opened against nothing shows 'the voice engine cannot be reached' every time")
        self.assertIsNotNone(self.deps("ws://127.0.0.1:1/").haru_factory)


class FakeHaru:
    opened: list = []

    def __init__(self):
        self.temperature = 0.7
        self.index = 0
        self.closed = False
        self.speak_frames = 0
        self.fed = []  # every frame the gateway gave Haru, in order

    async def open(self, card, ref, speak_first=False):
        FakeHaru.opened.append({"card": card, "speak_first": speak_first})
        self.speak_frames = 8 if speak_first else 0
        return Frame(np.zeros(FRAME_SAMPLES, np.float32), "", 0)

    async def step(self, frame):
        self.index += 1
        self.fed.append(frame)
        if np.sqrt(np.mean(frame ** 2)) > 0.05:
            self.speak_frames = 8
        if self.speak_frames > 0:
            self.speak_frames -= 1
            return Frame(tone(FRAME_SAMPLES / SAMPLE_RATE, 0.1), "네", self.index)
        return Frame(np.zeros(FRAME_SAMPLES, np.float32), "", self.index)

    async def close(self):
        self.closed = True


YES = [{"label": "네", "answer": "네 하세요"}, {"label": "아니요", "answer": "아니요 하지 마세요"}]


class GatewayCase:
    """Helpers to drive a real gateway over a WebSocket; no tests of its own."""

    __test__ = False

    @staticmethod
    async def ask(session, text="정말 할까요?", buttons=YES, ttl_s=180.0):
        """An action asks: it counts as work, so the conversation is not given back before the answer."""
        session.busy_actions += 1
        try:
            return await session.ask(text, buttons, ttl_s)
        finally:
            session.busy_actions -= 1
            await session.release_haru()

    @staticmethod
    def questions(events):
        return [e for e in events if isinstance(e, dict) and e.get("type") == "question"]

    async def overlapping(self, session, ws, holder):
        """A waits; B and C are asked at once while a send is slow. Returns the three tasks."""
        slow = session.send_json

        async def send_json(payload):
            await asyncio.sleep(0.01)
            await slow(payload)

        session.send_json = send_json
        a = asyncio.create_task(self.ask(session, "A?"))
        await asyncio.sleep(0.2)
        b = asyncio.create_task(self.ask(session, "B?", ttl_s=0.8))
        c = asyncio.create_task(self.ask(session, "C?", ttl_s=0.8))
        return a, b, c



    @staticmethod
    def velody_speaks(session, seconds_ago=0.0):
        """Her voice was last heard [secondsAgo] seconds ago (and at that moment only)."""
        at = session.deps.clock() - seconds_ago
        session.assistant_last_voice = at
        session._voice_marks.clear()
        session._voice_marks.append(at)

    playback = staticmethod(lambda playing, track="a": json.dumps({"type": "playback", "track_id": track, "position_ms": 0, "playing": playing}))

    async def speak(self, ws, seconds, amp=0.068, quiet=2.0):
        """The boss speaks into the microphone for [seconds], then is quiet; in real time, as the phone sends it."""
        for f in frames(np.concatenate([tone(seconds, amp), np.zeros(int(SAMPLE_RATE * quiet), np.float32)])):
            await ws.send(f32_to_pcm16(f))
            await asyncio.sleep(FRAME_SAMPLES / SAMPLE_RATE)

    async def continuous(self, ws, holder, mode="continuous"):
        await ws.send(json.dumps({"type": "hello", "device": "test", "mode": mode, "wake": False}))
        await asyncio.sleep(0.3)
        session = next(iter(holder["gw"].sessions.values()))
        self.assertIsNotNone(session.haru)
        return session

    @staticmethod
    async def listen(ws, seconds):
        """The phone streams its microphone all the time; Haru moves only while it does."""
        for _ in range(int(seconds * SAMPLE_RATE / FRAME_SAMPLES)):
            await ws.send(bytes(FRAME_SAMPLES * 2))
            await asyncio.sleep(FRAME_SAMPLES / SAMPLE_RATE)

    async def her_frame(self, session, voiced=True, text=""):
        """One frame of Haru's output, through the gate the pump uses: a muted conversation lets none of it through."""
        frame = Frame(tone(FRAME_SAMPLES / SAMPLE_RATE, 0.1) if voiced else np.zeros(FRAME_SAMPLES, np.float32), text, 1)
        now = session.deps.clock()
        for item in session.heard_from_haru(frame, now):
            await session.play_haru(item, now)

    async def speak_with_echo(self, ws):
        """He speaks, is quiet for 0.4 s, and her reply is then heard in the microphone for half a second."""
        audio = np.concatenate([tone(1.0, 0.068), np.zeros(int(SAMPLE_RATE * 0.4), np.float32), tone(0.5, 0.068), np.zeros(SAMPLE_RATE * 2, np.float32)])
        for f in frames(audio):
            await ws.send(f32_to_pcm16(f))
            await asyncio.sleep(FRAME_SAMPLES / SAMPLE_RATE)

    def run_session(self, scripted_texts, script, synthesize=None, on_user_text=None, holder=None, is_check=None,
                    polish=None):
        async def main():
            FakeHaru.opened = []
            texts = list(scripted_texts)

            async def transcribe(wav):
                return texts.pop(0) if texts else ""

            deps = Deps(
                haru_factory=FakeHaru,
                reference_wav=lambda: b"",
                transcribe=transcribe,
                match_wake=lambda t: "벨로디" in t,
                match_stop=lambda t: "그만" in t,
                synthesize=synthesize,
                on_user_text=on_user_text,
                strip_wake=phrases.strip_wake,
                is_check=is_check,
                polish=polish,
            )
            if holder is not None:
                holder["deps"] = deps
            gw = Gateway(deps, "secret")
            if holder is not None:
                holder["gw"] = gw
            server = await websockets.serve(gw.handler, "127.0.0.1", 0, process_request=gw.process_request)
            port = server.sockets[0].getsockname()[1]
            events = []
            try:
                async with websockets.connect(f"ws://127.0.0.1:{port}/v1/voice?token=secret") as ws:
                    async def reader():
                        async for m in ws:
                            events.append(m if isinstance(m, bytes) else json.loads(m))

                    task = asyncio.create_task(reader())
                    await script(ws)
                    task.cancel()
            finally:
                server.close()
                await server.wait_closed()
            return events

        return asyncio.run(main())

    @staticmethod
    async def stream(ws, audio):
        for f in frames(audio):
            await ws.send(f32_to_pcm16(f))
            await asyncio.sleep(0.01)


class LoopbackTest(GatewayCase, unittest.TestCase):
    def test_location_updates_and_permission_loss_reach_actions(self):
        holder, locations = {}, []

        async def script(ws):
            done = asyncio.Event()

            async def control(session, data):
                if data["type"] == "location":
                    locations.append(session.location)
                    if data.get("off"):
                        done.set()

            holder["deps"].on_control = control
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "idle"}))
            await ws.send(json.dumps({"type": "location", "lat": 1, "lon": 2, "accuracy": 15}))
            await ws.send(json.dumps({"type": "location", "off": True}))
            await asyncio.wait_for(done.wait(), 2)

        self.run_session([], script, holder=holder)
        self.assertEqual(locations, [{"lat": 1, "lon": 2, "accuracy": 15}, None])

    def test_tap_exchange_returns_audio_and_ends(self):
        async def script(ws):
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "idle", "wake": False}))
            await ws.send(json.dumps({"type": "set_mode", "mode": "tap", "reason": "tap"}))
            await asyncio.sleep(0.2)
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE * 5, np.float32)]))
            await self.listen(ws, 6.0)

        events = self.run_session(["오늘 뭐해"], script)
        modes = [e["mode"] for e in events if isinstance(e, dict) and e["type"] == "mode"]
        self.assertEqual(modes[:2], ["idle", "tap"])
        self.assertIn("idle", modes[2:])
        self.assertTrue(any(isinstance(e, bytes) and len(e) == FRAME_SAMPLES * 2 for e in events))
        self.assertIn({"type": "user_text", "text": "오늘 뭐해", "final": True, "seq": 1}, events)
        states = [e["state"] for e in events if isinstance(e, dict) and e.get("type") == "state"]
        self.assertIn("speaking", states)
        self.assertEqual(states[-1], "idle")

    def test_without_a_haru_a_request_is_taken_up_and_the_phone_hears_of_no_error(self):
        holder, seen = {}, []

        async def on_user_text(session, text):
            seen.append((text, session.haru))

        async def script(ws):
            holder["deps"].haru_factory = None
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "idle", "wake": False}))
            await ws.send(json.dumps({"type": "set_mode", "mode": "tap", "reason": "tap"}))
            await asyncio.sleep(0.2)
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE * 2, np.float32)]))
            await self.listen(ws, 1.0)

        events = self.run_session(["오늘 뭐해"], script, on_user_text=on_user_text, holder=holder)
        self.assertEqual([e for e in events if isinstance(e, dict) and e.get("type") == "error"], [])
        self.assertEqual(seen, [("오늘 뭐해", None)])

    def test_wake_phrase_enters_continuous_with_greeting(self):
        async def script(ws):
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "idle", "wake": True}))
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE, np.float32)]))
            await asyncio.sleep(0.8)

        events = self.run_session(["헤이 벨로디"], script)
        self.assertTrue(any(isinstance(e, dict) and e.get("type") == "mode" and e.get("mode") == "continuous"
                            and e.get("reason") == "wake" for e in events))
        self.assertTrue(FakeHaru.opened and FakeHaru.opened[0]["speak_first"])

    def test_the_conversation_is_muted_while_the_boss_is_still_asking_for_something_checked(self):
        seen = []

        async def on_user_text(session, text):
            seen.append((text, session.held, session.quiet, session.haru is not None))

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "tap", "reason": "tap"}))
            await asyncio.sleep(0.2)
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE * 5, np.float32)]))
            await asyncio.sleep(1.0)

        self.run_session(["오늘 날씨", "오늘 날씨 어때?"], script, on_user_text=on_user_text,
                         is_check=lambda text: "날씨" in text)
        self.assertEqual(seen, [("오늘 날씨 어때?", True, True, True)], "Haru is muted, not closed, before the request is dispatched")
        self.assertEqual(len(FakeHaru.opened), 1, "the early hold keeps the one session")

    def test_an_early_hold_that_no_request_follows_is_let_go_in_a_tap_exchange(self):
        """A hold taken for words that may need checking is lifted when nothing comes of them: the phone is not left on "thinking".
        In an open conversation such words are not held at all."""
        holder, seen = {}, {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "tap", "reason": "tap"}))
            await asyncio.sleep(0.2)
            session = next(iter(holder["gw"].sessions.values()))
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE * 3, np.float32)]))
            async with asyncio.timeout(5):
                while not session.early_held:
                    await asyncio.sleep(0.02)
                seen["held"] = session.state
                while session.early_held:
                    await asyncio.sleep(0.02)
            await asyncio.sleep(0.2)
            seen["after"] = (session.held, session.state)

        with mock.patch.object(voice_gateway, "EARLY_HOLD_S", 0.5):
            self.run_gateway_with_holder(script, None, holder, is_check=lambda text: "날씨" in text, scripted=["오늘 날씨", ""])
        self.assertEqual(seen, {"held": "thinking", "after": (False, "listening")}, "she thinks while it is held, and listens again when nothing follows")

    def test_request_spoken_with_the_wake_call_is_routed(self):
        heard = []

        async def on_user_text(session, text):
            heard.append((session.mode, text))

        async def script(ws):
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "idle", "wake": True}))
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE, np.float32)]))
            await asyncio.sleep(0.8)

        events = self.run_session(["헤이 벨로디, 날씨 알려줘"], script, on_user_text=on_user_text)
        self.assertTrue(FakeHaru.opened and FakeHaru.opened[0]["speak_first"])
        self.assertIn("날씨 알려줘", FakeHaru.opened[0]["card"], "the greeting session knows what was asked")
        self.assertEqual(heard, [("continuous", "날씨 알려줘")])
        users = [e["text"] for e in events if isinstance(e, dict) and e.get("type") == "user_text"]
        self.assertEqual(users, ["헤이 벨로디, 날씨 알려줘"])

    def test_a_sentence_cut_by_a_pause_reaches_the_actions_as_one_request(self):
        heard = []

        async def on_user_text(session, text):
            await handover.sentence_over()  # as every action does (#88); half a sentence never gets past it
            heard.append(text)

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.2)
            next(iter(holder["gw"].sessions.values())).aecho = True  # the phone cancels her voice with its reference
            pause = np.zeros(int(SAMPLE_RATE * 0.8), np.float32)
            await self.stream(ws, np.concatenate([tone(1.0), pause, tone(1.0), np.zeros(SAMPLE_RATE * 2, np.float32)]))
            await asyncio.sleep(2.0)

        holder = {}
        whole = "최신 차트 1위부터 10위까지 틀어줘"  # the second recognition is given the audio of both halves
        self.run_session(["최신 차트 1위부터", whole], script, on_user_text=on_user_text, holder=holder)
        self.assertEqual(heard, ["최신 차트 1위부터 10위까지 틀어줘"])

    def test_the_caption_shows_the_words_at_once_then_the_corrected_sentence(self):
        async def polish(text, turns):
            await asyncio.sleep(0.1)
            return "리센느 노래 틀어 줘."

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.2)
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE * 2, np.float32)]))
            await asyncio.sleep(2.0)

        events = self.run_session(["리셋느 노래 틀어줘"], script, polish=polish)
        captions = [(e["text"], e["seq"]) for e in events if isinstance(e, dict) and e.get("type") == "user_text"]
        self.assertEqual(captions, [("리셋느 노래 틀어줘", 1), ("리센느 노래 틀어 줘.", 1)], "the same seq corrects in place")

    def test_haru_is_not_heard_when_only_noise_reached_the_microphone(self):
        """2026-12-22, 10:45 to 11:00: "완료했어요", "오늘 날씨는 어때요?" to a room where nobody had spoken."""
        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.2)
            await self.stream(ws, tone(1.0))
            await self.listen(ws, 2.5)

        for heard, answered in (("Thank you.", False), ("오늘 좀 피곤하네", True)):
            events = self.run_session([heard], script)
            loud = [e for e in events if isinstance(e, bytes) and np.abs(np.frombuffer(e, "<i2")).max() > 0]
            words = "".join(e["delta"] for e in events if isinstance(e, dict) and e.get("type") == "assistant_text")
            self.assertEqual((bool(loud), bool(words)), (answered, answered), heard)

    def test_touched_words_are_answered_without_opening_the_conversation_first(self):
        seen, spoken = [], []

        async def synthesize(text):
            spoken.append(text)
            return tone(0.3, 0.1)

        async def on_user_text(session, text):
            seen.append((session.mode, session.haru is None, text))
            await session.report("첫 번째로 할게요.")

        async def script(ws):
            await ws.send(json.dumps({"type": "hello", "device": "t", "mode": "idle", "wake": False}))
            await ws.send(json.dumps({"type": "say", "text": "첫 번째 걸로 해 줘"}))
            await asyncio.sleep(1.0)

        events = self.run_session([], script, synthesize=synthesize, on_user_text=on_user_text)
        self.assertEqual(seen, [("tap", True, "첫 번째 걸로 해 줘")])
        self.assertEqual(spoken, ["첫 번째로 할게요."])
        self.assertEqual(len(FakeHaru.opened), 1, "it opens once, after the answer")
        states = [e["state"] for e in events if isinstance(e, dict) and e.get("type") == "state"]
        self.assertEqual(states, ["thinking", "speaking", "thinking", "listening"])

    def test_touching_something_cuts_what_velody_is_saying(self):
        async def synthesize(text):
            return tone(3.0 if "긴" in text else 0.2, 0.1)

        async def on_user_text(session, text):
            await session.report("짧은 답이에요.")

        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.2)
            session = next(iter(holder["gw"].sessions.values()))
            holder["gw"].deps.on_user_text = on_user_text
            long = asyncio.create_task(session.report("아주 긴 보고예요."))
            await asyncio.sleep(0.4)
            await ws.send(json.dumps({"type": "say", "text": "그만하고 시간 알려 줘"}))
            await asyncio.wait_for(long, 1.0)
            await asyncio.sleep(0.8)
            holder["said"] = [text for role, text in session.transcript if role == "assistant"]
            holder["open"] = session.haru is not None

        self.run_gateway_with_holder(script, synthesize, holder)
        self.assertEqual((holder["said"], holder["open"]), (["아주 긴 보고예요.", "짧은 답이에요."], True))

    def test_a_report_is_spoken_piece_by_piece_and_never_repeated_word_for_word(self):
        spoken = []

        async def synthesize(text):
            spoken.append(text)
            return tone(0.15, 0.1)

        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.2)
            session = next(iter(holder["gw"].sessions.values()))
            await session.report("이슈 #41 부탁하신 정리가 다 끝났어요. 이제 남은 일은 하나뿐이에요.")
            await session.report("부탁하신 정리가 다 끝났어요. 이제 남은 일은 하나뿐이에요. 이건 새 소식이에요.")
            await session.report("부탁하신 정리가 다 끝났어요. 이제 남은 일은 하나뿐이에요.", again=True)

        self.run_gateway_with_holder(script, synthesize, holder)
        self.assertEqual(spoken[:2], ["부탁하신 정리가 다 끝났어요.", "이제 남은 일은 하나뿐이에요."])
        self.assertEqual(spoken[2], "이건 새 소식이에요.")
        self.assertEqual(spoken[3:], spoken[:2], "unless he asked to hear it again")

    def test_a_result_waits_for_the_end_of_the_boss_s_sentence(self):
        async def synthesize(text):
            return tone(0.2, 0.1)

        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.2)
            session = next(iter(holder["gw"].sessions.values()))
            await self.stream(ws, tone(1.0))
            await asyncio.sleep(0.05)
            self.assertTrue(session.vad.active)
            report = asyncio.create_task(session.report("다 됐어요."))
            await asyncio.sleep(0.2)
            holder["during"] = session.clip_playing
            await self.listen(ws, 1.0)
            await report
            holder["said"] = session.said

        self.run_gateway_with_holder(script, synthesize, holder)
        self.assertEqual((holder["during"], holder["said"]), (False, "다 됐어요."))

    def test_a_crashed_worker_is_restarted_and_later_utterances_still_work(self):
        seen = []

        def match_stop(text):
            if text == "첫째":
                raise RuntimeError("worker bug")
            return False

        async def on_user_text(session, text):
            seen.append(text)

        async def main():
            texts = ["첫째", "둘째"]

            async def transcribe(wav):
                return texts.pop(0) if texts else ""

            deps = Deps(haru_factory=FakeHaru, reference_wav=lambda: b"", transcribe=transcribe, match_wake=lambda t: False,
                        match_stop=match_stop, on_user_text=on_user_text)
            gw = Gateway(deps, "secret")
            server = await websockets.serve(gw.handler, "127.0.0.1", 0, process_request=gw.process_request)
            port = server.sockets[0].getsockname()[1]
            try:
                async with websockets.connect(f"ws://127.0.0.1:{port}/v1/voice?token=secret") as ws:
                    await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
                    await asyncio.sleep(0.2)
                    next(iter(gw.sessions.values())).aecho = True  # Haru's answer to the first words has only just been played
                    await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE, np.float32)]))
                    await asyncio.sleep(2.0)
                    await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE, np.float32)]))
                    await asyncio.sleep(2.0)
            finally:
                server.close()
                await server.wait_closed()

        asyncio.run(main())
        self.assertEqual(seen, ["둘째"], "the worker comes back after the crash")

    def test_an_action_that_crashes_is_still_answered(self):
        spoken = []

        async def synthesize(text):
            spoken.append(text)
            return tone(0.2, 0.1)

        async def on_user_text(session, text):
            raise RuntimeError("action lane bug")

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.2)
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE * 3, np.float32)]))
            await asyncio.sleep(2.0)

        self.run_session(["검색해 줘"], script, synthesize=synthesize, on_user_text=on_user_text)
        self.assertEqual(" ".join(spoken), "앗, 그건 하다가 막혔어요. 한 번만 다시 말씀해 주세요.")

    def test_stop_phrase_returns_to_idle_after_goodbye(self):
        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.2)
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE * 4, np.float32)]))
            await self.listen(ws, 3.5)

        events = self.run_session(["그만하자"], script)
        reasons = [e.get("reason") for e in events if isinstance(e, dict) and e.get("type") == "mode"]
        self.assertIn("stop_phrase", reasons)

    def test_stop_phrase_with_tts_says_goodbye_then_idles(self):
        spoken = []

        async def synthesize(text):
            spoken.append(text)
            return tone(1.0, 0.1)

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.2)
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE * 2, np.float32)]))
            await asyncio.sleep(2.5)

        events = self.run_session(["그만하자"], script, synthesize=synthesize)
        reasons = [e.get("reason") for e in events if isinstance(e, dict) and e.get("type") == "mode"]
        self.assertEqual(reasons[-1], "stop_phrase")
        self.assertEqual(len(spoken), 1)
        texts = "".join(e.get("delta", "") for e in events if isinstance(e, dict) and e.get("type") == "assistant_text")
        self.assertIn(spoken[0], texts)

    def test_report_from_idle_speaks_exact_text_then_returns_to_idle(self):
        async def synthesize(text):
            return tone(1.0, 0.1)

        async def on_user_text(session, text):
            pass

        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "hello", "device": "t", "mode": "idle", "wake": False}))
            await asyncio.sleep(0.3)
            # trigger a proactive report on the server side
            gw_sessions = holder["gw"].sessions
            session = next(iter(gw_sessions.values()))
            await session.report("세션은 세 개예요.")
            await self.stream(ws, np.zeros(SAMPLE_RATE * 5, np.float32))
            await asyncio.sleep(3.5)

        events = self.run_gateway_with_holder(script, synthesize, holder)
        modes = [(e.get("mode"), e.get("reason")) for e in events if isinstance(e, dict) and e.get("type") == "mode"]
        self.assertIn(("tap", "report"), modes)
        self.assertEqual(modes[-1][0], "idle")
        texts = "".join(e.get("delta", "") for e in events if isinstance(e, dict) and e.get("type") == "assistant_text")
        self.assertIn("세션은 세 개예요.", texts)

    def run_gateway_with_holder(self, script, synthesize, holder, is_check=None, scripted=None, match_wake=None,
                                match_stop=None, on_user_text=None, to_stage=None, strip_wake=None):
        async def main():
            texts = list(scripted or [])

            async def transcribe(wav):
                return texts.pop(0) if texts else ""

            deps = Deps(haru_factory=FakeHaru, reference_wav=lambda: b"", transcribe=transcribe,
                        match_wake=match_wake or (lambda t: False), match_stop=match_stop or (lambda t: False),
                        synthesize=synthesize, is_check=is_check, on_user_text=on_user_text, to_stage=to_stage,
                        strip_wake=strip_wake or (lambda text: None))
            gw = Gateway(deps, "secret")
            holder["gw"] = gw
            server = await websockets.serve(gw.handler, "127.0.0.1", 0, process_request=gw.process_request)
            port = server.sockets[0].getsockname()[1]
            events = []
            FakeHaru.opened = []
            try:
                async with websockets.connect(f"ws://127.0.0.1:{port}/v1/voice?token=secret") as ws:
                    async def reader():
                        async for m in ws:
                            events.append(m if isinstance(m, bytes) else json.loads(m))

                    task = asyncio.create_task(reader())
                    await script(ws)
                    task.cancel()
            finally:
                server.close()
                await server.wait_closed()
            return events

        return asyncio.run(main())

    def test_operator_text_is_handled_as_the_boss_speaking_on_the_phone(self):
        heard = []

        async def on_user_text(session, text):
            heard.append((session.mode, text))

        async def main():
            deps = Deps(haru_factory=FakeHaru, reference_wav=lambda: b"", transcribe=lambda wav: asyncio.sleep(0, ""),
                        match_wake=lambda t: False, match_stop=lambda t: False, on_user_text=on_user_text)
            gw = Gateway(deps, "secret")
            server = await websockets.serve(gw.handler, "127.0.0.1", 0, process_request=gw.process_request)
            port = server.sockets[0].getsockname()[1]
            events = []
            try:
                async with websockets.connect(f"ws://127.0.0.1:{port}/v1/voice?token=secret") as phone:
                    async def reader():
                        async for m in phone:
                            events.append(m if isinstance(m, bytes) else json.loads(m))

                    task = asyncio.create_task(reader())
                    await phone.send(json.dumps({"type": "hello", "device": "t", "mode": "idle", "wake": False}))
                    await asyncio.sleep(0.2)
                    async with websockets.connect(f"ws://127.0.0.1:{port}/v1/operator?token=secret") as op:
                        await op.send(json.dumps({"type": "inject", "text": "오늘 날씨 어때?"}))
                        reply = json.loads(await op.recv())
                    await asyncio.sleep(0.2)
                    task.cancel()
            finally:
                server.close()
                await server.wait_closed()
            return reply, events

        reply, events = asyncio.run(main())
        self.assertTrue(reply["ok"])
        self.assertEqual(heard, [("tap", "오늘 날씨 어때?")])
        self.assertIn({"type": "user_text", "text": "오늘 날씨 어때?", "final": True, "seq": 1}, events)

    def test_stop_phrase_still_ends_the_conversation_when_synthesis_fails(self):
        calls = []

        async def synthesize(text):
            calls.append(text)
            raise RuntimeError("tts down")

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.2)
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE * 2, np.float32)]))
            await self.listen(ws, 5.0)

        events = self.run_session(["그만하자"], script, synthesize=synthesize)
        reasons = [e.get("reason") for e in events if isinstance(e, dict) and e.get("type") == "mode"]
        self.assertEqual(reasons[-1], "stop_phrase")

    def test_the_goodbye_the_synthesizer_cannot_speak_is_heard_from_haru_before_the_conversation_ends(self):
        holder = {}

        async def synthesize(text):
            raise RuntimeError("tts down")

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.3)
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE * 2, np.float32)]))
            await self.listen(ws, 6.0)
            session = next(iter(holder["gw"].sessions.values()))
            holder["after"] = session.mode

        events = self.run_gateway_with_holder(script, synthesize, holder, match_stop=lambda t: "그만" in t,
                                              scripted=["그만하자"])
        self.assertEqual(len(FakeHaru.opened), 2, "the goodbye is said by one rebuilt session, which is not rebuilt again")
        self.assertTrue(FakeHaru.opened[-1]["speak_first"], "the session that says the goodbye is asked to speak first")
        said = next(i for i, e in enumerate(events) if isinstance(e, dict) and e.get("type") == "user_text" and e.get("text") == "그만하자")
        idle = max(i for i, e in enumerate(events) if isinstance(e, dict) and e.get("type") == "mode" and e.get("mode") == "idle")
        self.assertGreater(idle, said, "the conversation ends after the goodbye was asked for")
        self.assertTrue(any(isinstance(e, bytes) and any(e) for e in events[said:idle]), "the goodbye is heard")
        self.assertEqual(holder["after"], "idle", "and the conversation ends after it")

    def test_held_conversation_is_answered_by_spoken_clips_then_resumed(self):
        spoken = []

        async def synthesize(text):
            spoken.append(text)
            return tone(1.0, 0.1)

        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            first = session.haru
            await session.hold_haru()
            self.assertIs(session.haru, first)
            self.assertFalse(first.closed, "a hold mutes the conversation, it does not close it")
            self.assertTrue(session.quiet)
            session.busy_actions += 1
            await session.ack("네, 확인해 볼게요.")
            session.busy_actions -= 1
            self.assertIs(session.haru, first, "the acknowledgement must not resume the conversation before the result")
            self.assertTrue(session.quiet)
            await session.report("결과는 세 개예요.")
            self.assertTrue(session.quiet, "the action has not said it is done: the conversation is still muted")
            await session.release_haru()
            self.assertIs(session.haru, first, "the result is followed by the same conversation, listening again")
            self.assertFalse(session.quiet)
            self.assertEqual(len(FakeHaru.opened), 1, "hold, clips and release keep the one session")
            await asyncio.sleep(0.3)

        events = self.run_gateway_with_holder(script, synthesize, holder)
        self.assertEqual(spoken, ["네, 확인해 볼게요.", "결과는 세 개예요."])
        texts = "".join(e.get("delta", "") for e in events if isinstance(e, dict) and e.get("type") == "assistant_text")
        self.assertIn("결과는 세 개예요.", texts)

    @staticmethod
    def playback(playing, track="a"):
        return json.dumps({"type": "playback", "track_id": track, "position_ms": 0, "playing": playing})

    def test_the_conversation_is_muted_while_music_plays(self):
        spoken = []

        async def synthesize(text):
            spoken.append(text)
            return tone(0.3, 0.1)

        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            first = session.haru
            self.assertIsNotNone(first)
            await ws.send(self.playback(True))
            await asyncio.sleep(0.2)
            self.assertIs(session.haru, first)
            self.assertFalse(first.closed)
            self.assertTrue(session.quiet)
            await session.report("음악을 틀었어요.")
            self.assertTrue(session.quiet, "a spoken clip does not unmute the conversation while music plays")
            self.assertEqual(len(FakeHaru.opened), 1)
            await ws.send(self.playback(False))  # between two songs the phone reports a stop
            await asyncio.sleep(0.1)
            await ws.send(self.playback(True, "b"))
            await asyncio.sleep(voice_gateway.MUSIC_GAP_S + 0.2)
            self.assertIs(session.haru, first)
            self.assertTrue(session.quiet)
            self.assertEqual(len(FakeHaru.opened), 1, "the gap between two songs does not unmute the conversation")
            await ws.send(self.playback(False, "b"))
            await asyncio.sleep(voice_gateway.MUSIC_GAP_S + 0.3)
            self.assertIs(session.haru, first, "the conversation comes back once the music has stopped")
            self.assertFalse(session.quiet)
            self.assertEqual(len(FakeHaru.opened), 1)
            self.assertFalse(session.music_playing)

        with mock.patch.object(voice_gateway, "MUSIC_GAP_S", 0.3):
            self.run_gateway_with_holder(script, synthesize, holder)
        self.assertEqual(spoken, ["음악을 틀었어요."])

    def test_a_video_with_sound_keeps_the_conversation_muted_like_music(self):
        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            first = session.haru
            await ws.send(json.dumps({"type": "video", "playing": True}))
            await ws.send(self.playback(True))
            await ws.send(self.playback(False))
            await asyncio.sleep(voice_gateway.MUSIC_GAP_S + 0.2)
            self.assertTrue(session.quiet, "the song has ended, the video has not")
            self.assertIs(session.haru, first)
            await ws.send(json.dumps({"type": "video", "playing": False}))
            await asyncio.sleep(0.2)
            self.assertIs(session.haru, first)
            self.assertFalse(session.quiet)
            self.assertEqual(len(FakeHaru.opened), 1)

        with mock.patch.object(voice_gateway, "MUSIC_GAP_S", 0.2):
            self.run_gateway_with_holder(script, None, holder)

    def test_a_song_that_never_starts_gives_the_conversation_back(self):
        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            first = session.haru
            await session.music_requested()
            self.assertTrue(session.quiet)
            self.assertIs(session.haru, first)
            await session.release_haru()  # the approval action ends before the phone reports the song
            self.assertTrue(session.quiet, "the conversation stays muted while the song is starting")
            await asyncio.sleep(voice_gateway.MUSIC_START_S + 0.3)
            self.assertIs(session.haru, first)
            self.assertFalse(session.quiet)
            self.assertEqual(len(FakeHaru.opened), 1)

        with mock.patch.object(voice_gateway, "MUSIC_START_S", 0.4):
            self.run_gateway_with_holder(script, None, holder)

    def test_the_rollover_still_rebuilds_the_session(self):
        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            first = session.haru
            await self.listen(ws, 6.5)  # a frame is FRAME_SECONDS long; the rollover needs 40 of them
            await asyncio.sleep(0.2)
            holder["rolled"] = (first.closed, first.index, session.haru is not first, session.haru is not None)

        with mock.patch.object(voice_gateway, "ROLLOVER_FRAMES", 40):
            self.run_gateway_with_holder(script, None, holder)
        closed, index, other, alive = holder["rolled"]
        self.assertGreaterEqual(index, 40)
        self.assertEqual((closed, other, alive), (True, True, True), "a long conversation is moved to a fresh session")
        self.assertEqual(len(FakeHaru.opened), 2)

    def test_haru_is_fed_nothing_but_silence_while_the_conversation_is_muted(self):
        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            haru = session.haru

            async def boss_speaks(fed_from):
                await self.stream(ws, tone(0.5))
                await asyncio.sleep(0.1)
                fed = haru.fed[fed_from:]
                return len(fed), sum(1 for f in fed if float(np.abs(f).max()) > 0)

            holder["live"] = await boss_speaks(len(haru.fed))
            await session.hold_haru()
            holder["muted"] = await boss_speaks(len(haru.fed))
            await session.release_haru()
            holder["again"] = await boss_speaks(len(haru.fed))
            holder["same"] = session.haru is haru

        self.run_gateway_with_holder(script, None, holder)
        self.assertGreater(holder["live"][1], 0, "the boss's voice reaches Haru while the conversation listens")
        self.assertGreater(holder["muted"][0], 0, "Haru is still being fed while muted")
        self.assertEqual(holder["muted"][1], 0, "and every frame it is fed is silence")
        self.assertGreater(holder["again"][1], 0, "his voice reaches it again once the hold ends")
        self.assertTrue(holder["same"])
        self.assertEqual(len(FakeHaru.opened), 1)

    def test_a_wake_call_during_music_is_greeted_by_a_clip_and_opens_a_talk_window(self):
        spoken = []

        async def synthesize(text):
            spoken.append(text)
            return tone(0.3, 0.1)

        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "idle", "wake": True}))
            await asyncio.sleep(0.2)
            await ws.send(self.playback(True))
            await asyncio.sleep(0.1)
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE, np.float32)]))
            await asyncio.sleep(1.2)
            session = next(iter(holder["gw"].sessions.values()))
            holder["state"] = (session.mode, session.haru is None, session.addressed())

        FakeHaru.opened = []
        events = self.run_gateway_with_holder(script, synthesize, holder, scripted=["헤이 벨로디"],
                                              match_wake=lambda t: "벨로디" in t)
        self.assertEqual(holder["state"], ("continuous", True, True))
        self.assertEqual(FakeHaru.opened, [], "no conversation is opened while the song plays")
        self.assertEqual(spoken, [voice_gateway.GREETINGS[0]])
        states = [e["state"] for e in events if isinstance(e, dict) and e.get("type") == "state"]
        self.assertEqual(states[-1], "listening", "after the greeting clip Velody listens again")

    def test_a_lyric_with_melody_in_it_does_not_count_as_calling_velody(self):
        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            await session.on_user_text("멜로디가 흐르는 밤")
            holder["lyric"] = session.addressed()
            await session.on_user_text("벨로디, 오늘 어때?")
            holder["call"] = session.addressed()

        self.run_gateway_with_holder(script, None, holder, match_wake=phrases.match_wake)
        self.assertEqual((holder["lyric"], holder["call"]), (False, True))

    def test_a_goodbye_that_cannot_be_spoken_during_music_still_ends_the_conversation(self):
        async def synthesize(text):
            raise RuntimeError("tts down")

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.2)
            await ws.send(self.playback(True))
            await asyncio.sleep(0.1)
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE * 2, np.float32)]))
            await asyncio.sleep(1.5)

        events = self.run_session(["그만하자"], script, synthesize=synthesize)
        reasons = [e.get("reason") for e in events if isinstance(e, dict) and e.get("type") == "mode"]
        self.assertEqual(reasons[-1], "stop_phrase")
        texts = "".join(e.get("delta", "") for e in events if isinstance(e, dict) and e.get("type") == "assistant_text")
        self.assertIn("이따 또 봬요", texts, "the unspoken goodbye is still shown")

    def test_the_conversation_stays_muted_until_the_clip_ends_when_the_music_stops(self):
        async def synthesize(text):
            return tone(1.2, 0.1)

        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            await ws.send(self.playback(True))
            await asyncio.sleep(0.2)
            speaking = asyncio.create_task(session.report("오늘은 맑고 영하 3도예요."))
            await asyncio.sleep(0.05)
            await ws.send(self.playback(False))
            await asyncio.sleep(voice_gateway.MUSIC_GAP_S + 0.3)
            self.assertTrue(session.clip_playing)
            self.assertTrue(session.quiet, "the conversation waits for the clip to end")
            await speaking
            await asyncio.sleep(0.2)
            self.assertFalse(session.quiet)
            self.assertEqual(len(FakeHaru.opened), 1, "the song and the clip did not rebuild the session")

        with mock.patch.object(voice_gateway, "MUSIC_GAP_S", 0.3):
            self.run_gateway_with_holder(script, synthesize, holder)

    def test_bad_token_is_rejected(self):
        async def main():
            deps = Deps(haru_factory=FakeHaru, reference_wav=lambda: b"", transcribe=None,
                        match_wake=lambda t: False, match_stop=lambda t: False)
            gw = Gateway(deps, "secret")
            server = await websockets.serve(gw.handler, "127.0.0.1", 0, process_request=gw.process_request)
            port = server.sockets[0].getsockname()[1]
            try:
                with self.assertRaises(websockets.exceptions.InvalidStatus):
                    async with websockets.connect(f"ws://127.0.0.1:{port}/v1/voice?token=wrong"):
                        pass
            finally:
                server.close()
                await server.wait_closed()

        asyncio.run(main())


if __name__ == "__main__":
    unittest.main()


class QuestionTest(GatewayCase, unittest.TestCase):
    run_gateway_with_holder = LoopbackTest.run_gateway_with_holder

    """A question with buttons (#86): Haru stays open and muted on the same session while it waits."""

    def test_a_question_keeps_the_same_haru_session_muted_and_resolves_with_the_pressed_answer(self):
        holder, stage = {}, []

        async def script(ws):
            session = await self.continuous(ws, holder)
            first = session.haru
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.3)
            self.assertIs(session.haru, first, "the question does not close Haru")
            self.assertFalse(first.closed)
            self.assertTrue(session.quiet, "Haru is muted while the question waits")
            question_id = session.question.id
            await ws.send(json.dumps({"type": "answer", "id": question_id, "answer": "네 하세요"}))
            self.assertEqual(await asyncio.wait_for(task, 1.0), "네 하세요")
            self.assertIsNone(session.question)
            self.assertFalse(session.quiet, "the same conversation listens again")
            self.assertEqual(len(FakeHaru.opened), 1)
            await asyncio.sleep(0.2)

        events = self.run_gateway_with_holder(script, None, holder, to_stage=stage.append)
        shown = self.questions(events)
        self.assertEqual([q.get("done") for q in shown], [None, True], "the question, then its end")
        self.assertEqual(shown[0]["buttons"], YES)
        self.assertEqual(shown[1]["id"], shown[0]["id"])
        self.assertEqual([m["type"] for m in stage], ["question", "question"])
        self.assertTrue(stage[0]["buttons"] and stage[1]["done"])
        self.assertEqual(events[-1]["state"] if events[-1].get("type") == "state" else "listening", "listening")

    def test_an_expired_question_resolves_none_and_clears_the_phone_quietly(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session, ttl_s=0.3))
            await asyncio.sleep(0.6)
            self.assertIsNone(await asyncio.wait_for(task, 0.1))
            self.assertIsNone(session.question)
            self.assertFalse(session.quiet)
            self.assertEqual(len(FakeHaru.opened), 1)

        events = self.run_gateway_with_holder(script, None, holder)
        self.assertEqual([q.get("done") for q in self.questions(events)], [None, True])

    def test_going_idle_ends_the_question(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            await ws.send(json.dumps({"type": "set_mode", "mode": "idle", "reason": "orb_tap"}))
            self.assertIsNone(await asyncio.wait_for(task, 1.0))
            self.assertIsNone(session.question)
            await asyncio.sleep(0.2)

        events = self.run_gateway_with_holder(script, None, holder)
        self.assertEqual(self.questions(events)[-1].get("done"), True)

    def test_a_stop_phrase_ends_the_question(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            await ws.send(json.dumps({"type": "say", "text": "그만"}))
            self.assertIsNone(await asyncio.wait_for(task, 1.0))
            for _ in range(30):  # the goodbye is said first
                if session.mode == "idle":
                    break
                await asyncio.sleep(0.1)
            self.assertEqual(session.mode, "idle")

        self.run_gateway_with_holder(script, lambda text: asyncio.sleep(0, tone(0.2)), holder, match_stop=lambda t: "그만" in t)

    def test_a_phone_drop_ends_the_question(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            await ws.close()
            self.assertIsNone(await asyncio.wait_for(task, 1.0))
            self.assertTrue(session.closed)

        self.run_gateway_with_holder(script, None, holder)

    def test_a_late_answer_to_an_ended_question_is_dropped(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            first = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            old_id = session.question.id
            await ws.send(json.dumps({"type": "answer", "id": old_id, "answer": "네 하세요"}))
            self.assertEqual(await asyncio.wait_for(first, 1.0), "네 하세요")
            second = asyncio.create_task(self.ask(session, "이번엔 얘기할까요?"))
            await asyncio.sleep(0.2)
            await ws.send(json.dumps({"type": "answer", "id": old_id, "answer": "아니요 하지 마세요"}))
            await asyncio.sleep(0.3)
            self.assertFalse(second.done(), "the answer to the ended question does not answer the new one")
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "아니요 하지 마세요"}))
            self.assertEqual(await asyncio.wait_for(second, 1.0), "아니요 하지 마세요")

        events = self.run_gateway_with_holder(script, None, holder)
        self.assertEqual([q.get("done") for q in self.questions(events)][:3], [None, True, None])

    def test_an_answer_that_is_not_a_button_of_the_question_is_dropped(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "다른 일 해 줘"}))
            await asyncio.sleep(0.2)
            self.assertFalse(task.done(), "a touch only ever presses a button of the question")
            await ws.send(json.dumps({"type": "answer", "id": "not-this-id", "answer": "네 하세요"}))
            await asyncio.sleep(0.2)
            self.assertFalse(task.done())
            await ws.send(json.dumps({"type": "set_mode", "mode": "idle", "reason": "orb_tap"}))
            await asyncio.wait_for(task, 1.0)

        self.run_gateway_with_holder(script, None, holder)

    def test_a_newer_question_ends_the_one_before_it(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            first = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            second = asyncio.create_task(self.ask(session, "다른 걸 할까요?"))
            self.assertIsNone(await asyncio.wait_for(first, 1.0), "the first question ends without an answer")
            await asyncio.sleep(0.2)
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            self.assertEqual(await asyncio.wait_for(second, 1.0), "네 하세요")
            self.assertEqual(len(FakeHaru.opened), 1)

        events = self.run_gateway_with_holder(script, None, holder)
        self.assertEqual([q.get("done") for q in self.questions(events)][:3], [None, True, None])

    def test_a_rollover_while_a_question_waits_rebuilds_the_session_muted_not_closed(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            first = session.haru
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            await self.listen(ws, 3.0)  # the rollover needs ROLLOVER_FRAMES of a quiet conversation
            await asyncio.sleep(0.2)
            second = session.haru
            self.assertTrue(first.closed, "the rollover moved the conversation")
            self.assertIsNotNone(second, "a waiting question must not leave Haru closed for good")
            self.assertIsNot(second, first)
            self.assertTrue(session.quiet, "and the new session is muted as long as the question waits")
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            self.assertEqual(await asyncio.wait_for(task, 1.0), "네 하세요")
            self.assertIs(session.haru, second, "the answer frees the same rebuilt session")
            self.assertFalse(session.quiet)
            holder["opened"] = len(FakeHaru.opened)

        with mock.patch.object(voice_gateway, "ROLLOVER_FRAMES", 12):
            self.run_gateway_with_holder(script, None, holder)
        self.assertEqual(holder["opened"], 2)

    def test_nothing_but_the_question_s_end_frees_the_conversation(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            first = session.haru
            task = asyncio.create_task(self.ask(session, ttl_s=5.0))
            await asyncio.sleep(0.2)
            playback = lambda playing: json.dumps({"type": "playback", "track_id": "a", "position_ms": 0, "playing": playing})
            await ws.send(playback(True))
            await ws.send(playback(False))
            await asyncio.sleep(0.6)  # the song's end releases its own hold
            await session.ack("네, 보스.")
            await session.release_haru(action_done=False)  # an acknowledgement after a clip
            await asyncio.sleep(0.2)
            self.assertIs(session.haru, first)
            self.assertTrue(session.quiet, "a song ending, an acknowledgement and another action's release leave the mute")
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            self.assertEqual(await asyncio.wait_for(task, 1.0), "네 하세요")
            self.assertFalse(session.quiet, "the question's end frees it")

        with mock.patch.object(voice_gateway, "MUSIC_GAP_S", 0.2):
            self.run_gateway_with_holder(script, lambda text: asyncio.sleep(0, tone(0.2)), holder)

    def test_a_question_that_ends_while_a_session_is_being_opened_leaves_it_free(self):
        holder = {}
        gate = asyncio.Event()

        class Slow(FakeHaru):
            async def open(self, card, ref, speak_first=False):
                await gate.wait()
                await super().open(card, ref, speak_first)
                self.speak_frames = 0

        async def script(ws):
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "continuous", "wake": False}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            first = session.haru
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            # A report spoken by Haru itself rebuilds the session while the question waits.
            holder["gw"].deps.haru_factory = Slow
            telling = asyncio.create_task(session.report("확인해 봤어요."))
            await asyncio.sleep(0.2)
            self.assertTrue(session._opening, "a session is being opened under the question")
            self.assertTrue(first.closed)
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            self.assertEqual(await asyncio.wait_for(task, 1.0), "네 하세요")
            self.assertTrue(session._opening, "its release waits for the opening")
            gate.set()
            await asyncio.wait_for(telling, 3.0)
            await asyncio.sleep(0.3)
            self.assertFalse(session._opening)
            self.assertFalse(session.quiet, "nothing holds the conversation any more once both are over")
            self.assertIsNot(session.haru, first)

        self.run_gateway_with_holder(script, None, holder)

    def test_overlapping_questions_all_end_and_none_is_left_waiting(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            a, b, c = await self.overlapping(session, ws, holder)
            self.assertIsNone(await asyncio.wait_for(a, 1.0))
            done = await asyncio.wait_for(asyncio.gather(b, c), 3.0)
            self.assertEqual(sorted(str(x) for x in done), ["None", "None"], "the replaced one and the expired one both end")
            await asyncio.sleep(0.2)
            self.assertIsNone(session.question, "no question is left that nobody holds")
            self.assertFalse(session.quiet, "and the conversation is not left muted")
            self.assertEqual(session.busy_actions, 0)

        events = self.run_gateway_with_holder(script, None, holder)
        shown = self.questions(events)
        asked = [q["id"] for q in shown if not q.get("done")]
        ended = [q["id"] for q in shown if q.get("done")]
        self.assertEqual(len(asked), 2, "A and C are put to the phone; B was replaced before it could be")
        self.assertEqual(len(set(asked)), 2)
        self.assertTrue(set(asked) <= set(ended), "every question put to the phone is taken off")

    def test_a_question_asked_as_the_conversation_goes_idle_ends_at_once(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            slow = session.send_json

            async def send_json(payload):  # the phone is slow just as the conversation ends
                await asyncio.sleep(0.03)
                await slow(payload)

            session.send_json = send_json
            a = asyncio.create_task(self.ask(session, "A?"))
            await asyncio.sleep(0.2)
            b = asyncio.create_task(self.ask(session, "B?", ttl_s=5.0))
            await asyncio.sleep(0.005)  # B is still ending A
            await ws.send(json.dumps({"type": "set_mode", "mode": "idle", "reason": "orb_tap"}))
            self.assertIsNone(await asyncio.wait_for(a, 1.0))
            self.assertIsNone(await asyncio.wait_for(b, 1.0), "nothing waits on in an idle conversation")
            await asyncio.sleep(0.1)
            self.assertIsNone(session.question)
            self.assertIsNone(session.haru)

        events = self.run_gateway_with_holder(script, None, holder)
        self.assertEqual([q.get("done") for q in self.questions(events)][:2], [None, True], "B was put to the phone, then taken off")

    def test_cancelling_whoever_asks_takes_the_question_down(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            task.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await task
            await asyncio.sleep(0.2)
            self.assertIsNone(session.question)
            self.assertFalse(session.quiet)

        events = self.run_gateway_with_holder(script, None, holder)
        self.assertEqual(self.questions(events)[-1].get("done"), True)

    def test_words_said_before_the_question_do_not_answer_it(self):
        handled = []

        async def on_user_text(session, text):
            handled.append(text)

        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            session.assistant_last_voice = -math.inf
            transcribe = session.deps.transcribe

            async def slowly(wav):
                await asyncio.sleep(0.3)
                return await transcribe(wav)

            session.deps.transcribe = slowly
            session.enqueue_segment(tone(1.0))  # "네 좋아요" is said, and recognised only after she has asked
            await asyncio.sleep(0.1)
            task = asyncio.create_task(self.ask(session, "전부 삭제할까요?"))
            await asyncio.sleep(1.6)
            self.assertFalse(task.done(), "a yes said before the question was asked is not its answer")
            self.assertEqual(handled, ["네 좋아요"], "it goes on as what it was: words with no question")
            await ws.send(json.dumps({"type": "set_mode", "mode": "idle", "reason": "orb_tap"}))
            await asyncio.wait_for(task, 1.0)

        self.run_gateway_with_holder(script, None, holder, scripted=["네 좋아요"], on_user_text=on_user_text)

    def test_a_lyric_does_not_answer_a_question_while_music_plays(self):
        handled = []

        async def on_user_text(session, text):
            handled.append(text)

        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            session.aecho = True
            await ws.send(self.playback(True))
            await asyncio.sleep(0.1)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            session._voiced_since = session._voiced_at = session.deps.clock()
            session.enqueue_segment(tone(1.0))  # the microphone hears the song
            await asyncio.sleep(1.3)
            self.assertFalse(task.done(), "a lyric is not the boss's answer")
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            self.assertEqual(await asyncio.wait_for(task, 1.0), "네 하세요", "a button is")

        with mock.patch.object(voice_gateway, "MUSIC_GAP_S", 0.2):
            self.run_gateway_with_holder(script, lambda text: asyncio.sleep(0, tone(0.2)), holder, scripted=["네 좋아요"],
                                         on_user_text=on_user_text)

    def test_words_begun_after_the_question_answer_it(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            session.assistant_last_voice = -math.inf
            session._voiced_since = session._voiced_at = session.deps.clock()
            session.enqueue_segment(tone(1.0))
            self.assertEqual(await asyncio.wait_for(task, 1.5), "네 좋아요")

        self.run_gateway_with_holder(script, None, holder, scripted=["네 좋아요"])

    def test_a_report_haru_speaks_is_muted_again_after_it_even_while_the_microphone_is_open(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            holder["gw"].deps.synthesize = None
            await session.report("결과는 세 개예요.")
            await self.listen(ws, 3.0)  # the phone keeps streaming its silent microphone: Haru's empty text frames arrive
            self.assertTrue(session.quiet, "muted again a sentence pause after the report, not 30 s later")
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            await asyncio.wait_for(task, 1.0)

        self.run_gateway_with_holder(script, None, holder)

    def test_a_report_haru_begins_late_is_heard_whole_and_then_mutes(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            holder["gw"].deps.synthesize = None
            await session.report("늦게 시작하는 보고예요.")
            await asyncio.sleep(2.4)  # Haru takes its time to begin
            self.assertFalse(session.quiet, "a report that has not begun is not cut")
            await self.listen(ws, 1.0)  # it speaks
            await asyncio.sleep(0.6)
            self.assertFalse(session.quiet, "nor while it is being said")
            await asyncio.sleep(1.2)
            self.assertTrue(session.quiet, "and the question mutes the conversation again after it")
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            await asyncio.wait_for(task, 1.0)

        self.run_gateway_with_holder(script, None, holder)

    def test_a_report_that_never_begins_does_not_keep_the_conversation_unmuted(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            holder["gw"].deps.synthesize = None
            await session.report("안 나오는 보고예요.")
            await asyncio.sleep(1.1)  # nothing is sent to Haru, so it never begins: given up after REPORT_START_S
            self.assertTrue(session.quiet, "given up after the time Haru has to begin")
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            await asyncio.wait_for(task, 1.0)

        with mock.patch.object(voice_gateway, "REPORT_START_S", 0.5):
            self.run_gateway_with_holder(script, None, holder)




    def test_his_long_sentence_is_not_cut_when_haru_begins_to_speak_mid_way(self):
        for aecho in (True, False):
            handled = []
            holder = {}

            async def on_user_text(session, text):
                handled.append(text)

            async def script(ws):
                session = await self.continuous(ws, holder)
                session.aecho = aecho
                speaking = asyncio.create_task(self.speak(ws, 5.0))  # one sentence, five seconds
                await asyncio.sleep(2.0)
                # She begins to speak while he is still talking: invited by the look-ahead, her voice goes through the pump
                # and the gate for real (his frames carry it once she has words to say).
                session.invited_at = session.deps.clock()
                session.haru.speak_frames = 8
                await asyncio.sleep(0.5)
                holder.setdefault("haru", []).append(session._haru_voice_at)
                await speaking
                await asyncio.sleep(2.5)

            self.run_gateway_with_holder(script, None, holder, scripted=["다섯 초짜리 긴 문장입니다"], on_user_text=on_user_text)
            self.assertEqual(handled, ["다섯 초짜리 긴 문장입니다"], f"aecho={aecho}: his sentence reaches recognition whole, as one")
            self.assertGreater(holder["haru"][0], 0, "and her voice really reached him meanwhile")

    def test_a_barge_in_with_a_short_pause_over_her_voice_stays_one_sentence(self):
        """Without the reference: he talks over her voice and takes a breath (three frames). That breath is not her echo beginning."""
        lengths = []
        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            self.assertFalse(session.aecho)
            stt = holder["gw"].deps.transcribe

            async def measured(wav):
                lengths.append(len(wav) / 2 / SAMPLE_RATE)
                return await stt(wav)

            holder["gw"].deps.transcribe = measured
            session.invited_at = session.deps.clock()
            session.haru.speak_frames = 60  # she talks for eight seconds
            for f in frames(np.concatenate([tone(1.0, 0.068), np.zeros(int(SAMPLE_RATE * 0.4), np.float32), tone(1.0, 0.068), np.zeros(SAMPLE_RATE, np.float32)])):
                await ws.send(f32_to_pcm16(f))
                await asyncio.sleep(FRAME_SAMPLES / SAMPLE_RATE)
            await asyncio.sleep(1.5)

        self.run_gateway_with_holder(script, None, holder)
        self.assertEqual(len(lengths), 1, f"one sentence, breath and all: {lengths}")
        self.assertAlmostEqual(lengths[0], 2.4, delta=0.3)

    def test_with_the_reference_his_segment_is_left_to_close_on_quiet_even_when_she_begins_after_he_stopped(self):
        """The early close is for her echo on a phone without the reference; with it, a loud sound after his words is
        still part of what recognition gets, as it always was."""
        lengths = []
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            session.aecho = True
            stt = holder["gw"].deps.transcribe

            async def measured(wav):
                lengths.append(len(wav) / 2 / SAMPLE_RATE)
                return await stt(wav)

            holder["gw"].deps.transcribe = measured
            await self.speak(ws, 1.0, quiet=0.25)
            session.invited_at = session.deps.clock()  # he stopped a moment ago, his segment still open; she answers
            session.haru.speak_frames = 8
            await self.listen(ws, 0.2)
            await self.speak(ws, 0.5, amp=0.2, quiet=1.5)  # a door, before the quiet closes his words
            await asyncio.sleep(1.5)

        self.run_gateway_with_holder(script, None, holder, scripted=["첫", "둘"])
        self.assertEqual(len(lengths), 1, f"nothing closed his segment early: {lengths}")
        self.assertGreaterEqual(lengths[0], 1.7, f"the sound after his words is in it, as when nobody speaks first: {lengths}")

    def test_a_short_ad_during_his_spoken_answer_does_not_refuse_it(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            session.aecho = True
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            speaking = asyncio.create_task(self.speak(ws, 1.5, quiet=1.5))  # his answer, a second and a half
            await asyncio.sleep(0.4)
            await ws.send(json.dumps({"type": "video", "playing": True}))  # a fifth of a second of video
            await asyncio.sleep(0.2)
            await ws.send(json.dumps({"type": "video", "playing": False}))
            self.assertEqual(await asyncio.wait_for(task, 3.0), "네, 그렇게 하세요", "a sound that short does not make his words a video's")
            await speaking

        self.run_gateway_with_holder(script, lambda text: asyncio.sleep(0, tone(0.2)), holder, scripted=["네, 그렇게 하세요"])

    def test_a_song_over_his_spoken_answer_still_refuses_it(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            session.aecho = True
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            speaking = asyncio.create_task(self.speak(ws, 1.5, quiet=1.5))
            await asyncio.sleep(0.4)
            await ws.send(json.dumps({"type": "video", "playing": True}))  # longer than a second over his words
            await asyncio.sleep(1.3)
            await ws.send(json.dumps({"type": "video", "playing": False}))
            await speaking
            await asyncio.sleep(1.0)
            self.assertFalse(task.done(), "what was heard over a video is not surely his answer")

        self.run_gateway_with_holder(script, lambda text: asyncio.sleep(0, tone(0.2)), holder, scripted=["네, 그렇게 하세요"])

    def test_a_second_report_haru_speaks_is_not_muted_by_the_first_ones_watcher(self):
        for first_begins in (False, True):
            holder = {}

            async def script(ws):
                session = await self.continuous(ws, holder)
                task = asyncio.create_task(self.ask(session))
                await asyncio.sleep(0.2)
                holder["gw"].deps.synthesize = None
                await session.report("첫 번째 보고예요.")
                if first_begins:
                    await self.listen(ws, 1.0)
                    await asyncio.sleep(3.0)
                else:
                    await asyncio.sleep(4.5)  # the first report never begins
                counted = {"on": False, "n": 0}
                send = session.send_audio

                async def counting(pcm):  # what reaches the phone of the second report
                    if counted["on"] and any(pcm):
                        counted["n"] += 1
                    await send(pcm)

                session.send_audio = counting
                await session.report("두 번째 보고예요.")
                await asyncio.sleep(3.5)  # Haru begins late; by now the first watcher has given up on its report
                holder["quiet_before"] = session.quiet
                counted["on"] = True
                await self.listen(ws, 1.2)  # the second report is spoken
                holder["sent"] = counted["n"]
                await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
                await asyncio.wait_for(task, 1.0)

            self.run_gateway_with_holder(script, None, holder)
            self.assertFalse(holder["quiet_before"], f"first_begins={first_begins}: the second report is not muted before it begins")
            self.assertEqual(holder["sent"], 8, f"first_begins={first_begins}: all of it reaches the phone")

    def test_stray_words_from_haru_on_a_long_silence_do_not_hold_the_conversation_unmuted(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            holder["gw"].deps.synthesize = None
            await session.report("결과는 세 개예요.")
            await self.listen(ws, 1.0)
            for i in range(25):  # a phantom word on every fourth silent frame
                await self.her_frame(session, voiced=False, text="방가" if i % 4 == 0 else "")
                await asyncio.sleep(0.1)
            await asyncio.sleep(0.5)
            self.assertTrue(session.quiet, "muted a sentence pause after the report, whatever stray words follow")
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            await asyncio.wait_for(task, 1.0)

        self.run_gateway_with_holder(script, None, holder)

    def test_a_bare_call_of_her_name_does_not_answer_and_a_bare_stop_drops_the_question(self):
        handled = []

        async def on_user_text(session, text):
            handled.append(text)

        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            session.aecho = True
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            session._voiced_since = session._voiced_at = session.deps.clock()
            session.enqueue_segment(tone(1.0))
            await asyncio.sleep(1.3)
            self.assertFalse(task.done(), "a call of her name alone is not an answer")
            session._voiced_since = session._voiced_at = session.deps.clock()
            session.enqueue_segment(tone(1.0))
            self.assertIsNone(await asyncio.wait_for(task, 2.0), "a bare stop drops the question")
            await asyncio.sleep(0.8)
            self.assertEqual(handled, ["헤이 벨로디", "그만"], "both go on as ordinary words, not as answers")
            self.assertIsNone(session.question)
            self.assertFalse(session.quiet)

        self.run_gateway_with_holder(script, None, holder, scripted=["헤이 벨로디", "그만"], on_user_text=on_user_text,
                                     match_stop=lambda t: False, match_wake=lambda t: "벨로디" in t, strip_wake=phrases.strip_wake)
    def test_cancelling_an_old_asker_ends_only_its_own_question(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            old = asyncio.create_task(self.ask(session, "예전 질문?"))
            await asyncio.sleep(0.2)

            async def newer():  # the newer action drops the old one and asks with nothing awaited in between
                old.cancel()
                return await self.ask(session, "새 질문?")

            new = asyncio.create_task(newer())
            await asyncio.sleep(0.05)
            self.assertEqual(session.question.text if session.question else None, "새 질문?", "the new question is pending")
            with self.assertRaises(asyncio.CancelledError):
                await old
            await asyncio.sleep(0.2)
            self.assertEqual(session.question.text, "새 질문?", "the old asker's end does not take the new question down")
            self.assertFalse(new.done())
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            self.assertEqual(await asyncio.wait_for(new, 1.0), "네 하세요")

        self.run_gateway_with_holder(script, None, holder)

    def test_a_question_ended_while_an_older_one_is_put_down_never_reaches_the_screens(self):
        holder, stage = {}, []

        async def script(ws):
            session = await self.continuous(ws, holder)
            slow = session.send_json

            async def send_json(payload):  # the phone is slow
                await asyncio.sleep(0.03)
                await slow(payload)

            session.send_json = send_json
            a = asyncio.create_task(self.ask(session, "A?"))
            await asyncio.sleep(0.2)
            b = asyncio.create_task(self.ask(session, "B?", ttl_s=5.0))
            await asyncio.sleep(0.005)  # B is still putting A down
            await ws.send(json.dumps({"type": "set_mode", "mode": "idle", "reason": "orb_tap"}))
            await asyncio.wait_for(a, 1.0)
            self.assertIsNone(await asyncio.wait_for(b, 1.0))
            await asyncio.sleep(0.1)

        events = self.run_gateway_with_holder(script, None, holder, to_stage=stage.append)
        for shown in (self.questions(events), stage):
            self.assertEqual([q.get("done") for q in shown], [None, True, True], "A, the end of A, the end of B: B itself is never shown")
            self.assertEqual(shown[0]["id"], shown[1]["id"], "what ends first is A")
            self.assertNotEqual(shown[2]["id"], shown[0]["id"], "and then B, never shown, is taken off")

    def test_a_report_spoken_by_haru_is_not_cut_at_the_pause_between_two_sentences(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            holder["gw"].deps.synthesize = None  # Haru says the report itself
            await session.report("첫 문장입니다. 두 번째 문장입니다.")
            await asyncio.sleep(0.3)
            session.assistant_last_voice = session.deps.clock()  # the second sentence begins after a short pause
            await asyncio.sleep(0.8)
            self.assertTrue(session.question_waits())
            self.assertFalse(session.quiet, "a pause between two sentences does not mute the report")
            await asyncio.sleep(1.6)
            self.assertTrue(session.quiet, "the pause after the whole report does")
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            self.assertEqual(await asyncio.wait_for(task, 1.0), "네 하세요")

        self.run_gateway_with_holder(script, lambda text: asyncio.sleep(0, tone(0.2)), holder)

    def test_a_lyric_does_not_answer_in_tap_mode_nor_right_after_a_bare_call(self):
        handled = []

        async def on_user_text(session, text):
            handled.append(text)

        for mode in ("tap", "continuous"):
            holder = {}

            async def script(ws):
                session = await self.continuous(ws, holder, mode=mode)
                session.aecho = True
                if mode == "continuous":
                    session.called_at = session.deps.clock()  # he said "벨로디" a moment ago
                await ws.send(self.playback(True))
                await asyncio.sleep(0.1)
                task = asyncio.create_task(self.ask(session))
                await asyncio.sleep(0.2)
                session._voiced_since = session._voiced_at = session.deps.clock()
                session.enqueue_segment(tone(1.0))  # the microphone hears the song
                await asyncio.sleep(1.3)
                self.assertFalse(task.done(), "a lyric is not the boss's answer, whatever the mode")
                await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
                self.assertEqual(await asyncio.wait_for(task, 1.0), "네 하세요", "a button is")

            with mock.patch.object(voice_gateway, "MUSIC_GAP_S", 0.2):
                self.run_gateway_with_holder(script, lambda text: asyncio.sleep(0, tone(0.2)), holder, scripted=["사랑은 비를 타고"],
                                             on_user_text=on_user_text)
        self.assertEqual(handled, ["사랑은 비를 타고", "사랑은 비를 타고"])


    def test_her_reply_does_not_swallow_his_words_when_her_echo_joins_the_microphone(self):
        heard = []

        async def on_user_text(session, text):
            heard.append(text)

        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            self.assertFalse(session.aecho)
            speaking = asyncio.create_task(self.speak_with_echo(ws))
            await asyncio.sleep(1.0 + 0.3)  # his words ended; her reply begins before her echo reaches the microphone
            await session.play_haru(Frame(tone(FRAME_SAMPLES / SAMPLE_RATE, 0.1), "", 1), session.deps.clock())
            await speaking
            await asyncio.sleep(2.5)

        self.run_gateway_with_holder(script, None, holder, scripted=["네 좋아요", "네"], on_user_text=on_user_text)
        self.assertEqual(heard, ["네 좋아요"], "his words are his, and the echo of her reply that follows is dropped")

    def test_the_last_words_of_a_video_do_not_answer_a_question(self):
        """The microphone hears the video; it stops a moment after its last word, before the segment closes."""
        handled = []

        async def on_user_text(session, text):
            handled.append(text)

        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            session.aecho = True
            await ws.send(json.dumps({"type": "video", "playing": True}))
            await asyncio.sleep(0.1)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            speaking = asyncio.create_task(self.speak(ws, 1.4))  # "네 그렇게 하겠습니다", then quiet
            await asyncio.sleep(1.75)  # a moment after his last word, before the segment closes
            await ws.send(json.dumps({"type": "video", "playing": False}))  # the video ends: no gap follows a video
            await speaking
            await asyncio.sleep(1.5)
            self.assertFalse(task.done(), "the last words of a video are not the boss's answer")
            self.assertEqual(handled, ["네 그렇게 하겠습니다"])
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            self.assertEqual(await asyncio.wait_for(task, 1.0), "네 하세요", "a button is")

        self.run_gateway_with_holder(script, lambda text: asyncio.sleep(0, tone(0.2)), holder, scripted=["네 그렇게 하겠습니다"],
                                     on_user_text=on_user_text)

    def test_the_short_last_line_of_a_video_does_not_answer_a_question(self):
        """Under a second of words: the rule takes half of what he said, not a full second of sound."""
        for seconds, until in ((1.0, 1.35), (0.8, 1.15)):
            holder = {}

            async def script(ws):
                session = await self.continuous(ws, holder)
                session.aecho = True
                await ws.send(json.dumps({"type": "video", "playing": True}))
                await asyncio.sleep(0.1)
                task = asyncio.create_task(self.ask(session))
                await asyncio.sleep(0.2)
                speaking = asyncio.create_task(self.speak(ws, seconds))
                await asyncio.sleep(until)  # a moment after his last word, before the segment closes
                await ws.send(json.dumps({"type": "video", "playing": False}))
                await speaking
                await asyncio.sleep(1.5)
                self.assertFalse(task.done(), f"the last words of a video ({seconds} s) are not the boss's answer")

            self.run_gateway_with_holder(script, lambda text: asyncio.sleep(0, tone(0.2)), holder, scripted=["네 그렇게 하겠습니다"])

    def test_a_spoken_stop_abides_by_the_same_rules_as_any_answer(self):
        handled = []

        async def on_user_text(session, text):
            handled.append(text)

        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder, mode="tap")  # where a stop phrase is not a stop
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            await ws.send(self.playback(True))  # music plays: only a button may end it
            await asyncio.sleep(0.1)
            session._voiced_since = session._voiced_at = session.deps.clock()
            session.enqueue_segment(tone(1.0))
            await asyncio.sleep(1.3)
            self.assertFalse(task.done(), "a lyric that sounds like a stop does not drop the question")
            self.assertEqual(handled, ["그만"])
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            await asyncio.wait_for(task, 1.0)

        with mock.patch.object(voice_gateway, "MUSIC_GAP_S", 0.2):
            self.run_gateway_with_holder(script, lambda text: asyncio.sleep(0, tone(0.2)), holder, scripted=["그만"],
                                         on_user_text=on_user_text, match_stop=lambda t: "그만" in t)

    def test_what_the_boss_says_in_reply_is_the_answer(self):
        handled = []

        async def on_user_text(session, text):
            handled.append(text)

        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            session.assistant_last_voice = -math.inf
            session._voiced_since = session._voiced_at = session.deps.clock()  # he begins after the question was posted
            session.enqueue_segment(tone(1.0))
            self.assertEqual(await asyncio.wait_for(task, 1.5), "음, 내일 하자")
            await asyncio.sleep(0.3)
            holder["transcript"] = list(session.transcript)

        events = self.run_gateway_with_holder(script, None, holder, scripted=["음, 내일 하자"], on_user_text=on_user_text)
        self.assertEqual(handled, [], "the words go to whoever asked, not through the request router as well")
        self.assertIn(("user", "음, 내일 하자"), holder["transcript"])
        self.assertEqual(self.questions(events)[-1].get("done"), True)


class CarTest(GatewayCase, unittest.TestCase):
    """In a car she comes out of its loudspeakers and back in through its microphone, 0.1 to 0.3 s later and in spite of the canceller."""
    __test__ = True

    async def in_car(self, ws, holder, car=True):
        session = await self.continuous(ws, holder)
        await ws.send(json.dumps({"type": "aecho", "aecho": True, "mic": "bt_sco", "output": "bt_sco", **({"car": True} if car else {})}))
        await asyncio.sleep(0.1)
        self.assertEqual((session.aecho, session.in_car), (True, car))
        return session

    async def she_speaks(self, session, seconds, ws, sound):
        """She is heard for ``seconds``; ``sound`` comes in through the microphone meanwhile, and after her."""
        for n, frame in enumerate(frames(sound)):
            if n * voice_gateway.FRAME_SECONDS < seconds:
                self.marks = session.deps.clock()
                session._voice_marks.append(self.marks)
            await ws.send(f32_to_pcm16(frame))
            await asyncio.sleep(FRAME_SAMPLES / SAMPLE_RATE)

    def hear(self, words, *, her=2.0, lead=0.3, sound=1.6, car=True, before=None, holds=False, says="원래 바다에는 바람이 분다는 소식은 아직 확인되지 않았어요"):
        """What is handed over when ``words`` are recognised in a sound that begins ``lead`` s after her and lasts ``sound`` s. ``before``: what he says before she speaks."""
        handed, holder = [], {}

        async def on_user_text(session, text):
            handed.append(text)

        async def script(ws):
            session = await self.in_car(ws, holder, car)
            session.assistant_text = session.said = says
            if holds:
                await ws.send(json.dumps({"type": "set_mode", "mode": "tap", "reason": "orb_hold"}))
                await asyncio.sleep(0.1)
                self.assertTrue(session.only_listens)
            quiet = lambda s: np.zeros(int(s * SAMPLE_RATE), np.float32)  # noqa: E731
            if before:
                await self.speak(ws, 1.0, quiet=0.45)
            await self.she_speaks(session, her, ws, np.concatenate([quiet(lead), tone(sound, 0.068), quiet(2.0)]))

        self.run_session([*([before] if before else []), *words], script, on_user_text=on_user_text, holder=holder)
        return handed

    def test_her_sentence_that_comes_back_is_dropped(self):
        self.assertEqual(self.hear(["바람이 분다는 소식은 아직 확인되지 않았어요"]), [])
        self.assertEqual(self.hear(["분다는 소식은 확인 안 됐는데"]), [], "heard a little otherwise")

    def test_her_words_do_not_become_the_end_of_his(self):
        handed = self.hear(["바람이 분다는 소식은 확인되지 않았어요", "바다에 지금 바람 불어?"], before="바다에 지금 바람 불어?")
        self.assertEqual(set(handed), {"바다에 지금 바람 불어?"})

    def test_what_goes_on_after_she_has_fallen_silent_is_his_even_with_her_words(self):
        self.assertEqual(self.hear(["소식이 왜 확인되지 않았어"], her=0.8, sound=2.4), ["소식이 왜 확인되지 않았어"])

    def test_a_short_word_into_hers_is_heard_when_it_is_for_her_and_not_hers(self):
        for words in ("벨로디 잠깐만", "다시 말해 줘", "소식 말고 날씨 알려 줘"):
            self.assertEqual(self.hear([words, words], sound=1.0), [words], words)

    def test_her_words_are_not_looked_at_while_she_speaks(self):
        """A look at what he is saying so far would take them for his, and cut her short for them."""
        looks = []

        async def script(ws):
            session = await self.in_car(ws, holder)
            session.assistant_text = "아주 긴 이야기를 하나 들려 드릴게요"
            with mock.patch.object(session.side, "hears", side_effect=lambda text, began: looks.append(text)):
                await self.she_speaks(session, 4.5, ws, np.concatenate([np.zeros(int(0.3 * SAMPLE_RATE), np.float32), tone(3.6, 0.068), np.zeros(2 * SAMPLE_RATE, np.float32)]))

        holder = {}
        self.run_session(["아주 긴 이야기를", "아주 긴 이야기를 하나", "아주 긴 이야기를 하나 들려"], script, on_user_text=None, holder=holder, is_check=lambda text: False)
        self.assertEqual(looks, [])

    def test_all_he_says_while_he_holds_the_screen_is_his(self):
        self.assertEqual(self.hear(["바다는 넓지", "바다는 넓지"], sound=1.0, holds=True), ["바다는 넓지"])

    def test_one_word_is_hers_only_when_she_says_that_word(self):
        """"네" is in many a word of hers, and was in what she said a minute ago."""
        self.assertEqual(self.hear(["네", "네"], sound=1.0, says="그네를 타면 네모난 하늘이 보여요"), ["네"])
        self.assertEqual(self.hear(["네", "네"], sound=1.0, says="네, 맞아요"), [])

    def test_she_falls_silent_when_he_holds_the_screen(self):
        async def script(ws):
            for known in (True, False):  # the phone has told of the car before, or tells it when he holds already
                session = await self.in_car(ws, holder, known)
                answer = asyncio.create_task(session.report("내일은 하루 종일 맑고 바람도 없어요."))
                while not session.clip_playing:
                    await asyncio.sleep(0.02)
                await ws.send(json.dumps({"type": "set_mode", "mode": "tap", "reason": "orb_hold"}))
                await asyncio.sleep(0.2)
                if not known:
                    self.assertTrue(session.clip_playing)
                    await ws.send(json.dumps({"type": "aecho", "aecho": True, "mic": "bt_sco", "output": "bt_sco", "car": True}))
                    await asyncio.sleep(0.2)
                with mock.patch.object(session, "send_audio", side_effect=lambda pcm: heard.append(known) or asyncio.sleep(0)):
                    await asyncio.sleep(0.6)
                    await ws.send(json.dumps({"type": "release"}))
                    await answer

        async def sound(text):
            return np.full(int(SAMPLE_RATE * 4.0), 0.1, np.float32)

        holder, heard = {}, []
        self.run_session([], script, synthesize=sound, holder=holder)
        self.assertEqual(heard, [], "nothing of the four seconds is left")

    def test_what_he_wears_on_his_head_is_no_car(self):
        self.assertEqual(self.hear(["바다는 넓지"], car=False), ["바다는 넓지"])


class EchoRuleTest(GatewayCase, unittest.TestCase):
    run_gateway_with_holder = LoopbackTest.run_gateway_with_holder

    """Echo is judged by timing, or by the phone's playback reference; never by text similarity (#90)."""

    def say_while_velody_speaks(self, holder, aecho, handled, velody_speaks=True):
        async def script(ws):
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "continuous", "wake": False,
                                      "aecho": aecho}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            session.assistant_recent = "보스, 세션은 세 개예요. 모두 작업 중이에요."
            session.assistant_text = "보스, 세션은 세 개예요."
            session.assistant_last_voice = session.deps.clock() if velody_speaks else -math.inf
            if velody_speaks:
                self.velody_speaks(session)
            session.enqueue_segment(tone(1.0))
            await asyncio.sleep(1.5)  # words are handed over once he has stopped

        self.run_with_recorder(script, holder, handled)

    def run_with_recorder(self, script, holder, handled):
        async def record(session, text):
            handled.append(text)

        with self.assertNoLogs("velody.gateway", level="ERROR"):
            self.run_gateway_with_holder(script, None, holder, scripted=["보스, 세션은 세 개예요"], on_user_text=record)

    def test_with_a_playback_reference_words_that_sound_like_velody_are_handled_while_she_speaks(self):
        handled = []
        self.say_while_velody_speaks({}, True, handled)
        self.assertEqual(handled, ["보스, 세션은 세 개예요"])

    def test_without_a_reference_words_that_end_while_velody_speaks_are_dropped_by_timing_alone(self):
        handled = []
        self.say_while_velody_speaks({}, False, handled)
        self.assertEqual(handled, [], "what arrives while she speaks is her own voice coming back")

    def test_without_a_reference_the_same_words_are_handled_once_velody_is_silent(self):
        handled = []
        self.say_while_velody_speaks({}, False, handled, velody_speaks=False)
        self.assertEqual(handled, ["보스, 세션은 세 개예요"])

    def test_a_conversation_the_gateway_opens_keeps_the_reference_the_phone_declared(self):
        handled = []

        async def script(ws):
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "idle", "wake": True, "aecho": True}))
            await asyncio.sleep(0.2)
            session = next(iter(holder["gw"].sessions.values()))
            holder["gw"].deps.match_wake = lambda t: "벨로디" in t
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "wake"}))  # as the gateway does on "헤이 벨로디"
            await asyncio.sleep(0.3)
            self.assertEqual(session.mode, "continuous")
            self.assertTrue(session.aecho, "the phone's reference does not depend on who opened the conversation")
            session.assistant_recent = "보스, 세션은 세 개예요."
            self.velody_speaks(session)
            session.enqueue_segment(tone(1.0))
            await asyncio.sleep(1.5)

        holder = {}
        self.run_with_recorder(script, holder, handled)
        self.assertEqual(handled, ["보스, 세션은 세 개예요"], "nothing is dropped by timing on a phone with the reference")

    def test_a_report_haru_speaks_itself_mutes_the_conversation_again_under_a_question(self):
        holder = {}

        async def script(ws):
            session = await self.continuous(ws, holder)
            task = asyncio.create_task(self.ask(session))
            await asyncio.sleep(0.2)
            holder["gw"].deps.synthesize = None  # no synthesis: Haru says the report itself
            await session.report("확인해 봤어요. 결과는 세 개예요.")
            await self.listen(ws, 2.5)  # the microphone stays open: Haru speaks, then its silent frames arrive
            self.assertTrue(session.question_waits())
            self.assertTrue(session.quiet, "the question still waits: Haru is muted again after the report")
            await ws.send(json.dumps({"type": "answer", "id": session.question.id, "answer": "네 하세요"}))
            self.assertEqual(await asyncio.wait_for(task, 1.0), "네 하세요")
            self.assertFalse(session.quiet)

        self.run_gateway_with_holder(script, lambda text: asyncio.sleep(0, tone(0.2)), holder)

    def test_the_timing_is_judged_by_when_he_stopped_speaking_not_by_when_recognition_finished(self):
        heard = []

        async def on_user_text(session, text):
            heard.append(text)

        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            self.assertFalse(session.aecho)

            async def slow(wav):  # recognition takes 1.2 s
                await asyncio.sleep(1.2)
                return "네 좋아요"

            holder["gw"].deps.transcribe = slow
            # He finishes his words; Haru answers 0.3 s later; recognition of his words comes back 0.9 s after that.
            session.assistant_last_voice = -math.inf
            session._voiced_since = session._voiced_at = session.deps.clock()
            session.enqueue_segment(tone(1.0))
            await asyncio.sleep(0.3)
            session.assistant_last_voice = session.deps.clock()
            await asyncio.sleep(2.5)
            self.assertEqual(heard, ["네 좋아요"], "words he finished before she replied are his, however long recognition took")
            heard.clear()
            # Her own voice is in the microphone the whole time and recognition takes 1.2 s: it is still her.
            self.velody_speaks(session)
            session._voiced_since = session._voiced_at = session.deps.clock()
            session.enqueue_segment(tone(1.0))
            await asyncio.sleep(2.5)
            self.assertEqual(heard, [], "a slow recognition does not let her voice pass as his")

        self.run_gateway_with_holder(script, None, holder, on_user_text=on_user_text)

    def test_the_echo_window_is_judged_from_his_last_voiced_frame(self):
        heard = []

        async def on_user_text(session, text):
            heard.append(text)

        for hers in ("after", "before"):
            heard.clear()
            holder = {}

            async def script(ws):
                await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
                await asyncio.sleep(0.3)
                session = next(iter(holder["gw"].sessions.values()))
                if hers == "before":
                    self.velody_speaks(session)  # her voice is in the microphone; what follows is it coming back
                    speaking = asyncio.create_task(self.speak(ws, 0.4))
                else:
                    speaking = asyncio.create_task(self.speak(ws, 1.0))  # his words, one second
                    await asyncio.sleep(1.45)  # he stopped 0.4 s ago (the segment still waits for its quiet tail)
                    self.velody_speaks(session)  # and she replies
                await speaking
                await asyncio.sleep(2.5)

            self.run_gateway_with_holder(script, None, holder, scripted=["네 좋아요"], on_user_text=on_user_text)
            if hers == "before":
                self.assertEqual(heard, [], "what is heard up to half a second after her last frame is her own voice")
            else:
                self.assertEqual(heard, ["네 좋아요"], "words he finished 0.4 s before she replied are his")

    def test_the_real_reference_replaces_the_declared_one(self):
        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "idle", "wake": True, "aecho": True}))
            await asyncio.sleep(0.15)
            session = next(iter(holder["gw"].sessions.values()))
            self.assertTrue(session.aecho, "declared for a conversation")
            await ws.send(json.dumps({"type": "aecho", "aecho": False}))  # its canceller did not attach
            await asyncio.sleep(0.1)
            self.assertFalse(session.aecho)
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "wake", "aecho": True}))
            await asyncio.sleep(0.2)
            self.assertFalse(session.aecho, "a declared value does not overwrite what the phone reported")

        self.run_gateway_with_holder(script, None, holder)

    def test_a_message_from_the_phone_about_its_reference_counts(self):
        holder = {}

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.3)
            session = next(iter(holder["gw"].sessions.values()))
            await ws.send(json.dumps({"type": "aecho", "aecho": True}))
            await asyncio.sleep(0.1)
            self.assertTrue(session.aecho, "the gateway believes what the phone's audio session really has")
            await ws.send(json.dumps({"type": "aecho", "aecho": False}))
            await asyncio.sleep(0.1)
            self.assertFalse(session.aecho)

        self.run_gateway_with_holder(script, None, holder)

    def test_no_text_similarity_rule_remains(self):
        self.assertFalse(hasattr(voice_gateway, "is_echo"))
        self.assertNotIn("bigram", voice_gateway.__doc__ or "")
        self.assertFalse(callable(getattr(voice_gateway, "_bigrams", None)))
