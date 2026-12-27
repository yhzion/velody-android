"""Continuous server-side context documents for every Rex tab.

Rex tabs running an OMP agent are followed through their session JSONL (read
incrementally by byte offset) and rex-flow-pane summary snapshots, which already
provide a compact title/goal/status/doing/next summary without an LLM call.
Shell tabs are delegated to ContextMonitor (terminal capture + LLM compaction).
Everything is stored in one SQLite database on the workstation.
"""

from __future__ import annotations

import hashlib
import json
import logging
import os
import re
import shutil
import sqlite3
import subprocess
import threading
import time
from contextlib import contextmanager
from datetime import datetime
from pathlib import Path
from typing import Any, Callable, Iterator

from context_monitor import COMPACT_INTERVAL_S, ContextMonitor

log = logging.getLogger("velody.rex")

MAX_TIMELINE_EVENTS = 2000
MAX_DOC_CHARS = 3000
REX_TIMEOUT_S = 12.0
MAX_DOC_TIMELINE_ROWS = 500
KIND_LABELS = {"user": "사용자", "assistant": "응답", "tool": "도구", "error": "오류", "flow": "요약"}

# API keys, Slack/GitHub/AWS tokens and plaintext password assignments are never stored.
SECRET_RE = re.compile(
    r"(?i:(?<![A-Za-z0-9])sk-[A-Za-z0-9_-]{2,}|ghp_[A-Za-z0-9]{2,}"
    r"|(?<![A-Za-z0-9])xox[a-z0-9_-]{1,}|password\s*=)"
    r"|(?<![A-Za-z0-9])AKIA[0-9A-Z]{2,}"
)

_STOP_WORDS = {
    "현재", "지금", "세션", "세션의", "탭", "탭의", "블록", "블록의", "최신", "내용", "상황",
    "알려줘", "알려", "보여줘", "보여", "무슨", "어떻게", "어디까지", "진행", "하고", "있어",
    "있니", "뭐야", "뭐지", "그거", "그", "관련", "대한", "뭐가", "있지", "알고싶어", "말해줘",
}


def _one_line(text: Any) -> str:
    return re.sub(r"\s+", " ", str(text or "")).strip()


def _clip(text: Any, limit: int) -> str:
    value = _one_line(text)
    return value if len(value) <= limit else value[:limit]


def _has_secret(text: str) -> bool:
    return bool(SECRET_RE.search(text or ""))


def _safe_text(value: Any, limit: int) -> str:
    text = _clip(value, limit)
    return "" if _has_secret(text) else text


def _drop_secret_lines(text: str) -> str:
    return "\n".join(line for line in (text or "").splitlines() if not _has_secret(line))


def _clean_title(title: str) -> str:
    if not title:
        return ""
    t = re.sub(r"[\u2800-\u28ff\ue000-\uf8ff\u2190-\u21ff\u2500-\u25ff\u2b00-\u2bff\ufe0f]", " ", title)
    t = t.replace("π", " ")
    t = re.sub(r"[^\w가-힣()\[\]/:.,+\-# ]+", " ", t, flags=re.UNICODE)
    t = re.sub(r"\s+", " ", t).strip(" -:|")
    return t[:160]


def _safe_name(value: Any) -> str:
    return re.sub(r"[^A-Za-z0-9._-]", "_", str(value or ""))


def _parse_ts(value: Any) -> int:
    if not value:
        return 0
    if isinstance(value, (int, float)):
        number = int(value)
        return number // 1000 if number > 1_000_000_000_000 else number
    try:
        return int(datetime.fromisoformat(str(value).replace("Z", "+00:00")).timestamp())
    except (ValueError, OverflowError, OSError):  # no time, or one no clock has
        return 0


def _parse_ms_ts(value: Any) -> int:
    if isinstance(value, (int, float)) and value > 0:
        return int(value // 1000) if value > 1_000_000_000_000 else int(value)
    return _parse_ts(value)


def _read_json(path: Path) -> Any:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None


def _message_text(message: dict) -> str:
    content = message.get("content")
    if isinstance(content, str):
        return content.strip()
    if isinstance(content, list):
        parts = [
            block.get("text", "")
            for block in content
            if isinstance(block, dict) and block.get("type") == "text" and isinstance(block.get("text"), str)
        ]
        return "\n".join(parts).strip()
    return ""


def _summarize_tool_call(name: str, args: Any) -> str:
    if isinstance(args, dict):
        for key in ("path", "file_path", "file", "target"):
            value = args.get(key)
            if isinstance(value, str) and value.strip():
                return f"{name}: {value.strip()}"
        command = args.get("command")
        if isinstance(command, str) and command.strip():
            return f"{name}: {command.strip().splitlines()[0]}"
        query = args.get("query")
        if isinstance(query, str) and query.strip():
            return f"{name}: {query.strip()}"
        text = args.get("text")
        if isinstance(text, str) and text.strip():
            return f"{name}: {text.strip()}"
    return name or "도구 실행"


def _ends_with_question(text: str) -> bool:
    tail = (text or "").strip()[-400:]
    return bool(re.search(r"[?？]\s*[\"'”’)\]]*\s*$", tail))


def _default_rex(argv: list[str]) -> str:
    rex_bin = shutil.which("rex") or os.path.expanduser("~/.local/bin/rex")
    env = dict(os.environ)
    env["NO_COLOR"] = "1"
    try:
        proc = subprocess.run(
            [rex_bin, *argv], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=REX_TIMEOUT_S, env=env
        )
    except FileNotFoundError as exc:
        raise RuntimeError(f"rex CLI not found: {rex_bin}") from exc
    except subprocess.TimeoutExpired as exc:
        raise RuntimeError(f"rex {' '.join(argv[:3])} timed out after {REX_TIMEOUT_S:.0f}s") from exc
    if proc.returncode != 0:
        detail = (proc.stderr or proc.stdout or "").strip()
        raise RuntimeError(detail[:800] or f"rex exited {proc.returncode}")
    return proc.stdout


def _default_llm(messages: list[dict], max_tokens: int, timeout: float) -> dict:
    import roles

    return {"content": roles.call_role("quick", messages, max_tokens=max_tokens).text}


def _query_tokens(text: str) -> list[str]:
    tokens: list[str] = []
    for token in re.findall(r"[A-Za-z0-9가-힣_]+", (text or "").lower()):
        if len(token) >= 2 and token not in _STOP_WORDS and token not in tokens:
            tokens.append(token)
    return tokens


def _doc_body_first_line(content: str) -> str:
    for line in (content or "").splitlines():
        stripped = line.strip()
        if stripped and not stripped.startswith("#") and not stripped.startswith("updated:"):
            return _clip(stripped, 240)
    return ""


def _combine_state(flow_status: str, sheet_state: str, program_state: str) -> str:
    if flow_status in ("waiting_user", "waiting_external"):
        return flow_status
    if flow_status == "working" and program_state in ("done", "ended"):
        return "done"
    if flow_status in ("working", "blocked", "done"):
        return flow_status
    if sheet_state in ("waiting_user", "waiting_external", "blocked", "failed"):
        return sheet_state
    if program_state in ("working", "blocked", "failed"):
        return program_state
    if sheet_state == "working":
        return "working"
    if program_state in ("done", "ended") or sheet_state in ("done", "ended"):
        return "done"
    return program_state or sheet_state or "idle"


class RexObserver:
    def __init__(
        self,
        db_path: Path | str | None = None,
        llm: Callable[[list[dict], int, float], dict] | None = None,
        rex: Callable[[list[str]], str] | None = None,
        flow_dir: Path | str | None = None,
        briefing_dir: Path | str | None = None,
        runtime_dir: Path | str | None = None,
    ) -> None:
        home = Path.home()
        self.db_path = Path(db_path) if db_path is not None else home / ".local/share/velody/context/context.db"
        self.flow_dir = Path(flow_dir) if flow_dir is not None else home / ".local/state/flow-pane"
        self.briefing_dir = Path(briefing_dir) if briefing_dir is not None else home / ".local/state/velody/briefings"
        self.runtime_dir = (
            Path(runtime_dir)
            if runtime_dir is not None
            else Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp")) / "flow-pane"
        )
        self.rex = rex or _default_rex
        self._llm_fn = llm or _default_llm
        self._lock = threading.RLock()
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self._live_snapshot: list[dict] | None = None
        self._last_compact = 0.0

        self.db_path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        if self.db_path.parent not in {Path("/"), Path("/tmp"), Path("/var/tmp"), home}:
            os.chmod(self.db_path.parent, 0o700)
        self.monitor = ContextMonitor(
            snapshot_fn=self._snapshot_for_monitor,
            capture_fn=self._capture_shell,
            llm_fn=self._llm_fn,
            db_path=self.db_path,
        )
        self._init_db()
        try:
            os.chmod(self.db_path, 0o600)
        except OSError:
            pass

    # ------------------------------------------------------------------
    # storage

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
                CREATE TABLE IF NOT EXISTS rex_tabs (
                    tab_id TEXT PRIMARY KEY,
                    session_id TEXT NOT NULL DEFAULT '',
                    session_label TEXT NOT NULL DEFAULT '',
                    block_id TEXT NOT NULL DEFAULT '',
                    block_label TEXT NOT NULL DEFAULT '',
                    title TEXT NOT NULL DEFAULT '',
                    kind TEXT NOT NULL DEFAULT '',
                    session_file TEXT NOT NULL DEFAULT '',
                    status TEXT NOT NULL DEFAULT 'idle',
                    goal TEXT NOT NULL DEFAULT '',
                    doing TEXT NOT NULL DEFAULT '',
                    next_step TEXT NOT NULL DEFAULT '',
                    waiting_question TEXT NOT NULL DEFAULT '',
                    open_json TEXT NOT NULL DEFAULT '[]',
                    updated_at INTEGER NOT NULL DEFAULT 0,
                    flow_hash TEXT NOT NULL DEFAULT ''
                );
                CREATE TABLE IF NOT EXISTS rex_timeline (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    tab_id TEXT NOT NULL,
                    ts INTEGER NOT NULL,
                    kind TEXT NOT NULL,
                    text TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS rex_timeline_tab
                    ON rex_timeline (tab_id, id);
                CREATE TABLE IF NOT EXISTS rex_file_offsets (
                    path TEXT PRIMARY KEY,
                    offset INTEGER NOT NULL DEFAULT 0,
                    inode INTEGER NOT NULL DEFAULT 0,
                    updated_at INTEGER NOT NULL DEFAULT 0
                );
                """
            )

    def _trim_timeline(self, conn: sqlite3.Connection, tab_id: str) -> None:
        conn.execute(
            "DELETE FROM rex_timeline WHERE tab_id=? AND id NOT IN"
            " (SELECT id FROM rex_timeline WHERE tab_id=? ORDER BY id DESC LIMIT ?)",
            (tab_id, tab_id, MAX_TIMELINE_EVENTS),
        )

    # ------------------------------------------------------------------
    # live Rex discovery

    def _rex_json(self, argv: list[str]) -> Any:
        out = self.rex(argv)
        if isinstance(out, (dict, list)):
            return out
        text = str(out or "").strip()
        if not text:
            return None
        try:
            return json.loads(text)
        except json.JSONDecodeError:
            return None

    def _read_briefing(self, block_id: str, pid: int | None) -> dict | None:
        if block_id:
            sheet = _read_json(self.briefing_dir / f"block-{_safe_name(block_id)}.json")
            if isinstance(sheet, dict):
                return sheet
        if pid:
            sheet = _read_json(self.briefing_dir / f"pid-{_safe_name(pid)}.json")
            if isinstance(sheet, dict):
                return sheet
        return None

    def _block_info(self, session_id: str, session_label: str, block_id: str, block_label: str) -> dict:
        title = ""
        state = "idle"
        state_ts = 0
        owner_pid: int | None = None
        try:
            out = self._rex_json(["block", "call", "-s", session_id, "-b", block_id, "title", "{}"])
            if isinstance(out, dict):
                title = _clean_title(str(out.get("title") or ""))
                owner = out.get("owner")
                if isinstance(owner, dict) and owner.get("pid"):
                    try:
                        owner_pid = int(owner.get("pid"))
                    except (TypeError, ValueError):
                        owner_pid = None
        except Exception as exc:
            log.info("a pane without its title: %s", type(exc).__name__)
        try:
            out = self._rex_json(["block", "call", "-s", session_id, "-b", block_id, "program_status", "{}"])
            if isinstance(out, dict):
                records = out.get("records") if isinstance(out.get("records"), list) else []
                if records:
                    record = records[-1] if isinstance(records[-1], dict) else {}
                    state = str(record.get("state") or "idle")
                    state_ts = _parse_ts(record.get("updated_at"))
                    owner = record.get("owner")
                    if isinstance(owner, dict) and owner.get("pid"):
                        try:
                            owner_pid = int(owner.get("pid"))
                        except (TypeError, ValueError):
                            pass
        except Exception as exc:
            log.info("a pane without its state: %s", type(exc).__name__)

        flow_state = None
        if owner_pid:
            data = _read_json(self.runtime_dir / f"state-{owner_pid}.json")
            if isinstance(data, dict):
                anchor = str(data.get("anchor") or "")
                if not anchor or anchor == block_id:
                    flow_state = data
        sheet = self._read_briefing(block_id, owner_pid)
        session_file = ""
        if isinstance(flow_state, dict):
            session_file = str(flow_state.get("sessionFile") or "")
        if not session_file and isinstance(sheet, dict):
            session_file = str(sheet.get("sessionFile") or "")
        is_omp = bool((isinstance(flow_state, dict) and flow_state.get("sessionFile")) or sheet)
        kind = "omp" if is_omp else "shell"
        if kind == "omp":
            sheet_source = "briefing" if sheet else "session-jsonl"
        else:
            sheet_source = ""
        return {
            "tab_id": block_id,
            "session_id": session_id,
            "session_label": session_label,
            "block_id": block_id,
            "block_label": block_label,
            "title": title,
            "state": state,
            "state_ts": state_ts,
            "owner_pid": owner_pid,
            "flow_state": flow_state,
            "sheet": sheet,
            "session_file": session_file,
            "kind": kind,
            "sheet_source": sheet_source,
        }

    def _collect_live(self) -> dict:
        data = self._rex_json(["ls", "--json"])
        sessions = data.get("sessions") if isinstance(data, dict) else None
        # "open" is every block Rex lists, blank ones too, and None when Rex did not say; "unread" is the sessions it did not say it for.
        live: dict = {"sessions": [], "snapshot": [], "open": set() if isinstance(sessions, list) else None, "unread": set()}
        for session in sessions or []:
            if not isinstance(session, dict):
                continue
            sid = str(session.get("session_id") or "")
            label = str(session.get("label") or "")
            if not sid:
                continue
            try:
                block_data = self._rex_json(["block", "ls", "-s", sid, "--json"])
            except Exception as exc:
                log.info("a tab without its panes: %s", type(exc).__name__)
                block_data = None
            blocks = block_data.get("blocks") if isinstance(block_data, dict) else None
            if not isinstance(blocks, list):
                live["unread"].add(sid)
            session_blocks: list[dict] = []
            snapshot_blocks: list[dict] = []
            for block in blocks or []:
                if not isinstance(block, dict):
                    continue
                bid = str(block.get("block_id") or "")
                if not bid:
                    continue
                live["open"].add(bid)
                block_label = str(block.get("label") or "")
                info = self._block_info(sid, label, bid, block_label)
                if (
                    not info["title"]
                    and info["state"] == "idle"
                    and not info["session_file"]
                    and not info["sheet"]
                ):
                    continue
                session_blocks.append(info)
                snapshot_blocks.append(
                    {
                        "block_id": bid,
                        "label": block_label or "tab",
                        "state": info["state"],
                        "title": info["title"] or block_label,
                        "flow_title": "",
                        "session_file": info["session_file"] if info["kind"] == "omp" else "",
                        "sheet_source": info["sheet_source"],
                    }
                )
            live["sessions"].append({"session_id": sid, "label": label, "blocks": session_blocks})
            live["snapshot"].append({"session_id": sid, "label": label, "blocks": snapshot_blocks})
        return live

    def _snapshot_for_monitor(self) -> list[dict]:
        if self._live_snapshot is not None:
            return self._live_snapshot
        return self._collect_live()["snapshot"]

    def _capture_shell(self, session_id: str, block_id: str, max_chars: int) -> str:
        out = self.rex(["capture", "-s", session_id, "-b", block_id, "--trim"])
        text = out if isinstance(out, str) else json.dumps(out, ensure_ascii=False)
        text = re.sub(r"\x1b\[[0-9;?]*[ -/]*[@-~]", "", text or "")
        text = _drop_secret_lines(text)
        return text[-max_chars:]

    # ------------------------------------------------------------------
    # OMP session JSONL and flow summary

    def _events_from_row(self, row: dict, default_ts: int) -> list[tuple[int, str, str]]:
        events: list[tuple[int, str, str]] = []
        rtype = row.get("type")
        ts = _parse_ts(row.get("timestamp")) or default_ts
        if rtype == "message":
            message = row.get("message") if isinstance(row.get("message"), dict) else {}
            role = message.get("role")
            if role == "user":
                text = _one_line(_message_text(message))[:300]
                if text:
                    events.append((ts, "user", text))
            elif role == "assistant":
                text = _one_line(_message_text(message))[:500]
                if text:
                    events.append((ts, "assistant", text))
            elif role == "toolResult" and message.get("isError"):
                tool = _one_line(message.get("toolName"))
                body = _one_line(_message_text(message))[:300]
                text = f"{tool}: {body}" if tool and body else (body or tool)
                if text:
                    events.append((ts, "error", text[:400]))
        elif rtype == "custom" and row.get("customType") == "tool_execution_start":
            data = row.get("data") if isinstance(row.get("data"), dict) else {}
            name = _one_line(data.get("toolName"))
            intent = _one_line(data.get("intent"))
            detail = intent or _summarize_tool_call(name, data.get("args"))
            text = f"{name}: {detail}" if name and detail else (name or detail)
            if text:
                events.append((ts, "tool", text[:300]))
        return [(ts, kind, text) for ts, kind, text in events if not _has_secret(text)]

    def _ingest_session_file(self, tab_id: str, session_file: str, now: int) -> tuple[int, int]:
        if not session_file:
            return 0, 0
        path = Path(session_file)
        try:
            st = path.stat()
        except OSError:
            return 0, 0
        if not path.is_file():
            return 0, 0
        path_key = str(path)
        with self._db() as conn:
            saved = conn.execute(
                "SELECT offset, inode FROM rex_file_offsets WHERE path=?", (path_key,)
            ).fetchone()
            offset = int(saved["offset"]) if saved else 0
            inode = int(saved["inode"]) if saved else 0
            reset = False
            if saved is not None and ((inode and st.st_ino != inode) or st.st_size < offset):
                offset = 0
                reset = True
            rows_to_store: list[tuple[int, str, str]] = []
            new_offset = offset
            try:
                with path.open("rb") as fh:
                    fh.seek(offset)
                    while True:
                        line = fh.readline()
                        if not line:
                            break
                        if not line.endswith(b"\n"):
                            break
                        new_offset += len(line)
                        text = line.decode("utf-8", "replace").strip()
                        if not text:
                            continue
                        try:
                            row = json.loads(text)
                        except json.JSONDecodeError:
                            continue
                        if not isinstance(row, dict):
                            continue
                        rows_to_store.extend(self._events_from_row(row, now))
            except OSError:
                return 0, 0
            if new_offset != offset or reset or saved is None:
                conn.execute(
                    "INSERT INTO rex_file_offsets (path, offset, inode, updated_at) VALUES (?, ?, ?, ?)"
                    " ON CONFLICT(path) DO UPDATE SET offset=excluded.offset, inode=excluded.inode,"
                    " updated_at=excluded.updated_at",
                    (path_key, new_offset, int(st.st_ino), now),
                )
            count = 0
            latest_ts = 0
            for ts, kind, text in rows_to_store:
                if _has_secret(text):
                    continue
                conn.execute(
                    "INSERT INTO rex_timeline (tab_id, ts, kind, text) VALUES (?, ?, ?, ?)",
                    (tab_id, ts, kind, text),
                )
                count += 1
                if ts > latest_ts:
                    latest_ts = ts
            if count:
                self._trim_timeline(conn, tab_id)
            return count, latest_ts

    def _flow_summary_path(self, session_file: str) -> Path:
        name = Path(session_file).name
        if name.endswith(".jsonl"):
            name = name[:-6]
        return self.flow_dir / f"{name}.json"

    def _flow_ts(self, data: dict, path: Path) -> int:
        value = data.get("updatedTs") if isinstance(data, dict) else None
        if isinstance(value, (int, float)) and value > 0:
            return int(value // 1000) if value > 1_000_000_000_000 else int(value)
        try:
            return int(path.stat().st_mtime)
        except OSError:
            return 0

    def _flow_payload(self, summary: dict) -> dict:
        now_obj = summary.get("now") if isinstance(summary.get("now"), dict) else {}
        open_items: list[dict] = []
        for item in summary.get("open") or []:
            if isinstance(item, dict):
                text = _safe_text(item.get("text"), 300)
                kind = _safe_text(item.get("kind"), 40)
            elif isinstance(item, str):
                text = _safe_text(item, 300)
                kind = ""
            else:
                continue
            if text:
                open_items.append({"text": text, "kind": kind})
        return {
            "title": _safe_text(summary.get("title"), 160),
            "goal": _safe_text(summary.get("goal"), 300),
            "status": _safe_text(summary.get("status"), 40),
            "doing": _safe_text(now_obj.get("doing"), 300),
            "next": _safe_text(now_obj.get("next"), 200),
            "open": open_items,
        }

    def _flow_event_text(self, payload: dict) -> str:
        parts: list[str] = []
        if payload["title"]:
            parts.append(payload["title"])
        if payload["status"]:
            parts.append(f"상태: {payload['status']}")
        if payload["goal"]:
            parts.append(f"목표: {payload['goal']}")
        if payload["doing"]:
            parts.append(f"지금: {payload['doing']}")
        if payload["next"]:
            parts.append(f"다음: {payload['next']}")
        open_texts = [item["text"] for item in payload["open"] if item.get("text")]
        if open_texts:
            parts.append("열린 질문: " + "; ".join(open_texts))
        return " | ".join(parts)[:1000]

    def _ingest_flow(self, tab_id: str, session_file: str, now: int) -> tuple[int, dict | None, str, int]:
        if not session_file:
            return 0, None, "", 0
        path = self._flow_summary_path(session_file)
        data = _read_json(path)
        summary = data.get("summary") if isinstance(data, dict) else None
        if not isinstance(summary, dict):
            return 0, None, "", 0
        payload = self._flow_payload(summary)
        digest = hashlib.sha256(
            json.dumps(payload, ensure_ascii=False, sort_keys=True).encode("utf-8")
        ).hexdigest()
        flow_ts = self._flow_ts(data, path)
        added = 0
        with self._db() as conn:
            existing = conn.execute("SELECT flow_hash FROM rex_tabs WHERE tab_id=?", (tab_id,)).fetchone()
            previous = str(existing["flow_hash"]) if existing else ""
            if previous != digest:
                text = self._flow_event_text(payload)
                if text and not _has_secret(text):
                    conn.execute(
                        "INSERT INTO rex_timeline (tab_id, ts, kind, text) VALUES (?, ?, 'flow', ?)",
                        (tab_id, flow_ts or now, text),
                    )
                    self._trim_timeline(conn, tab_id)
                    added = 1
            conn.execute(
                "INSERT INTO rex_tabs (tab_id, flow_hash) VALUES (?, ?)"
                " ON CONFLICT(tab_id) DO UPDATE SET flow_hash=excluded.flow_hash",
                (tab_id, digest),
            )
        return added, payload, digest, flow_ts

    def _observe_omp(self, info: dict) -> tuple[int, int]:
        tab_id = info["tab_id"]
        session_file = info["session_file"]
        sheet = info["sheet"] if isinstance(info["sheet"], dict) else None
        now = int(time.time())
        event_added, latest_event_ts = self._ingest_session_file(tab_id, session_file, now)
        flow_added, flow_meta, flow_hash, flow_ts = self._ingest_flow(tab_id, session_file, now)

        sheet_state = str(sheet.get("state") or "") if sheet else ""
        flow_status = str(flow_meta.get("status") or "") if flow_meta else ""
        status = _combine_state(flow_status, sheet_state, info["state"])

        sheet_activity = _safe_text(sheet.get("lastActivity"), 500) if sheet else ""
        flow_doing = flow_meta["doing"] if flow_meta else ""
        flow_next = flow_meta["next"] if flow_meta else ""

        with self._db() as conn:
            existing = conn.execute("SELECT * FROM rex_tabs WHERE tab_id=?", (tab_id,)).fetchone()
            last_assistant_row = conn.execute(
                "SELECT text FROM rex_timeline WHERE tab_id=? AND kind='assistant' ORDER BY id DESC LIMIT 1",
                (tab_id,),
            ).fetchone()
            last_assistant = str(last_assistant_row["text"]) if last_assistant_row else ""

            if flow_meta and flow_meta["title"]:
                title = flow_meta["title"]
            elif info["title"]:
                title = info["title"]
            elif existing and existing["title"]:
                title = str(existing["title"])
            else:
                title = info["block_label"] or "탭"

            if flow_doing:
                doing = flow_doing
            elif sheet_activity:
                doing = sheet_activity
            elif last_assistant:
                doing = last_assistant[:300]
            elif existing:
                doing = str(existing["doing"] or "")
            else:
                doing = ""

            if flow_meta is not None:
                goal = flow_meta["goal"]
                next_step = flow_next
                open_json = json.dumps(flow_meta["open"], ensure_ascii=False)
                stored_flow_hash = flow_hash
            else:
                goal = str(existing["goal"]) if existing else ""
                next_step = str(existing["next_step"]) if existing else ""
                open_json = str(existing["open_json"]) if existing else "[]"
                stored_flow_hash = str(existing["flow_hash"]) if existing else ""

            waiting = ""
            if flow_meta and flow_status == "waiting_user":
                open_texts = [item["text"] for item in flow_meta["open"] if item.get("text")]
                waiting = open_texts[0] if open_texts else (
                    flow_meta["next"] or flow_meta["doing"] or "사용자 결정을 기다리고 있습니다"
                )
            elif sheet:
                pending = _safe_text(sheet.get("pendingQuestion"), 300)
                if pending:
                    waiting = pending
                elif sheet.get("lastAssistantIsQuestion"):
                    waiting = _safe_text(sheet.get("lastAssistant"), 300)
            if not waiting and status != "working":
                candidate = last_assistant or (_safe_text(sheet.get("lastAssistant"), 500) if sheet else "")
                if candidate and _ends_with_question(candidate):
                    waiting = candidate[:300]

            sheet_ts = _parse_ms_ts(sheet.get("updatedAt")) if sheet else 0
            updated_at = max(
                int(existing["updated_at"]) if existing else 0,
                latest_event_ts,
                flow_ts,
                int(info.get("state_ts") or 0),
                sheet_ts,
            )
            conn.execute(
                "INSERT INTO rex_tabs (tab_id, session_id, session_label, block_id, block_label, title, kind,"
                " session_file, status, goal, doing, next_step, waiting_question, open_json, updated_at, flow_hash)"
                " VALUES (?, ?, ?, ?, ?, ?, 'omp', ?, ?, ?, ?, ?, ?, ?, ?, ?)"
                " ON CONFLICT(tab_id) DO UPDATE SET"
                " session_id=excluded.session_id, session_label=excluded.session_label,"
                " block_id=excluded.block_id, block_label=excluded.block_label, title=excluded.title,"
                " kind=excluded.kind, session_file=excluded.session_file, status=excluded.status,"
                " goal=excluded.goal, doing=excluded.doing, next_step=excluded.next_step,"
                " waiting_question=excluded.waiting_question, open_json=excluded.open_json,"
                " updated_at=excluded.updated_at, flow_hash=excluded.flow_hash",
                (
                    tab_id,
                    info["session_id"],
                    info["session_label"],
                    info["block_id"],
                    info["block_label"],
                    _safe_text(title, 160),
                    session_file,
                    status,
                    goal,
                    _safe_text(doing, 400),
                    next_step,
                    _safe_text(waiting, 400),
                    open_json,
                    updated_at,
                    stored_flow_hash,
                ),
            )
        return event_added + flow_added, flow_added

    # ------------------------------------------------------------------
    # observation loop

    def observe_once(self) -> dict:
        with self._lock:
            live = self._collect_live()
            self._close_gone_tabs(live)
            counts = {"tabs": 0, "events": 0, "flow": 0, "captures": 0, "docs": 0}
            for session in live["sessions"]:
                for info in session["blocks"]:
                    counts["tabs"] += 1
                    if info["kind"] == "omp":
                        events, flow = self._observe_omp(info)
                        counts["events"] += events
                        counts["flow"] += flow
            self._live_snapshot = live["snapshot"]
            try:
                counts["captures"] = self.monitor.capture_once()
                if time.time() - self._last_compact >= COMPACT_INTERVAL_S:
                    counts["docs"] = self.monitor.compact_once()
                    self._last_compact = time.time()
            finally:
                self._live_snapshot = None
            self._refresh_shell_tabs(live)
            return counts

    def _close_gone_tabs(self, live: dict) -> None:
        """A tab that is no longer in Rex asks nothing of the boss. What it did stays in the timeline."""
        if live["open"] is None:
            return
        with self._db() as conn:
            rows = conn.execute("SELECT tab_id, session_id FROM rex_tabs WHERE status != 'closed'").fetchall()
            conn.executemany(
                "UPDATE rex_tabs SET status='closed', waiting_question='', open_json='[]' WHERE tab_id=?",
                [(row["tab_id"],) for row in rows
                 if row["tab_id"] not in live["open"] and row["session_id"] not in live["unread"]],
            )

    def _refresh_shell_tabs(self, live: dict) -> None:
        with self._db() as conn:
            for session in live["sessions"]:
                for info in session["blocks"]:
                    if info["kind"] != "shell":
                        continue
                    sid = info["session_id"]
                    bid = info["block_id"]
                    tab_id = info["tab_id"]
                    doc = conn.execute(
                        "SELECT updated_at, content, title, session_label FROM docs"
                        " WHERE session_id=? AND block_id=?",
                        (sid, bid),
                    ).fetchone()
                    cap = conn.execute(
                        "SELECT captured_at FROM captures WHERE session_id=? AND block_id=?"
                        " ORDER BY captured_at DESC, id DESC LIMIT 1",
                        (sid, bid),
                    ).fetchone()
                    title = info["title"] or info["block_label"] or "탭"
                    label = info["session_label"]
                    doing = ""
                    doc_ts = 0
                    if doc:
                        doc_ts = int(doc["updated_at"] or 0)
                        if doc["title"]:
                            title = str(doc["title"])
                        if doc["session_label"]:
                            label = str(doc["session_label"])
                        doing = _doc_body_first_line(str(doc["content"] or ""))
                    cap_ts = int(cap["captured_at"] or 0) if cap else 0
                    existing = conn.execute(
                        "SELECT updated_at, doing FROM rex_tabs WHERE tab_id=?", (tab_id,)
                    ).fetchone()
                    prev_updated = int(existing["updated_at"] or 0) if existing else 0
                    updated_at = max(doc_ts, cap_ts, prev_updated, int(info.get("state_ts") or 0))
                    if not doing and existing:
                        doing = str(existing["doing"] or "")
                    conn.execute(
                        "INSERT INTO rex_tabs (tab_id, session_id, session_label, block_id, block_label,"
                        " title, kind, session_file, status, doing, updated_at)"
                        " VALUES (?, ?, ?, ?, ?, ?, 'shell', '', ?, ?, ?)"
                        " ON CONFLICT(tab_id) DO UPDATE SET"
                        " session_id=excluded.session_id, session_label=excluded.session_label,"
                        " block_id=excluded.block_id, block_label=excluded.block_label,"
                        " title=excluded.title, kind='shell', status=excluded.status,"
                        " doing=excluded.doing, updated_at=excluded.updated_at",
                        (
                            tab_id,
                            sid,
                            label,
                            bid,
                            info["block_label"],
                            _safe_text(title, 160),
                            info["state"] or "idle",
                            _safe_text(doing, 300),
                            updated_at,
                        ),
                    )

    def run_forever(self, interval: float = 30.0, *, block: bool = False):
        def loop() -> None:
            while not self._stop.is_set():
                try:
                    self.observe_once()
                except Exception as exc:  # keep observing even if one cycle fails
                    print(f"rex observer error: {exc}", flush=True)
                if self._stop.wait(interval):
                    break

        if block:
            self._stop.clear()
            loop()
            return None
        if self._thread and self._thread.is_alive():
            return self._thread
        self._stop.clear()
        self._thread = threading.Thread(target=loop, name="velody-rex-observer", daemon=True)
        self._thread.start()
        return self._thread

    def stop(self) -> None:
        self._stop.set()
        thread = self._thread
        if thread and thread.is_alive() and thread is not threading.current_thread():
            thread.join(timeout=5)

    # ------------------------------------------------------------------
    # retrieval

    def tab_brief(self, limit: int = 12) -> list[str]:
        if limit <= 0:
            return []
        conn = self._connect()
        try:
            rows = conn.execute(
                "SELECT session_label, title, block_label, status, doing, next_step, waiting_question"
                " FROM rex_tabs WHERE status != 'closed'"
                " ORDER BY updated_at DESC, session_label ASC, title ASC LIMIT ?",
                (int(limit),),
            ).fetchall()
        finally:
            conn.close()
        lines: list[str] = []
        for row in rows:
            label = _one_line(row["session_label"]) or "세션"
            title = _one_line(row["title"]) or _one_line(row["block_label"]) or "탭"
            status = _one_line(row["status"]) or "idle"
            line = f"- {_clip(label, 60)} / {_clip(title, 120)} ({status})"
            doing = _one_line(row["doing"])
            if doing:
                line += f" · 지금: {_clip(doing, 160)}"
            next_step = _one_line(row["next_step"])
            if next_step:
                line += f" · 다음: {_clip(next_step, 120)}"
            waiting = _one_line(row["waiting_question"])
            if waiting:
                line += f" · 질문: {_clip(waiting, 160)}"
            lines.append(line)
        return lines

    def waiting_decisions(self) -> list[dict]:
        conn = self._connect()
        try:
            rows = conn.execute(
                "SELECT session_id, session_label, block_id, title, status, waiting_question"
                " FROM rex_tabs WHERE waiting_question != '' OR status = 'waiting_user'"
                " ORDER BY updated_at DESC, tab_id ASC"
            ).fetchall()
        finally:
            conn.close()
        out: list[dict] = []
        for row in rows:
            question = _one_line(row["waiting_question"]) or "사용자 결정을 기다리고 있습니다"
            out.append(
                {
                    "session_id": row["session_id"],
                    "session_label": row["session_label"],
                    "block_id": row["block_id"],
                    "title": row["title"],
                    "state": row["status"],
                    "question": _clip(question, 260),
                }
            )
        return out

    def tab_document(self, query: str) -> str:
        tokens = _query_tokens(query)
        if not tokens:
            return ""
        conn = self._connect()
        try:
            rows = conn.execute(
                "SELECT * FROM rex_tabs ORDER BY updated_at DESC, tab_id ASC"
            ).fetchall()
            best = None
            best_score = 0
            for row in rows:
                tab_id = str(row["tab_id"])
                title_corpus = " ".join(
                    str(row[key] or "")
                    for key in ("session_label", "title", "block_label")
                ).lower()
                try:
                    open_items = json.loads(str(row["open_json"] or "[]"))
                except (TypeError, json.JSONDecodeError):
                    open_items = []
                open_corpus = " ".join(
                    _one_line(item.get("text"))
                    for item in open_items
                    if isinstance(item, dict) and item.get("text")
                ) if isinstance(open_items, list) else ""
                meta_corpus = " ".join(
                    str(row[key] or "")
                    for key in ("goal", "doing", "next_step", "waiting_question")
                ).lower() + " " + open_corpus.lower()
                timeline_rows = conn.execute(
                    "SELECT ts, kind, text FROM rex_timeline WHERE tab_id=?"
                    " ORDER BY id DESC LIMIT ?",
                    (tab_id, MAX_DOC_TIMELINE_ROWS),
                ).fetchall()
                shells: list[sqlite3.Row] = []
                shell_doc = ""
                if row["kind"] == "shell":
                    doc = conn.execute(
                        "SELECT content FROM docs WHERE session_id=? AND block_id=?",
                        (row["session_id"], row["block_id"]),
                    ).fetchone()
                    if doc:
                        shell_doc = str(doc["content"] or "")
                    shells = conn.execute(
                        "SELECT captured_at, state, text FROM captures WHERE session_id=? AND block_id=?"
                        " ORDER BY captured_at DESC, id DESC LIMIT 20",
                        (row["session_id"], row["block_id"]),
                    ).fetchall()
                text_corpus = " ".join(
                    [str(item["text"] or "") for item in timeline_rows]
                    + [shell_doc]
                    + [str(cap["text"] or "") for cap in shells]
                ).lower()
                score = 0
                for token in tokens:
                    if token in title_corpus:
                        score += 3
                    if token in meta_corpus:
                        score += 2
                    if token in text_corpus:
                        score += 1
                if score > best_score:
                    best_score = score
                    best = (row, timeline_rows, shell_doc, shells)
            if best is None:
                return ""
            return self._format_tab_document(*best)
        finally:
            conn.close()

    def _format_tab_document(
        self,
        row: sqlite3.Row,
        timeline_rows: list[sqlite3.Row],
        shell_doc: str,
        shells: list[sqlite3.Row],
    ) -> str:
        label = _one_line(row["session_label"]) or "세션"
        title = _one_line(row["title"]) or _one_line(row["block_label"]) or "탭"
        status = _one_line(row["status"]) or "idle"
        lines = [f"# {_clip(label, 60)} / {_clip(title, 120)}", f"상태: {status}"]
        goal = _one_line(row["goal"])
        if goal:
            lines.append(f"목표: {_clip(goal, 250)}")
        doing = _one_line(row["doing"])
        if doing:
            lines.append(f"지금: {_clip(doing, 250)}")
        next_step = _one_line(row["next_step"])
        if next_step:
            lines.append(f"다음: {_clip(next_step, 200)}")
        waiting = _one_line(row["waiting_question"])
        if waiting:
            lines.append(f"질문: {_clip(waiting, 250)}")
        try:
            open_items = json.loads(str(row["open_json"] or "[]"))
        except (TypeError, json.JSONDecodeError):
            open_items = []
        if isinstance(open_items, list):
            open_texts = [
                _one_line(item.get("text"))
                for item in open_items
                if isinstance(item, dict) and item.get("text")
            ]
            if open_texts:
                lines.append("열린 질문: " + "; ".join(open_texts)[:400])
        if shell_doc:
            summary_lines = [
                line.strip()
                for line in shell_doc.splitlines()
                if line.strip() and not line.startswith("#") and not line.startswith("updated:")
            ]
            if summary_lines:
                lines.append("문서: " + " ".join(summary_lines)[:600])

        event_lines: list[str] = []
        if row["kind"] == "omp":
            for event in reversed(timeline_rows):
                ts = int(event["ts"] or 0)
                stamp = time.strftime("%m-%d %H:%M", time.localtime(ts)) if ts > 0 else "--"
                kind_label = KIND_LABELS.get(str(event["kind"]), str(event["kind"]))
                text = _clip(event["text"], 400)
                event_lines.append(f"- {stamp} [{kind_label}] {text}")
        else:
            for cap in reversed(shells[:5]):
                ts = int(cap["captured_at"] or 0)
                stamp = time.strftime("%m-%d %H:%M", time.localtime(ts)) if ts > 0 else "--"
                text = _clip(cap["text"], 300)
                event_lines.append(f"- {stamp} [{cap['state']}] {text}")

        header = "\n".join(lines)
        if len(header) > 900:
            header = header[:900]
        if not event_lines:
            return header[:MAX_DOC_CHARS]
        prefix = header + "\n\n타임라인:\n"
        budget = MAX_DOC_CHARS - len(prefix)
        kept_reversed: list[str] = []
        used = 0
        if budget > 0:
            for line in reversed(event_lines):
                cost = len(line) + 1
                if used + cost > budget:
                    remaining = budget - used - 1
                    if remaining > 20:
                        kept_reversed.append(line[: remaining - 1] + "…")
                        used += remaining
                    break
                kept_reversed.append(line)
                used += cost
        kept_reversed.reverse()
        doc = prefix + "\n".join(kept_reversed) if kept_reversed else header
        return doc[:MAX_DOC_CHARS]
