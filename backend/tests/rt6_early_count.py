"""Early-check requests per minute of speech with the gateway's fakes.

    python3 early_count.py <backend dir> <label>

Speech and recognition time are both shortened ten times (same ratio as the real thing).
"""
import asyncio
import sys

import numpy as np

backend = sys.argv[1]
sys.path.insert(0, backend)
import voice_gateway  # noqa: E402
from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE  # noqa: E402
from voice_gateway import Deps, PhoneSession  # noqa: E402

FPS = SAMPLE_RATE / FRAME_SAMPLES
SCALE = 10


def session_with(texts, delay):
    sent = []

    async def transcribe(wav):
        sent.append(len(wav) / 2 / SAMPLE_RATE)
        if delay:
            await asyncio.sleep(delay)
        return texts.pop(0) if texts else ""

    deps = Deps(haru_factory=None, reference_wav=lambda: b"", transcribe=transcribe,
                match_wake=lambda t: False, match_stop=lambda t: False, is_check=lambda text: False)
    session = PhoneSession(None, deps)
    session.mode = "tap"
    session.vad.active = True
    return session, sent


async def count(seconds, latency):
    session, sent = session_with(["아무 말"] * 5000, latency / SCALE)
    for _ in range(int(seconds * FPS)):
        session.track_speech(np.full(FRAME_SAMPLES, 0.2, np.float32))
        await asyncio.sleep(1.0 / FPS / SCALE)
    if session._early_task:
        await asyncio.gather(session._early_task, return_exceptions=True)
    return len(sent), (min(sent), max(sent)) if sent else None


for latency in (0.0, 0.27, 1.24):
    n, heard = asyncio.run(count(60.0, latency))
    print(f"{sys.argv[2]:7} recognition {latency:.2f} s: {n:4d} look-aheads per minute of speech; audio {heard[0]:.1f}-{heard[1]:.1f} s")
