"""Where he waits for the first word, a model that reasons gets a rival: itself."""
import asyncio
import threading
import time
import unittest
from unittest import mock

from test_stage_sandbox import director  # noqa: F401 - puts the stage on the path

import models


class Who:
    system, limit, rank, queued, spoken_by, hurried = "", 100, 0, 0.0, "", False

    def __init__(self, eager: bool):
        self.model, self.eager, self.stop = "fake/one", eager, threading.Event()

    def prompt(self) -> str:
        return "?"


class EagerTest(unittest.TestCase):
    def listen(self, eager: bool, *waits: float) -> tuple[str, int]:
        """What is heard from a model that reasons so long at each call, and how often it was called."""
        calls = []

        def stream_model(model, system, user, on_text, stop, limit, on_sock, on_taken, hurried):
            n = len(calls)
            calls.append(model)
            on_taken()
            time.sleep(waits[n])
            on_text(f"call {n}")

        async def day() -> str:
            return "".join([t async for t in models.speak(Who(eager)) if t])
        with mock.patch.multiple(models, stream_model=stream_model, line_up=lambda model: [model], EAGER_S=0.05):
            return asyncio.run(day()), len(calls)

    def test_the_first_to_speak_is_heard_alone(self) -> None:
        self.assertEqual(self.listen(True, 0.6, 0.0), ("call 1", 2))
        self.assertEqual(self.listen(True, 0.2, 0.6), ("call 0", 2))

    def test_nobody_is_asked_twice_without_need(self) -> None:
        self.assertEqual(self.listen(True, 0.0), ("call 0", 1))
        self.assertEqual(self.listen(False, 0.3), ("call 0", 1))

    def test_a_model_that_is_done_at_once_is_heard_whole(self) -> None:
        """Its thread has ended before the loop looks at it: the end must not overtake the words."""
        async def done_at_once(work, *args, **more):
            thread = threading.Thread(target=work, args=args, kwargs=more)
            thread.start()
            thread.join()

        with mock.patch.object(models.asyncio, "to_thread", done_at_once):
            self.assertEqual(self.listen(True, 0.0), ("call 0", 1))


if __name__ == "__main__":
    unittest.main()
