"""Drive one Haru session for N seconds with a recorded voice, at the pace the gateway uses.

    haru_drive.py <backend dir> <seconds>

Feeds FLEURS Korean speech (24 kHz) frame by frame and reports how much of Haru's answer was voice.
"""
import asyncio
import sys
import time
import wave
from pathlib import Path

import numpy as np

sys.path.insert(0, sys.argv[1])
from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, HaruSession, pcm16_to_f32

FRAME_SECONDS = FRAME_SAMPLES / SAMPLE_RATE  # noqa: E402
from voice_gateway import REF_VOICE, build_card, rms  # noqa: E402

secs = float(sys.argv[2])
with wave.open("/tmp/rt6/utt/03.wav", "rb") as w:
    audio = pcm16_to_f32(w.readframes(w.getnframes()))
audio = np.resize(audio, len(audio) * 3)  # the same sentence again and again, ~15 s before it repeats


async def main():
    session = HaruSession("ws://127.0.0.1:8110/v1/realtime?duplex=1")
    card = build_card(boss_context="", transcript="보스: 오늘 날씨 어때?\n벨로디: 대전은 맑고 추워요.")
    t0 = time.time()
    await session.open(card, REF_VOICE.read_bytes(), speak_first=True)
    open_took = time.time() - t0
    print(f"haru open in {open_took:.2f}s", flush=True)
    voiced = total = 0
    i = 0
    end = time.time() + secs
    while len(audio) < int(secs * SAMPLE_RATE) + FRAME_SAMPLES:  # Haru must be driven for the whole run: repeat the speech
        audio = np.concatenate([audio, audio])
    while time.time() < end:
        frame = audio[(i * FRAME_SAMPLES) % len(audio):((i * FRAME_SAMPLES) % len(audio)) + FRAME_SAMPLES]
        i += 1
        out = await asyncio.wait_for(session.step(frame), 20)
        total += 1
        voiced += rms(out.audio) > 0.012
        if total % 75 == 0:
            print(f"haru {total / (SAMPLE_RATE / FRAME_SAMPLES):.0f}s voiced {voiced}/{total}", flush=True)
        await asyncio.sleep(max(0.0, t0 + (i + 1) * FRAME_SECONDS + open_took - time.time()))  # the phone's pace
    await session.close()
    print(f"haru done voiced {voiced}/{total}", flush=True)


asyncio.run(main())
