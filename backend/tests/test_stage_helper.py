"""How the resident helpers take their requests. On 2026-12-24 two songs were asked about in one breath and only one was answered: ffmpeg had
read the other request, and what was already in a buffer nobody looked at."""
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

STAGE = Path(__file__).resolve().parents[1] / "stage"
HELPER = """import json, sys
sys.path.insert(0, sys.argv[1])
import helper
print("ready", flush=True)
for row in helper.requests(float(sys.argv[2])):
    print(json.loads(row)["id"], len(helper.output([sys.argv[3]])), flush=True)
"""


class HelperTest(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.greedy = Path(folder.name) / "greedy"  # as ffmpeg does, it reads what is on its stdin
        self.greedy.write_text("#!/bin/sh\ncat\n")
        self.greedy.chmod(0o755)

    def helper(self, idle: float = 5.0) -> subprocess.Popen:
        p = subprocess.Popen([sys.executable, "-c", HELPER, str(STAGE), str(idle), str(self.greedy)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.addCleanup(p.stdout.close)
        self.addCleanup(p.wait)
        self.addCleanup(p.kill)
        self.addCleanup(p.stdin.close)
        end = threading.Timer(20, p.kill)  # an answer that never comes is a test that fails, not one that waits for ever
        end.start()
        self.addCleanup(end.cancel)
        self.assertEqual(p.stdout.readline(), "ready\n")
        return p

    def test_every_request_is_answered_however_they_come(self) -> None:
        for long in (10, 30_000):  # all in one buffer; more than one of them holds
            with self.subTest(long):
                p, began = self.helper(), time.monotonic()
                rows = "".join(json.dumps({"id": n, "words": "가" * long}) + "\n" for n in range(4))
                os.write(p.stdin.fileno(), rows[:len(rows) // 3].encode())
                time.sleep(0.1)
                p.stdin.write(rows[len(rows) // 3:])
                p.stdin.flush()
                self.assertEqual([p.stdout.readline() for _ in range(4)], [f"{n} 0\n" for n in range(4)])
                self.assertLess(time.monotonic() - began, 4, "none of them waited for the end")

    def test_it_leaves_when_nobody_asks_any_more(self) -> None:
        self.assertEqual(self.helper(0.2).wait(5), 0)
        p = self.helper(30)
        p.stdin.close()
        self.assertEqual(p.wait(5), 0)


if __name__ == "__main__":
    unittest.main()
