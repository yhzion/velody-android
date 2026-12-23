#!/usr/bin/env python3
"""Drive the voice gateway like the phone does, from WAV files.

  phone_sim.py --mode tap --say question.wav --listen 12 --out reply.wav
  phone_sim.py --port 8309 --touch "오늘 날씨 어때?" "작업 상황 알려줘" --listen 20

Streams each ``--say`` WAV in real time (24 kHz mono 16-bit), keeps streaming
silence while listening, records Velody's audio, and prints every control
message the gateway sends. ``--touch`` sends words as if the boss had touched
them on the screen, ``--gap`` seconds apart. Exit code 0 when Velody answered with audio.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import time
import wave

import numpy as np
import websockets

from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, f32_to_pcm16, pcm16_to_f32
from voice_gateway import TOKEN_FILE, rms


def read_wav(path: str) -> np.ndarray:
    with wave.open(path, "rb") as w:
        if w.getframerate() != SAMPLE_RATE or w.getsampwidth() != 2:
            raise SystemExit(f"{path}: need 24 kHz 16-bit mono WAV")
        return pcm16_to_f32(w.readframes(w.getnframes()))


async def inject(args) -> int:
    """Type a line into the newest real phone session (as if the boss said it)."""
    token = args.token or TOKEN_FILE.read_text().strip()
    async with websockets.connect(f"ws://127.0.0.1:{args.port}/v1/operator?token={token}") as ws:
        for text in args.inject:
            await ws.send(json.dumps({"type": "inject", "text": text}))
            print(await ws.recv())
    return 0


async def touch(ws, words: list[str], gap: float) -> None:
    for text in words:
        await ws.send(json.dumps({"type": "say", "text": text}))
        await asyncio.sleep(gap)


async def play(ws, track_id: str, seconds: float) -> None:
    """Report playback the way the phone's player does."""
    for step in range(int(seconds * 4)):
        await ws.send(json.dumps({"type": "playback", "track_id": track_id, "position_ms": step * 250, "playing": True}))
        await asyncio.sleep(0.25)
    await ws.send(json.dumps({"type": "playback", "track_id": track_id, "position_ms": int(seconds * 1000), "playing": False}))


async def run(args) -> int:
    token = args.token or TOKEN_FILE.read_text().strip()
    url = f"ws://{args.host}:{args.port}/v1/voice?token={token}"
    received: list[np.ndarray] = []
    events: list[dict] = []
    t0 = time.monotonic()
    first_voice: list[float] = []
    playing: list[asyncio.Task] = []

    async with websockets.connect(url, max_size=None) as ws:
        async def reader():
            async for m in ws:
                if isinstance(m, bytes):
                    a = pcm16_to_f32(m)
                    received.append(a)
                    if not first_voice and rms(a) > 0.012:
                        first_voice.append(time.monotonic() - t0)
                else:
                    e = json.loads(m)
                    events.append(e)
                    if e.get("type") == "music" and e.get("action") == "play" and args.play:
                        playing.append(asyncio.create_task(play(ws, e["track"]["id"], args.play)))
                    if e.get("type") != "state":
                        print(f"{time.monotonic() - t0:6.2f}s <- {json.dumps(e, ensure_ascii=False)[:200]}")

        task = asyncio.create_task(reader())
        place = {"location": dict(zip(("lat", "lon"), args.at), accuracy=30)} if args.at else {}  # the gateway keeps it as where the boss is
        await ws.send(json.dumps({"type": "hello", "device": args.device, "app_version": "sim", "mode": "idle", "wake": args.wake, **place}))
        if args.mode != "idle":
            await ws.send(json.dumps({"type": "set_mode", "mode": args.mode, "reason": "sim"}))
        if args.models:
            await ws.send(json.dumps({"type": "models"}))
        touching = asyncio.create_task(touch(ws, args.touch, args.gap))
        audio = [read_wav(p) for p in args.say]
        silence = np.zeros(int(args.listen * SAMPLE_RATE), np.float32)
        gap = np.zeros(int(args.gap * SAMPLE_RATE), np.float32)
        parts = [piece for clip in audio for piece in (clip, gap)][:-1] if audio else []
        stream = np.concatenate(parts + [silence]) if parts else silence
        frame_s = FRAME_SAMPLES / SAMPLE_RATE
        start = time.monotonic()
        for i in range(len(stream) // FRAME_SAMPLES):
            await ws.send(f32_to_pcm16(stream[i * FRAME_SAMPLES:(i + 1) * FRAME_SAMPLES]))
            delay = start + (i + 1) * frame_s - time.monotonic()
            if delay > 0:
                await asyncio.sleep(delay)
        await asyncio.sleep(1.0)
        for job in (task, touching, *playing):
            job.cancel()

    text = "".join(e.get("delta", "") for e in events if e.get("type") == "assistant_text")
    print("ASSISTANT:", text.strip())
    print("FIRST_VOICE_S:", round(first_voice[0], 2) if first_voice else None)
    if args.out and received:
        with wave.open(args.out, "wb") as w:
            w.setnchannels(1)
            w.setsampwidth(2)
            w.setframerate(SAMPLE_RATE)
            w.writeframes(f32_to_pcm16(np.concatenate(received)))
    return 0 if first_voice else 1


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--port", type=int, default=8121)
    ap.add_argument("--token")
    ap.add_argument("--mode", default="tap", choices=["idle", "tap", "continuous"])
    ap.add_argument("--wake", action="store_true")
    ap.add_argument("--say", nargs="*", default=[])
    ap.add_argument("--touch", nargs="*", default=[], help="words touched on the screen")
    ap.add_argument("--device", default="phone_sim")
    ap.add_argument("--at", nargs=2, type=float, metavar=("LAT", "LON"), help="where the phone says it is; the gateway takes it for where the boss is")
    ap.add_argument("--play", type=float, default=0.0, help="report this many seconds of playback for a song that is sent")
    ap.add_argument("--models", action="store_true", help="ask for the models on offer")
    ap.add_argument("--listen", type=float, default=10.0)
    ap.add_argument("--gap", type=float, default=0.0, help="seconds between --say clips or --touch words")
    ap.add_argument("--out")
    ap.add_argument("--inject", nargs="*", help="type these lines into the newest phone session instead of simulating one")
    args = ap.parse_args()
    raise SystemExit(asyncio.run(inject(args) if args.inject else run(args)))


if __name__ == "__main__":
    main()
