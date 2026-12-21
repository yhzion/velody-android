import sqlite3
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from context_monitor import ContextMonitor


def openai_response(text: str) -> dict:
    return {"choices": [{"message": {"content": text}}]}


class ContextMonitorTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.db = Path(self.tmp.name) / "context.db"
        self.snapshot = []
        self.captures: dict[tuple[str, str], str] = {}
        self.llm_calls: list[list[dict]] = []
        self.monitor = ContextMonitor(
            snapshot_fn=lambda: self.snapshot,
            capture_fn=lambda sid, bid, n: self.captures[(sid, bid)],
            llm_fn=self.fake_llm,
            db_path=self.db,
        )

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def fake_llm(self, messages, max_tokens, timeout):
        self.llm_calls.append(messages)
        return openai_response("요약: 작업 진행 중")

    def add_block(self, sid: str, bid: str, state: str = "working", title: str = "tab") -> None:
        self.snapshot = [{
            "session_id": sid,
            "label": "session",
            "blocks": [{"block_id": bid, "state": state, "title": title, "label": "tab"}],
        }]

    def test_capture_stores_new_text_and_skips_duplicate(self) -> None:
        self.add_block("s", "b")
        self.captures[("s", "b")] = "hello"
        self.assertEqual(self.monitor.capture_once(), 1)
        self.assertEqual(self.monitor.capture_once(), 0)
        with sqlite3.connect(self.db) as conn:
            self.assertEqual(conn.execute("SELECT COUNT(*) FROM captures").fetchone()[0], 1)

    def test_capture_skips_omp_panels_with_session_log(self) -> None:
        self.snapshot = [{
            "session_id": "s",
            "label": "session",
            "blocks": [
                {"block_id": "omp", "state": "working", "title": "agent", "session_file": "/x.jsonl"},
                {"block_id": "sheet", "state": "working", "title": "agent", "sheet_source": "briefing"},
                {"block_id": "shell", "state": "working", "title": "shell"},
            ],
        }]
        for bid in ("omp", "sheet", "shell"):
            self.captures[("s", bid)] = f"text-{bid}"
        self.assertEqual(self.monitor.capture_once(), 1)
        with sqlite3.connect(self.db) as conn:
            captured = {row[0] for row in conn.execute("SELECT block_id FROM captures")}
        self.assertEqual(captured, {"shell"})

    def test_capture_retention_limit(self) -> None:
        self.add_block("s", "b")
        from context_monitor import MAX_CAPTURES_PER_BLOCK

        for i in range(MAX_CAPTURES_PER_BLOCK + 3):
            self.captures[("s", "b")] = f"text-{i}"
            self.monitor.capture_once()
        with sqlite3.connect(self.db) as conn:
            self.assertEqual(conn.execute("SELECT COUNT(*) FROM captures").fetchone()[0], MAX_CAPTURES_PER_BLOCK)

    def test_compact_only_sends_changed_blocks(self) -> None:
        self.add_block("s", "b")
        self.captures[("s", "b")] = "one"
        self.monitor.capture_once()
        self.assertEqual(self.monitor.compact_once(), 1)
        self.assertEqual(len(self.llm_calls), 1)
        self.assertEqual(self.monitor.compact_once(), 0)
        self.assertEqual(len(self.llm_calls), 1)
        self.captures[("s", "b")] = "two"
        self.monitor.capture_once()
        self.assertEqual(self.monitor.compact_once(), 1)
        self.assertEqual(len(self.llm_calls), 2)

    def test_compact_reads_openai_content(self) -> None:
        self.add_block("s", "b")
        self.captures[("s", "b")] = "hello"
        self.monitor.capture_once()
        self.monitor.compact_once()
        doc = self.monitor.doc("s", "b")
        self.assertTrue(doc["ok"])
        self.assertIn("요약: 작업 진행 중", doc["doc"]["content"])

    def test_brief_lines_returns_body_not_updated_line(self) -> None:
        self.add_block("s", "b")
        self.captures[("s", "b")] = "hello"
        self.monitor.capture_once()
        self.monitor.compact_once()
        line = self.monitor.brief_lines()[0]
        self.assertIn("요약: 작업 진행 중", line)
        self.assertNotIn("updated:", line)

    def test_capture_round_robins_blocks(self) -> None:
        from context_monitor import MAX_BLOCKS_PER_CYCLE

        total = MAX_BLOCKS_PER_CYCLE + 5
        self.snapshot = [{
            "session_id": "s",
            "label": "session",
            "blocks": [
                {"block_id": f"b{i}", "state": "working", "title": f"t{i}", "label": "tab"}
                for i in range(total)
            ],
        }]
        cycle = 0
        for cycle in range(3):
            for i in range(total):
                self.captures[("s", f"b{i}")] = f"text-{cycle}-{i}"
            self.monitor.capture_once()
        with sqlite3.connect(self.db) as conn:
            captured = {row[0] for row in conn.execute("SELECT block_id FROM captures")}
        self.assertEqual(len(captured), total)


if __name__ == "__main__":
    unittest.main()
