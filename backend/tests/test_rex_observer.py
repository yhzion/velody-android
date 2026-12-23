import json
import os
import sqlite3
import stat
import sys
import tempfile
import threading
import time
import unittest
from contextlib import closing
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from rex_observer import RexObserver


def iso_to_ms(value: str) -> int:
    return int(datetime.fromisoformat(value.replace("Z", "+00:00")).timestamp() * 1000)


def user_row(text: str, ts: str = "2026-12-22T01:00:00.000Z") -> dict:
    return {"type": "message", "timestamp": ts, "message": {"role": "user", "content": [{"type": "text", "text": text}]}}


def assistant_row(text: str, ts: str = "2026-12-22T01:00:01.000Z") -> dict:
    return {"type": "message", "timestamp": ts, "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}}


def tool_row(name: str, intent: str, ts: str = "2026-12-22T01:00:02.000Z") -> dict:
    return {
        "type": "custom",
        "customType": "tool_execution_start",
        "timestamp": ts,
        "data": {"toolName": name, "intent": intent, "args": {}},
    }


def tool_result_row(text: str, *, is_error: bool = False, tool_name: str = "bash", ts: str = "2026-12-22T01:00:03.000Z") -> dict:
    return {
        "type": "message",
        "timestamp": ts,
        "message": {
            "role": "toolResult",
            "toolName": tool_name,
            "isError": is_error,
            "content": [{"type": "text", "text": text}],
        },
    }


def write_jsonl(path: Path, rows: list[dict], mode: str = "w") -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open(mode, encoding="utf-8") as fh:
        for row in rows:
            fh.write(json.dumps(row, ensure_ascii=False) + "\n")


def write_json(path: Path, data: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")


class FakeRex:
    """Minimal stand-in for the rex CLI used by RexObserver."""

    def __init__(self) -> None:
        self.sessions: list[dict] = []
        self.calls: list[list[str]] = []

    def add_session(self, session_id: str, label: str) -> dict:
        for session in self.sessions:
            if session["session_id"] == session_id:
                return session
        session = {"session_id": session_id, "label": label, "blocks": []}
        self.sessions.append(session)
        return session

    def add_block(
        self,
        session_id: str,
        block_id: str,
        *,
        label: str = "shell",
        title: str = "",
        state: str = "idle",
        owner_pid: int | None = None,
        app: str = "",
        capture: str = "",
    ) -> None:
        session = self.add_session(session_id, session_id)
        session["blocks"].append(
            {
                "block_id": block_id,
                "label": label,
                "title": title,
                "state": state,
                "owner_pid": owner_pid,
                "app": app,
                "capture": capture,
            }
        )

    def _block(self, sid: str, bid: str) -> dict:
        for session in self.sessions:
            if session["session_id"] != sid:
                continue
            for block in session["blocks"]:
                if block["block_id"] == bid:
                    return block
        raise RuntimeError(f"unknown block {sid} {bid}")

    def __call__(self, argv: list[str]) -> str:
        self.calls.append(list(argv))
        args = [str(a) for a in argv]
        if args == ["ls", "--json"]:
            return json.dumps(
                {"sessions": [{"session_id": s["session_id"], "label": s["label"]} for s in self.sessions]}
            )
        if args[:2] == ["block", "ls"]:
            sid = args[args.index("-s") + 1]
            session = next(s for s in self.sessions if s["session_id"] == sid)
            return json.dumps(
                {
                    "blocks": [
                        {"block_id": b["block_id"], "label": b["label"], "window_id": "window:1"}
                        for b in session["blocks"]
                    ]
                }
            )
        if args[:2] == ["block", "call"]:
            sid = args[args.index("-s") + 1]
            bid = args[args.index("-b") + 1]
            method = args[6]
            block = self._block(sid, bid)
            if method == "title":
                out: dict = {"title": block["title"]}
                if block["owner_pid"]:
                    out["owner"] = {"pid": block["owner_pid"], "name": block["app"] or "zsh"}
                return json.dumps(out)
            if method == "program_status":
                records = []
                if block["owner_pid"]:
                    records.append(
                        {
                            "state": block["state"],
                            "app": block["app"],
                            "owner": {"pid": block["owner_pid"], "name": block["app"] or "zsh"},
                        }
                    )
                return json.dumps({"records": records})
        if args and args[0] == "capture":
            sid = args[args.index("-s") + 1]
            bid = args[args.index("-b") + 1]
            return self._block(sid, bid)["capture"]
        raise AssertionError(f"unexpected rex argv: {args}")


class RexObserverTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.db = self.root / "context" / "context.db"
        self.flow_dir = self.root / "flow"
        self.briefing_dir = self.root / "briefings"
        self.runtime_dir = self.root / "runtime"
        self.sessions_dir = self.root / "sessions"
        for directory in (self.flow_dir, self.briefing_dir, self.runtime_dir, self.sessions_dir):
            directory.mkdir(parents=True, exist_ok=True)
        self.rex = FakeRex()
        self.llm_calls: list[list[dict]] = []
        self.observer = RexObserver(
            db_path=self.db,
            llm=self.fake_llm,
            rex=self.rex,
            flow_dir=self.flow_dir,
            briefing_dir=self.briefing_dir,
            runtime_dir=self.runtime_dir,
        )

    def tearDown(self) -> None:
        self.observer.stop()
        self.tmp.cleanup()

    def fake_llm(self, messages, max_tokens, timeout):
        self.llm_calls.append(messages)
        return {"choices": [{"message": {"content": "요약: shell 작업 진행 중"}}]}

    def add_omp_tab(
        self,
        *,
        session_id: str = "session:s1",
        label: str = "세션",
        block_id: str = "block:omp1",
        title: str = "작업 탭",
        pid: int = 1000,
        session_file: Path | None = None,
        state: str = "working",
    ) -> Path:
        self.rex.add_session(session_id, label)
        self.rex.add_block(session_id, block_id, label="shell", title=title, state=state, owner_pid=pid, app="omp")
        if session_file is None:
            session_file = self.sessions_dir / f"{block_id.replace(':', '_')}.jsonl"
            session_file.parent.mkdir(parents=True, exist_ok=True)
            session_file.touch()
        write_json(
            self.runtime_dir / f"state-{pid}.json",
            {"anchor": block_id, "ownerPid": pid, "agent": "omp", "sessionFile": str(session_file)},
        )
        return session_file

    def timeline(self, tab_id: str | None = None) -> list[tuple[str, str]]:
        with closing(sqlite3.connect(self.db)) as conn:
            if tab_id:
                rows = conn.execute(
                    "SELECT kind, text FROM rex_timeline WHERE tab_id=? ORDER BY id ASC", (tab_id,)
                ).fetchall()
            else:
                rows = conn.execute("SELECT kind, text FROM rex_timeline ORDER BY id ASC").fetchall()
        return [(row[0], row[1]) for row in rows]

    def flow_path(self, session_file: Path) -> Path:
        name = session_file.name[:-6] if session_file.name.endswith(".jsonl") else session_file.name
        return self.flow_dir / f"{name}.json"

    def test_incremental_offset_reading_append_and_rotation(self) -> None:
        session_file = self.sessions_dir / "omp-incremental.jsonl"
        write_jsonl(session_file, [user_row("첫 요청"), assistant_row("첫 응답")])
        self.add_omp_tab(session_file=session_file)

        first = self.observer.observe_once()
        self.assertEqual(first["events"], 2)
        self.assertEqual(self.timeline("block:omp1"), [("user", "첫 요청"), ("assistant", "첫 응답")])

        write_jsonl(session_file, [assistant_row("둘째 응답", "2026-12-22T01:01:00.000Z"), tool_row("bash", "Run tests", "2026-12-22T01:01:01.000Z")], mode="a")
        second = self.observer.observe_once()
        self.assertEqual(second["events"], 2)
        self.assertEqual(
            self.timeline("block:omp1"),
            [("user", "첫 요청"), ("assistant", "첫 응답"), ("assistant", "둘째 응답"), ("tool", "bash: Run tests")],
        )

        rotated = self.sessions_dir / "omp-incremental.tmp"
        write_jsonl(rotated, [user_row("재시작 요청", "2026-12-22T01:02:00.000Z")])
        os.replace(rotated, session_file)
        third = self.observer.observe_once()
        self.assertEqual(third["events"], 1)
        self.assertEqual(self.timeline("block:omp1")[-1], ("user", "재시작 요청"))

        session_file.write_text("", encoding="utf-8")
        fourth = self.observer.observe_once()
        self.assertEqual(fourth["events"], 0)
        write_jsonl(session_file, [user_row("잘린 뒤 요청", "2026-12-22T01:03:00.000Z")])
        fifth = self.observer.observe_once()
        self.assertEqual(fifth["events"], 1)
        self.assertEqual(self.timeline("block:omp1")[-1], ("user", "잘린 뒤 요청"))

    def test_partial_trailing_line_is_not_lost(self) -> None:
        session_file = self.sessions_dir / "omp-partial.jsonl"
        session_file.parent.mkdir(parents=True, exist_ok=True)
        session_file.write_text("", encoding="utf-8")
        self.add_omp_tab(session_file=session_file)
        row = json.dumps(user_row("부분 줄 요청"), ensure_ascii=False)
        session_file.write_text(row[:15], encoding="utf-8")
        self.assertEqual(self.observer.observe_once()["events"], 0)
        with session_file.open("a", encoding="utf-8") as fh:
            fh.write(row[15:] + "\n")
        self.assertEqual(self.observer.observe_once()["events"], 1)
        self.assertEqual(self.timeline("block:omp1"), [("user", "부분 줄 요청")])

    def test_omp_event_shapes_and_truncation(self) -> None:
        session_file = self.sessions_dir / "omp-shapes.jsonl"
        assistant_tool_only = {
            "type": "message",
            "timestamp": "2026-12-22T01:00:04.000Z",
            "message": {"role": "assistant", "content": [{"type": "toolCall", "name": "read", "arguments": {}}]},
        }
        write_jsonl(
            session_file,
            [
                user_row("u" * 400),
                assistant_row("a" * 700),
                tool_row("read", "Read the brief"),
                tool_result_row("ok output", is_error=False),
                tool_result_row("command failed", is_error=True, tool_name="bash"),
                assistant_tool_only,
            ],
        )
        self.add_omp_tab(session_file=session_file)
        counts = self.observer.observe_once()
        self.assertEqual(counts["events"], 4)
        events = self.timeline("block:omp1")
        self.assertEqual([kind for kind, _ in events], ["user", "assistant", "tool", "error"])
        self.assertEqual(len(events[0][1]), 300)
        self.assertEqual(len(events[1][1]), 500)
        self.assertEqual(events[2][1], "read: Read the brief")
        self.assertIn("command failed", events[3][1])

    def test_flow_summary_snapshot_only_when_changed(self) -> None:
        session_file = self.add_omp_tab()
        summary_path = self.flow_path(session_file)
        base = {
            "version": 1,
            "updatedTs": iso_to_ms("2026-12-22T01:10:00.000Z"),
            "summary": {
                "title": "M3 정식 릴리즈",
                "goal": "릴리스를 발행한다",
                "status": "working",
                "now": {"doing": "테스트 실행 중", "next": "릴리스 발행"},
                "open": [{"text": "M4 명세 확인", "kind": "parked"}],
            },
        }
        write_json(summary_path, base)
        first = self.observer.observe_once()
        self.assertEqual(first["flow"], 1)
        flow_events = [text for kind, text in self.timeline("block:omp1") if kind == "flow"]
        self.assertEqual(len(flow_events), 1)
        self.assertIn("M3 정식 릴리즈", flow_events[0])
        self.assertIn("테스트 실행 중", flow_events[0])
        self.assertIn("릴리스 발행", flow_events[0])
        self.assertIn("M4 명세 확인", flow_events[0])

        second = self.observer.observe_once()
        self.assertEqual(second["flow"], 0)
        self.assertEqual(second["events"], 0)
        self.assertEqual(len([kind for kind, _ in self.timeline("block:omp1") if kind == "flow"]), 1)

        base["summary"]["now"]["doing"] = "릴리스 발행 완료"
        base["summary"]["status"] = "waiting_user"
        base["updatedTs"] = iso_to_ms("2026-12-22T01:20:00.000Z")
        write_json(summary_path, base)
        third = self.observer.observe_once()
        self.assertEqual(third["flow"], 1)
        flow_events = [text for kind, text in self.timeline("block:omp1") if kind == "flow"]
        self.assertEqual(len(flow_events), 2)
        self.assertIn("릴리스 발행 완료", flow_events[-1])
        line = self.observer.tab_brief()[0]
        self.assertIn("M3 정식 릴리즈", line)
        self.assertIn("waiting_user", line)
        self.assertIn("릴리스 발행 완료", line)
        self.assertIn("M4 명세 확인", line)

    def test_secret_like_lines_are_never_stored(self) -> None:
        session_file = self.sessions_dir / "omp-secrets.jsonl"
        write_jsonl(
            session_file,
            [
                user_row("API 키 sk-abc1234567890 여기"),
                assistant_row("토큰 ghp_abc1234567890 노출"),
                tool_row("bash", "password=hunter2 로그인"),
                tool_result_row("xoxb-12345-67890 실패", is_error=True),
                tool_result_row("AKIAABCDEFGHIJKLMNOP 실패", is_error=True),
                user_row("정상 프롬프트"),
                assistant_row("정상 응답"),
                tool_result_row("Traceback: normal failure", is_error=True, tool_name="bash"),
            ],
        )
        self.add_omp_tab(session_file=session_file)
        flow = {
            "updatedTs": iso_to_ms("2026-12-22T01:05:00.000Z"),
            "summary": {
                "title": "AKIAABCDEFGHIJKLMNOP 제목",
                "goal": "안전한 목표",
                "status": "working",
                "now": {"doing": "sk-hidden1234567890 작업", "next": "다음 단계"},
                "open": [{"text": "ghp_hidden1234567890 질문", "kind": "risk"}, {"text": "공개 질문", "kind": "risk"}],
            },
        }
        write_json(self.flow_path(session_file), flow)
        self.observer.observe_once()
        texts = [text for _, text in self.timeline("block:omp1")]
        joined = "\n".join(texts)
        for needle in ("sk-abc1234567890", "ghp_abc1234567890", "password=hunter2", "xoxb-12345-67890", "AKIAABCDEFGHIJKLMNOP", "sk-hidden1234567890", "ghp_hidden1234567890"):
            self.assertNotIn(needle, joined)
        self.assertIn("정상 프롬프트", texts)
        self.assertIn("정상 응답", texts)
        self.assertTrue(any("normal failure" in text for text in texts))
        self.assertTrue(any("공개 질문" in text for kind, text in self.timeline("block:omp1") if kind == "flow"))
        with closing(sqlite3.connect(self.db)) as conn:
            tab = conn.execute("SELECT title, doing, waiting_question, open_json FROM rex_tabs WHERE tab_id='block:omp1'").fetchone()
        self.assertIsNotNone(tab)
        self.assertNotIn("AKIA", tab[0])
        self.assertNotIn("sk-", tab[1])
        self.assertEqual(tab[2], "")
        self.assertNotIn("ghp_", tab[3])

    def test_timeline_retention_cap_keeps_newest_2000(self) -> None:
        session_file = self.sessions_dir / "omp-many.jsonl"
        rows = [user_row(f"event-{i}", "2026-12-22T01:00:00.000Z") for i in range(2005)]
        write_jsonl(session_file, rows)
        self.add_omp_tab(session_file=session_file)
        counts = self.observer.observe_once()
        self.assertEqual(counts["events"], 2005)
        with closing(sqlite3.connect(self.db)) as conn:
            count = conn.execute("SELECT COUNT(*) FROM rex_timeline WHERE tab_id='block:omp1'").fetchone()[0]
            oldest = conn.execute(
                "SELECT text FROM rex_timeline WHERE tab_id='block:omp1' ORDER BY id ASC LIMIT 1"
            ).fetchone()[0]
            newest = conn.execute(
                "SELECT text FROM rex_timeline WHERE tab_id='block:omp1' ORDER BY id DESC LIMIT 1"
            ).fetchone()[0]
        self.assertEqual(count, 2000)
        self.assertEqual(oldest, "event-5")
        self.assertEqual(newest, "event-2004")

        write_jsonl(session_file, [user_row(f"event-{i}", "2026-12-22T01:00:00.000Z") for i in range(2005, 2008)], mode="a")
        self.observer.observe_once()
        with closing(sqlite3.connect(self.db)) as conn:
            count = conn.execute("SELECT COUNT(*) FROM rex_timeline WHERE tab_id='block:omp1'").fetchone()[0]
            oldest = conn.execute(
                "SELECT text FROM rex_timeline WHERE tab_id='block:omp1' ORDER BY id ASC LIMIT 1"
            ).fetchone()[0]
            newest = conn.execute(
                "SELECT text FROM rex_timeline WHERE tab_id='block:omp1' ORDER BY id DESC LIMIT 1"
            ).fetchone()[0]
        self.assertEqual(count, 2000)
        self.assertEqual(oldest, "event-8")
        self.assertEqual(newest, "event-2007")

    def test_tab_brief_newest_activity_first_and_limit(self) -> None:
        file_a = self.sessions_dir / "omp-a.jsonl"
        write_jsonl(file_a, [user_row("A 작업", "2026-12-22T01:00:00.000Z")])
        self.add_omp_tab(session_id="session:sa", label="velo", block_id="block:a", title="탭 A", pid=101, session_file=file_a)
        file_b = self.sessions_dir / "omp-b.jsonl"
        write_jsonl(file_b, [user_row("B 작업", "2026-12-22T02:00:00.000Z")])
        self.add_omp_tab(session_id="session:sb", label="velody", block_id="block:b", title="탭 B", pid=102, session_file=file_b)
        self.rex.add_block("session:sb", "block:flow", label="Flow", title="", state="idle")
        write_json(
            self.runtime_dir / "state-102.json",
            {
                "anchor": "block:b",
                "ownerPid": 102,
                "agent": "omp",
                "sessionFile": str(file_b),
            },
        )
        write_json(
            self.flow_path(file_b),
            {
                "updatedTs": iso_to_ms("2026-12-22T02:30:00.000Z"),
                "summary": {
                    "title": "탭 B 흐름",
                    "goal": "목표 B",
                    "status": "waiting_user",
                    "now": {"doing": "결정을 기다리는 중", "next": "결정 후 배포"},
                    "open": [{"text": "배포할까요?", "kind": "parked"}],
                },
            },
        )
        self.observer.observe_once()
        lines = self.observer.tab_brief()
        self.assertEqual(len(lines), 2)
        self.assertIn("velody", lines[0])
        self.assertIn("탭 B 흐름", lines[0])
        self.assertIn("waiting_user", lines[0])
        self.assertIn("결정을 기다리는 중", lines[0])
        self.assertIn("결정 후 배포", lines[0])
        self.assertIn("배포할까요?", lines[0])
        self.assertNotIn("\n", lines[0])
        self.assertIn("velo", lines[1])
        self.assertIn("탭 A", lines[1])
        limited = self.observer.tab_brief(limit=1)
        self.assertEqual(len(limited), 1)
        self.assertIn("탭 B", limited[0])

    def test_tab_document_matching_and_length_cap(self) -> None:
        file_a = self.sessions_dir / "omp-doc-a.jsonl"
        write_jsonl(file_a, [user_row("gradle test failed on terminal", "2026-12-22T01:00:00.000Z")])
        self.add_omp_tab(session_id="session:sa", label="velo", block_id="block:a", title="build pipeline", pid=111, session_file=file_a)
        file_b = self.sessions_dir / "omp-doc-b.jsonl"
        write_jsonl(file_b, [assistant_row("changelog published for v1", "2026-12-22T02:00:00.000Z")])
        self.add_omp_tab(session_id="session:sb", label="velody", block_id="block:b", title="release checklist", pid=112, session_file=file_b)
        self.observer.observe_once()

        doc = self.observer.tab_document("gradle")
        self.assertIn("velo", doc)
        self.assertIn("build pipeline", doc)
        self.assertIn("gradle test failed on terminal", doc)
        self.assertNotIn("release checklist", doc)
        self.assertLessEqual(len(doc), 3000)

        doc = self.observer.tab_document("release checklist")
        self.assertIn("velody", doc)
        self.assertIn("release checklist", doc)
        self.assertIn("changelog published for v1", doc)
        self.assertNotIn("build pipeline", doc)

        self.assertEqual(self.observer.tab_document("zzzz-no-match"), "")

        rows = [assistant_row(f"longtoken-{i} " + ("x" * 400), f"2026-12-22T03:{i // 60:02d}:{i % 60:02d}.000Z") for i in range(40)]
        write_jsonl(file_b, rows, mode="a")
        self.observer.observe_once()
        doc = self.observer.tab_document("longtoken")
        self.assertLessEqual(len(doc), 3000)
        self.assertIn("longtoken-39", doc)

    def test_waiting_decisions_from_flow_and_briefing(self) -> None:
        file_a = self.sessions_dir / "omp-wait-a.jsonl"
        write_jsonl(file_a, [user_row("작업 A", "2026-12-22T01:00:00.000Z")])
        self.add_omp_tab(session_id="session:sa", label="velo", block_id="block:a", title="탭 A", pid=121, session_file=file_a)
        write_json(
            self.flow_path(file_a),
            {
                "updatedTs": iso_to_ms("2026-12-22T01:30:00.000Z"),
                "summary": {
                    "title": "탭 A 흐름",
                    "goal": "목표 A",
                    "status": "waiting_user",
                    "now": {"doing": "대기 중", "next": "결정 후 진행"},
                    "open": [{"text": "M4 명세가 필요합니다", "kind": "parked"}],
                },
            },
        )
        write_jsonl(self.sessions_dir / "omp-wait-b.jsonl", [assistant_row("배포해도 될까요?", "2026-12-22T02:00:00.000Z")])
        self.add_omp_tab(session_id="session:sb", label="velody", block_id="block:b", title="탭 B", pid=122, state="working")
        briefing = {
            "v": 1,
            "rexBlock": "block:b",
            "state": "waiting_user",
            "pendingQuestion": "배포할까요?",
            "lastAssistant": "배포해도 될까요?",
            "lastAssistantIsQuestion": True,
            "lastActivity": "배포 확인 대기",
            "updatedAt": iso_to_ms("2026-12-22T02:10:00.000Z"),
            "sessionFile": None,
        }
        write_json(self.briefing_dir / "block-block_b.json", briefing)
        self.observer.observe_once()
        decisions = self.observer.waiting_decisions()
        self.assertEqual(len(decisions), 2)
        by_block = {d["block_id"]: d for d in decisions}
        self.assertIn("block:a", by_block)
        self.assertIn("block:b", by_block)
        self.assertEqual(by_block["block:a"]["state"], "waiting_user")
        self.assertIn("M4 명세가 필요합니다", by_block["block:a"]["question"])
        self.assertEqual(by_block["block:a"]["session_label"], "velo")
        self.assertEqual(by_block["block:a"]["title"], "탭 A 흐름")
        self.assertEqual(by_block["block:b"]["state"], "waiting_user")
        self.assertIn("배포할까요?", by_block["block:b"]["question"])
        self.assertEqual(decisions[0]["block_id"], "block:b")

    def test_a_closed_tab_no_longer_waits_for_the_boss(self) -> None:
        for name, pid in (("a", 131), ("b", 132)):
            session_file = self.add_omp_tab(session_id=f"session:{name}", label=name, block_id=f"block:{name}", pid=pid)
            write_jsonl(session_file, [user_row(f"request_{name}")])
            write_json(self.flow_path(session_file), {
                "updatedTs": iso_to_ms("2026-12-22T01:30:00.000Z"),
                "summary": {"title": f"탭 {name}", "status": "waiting_user", "open": [{"text": f"{name} 배포할까요?", "kind": "ask"}]},
            })

        def waiting() -> set[str]:
            self.observer.observe_once()
            return {d["block_id"] for d in self.observer.waiting_decisions()}

        self.assertEqual(waiting(), {"block:a", "block:b"})
        sessions, answer = self.rex.sessions, self.observer.rex

        # Rex says nothing, or not about one session: nothing is known to be closed.
        self.observer.rex = lambda argv: ""
        self.assertEqual(waiting(), {"block:a", "block:b"})

        def one_session_fails(argv: list[str]) -> str:
            if argv[:2] == ["block", "ls"] and "session:a" in argv:
                raise RuntimeError("timed out")
            return answer(argv)

        self.observer.rex = one_session_fails
        self.assertEqual(waiting(), {"block:a", "block:b"})
        self.observer.rex = answer

        self.rex.sessions = sessions[1:]  # the whole session is closed
        self.assertEqual(waiting(), {"block:b"})
        self.assertEqual(len(self.observer.tab_brief()), 1)
        history = self.observer.tab_document("request_a")
        self.assertIn("상태: closed", history)
        self.assertNotIn("\n질문:", history)

        self.rex.sessions = sessions  # and opened again
        self.assertEqual(waiting(), {"block:a", "block:b"})

        sessions[0]["blocks"].clear()  # its tab is closed, the session stays
        self.assertEqual(waiting(), {"block:b"})

        self.rex.sessions = []
        self.assertEqual(waiting(), set())

    def test_a_blank_pane_is_still_open(self) -> None:
        self.rex.add_block("session:s1", "block:shell1", title="shell tab", capture="hello")
        self.observer.observe_once()
        self.rex.sessions[0]["blocks"][0]["title"] = ""
        self.observer.observe_once()
        self.assertEqual(len(self.observer.tab_brief()), 1)

    def test_shell_panels_delegate_to_context_monitor_and_permissions(self) -> None:
        self.rex.add_block(
            "session:s1",
            "block:shell1",
            label="shell",
            title="shell tab",
            state="working",
            owner_pid=None,
            capture="hello shell\npassword=topsecret\nls output",
        )
        self.rex.add_session("session:s1", "상시")
        counts = self.observer.observe_once()
        self.assertEqual(counts["tabs"], 1)
        self.assertEqual(counts["captures"], 1)
        self.assertEqual(counts["docs"], 1)
        self.assertEqual(len(self.llm_calls), 1)
        doc = self.observer.monitor.doc("session:s1", "block:shell1")
        self.assertTrue(doc["ok"])
        self.assertIn("요약: shell 작업 진행 중", doc["doc"]["content"])
        with closing(sqlite3.connect(self.db)) as conn:
            stored = conn.execute("SELECT text FROM captures WHERE block_id='block:shell1'").fetchone()
            kind = conn.execute("SELECT kind FROM rex_tabs WHERE tab_id='block:shell1'").fetchone()[0]
        self.assertEqual(stored[0], "hello shell\nls output")
        self.assertNotIn("password=", stored[0])
        self.assertEqual(kind, "shell")
        lines = self.observer.tab_brief()
        self.assertEqual(len(lines), 1)
        self.assertIn("shell tab", lines[0])
        self.assertIn("요약: shell 작업 진행 중", lines[0])
        doc_text = self.observer.tab_document("ls output")
        self.assertIn("shell tab", doc_text)
        self.assertLessEqual(len(doc_text), 3000)

        again = self.observer.observe_once()
        self.assertEqual(again["captures"], 0)
        self.assertEqual(again["docs"], 0)
        self.assertEqual(len(self.llm_calls), 1)

        self.assertEqual(stat.S_IMODE(self.db.parent.stat().st_mode), 0o700)
        self.assertEqual(stat.S_IMODE(self.db.stat().st_mode), 0o600)

    def test_run_forever_observes_in_background_thread(self) -> None:
        session_file = self.sessions_dir / "omp-thread.jsonl"
        write_jsonl(session_file, [user_row("스레드 요청")])
        self.add_omp_tab(session_file=session_file)
        thread = self.observer.run_forever(interval=0.05)
        self.assertIsInstance(thread, threading.Thread)
        self.assertTrue(thread.is_alive())
        deadline = time.time() + 3.0
        while time.time() < deadline and not self.timeline("block:omp1"):
            time.sleep(0.02)
        self.observer.stop()
        self.assertFalse(thread.is_alive())
        self.assertEqual(self.timeline("block:omp1")[0], ("user", "스레드 요청"))


if __name__ == "__main__":
    unittest.main()
