"""The Raon switch of the mind's quick answers, against a stand-in server that speaks its stream."""

import asyncio
import json
import sys
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import answer  # noqa: E402


class Mind:
    """``roles`` of the mind: says one thing and remembers that it was asked."""

    def __init__(self):
        self.asked = []

    def stream_role(self, role, messages, max_tokens, thinks=False, served=None):
        self.asked.append(thinks)
        yield "마음"


def delta(text: str) -> bytes:
    return f"data: {json.dumps({'choices': [{'delta': {'content': text}}]})}\n\n".encode()


class RaonSwitchTest(unittest.TestCase):
    def serve(self, status: int, *lines: bytes) -> list:
        calls = []

        class Stand(BaseHTTPRequestHandler):
            def do_POST(self):
                calls.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
                self.send_response(status)
                self.end_headers()
                self.wfile.write(b"".join(lines))

            def log_message(self, *a):
                pass

        server = ThreadingHTTPServer(("127.0.0.1", 0), Stand)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        patch = mock.patch.object(answer, "RAON_URL", f"http://127.0.0.1:{server.server_port}/v1/chat/completions")
        patch.start()
        self.addCleanup(patch.stop)
        return calls

    def run_written(self, mind: Mind, thinks: bool = False) -> tuple[list, list]:
        pieces, writers = [], []

        async def main():
            async for piece in answer.written(mind, [{"role": "user", "content": "안녕"}], thinks=thinks,
                                              served=lambda model, thought: writers.append((model, thought))):
                pieces.append(piece)

        asyncio.run(main())
        return pieces, writers

    def test_quick_answer_is_raons_and_counts_as_unthought(self):
        self.serve(200, delta("라"), delta("온"), b"data: [DONE]\n\n")
        mind = Mind()
        self.assertEqual(self.run_written(mind), (["라", "온"], [("raon", False)]))
        self.assertEqual(mind.asked, [])

    def test_what_needs_thought_never_goes_to_raon(self):
        calls = self.serve(200, delta("라온"), b"data: [DONE]\n\n")
        self.assertEqual(self.run_written(Mind(), thinks=True)[0], ["마음"])
        self.assertEqual(calls, [])

    def test_mind_answers_when_raon_refuses(self):
        self.serve(500)
        with self.assertLogs("velody.answer", "WARNING"):
            self.assertEqual(self.run_written(Mind())[0], ["마음"])

    def test_half_an_answer_is_not_finished_by_the_mind(self):
        self.serve(200, delta("라"), b"data: {broken\n\n")
        mind = Mind()
        with self.assertRaises(ValueError):
            self.run_written(mind)
        self.assertEqual(mind.asked, [])


if __name__ == "__main__":
    unittest.main()
