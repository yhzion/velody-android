"""Tests that take real time, run side by side in one event loop.

A test that sends sound at the pace it is spoken waits nearly all the time. The first test of the run that is asked for its
result starts every ``SideBySide`` test that was chosen, each with its own setting and its own clock; every test then reports
what became of it under its own name. Nothing may be shared: a test changes only what belongs to itself (its ``deps``, its
session), never a module or a class. What all of them need changed is in ``for_all``.

On a machine so busy that the event loop itself stands still, sound is not sent at the pace it is spoken, and such a test says
nothing. One that broke while that was measured is run again by itself. One that broke without it has failed.
"""

import asyncio
import contextlib
import sys
import time
import unittest
from concurrent.futures import ThreadPoolExecutor

AT_ONCE = 10  # more need so much of a core that a busy machine makes them late
APART_S = 0.011  # so that they do not all send at the same moment
LIMIT_S = 60.0  # one that hangs does not hold up the others
STALL_S = 0.06  # half a frame of sound: later than this, what the detector hears is not what was said
AGAIN = 3


class SideBySide(unittest.TestCase):
    chosen: list["SideBySide"] = []  # every test the loader has made, until it has run

    def __init__(self, name="runTest"):
        super().__init__(name)
        self.broken: list[BaseException] = []
        self.took = None
        self.stalled = 0.0  # the longest the event loop stood still meanwhile
        SideBySide.chosen.append(self)

    @classmethod
    def for_all(cls):
        """What is changed as long as they run."""
        return contextlib.nullcontext()

    async def asyncSetUp(self):
        pass

    async def asyncTearDown(self):
        pass

    @contextlib.contextmanager
    def subTest(self, msg=None, **params):
        try:
            yield
        except Exception as exc:
            exc.add_note(f"scenario: {' '.join([str(msg or ''), *(f'{name}={value!r}' for name, value in params.items())]).strip()}")
            self.broken.append(exc)

    async def _watches(self) -> None:
        while True:
            due = time.monotonic() + 0.01
            await asyncio.sleep(0.01)
            self.stalled = max(self.stalled, time.monotonic() - due)

    async def _runs(self) -> None:
        start = time.monotonic()
        self.broken, self.stalled = [], 0.0
        watching = asyncio.create_task(self._watches())
        try:
            async with asyncio.timeout(LIMIT_S):
                await self.asyncSetUp()
                try:
                    await getattr(self, self._testMethodName)()
                finally:
                    await self.asyncTearDown()
        except (Exception, asyncio.CancelledError) as exc:
            self.broken.append(exc)
        if not self.doCleanups():
            self.broken.append(RuntimeError("a cleanup failed"))
        watching.cancel()
        self.took = time.monotonic() - start

    @staticmethod
    async def _all(tests: list["SideBySide"]) -> None:
        asyncio.get_running_loop().set_default_executor(ThreadPoolExecutor(4 * AT_ONCE))  # played models block a thread each
        room = asyncio.Semaphore(AT_ONCE)

        async def one(n: int, test: "SideBySide") -> None:
            async with room:
                await asyncio.sleep(n % AT_ONCE * APART_S)
                await test._runs()

        await asyncio.gather(*(one(n, test) for n, test in enumerate(tests)))
        for test in tests:
            for _ in range(AGAIN):
                if test.broken and test.stalled > STALL_S:
                    print(f"{test._testMethodName}: the machine stood still for {test.stalled:.2f} s, once more", file=sys.stderr)
                    await test._runs()

    def run(self, result=None):
        result = result if result is not None else self.defaultTestResult()
        result.startTest(self)
        if self.took is None:
            alike = [test for test in SideBySide.chosen if test.for_all.__func__ is self.for_all.__func__]
            SideBySide.chosen[:] = [test for test in SideBySide.chosen if test not in alike]
            with self.for_all():
                asyncio.run(self._all(alike))
        for exc in self.broken:
            tell = result.addFailure if isinstance(exc, self.failureException) else result.addError
            tell(self, (type(exc), exc, exc.__traceback__))
        if not self.broken:
            result.addSuccess(self)
        result.addDuration(self, self.took)
        result.stopTest(self)
        return result
