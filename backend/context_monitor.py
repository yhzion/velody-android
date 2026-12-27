"""Server-side Rex context monitor.

Continuously captures active Rex terminal blocks, stores the raw captures in
SQLite, and periodically compacts them into per-block context documents with
the "quick" role model. The documents are the long-lived memory the voice manager can cite
even when nobody asked a question at the moment the work happened.
"""

from __future__ import annotations

import logging
import re
import sqlite3
import threading
import time
from contextlib import contextmanager
from pathlib import Path
from typing import Callable, Iterator

log = logging.getLogger("velody.rex")

ACTIVE_STATES = ("working", "waiting_user", "waiting_external", "blocked", "failed")
CAPTURE_INTERVAL_S = 30.0
COMPACT_INTERVAL_S = 300.0
MAX_BLOCKS_PER_CYCLE = 20
MAX_CAPTURE_CHARS = 12000
MAX_CAPTURES_PER_BLOCK = 200
MAX_CAPTURES_IN_PROMPT = 8


def _clean(text: str) -> str:
    text = re.sub(r"\x1b\[[0-9;?]*[ -/]*[@-~]", "", text or "")
    return text.strip()


def _doc_text(content: str, updated_at: int, session_label: str, title: str) -> str:
    return f"""# {session_label} / {title}

updated: {time.strftime("%Y-%m-%d %H:%M:%S %Z", time.localtime(updated_at))}

{content.strip()}
"""


class ContextMonitor:
    def __init__(
        self,
        snapshot_fn: Callable[[], list[dict]],
        capture_fn: Callable[[str, str, int], str],
        llm_fn: Callable[[list[dict], int, float], dict],
        db_path: Path,
    ) -> None:
        self.snapshot_fn = snapshot_fn
        self.capture_fn = capture_fn
        self.llm_fn = llm_fn
        self.db_path = db_path
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self._last_compact = 0.0
        self._lock = threading.Lock()
        self._cursor: dict[str, int] = {}
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self._init_db()

    def _connect(self) -> sqlite3.Connection:
        conn = sqlite3.connect(self.db_path, timeout=10)
        conn.row_factory = sqlite3.Row
        return conn

    @contextmanager
    def _db(self) -> Iterator[sqlite3.Connection]:
        conn = self._connect()
        try:
            yield conn
            conn.commit()
        except Exception:
            conn.rollback()
            raise
        finally:
            conn.close()

    def _init_db(self) -> None:
        with self._db() as conn:
            conn.executescript(
                """
                CREATE TABLE IF NOT EXISTS captures (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    session_id TEXT NOT NULL,
                    block_id TEXT NOT NULL,
                    session_label TEXT NOT NULL,
                    title TEXT NOT NULL,
                    state TEXT NOT NULL,
                    captured_at INTEGER NOT NULL,
                    text TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS captures_block_time
                    ON captures (session_id, block_id, captured_at DESC);
                CREATE TABLE IF NOT EXISTS docs (
                    session_id TEXT NOT NULL,
                    block_id TEXT NOT NULL,
                    session_label TEXT NOT NULL,
                    title TEXT NOT NULL,
                    updated_at INTEGER NOT NULL,
                    content TEXT NOT NULL,
                    last_capture_id INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (session_id, block_id)
                );
                """
            )

    def start(self) -> None:
        if self._thread and self._thread.is_alive():
            return
        self._stop.clear()
        self._thread = threading.Thread(target=self._run, name="velody-context", daemon=True)
        self._thread.start()

    def stop(self) -> None:
        self._stop.set()
        if self._thread:
            self._thread.join(timeout=5)

    def _run(self) -> None:
        while not self._stop.is_set():
            try:
                self.capture_once()
                if time.time() - self._last_compact >= COMPACT_INTERVAL_S:
                    self.compact_once()
                    self._last_compact = time.time()
            except Exception as exc:  # never kill the bridge
                print(f"context monitor error: {exc}", flush=True)
            self._stop.wait(CAPTURE_INTERVAL_S)

    def capture_once(self) -> int:
        snapshot = self.snapshot_fn()
        now = int(time.time())
        count = 0
        with self._lock, self._db() as conn:
            for session in snapshot:
                sid = str(session.get("session_id") or "")
                label = str(session.get("label") or "")
                if not sid:
                    continue
                blocks = list(session.get("blocks") or [])
                start = self._cursor.get(sid, 0) % len(blocks) if blocks else 0
                ordered = blocks[start:] + blocks[:start]
                for offset, block in enumerate(ordered):
                    if count >= MAX_BLOCKS_PER_CYCLE:
                        self._cursor[sid] = (start + offset) % len(blocks) if blocks else 0
                        break
                    bid = str(block.get("block_id") or "")
                    if not bid:
                        continue
                    if block.get("session_file") or block.get("sheet_source") in ("briefing", "session-jsonl"):
                        continue
                    state = str(block.get("state") or "idle")
                    title = str(block.get("flow_title") or block.get("title") or block.get("label") or "")
                    if state not in ACTIVE_STATES and not title:
                        continue
                    try:
                        text = _clean(self.capture_fn(sid, bid, MAX_CAPTURE_CHARS))
                    except Exception as exc:
                        log.info("a pane that cannot be read: %s", type(exc).__name__)
                        continue
                    if not text:
                        continue
                    prev = conn.execute(
                        "SELECT text FROM captures WHERE session_id=? AND block_id=? ORDER BY captured_at DESC, id DESC LIMIT 1",
                        (sid, bid),
                    ).fetchone()
                    if prev and prev["text"] == text:
                        continue
                    conn.execute(
                        "INSERT INTO captures (session_id, block_id, session_label, title, state, captured_at, text)"
                        " VALUES (?, ?, ?, ?, ?, ?, ?)",
                        (sid, bid, label, title, state, now, text),
                    )
                    conn.execute(
                        "DELETE FROM captures WHERE session_id=? AND block_id=? AND id NOT IN"
                        " (SELECT id FROM captures WHERE session_id=? AND block_id=? ORDER BY captured_at DESC, id DESC LIMIT ?)",
                        (sid, bid, sid, bid, MAX_CAPTURES_PER_BLOCK),
                    )
                    count += 1
            conn.commit()
        return count

    def compact_once(self) -> int:
        now = int(time.time())
        docs = 0
        with self._db() as conn:
            rows = conn.execute(
                "SELECT c.session_id, c.block_id, c.session_label, c.title,"
                " MAX(c.id) AS last_capture_id, d.last_capture_id AS doc_capture_id"
                " FROM captures c LEFT JOIN docs d"
                " ON d.session_id = c.session_id AND d.block_id = c.block_id"
                " GROUP BY c.session_id, c.block_id"
                " HAVING d.last_capture_id IS NULL OR MAX(c.id) > d.last_capture_id"
            ).fetchall()
        for row in rows:
            doc = self._build_doc(row)
            if not doc:
                continue
            with self._db() as conn:
                conn.execute(
                    "INSERT INTO docs (session_id, block_id, session_label, title, updated_at, content, last_capture_id)"
                    " VALUES (?, ?, ?, ?, ?, ?, ?)"
                    " ON CONFLICT(session_id, block_id) DO UPDATE SET"
                    " session_label=excluded.session_label, title=excluded.title,"
                    " updated_at=excluded.updated_at, content=excluded.content,"
                    " last_capture_id=excluded.last_capture_id",
                    (row["session_id"], row["block_id"], row["session_label"], row["title"], now, doc, row["last_capture_id"]),
                )
            docs += 1
        return docs

    def _build_doc(self, row: sqlite3.Row) -> str:
        with self._db() as conn:
            captures = conn.execute(
                "SELECT captured_at, state, text FROM captures WHERE session_id=? AND block_id=?"
                " ORDER BY captured_at DESC, id DESC LIMIT ?",
                (row["session_id"], row["block_id"], MAX_CAPTURES_IN_PROMPT),
            ).fetchall()
            old = conn.execute(
                "SELECT content FROM docs WHERE session_id=? AND block_id=?",
                (row["session_id"], row["block_id"]),
            ).fetchone()
        if not captures:
            return ""
        chunks = []
        for cap in reversed(captures):
            chunks.append(f"## {time.strftime('%H:%M:%S', time.localtime(cap['captured_at']))} ({cap['state']})\n{cap['text'][-3000:]}")
        prompt = (
            "다음은 Rex 탭의 최근 터미널 캡처다. 이전 컨텍스트 문서와 최신 캡처를 합쳐"
            " 컨텍스트 문서를 갱신하라. 사용자 결정, 진행 중인 작업, 다음 행동, 에러,"
            " 변경된 파일, 확인이 필요한 질문을 빠뜨리지 마라. 한국어 600자 이내."
            " 추측하지 말고 캡처에 없는 내용은 쓰지 마라.\n\n"
        )
        if old:
            prompt += f"[이전 문서]\n{old['content'][:1500]}\n\n"
        prompt += "[최신 캡처]\n" + "\n\n".join(chunks)
        try:
            out = self.llm_fn(
                [
                    {"role": "system", "content": "너는 Rex 세션의 컨텍스트 관리자다. 사실만 간결하게 정리한다."},
                    {"role": "user", "content": prompt},
                ],
                800,
                60.0,
            )
        except Exception as exc:
            print(f"context compact failed: {exc}", flush=True)
            return ""
        content = ""
        try:
            content = str(out["choices"][0]["message"]["content"] or "").strip()
        except (KeyError, IndexError, TypeError):
            content = str(out.get("content") or out.get("text") or "").strip()
        if not content:
            return ""
        return _doc_text(content, int(time.time()), row["session_label"], row["title"])

    def status(self) -> dict:
        with self._db() as conn:
            docs = conn.execute(
                "SELECT session_id, block_id, session_label, title, updated_at, LENGTH(content) AS chars"
                " FROM docs ORDER BY updated_at DESC"
            ).fetchall()
            captures = conn.execute("SELECT COUNT(*) AS n FROM captures").fetchone()["n"]
        return {
            "ok": True,
            "captures": captures,
            "docs": [dict(r) for r in docs],
            "capture_interval_s": CAPTURE_INTERVAL_S,
            "compact_interval_s": COMPACT_INTERVAL_S,
        }

    def doc(self, session_id: str, block_id: str) -> dict:
        with self._db() as conn:
            row = conn.execute(
                "SELECT * FROM docs WHERE session_id=? AND block_id=?",
                (session_id, block_id),
            ).fetchone()
        return {"ok": bool(row), "doc": dict(row) if row else None}

    def brief_lines(self, limit: int = 12) -> list[str]:
        with self._db() as conn:
            rows = conn.execute(
                "SELECT session_label, title, updated_at, content FROM docs ORDER BY updated_at DESC LIMIT ?",
                (limit,),
            ).fetchall()
        lines = []
        for row in rows:
            first = next(
                (
                    ln.strip()
                    for ln in row["content"].splitlines()
                    if ln.strip() and not ln.startswith("#") and not ln.startswith("updated:")
                ),
                "",
            )
            lines.append(f"- [{row['session_label']} / {row['title']}] {first[:240]}")
        return lines
