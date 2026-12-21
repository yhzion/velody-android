import asyncio
import os
import sys
import unittest
import wave
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from haru_realtime import (
    FRAME_SAMPLES,
    FrameAssembler,
    HaruSession,
    pcm16_to_f32,
    render_card,
    wav_data_uri,
)

HARU_URL = os.environ.get("VELODY_HARU_WS", "ws://127.0.0.1:8110/v1/realtime?duplex=1")
LIVE = os.environ.get("VELODY_LIVE_HARU") == "1"
REF = Path.home() / ".local/share/velody/voice/ref.wav"


class FramingTest(unittest.TestCase):
    def test_assembler_emits_whole_frames_and_keeps_remainder(self) -> None:
        asm = FrameAssembler()
        self.assertEqual(asm.push(np.zeros(1000, dtype=np.float32)), [])
        frames = asm.push(np.ones(5400, dtype=np.float32))
        self.assertEqual(len(frames), 2)
        self.assertTrue(all(f.shape == (FRAME_SAMPLES,) for f in frames))
        self.assertEqual(frames[0][999], 0.0)
        self.assertEqual(frames[0][1000], 1.0)
        self.assertEqual(asm.pending, 0)

    def test_pcm16_conversion_range(self) -> None:
        pcm = np.array([-32768, 0, 32767], dtype="<i2").tobytes()
        f = pcm16_to_f32(pcm)
        self.assertAlmostEqual(float(f[0]), -1.0)
        self.assertEqual(float(f[1]), 0.0)
        self.assertLess(float(f[2]), 1.0)

    def test_render_card_matches_haru_template(self) -> None:
        text = render_card({"name": "벨로디", "backchannel": "mid", "relationship": "보스", "persona": "관리자"})
        lines = text.splitlines()
        self.assertEqual(lines[0], "당신은 아래에 설명된 인물이며, 상대방과 음성으로 대화합니다.")
        self.assertEqual(lines[1:3], ["[당신의 인물 설정]", "관리자"])
        self.assertIn("[당신의 맞장구]", lines)
        self.assertEqual(lines[lines.index("[당신의 맞장구]") + 1], "보통")
        self.assertNotIn("[상황]", lines)

    def test_wav_data_uri_header(self) -> None:
        uri = wav_data_uri(np.zeros(24000, dtype=np.float32))
        self.assertTrue(uri.startswith("data:audio/wav;base64,"))


@unittest.skipUnless(LIVE and REF.exists(), "set VELODY_LIVE_HARU=1 with a reference voice")
class LiveHaruTest(unittest.TestCase):
    def test_silent_frame_returns_frame_zero_and_audio_frames(self) -> None:
        async def run() -> tuple[int, int]:
            session = HaruSession(HARU_URL)
            first = await session.open(render_card({"name": "벨로디", "persona": "짧게 답한다."}), REF.read_bytes())
            out = await session.step(np.zeros(FRAME_SAMPLES, dtype=np.float32))
            await session.close()
            return len(first.audio), len(out.audio)

        a, b = asyncio.run(run())
        self.assertEqual(a, FRAME_SAMPLES)
        self.assertEqual(b, FRAME_SAMPLES)

    def test_speech_then_silence_yields_text(self) -> None:
        user = Path("/tmp/haru-user.wav")
        if not user.exists():
            self.skipTest("no /tmp/haru-user.wav")
        with wave.open(str(user), "rb") as w:
            pcm = pcm16_to_f32(w.readframes(w.getnframes()))

        async def run() -> str:
            session = HaruSession(HARU_URL)
            await session.open(render_card({"name": "벨로디", "persona": "한국어로 짧게 답한다."}), REF.read_bytes())
            asm = FrameAssembler()
            text = ""
            for frame in asm.push(np.concatenate([pcm, np.zeros(24000 * 5, dtype=np.float32)])):
                out = await session.step(frame)
                text += out.text
            await session.close()
            return text

        self.assertTrue(asyncio.run(run()).strip())


if __name__ == "__main__":
    unittest.main()
