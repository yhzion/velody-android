import asyncio
import json
import sys
import unittest
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import websockets

from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, Frame, f32_to_pcm16
from voice_gateway import Deps, Gateway, TurnClock, VadSegmenter, build_card, is_echo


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

    def test_click_is_not_an_utterance(self) -> None:
        vad = VadSegmenter()
        audio = np.concatenate([tone(0.3), np.zeros(SAMPLE_RATE, np.float32)])
        out = [s for f in frames(audio) for s in vad.feed(f)]
        self.assertEqual(out, [])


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


class CardTest(unittest.TestCase):
    def test_card_respects_haru_limit_and_carries_report(self) -> None:
        card = build_card(boss_context="가" * 3000, transcript="보스: 안녕\n" * 600, report="세션은 세 개다")
        self.assertLessEqual(len(card), 4000)
        self.assertIn("세션은 세 개다", card)
        self.assertIn("[당신의 이름]\n벨로디", card)

    def test_earlier_sessions_keep_only_what_the_boss_asked(self) -> None:
        history = "보스: 겨울 노래 틀어줘\n벨로디: 6곡을 골라 봤어요.\n보스: 날씨 어때?\n벨로디: 대전은 맑고 영하 2도예요."
        fresh = build_card(transcript=history, greeting=True, past=True)
        ongoing = build_card(transcript=history)
        self.assertIn("보스: 겨울 노래 틀어줘", fresh)
        self.assertNotIn("영하 2도", fresh)
        self.assertIn("영하 2도", ongoing)
        self.assertIn("지금까지의 대화", ongoing)

    def test_echo_detection(self) -> None:
        self.assertTrue(is_echo("세션은 세 개예요", "보스, 세션은 세 개예요. 모두 작업 중이에요."))
        self.assertFalse(is_echo("날씨 어때", "보스, 세션은 세 개예요."))


class FakeHaru:
    opened: list = []

    def __init__(self):
        self.temperature = 0.7
        self.index = 0
        self.closed = False
        self.speak_frames = 0

    async def open(self, card, ref, speak_first=False):
        FakeHaru.opened.append({"card": card, "speak_first": speak_first})
        self.speak_frames = 8 if speak_first else 0
        return Frame(np.zeros(FRAME_SAMPLES, np.float32), "", 0)

    async def step(self, frame):
        self.index += 1
        if np.sqrt(np.mean(frame ** 2)) > 0.05:
            self.speak_frames = 8
        if self.speak_frames > 0:
            self.speak_frames -= 1
            return Frame(tone(FRAME_SAMPLES / SAMPLE_RATE, 0.1), "네", self.index)
        return Frame(np.zeros(FRAME_SAMPLES, np.float32), "", self.index)

    async def close(self):
        self.closed = True


class LoopbackTest(unittest.TestCase):
    def run_session(self, scripted_texts, script, synthesize=None, on_user_text=None, holder=None):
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
            )
            if holder is not None:
                holder["deps"] = deps
            gw = Gateway(deps, "secret")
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

    def test_tap_exchange_returns_audio_and_ends(self):
        async def script(ws):
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "idle", "wake": False}))
            await ws.send(json.dumps({"type": "set_mode", "mode": "tap", "reason": "tap"}))
            await asyncio.sleep(0.2)
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE * 5, np.float32)]))
            await asyncio.sleep(8.0)

        events = self.run_session(["오늘 뭐해"], script)
        modes = [e["mode"] for e in events if isinstance(e, dict) and e["type"] == "mode"]
        self.assertEqual(modes[:2], ["idle", "tap"])
        self.assertIn("idle", modes[2:])
        self.assertTrue(any(isinstance(e, bytes) and len(e) == FRAME_SAMPLES * 2 for e in events))
        self.assertIn({"type": "user_text", "text": "오늘 뭐해", "final": True}, events)
        states = [e["state"] for e in events if isinstance(e, dict) and e.get("type") == "state"]
        self.assertIn("speaking", states)
        self.assertEqual(states[-1], "idle")

    def test_wake_phrase_enters_continuous_with_greeting(self):
        async def script(ws):
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "idle", "wake": True}))
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE, np.float32)]))
            await asyncio.sleep(0.8)

        events = self.run_session(["헤이 벨로디"], script)
        self.assertTrue(any(isinstance(e, dict) and e.get("type") == "mode" and e.get("mode") == "continuous"
                            and e.get("reason") == "wake" for e in events))
        self.assertTrue(FakeHaru.opened and FakeHaru.opened[0]["speak_first"])

    def test_stop_phrase_returns_to_idle_after_goodbye(self):
        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "long_press"}))
            await asyncio.sleep(0.2)
            await self.stream(ws, np.concatenate([tone(1.0), np.zeros(SAMPLE_RATE * 4, np.float32)]))
            await asyncio.sleep(3.5)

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
            from voice_gateway import PhoneSession  # noqa: F401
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

    def run_gateway_with_holder(self, script, synthesize, holder):
        async def main():
            deps = Deps(haru_factory=FakeHaru, reference_wav=lambda: b"", transcribe=lambda wav: asyncio.sleep(0, ""),
                        match_wake=lambda t: False, match_stop=lambda t: False, synthesize=synthesize)
            gw = Gateway(deps, "secret")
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
        self.assertIn({"type": "user_text", "text": "오늘 날씨 어때?", "final": True}, events)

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
            self.assertIsNone(session.haru)
            self.assertTrue(first.closed)
            await session.ack("네, 확인해 볼게요.")
            self.assertIsNone(session.haru, "the acknowledgement must not resume the conversation before the result")
            await session.report("결과는 세 개예요.")
            self.assertIsNotNone(session.haru, "the result is followed by a listening conversation")
            await asyncio.sleep(0.3)

        events = self.run_gateway_with_holder(script, synthesize, holder)
        self.assertEqual(spoken, ["네, 확인해 볼게요.", "결과는 세 개예요."])
        texts = "".join(e.get("delta", "") for e in events if isinstance(e, dict) and e.get("type") == "assistant_text")
        self.assertIn("결과는 세 개예요.", texts)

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
