"""RT6 (#89): speech recognition gets its own budget."""

import asyncio
import sys
import types
import unittest
from pathlib import Path
from unittest import mock

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import voice_gateway
import voice_service
from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, Frame
from voice_gateway import EARLY_EVERY_FRAMES, EARLY_FIRST_FRAMES, WITHHELD_FRAMES, Deps, PhoneSession
sys.path.insert(0, str(Path(__file__).resolve().parent))

import test_voice_gateway
from test_voice_gateway import FakeHaru, frames, tone
from waits import settled

FPS = SAMPLE_RATE / FRAME_SAMPLES


def bare_session(texts: list[str], delay: float = 0.0) -> tuple[PhoneSession, list[float]]:
    """A session whose microphone is open (the VAD sees speech), with a recognition fake."""
    durations: list[float] = []

    async def transcribe(wav):
        durations.append(len(wav) / 2 / SAMPLE_RATE)
        if delay:
            await asyncio.sleep(delay)
        return texts.pop(0) if texts else ""

    deps = Deps(haru_factory=FakeHaru, reference_wav=lambda: b"", transcribe=transcribe,
                match_wake=lambda t: "벨로디" in t, match_stop=lambda t: "그만" in t, is_check=lambda text: False)
    session = PhoneSession(None, deps)
    session.mode = "tap"
    session.vad.active = True
    return session, durations


async def speak(session: PhoneSession, seconds: float, step: float = 0.0) -> int:
    """Feed ``seconds`` of speech to track_speech the way on_audio does; returns the look-aheads sent."""
    count = 0
    for _ in range(int(seconds * FPS)):
        before = session._early_frame
        session.track_speech(np.full(FRAME_SAMPLES, 0.2, np.float32))
        if session._early_frame != before:
            count += 1
        if step:
            await asyncio.sleep(step)
        else:
            await asyncio.sleep(0)
    pending = [t for t in (session._early_task,) if t is not None and not t.done()]
    if pending:
        await asyncio.gather(*pending)
    return count


class EarlyCheckBudgetTest(unittest.TestCase):
    def test_a_minute_of_speech_costs_few_look_aheads(self) -> None:
        async def main():
            session, sent = bare_session(["아무 말"] * 500)
            count = await speak(session, 60.0)
            return count, len(sent)

        count, sent = asyncio.run(main())
        self.assertEqual(count, sent)
        self.assertLessEqual(count, 1 + (60.0 * FPS - EARLY_FIRST_FRAMES) / EARLY_EVERY_FRAMES, "one per 1.2 s of speech")
        self.assertGreaterEqual(count, 40, "the look-ahead keeps running through a long request")

    def test_nothing_is_sent_before_one_and_a_half_seconds_of_speech(self) -> None:
        async def main():
            session, sent = bare_session(["아무 말"])
            await speak(session, (EARLY_FIRST_FRAMES - 1) / FPS)
            first = len(sent)
            await speak(session, 3.0 / FPS)
            return first, len(sent), len(session._speech) / FPS

        first, then, heard = asyncio.run(main())
        self.assertEqual(first, 0, "a short greeting is recognised once, when it is over")
        self.assertEqual(then, 1)
        self.assertGreaterEqual(heard, EARLY_FIRST_FRAMES / FPS, "the look-ahead hears what was said from the start")

    def test_no_look_ahead_while_the_final_transcription_of_the_same_words_runs(self) -> None:
        async def main():
            session, sent = bare_session(["아무 말"])
            session._transcribing = True
            await speak(session, 10.0)
            first = len(sent)
            session._transcribing = False
            await speak(session, 2.0 / FPS)
            return first, len(sent)

        first, then = asyncio.run(main())
        self.assertEqual(first, 0)
        self.assertEqual(then, 1)

    def test_one_look_ahead_in_flight_at_a_time(self) -> None:
        async def main():
            session, sent = bare_session(["아무 말"] * 500, delay=0.2)
            await speak(session, 10.0, step=1.0 / FPS / 20)  # 10 s of speech in half a second
            return len(sent), (10.0 - EARLY_FIRST_FRAMES / FPS) / (EARLY_EVERY_FRAMES / FPS)

        sent, due = asyncio.run(main())
        self.assertLess(sent, due, "a slow recognition is not piled on")  # without the guard about twice as many go out

    def test_a_request_that_must_be_checked_still_stops_the_conversation_early(self) -> None:
        holds: list[tuple[int, bool]] = []
        transcribed: list[float] = []
        original = voice_gateway.PhoneSession.hold_haru

        async def hold(session):
            holds.append((len(transcribed), session.vad.active))
            await original(session)

        async def transcribe(wav):
            seconds = len(wav) / 2 / SAMPLE_RATE
            transcribed.append(seconds)
            return "오늘 날씨" if seconds < 4.0 else "오늘 날씨 어때?"

        async def script(ws):
            holder["deps"].transcribe = transcribe
            await ws.send('{"type":"set_mode","mode":"tap","reason":"tap"}')
            await settled(0.2)
            for f in frames(tone(4.0)) + frames(np.zeros(SAMPLE_RATE * 4, np.float32)):
                await ws.send(voice_gateway.f32_to_pcm16(f))
                await asyncio.sleep(0.01)
            await asyncio.sleep(1.0)

        holder: dict = {}
        with mock.patch.object(voice_gateway.PhoneSession, "hold_haru", hold):
            case = test_voice_gateway.LoopbackTest()
            case.run_session([], script, holder=holder, is_check=lambda text: "날씨" in text)
        self.assertEqual(holds, [(1, True)], "the conversation is muted while the boss is still speaking, before the final transcript")
        self.assertLess(transcribed[0], 3.0, "the first recognition is a look-ahead, not the finished utterance")


class VoiceServiceTest(unittest.TestCase):
    def test_the_wanted_gpu_first_then_the_other_then_the_cpu(self) -> None:
        places = voice_service._places("cuda:1", "float16")
        self.assertEqual([kwargs.get("device_index", "cpu") for kwargs, _, _ in places], [1, 0, "cpu"])
        self.assertEqual([compute for _, compute, _ in places], ["float16", "float16", "int8"])
        self.assertEqual(voice_service._places("cpu", "float16"), [({"device": "cpu"}, "int8", "the CPU")])
        self.assertEqual(voice_service._places("cuda", "float16")[0][0], {"device": "cuda", "device_index": 0})

    def test_a_gpu_whose_first_inference_fails_is_left_for_the_next_one(self) -> None:
        """Loading fits and the first inference may not: the warm-up belongs to the fallback (#89)."""
        opened = []

        class Model:
            def __init__(self, _dir, device, device_index=0, **_):
                opened.append(device_index)

            def transcribe(self, audio, **_):
                if opened[-1] == 1:
                    raise RuntimeError("CUDA out of memory")
                return iter([]), None

        fake = types.SimpleNamespace(WhisperModel=Model)
        with mock.patch.dict(sys.modules, {"faster_whisper": fake}), \
                mock.patch.object(voice_service, "WHISPER_DEVICE", "cuda:1"):
            voice_service.load_models()
        self.assertEqual(opened, [1, 0])
        self.assertEqual(voice_service._whisper_runtime, "cuda:0:float16")

    def test_whisper_tries_once_on_sounds_that_are_no_clear_speech(self) -> None:
        """Left to itself it tries again up to five times at a higher temperature on a song or a noisy room, and for up to 4 s his next words wait (#89)."""
        seen: dict = {}

        class Whisper:
            def transcribe(self, data, **how):
                seen.update(how)
                return [], types.SimpleNamespace(language="ko", language_probability=0.9)

        with mock.patch.object(voice_service, "_whisper", Whisper()):
            voice_service._run(np.zeros(16000, np.float32), "ko")
        self.assertIsInstance(seen.get("temperature"), (int, float), "a list of temperatures is a list of tries")

    def test_a_confident_korean_pass_is_not_repeated_when_it_heard_nothing(self) -> None:
        calls: list[str | None] = []

        def run(data, language, words=""):
            calls.append(language)
            return "", "ko", 0.93

        with mock.patch.object(voice_service, "_whisper", object()), mock.patch.object(voice_service, "_run", run):
            res = voice_service.transcribe_audio(np.zeros(16000, np.float32))
        self.assertEqual((res["passes"], res["fallback_language"], res["language"]), (1, False, "ko"))
        self.assertEqual(calls, [None], "silence recognised as Korean is recognised once")

    def test_a_doubtful_language_gets_a_second_korean_pass(self) -> None:
        calls: list[str | None] = []

        def run(data, language, words=""):
            calls.append(language)
            return ("안녕" if language == "ko" else "", "ja", 0.61)

        with mock.patch.object(voice_service, "_whisper", object()), mock.patch.object(voice_service, "_run", run):
            res = voice_service.transcribe_audio(np.zeros(16000, np.float32))
        self.assertEqual((res["passes"], res["fallback_language"], res["text"]), (2, True, "안녕"))
        self.assertEqual(calls, [None, "ko"])

    def test_both_passes_know_the_words_that_may_occur(self) -> None:
        given: list[str] = []

        def run(data, language, words=""):
            given.append(words)
            return "", "ja", 0.4

        with mock.patch.object(voice_service, "_whisper", object()), mock.patch.object(voice_service, "_run", run):
            voice_service.transcribe_audio(np.zeros(16000, np.float32), "RAG, 노바엣지")
        self.assertEqual(given, ["RAG, 노바엣지"] * 2)

    def test_every_answer_reports_how_long_it_waited_and_ran(self) -> None:
        with mock.patch.object(voice_service, "_whisper", object()), \
                mock.patch.object(voice_service, "_run", lambda data, language, words="": ("네", "ko", 0.95)):
            res = voice_service.transcribe_audio(np.zeros(16000, np.float32))
        self.assertEqual([res[k] for k in ("wait_ms", "infer_ms", "latency_ms", "passes")], [0, 0, 0, 1])


class WithheldReplyTest(unittest.TestCase):
    def test_a_slow_recognition_holds_harus_reply_without_discarding_it(self) -> None:
        session, _ = bare_session([])
        session._transcribing = True  # the recognition of the boss's last words is slow
        said = [Frame(tone(FRAME_SAMPLES / SAMPLE_RATE, 0.1), "네", i) for i in range(WITHHELD_FRAMES)]
        out = [session.heard_from_haru(f, i * 0.1) for i, f in enumerate(said)]
        self.assertEqual(out, [[]] * WITHHELD_FRAMES, "nothing of the reply is played before it is known whether the boss spoke")
        self.assertEqual(len(session._withheld), WITHHELD_FRAMES)
        session._transcribing = False  # the boss's words were heard: Haru's turn starts and the reply goes out whole
        session.invited_at = 8.0
        last = Frame(said[-1].audio, "네", 9.0)
        out = session.heard_from_haru(last, 9.0)
        self.assertEqual(out, [*said, last], "every held frame is played, in order, then the new one")


if __name__ == "__main__":
    unittest.main()
