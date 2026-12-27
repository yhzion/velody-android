"""Waiting in the tests: a fixed time is too short whenever the computer is busy."""
import asyncio


async def settled(seconds):
    """Time enough for what has been set going. On a busy computer its threads and tasks come later, and so does this end.

    Not for hitting a moment while something goes on (half way through her words): that one passes, and a longer wait misses it."""
    for _ in range(10):
        await asyncio.sleep(seconds / 10)
        await asyncio.to_thread(int)
