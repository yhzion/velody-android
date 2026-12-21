import asyncio
import io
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
    HaruError,
    HaruSession,
    pcm16_to_f32,
    render_card,
    wav_data_uri,
)

HARU_URL = os.environ.get("VELODY_HARU_WS", "ws://127.0.0.1:8110/v1/realtime?duplex=1")
LIVE = os.environ.get("VELODY_LIVE_HARU") == "1"
REF = Path.home() / ".local/share/velody/voice/ref.wav"


def reference_wav() -> bytes:
    buffer = io.BytesIO()
    with wave.open(buffer, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(24000)
        w.writeframes(np.zeros(24000, np.int16).tobytes())
    return buffer.getvalue()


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


class HandshakeFailureTest(unittest.TestCase):
    """A Haru server that drops the socket while a session is being created must surface as
    HaruError: the gateway catches that, while a raw ConnectionClosed would kill the phone session."""

    def open_against(self, behaviour) -> None:
        async def handler(ws):
            await ws.recv()  # session.update
            await behaviour(ws)

        async def main():
            import websockets

            server = await websockets.serve(handler, "127.0.0.1", 0)
            port = server.sockets[0].getsockname()[1]
            session = HaruSession(url=f"ws://127.0.0.1:{port}/v1/realtime?duplex=1")
            import haru_realtime

            saved = haru_realtime.HARU_OPEN_TIMEOUT_S
            haru_realtime.HARU_OPEN_TIMEOUT_S = 0.5  # the product waits two minutes
            try:
                await session.open("[당신의 이름]\n벨로디", reference_wav())
            finally:
                haru_realtime.HARU_OPEN_TIMEOUT_S = saved
                server.close()
                await server.wait_closed()

        asyncio.run(main())

    def test_server_closing_during_the_handshake_is_a_haru_error(self) -> None:
        async def drop(ws):
            await ws.close(code=1013, reason="try again later")

        with self.assertRaises(HaruError) as raised:
            self.open_against(drop)
        self.assertEqual(raised.exception.code, "haru_unavailable")

    def test_server_silence_during_the_handshake_is_a_haru_error(self) -> None:
        async def stall(ws):
            await asyncio.sleep(10)

        with self.assertRaises(HaruError) as raised:
            self.open_against(stall)
        self.assertEqual(raised.exception.code, "haru_unavailable")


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
