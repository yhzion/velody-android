"""Keep full message evidence for the two servers and their private queue."""

import asyncio
import json
import runpy
import tempfile
import unittest
from pathlib import Path

TWIN = runpy.run_path(str(Path(__file__).resolve().parents[2] / "tools/native/twin/compare.py"))
QUEUE = runpy.run_path(str(Path(__file__).resolve().parents[2] / "tools/native/twin/queue_peer.py"))


class RecordingTest(unittest.TestCase):
    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.home = Path(room.name)
        self.name = ".local/share/velody/stage/recordings/lesson.jsonl"
        self.path = self.home / self.name
        self.path.parent.mkdir(parents=True)

    def capture(self, data):
        self.path.write_bytes(data)
        files = TWIN["recorded_files"](self.home, {self.name: data[:4000].decode("utf-8", "replace")})
        return {"files": files, "began": 1_800_000_000, "folders": {}, "outside": {}, "programs": []}

    def test_elapsed_time_does_not_move_the_cut_or_hide_the_tail(self):
        def scene(dt, ending):
            rows = [{"dt": dt, "type": "say", "text": "길" * 1500}, {"dt": dt, "type": "stream", "state": ending}]
            return self.capture(b"".join((json.dumps(row, ensure_ascii=False) + "\n").encode() for row in rows))

        old = scene(0.0, "end")
        self.assertEqual(TWIN["differences"](old, scene(0.123, "end"), ("old", "new")), [])
        changed = TWIN["differences"](old, scene(0.0, "cut"), ("old", "new"))
        self.assertTrue(any(self.name in item for item in changed), changed)

    def test_invalid_or_oversized_messages_fail_instead_of_comparing_prefixes(self):
        for raw in (b'{"dt": 0', b'{}\n{"text":\n', b'"not an event"\n', b'{"text":"\xff"}\n', b" " * TWIN["MAX_RECORDING"] + b"{}\n"):
            with self.assertRaises(ValueError):
                self.capture(raw)


class QueueTest(unittest.IsolatedAsyncioTestCase):
    def setUp(self):
        self.calls = [("GET", "/v1/news?after=3"), ("POST", "/v1/jobs")]

    def request(self, line, call, nonce, body=""):
        return {"verified": True, "connection": line, "method": call[0], "path": call[1], "body": body, "headers": [["x-velody-nonce", nonce]]}

    async def connected(self):
        pair = QUEUE["Concurrent"](self.calls, 0)
        first = asyncio.create_task(pair.arrive(self.request(1, ("GET", "/v1/health"), 1)))
        await asyncio.sleep(0)
        self.assertFalse(first.done(), "one connection must not receive its reply alone")
        await pair.arrive(self.request(2, ("GET", "/v1/health"), 2))
        await first
        return pair

    async def test_only_proven_parallel_requests_have_no_cross_connection_order(self):
        async def sent(reverse, body):
            pair = await self.connected()
            subscribe, submit = self.calls
            one, two = (2, 1) if reverse else (1, 2)
            first = asyncio.create_task(pair.arrive(self.request(two, submit, 3, body)))
            await asyncio.sleep(0)
            self.assertFalse(first.done(), "the stream must open while the job is unanswered")
            await pair.arrive(self.request(one, subscribe, 4))
            await first
            return list(pair.exchanges())

        old = await sent(False, "order")
        self.assertEqual(old, await sent(True, "order"))
        self.assertNotEqual(old, await sent(True, "another order"))
        self.assertEqual([(row["method"], row["path"]) for row in old], [("GET", "/v1/health"), self.calls[0], ("GET", "/v1/health"), self.calls[1]])

    async def test_missing_or_invalid_authenticated_lines_cannot_form_a_pair(self):
        pair = await self.connected()
        first = asyncio.create_task(pair.arrive(self.request(1, self.calls[0], 3)))
        await asyncio.sleep(0)
        try:
            with self.assertRaises(ValueError):
                list(pair.exchanges())
            other = self.request(2, self.calls[1], 4)
            for fault in ({"verified": False}, {"connection": 1}, {"connection": 3}, {"path": "/v1/other"}, {"unexpected": True}, {"method": "GET", "path": self.calls[0][1]}):
                with self.assertRaises(ValueError):
                    await pair.arrive(other | fault)
        finally:
            first.cancel()
            await asyncio.gather(first, return_exceptions=True)
