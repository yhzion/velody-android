"""O8, the old side: the ear and the synthesis of voice_gateway.py, as the gateway calls them. Sound goes in and comes out as the hex
of its bytes. The second argument of ``tts_synthesize``: after so many seconds the caller cancels the sentence."""

import asyncio
import logging

import voice_gateway

PORTS = [8130, 18765]
MODULES = ["voice_gateway"]
logging.disable(logging.CRITICAL)


def reset():
    voice_gateway._tts_cache.clear()  # the sounds it has made


async def _asked(coroutine, leaves_after):
    if leaves_after is None:
        return await coroutine
    task = asyncio.ensure_future(coroutine)
    done, _ = await asyncio.wait({task}, timeout=leaves_after)
    if done:
        return task.result()
    task.cancel()
    return None  # left


def call(name, args, kwargs):
    if name == "voice.stt_transcribe":
        return asyncio.run(voice_gateway.stt_transcribe(bytes.fromhex(args[0])))
    if name == "voice.overhear":
        return asyncio.run(voice_gateway.overhear(bytes.fromhex(args[0]), args[1]))
    made = asyncio.run(
        _asked(voice_gateway.tts_synthesize(args[0]), args[1] if len(args) > 1 else None)
    )
    return "left" if made is None else made.astype("<f4").tobytes().hex()


def said(error):
    """Every caller takes any failure of the ear or the synthesis the same way."""
    return {"raises": "failed"}
