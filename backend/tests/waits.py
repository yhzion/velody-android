"""Waiting in the tests: a fixed time is too short whenever the computer is busy."""
import asyncio


async def settled(seconds):
    """Time enough for what has been set going. On a busy computer its threads and tasks come later, and so does this end."""
    for _ in range(10):
        await asyncio.sleep(seconds / 10)
        await asyncio.to_thread(int)
