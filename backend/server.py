#!/usr/bin/env python3
"""velody bridge server.

Small HTTP bridge on 0.0.0.0:8120 beside the Rex server. The full-duplex
conversation runs in voice_gateway.py on :8121; this bridge serves:

- reads per-tab OMP briefing sheets (~/.local/state/velody/briefings) and
  flow-pane summaries for the compact session snapshot
- GET /health   dependency health (rex, llm, tts, haru, voice, gateway)
- GET /sessions compact Rex session snapshot for the phone
- GET /media/<id> cached music tracks (range-enabled)
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request
from datetime import datetime
from concurrent.futures import ThreadPoolExecutor, as_completed
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import media_route

REX = shutil.which("rex") or "/home/feel_so_good/.local/bin/rex"
LLM_HEALTH = os.environ.get("VELODY_LLM_HEALTH", "http://127.0.0.1:10100/healthz")
LLM_MODEL = os.environ.get("VELODY_LLM_MODEL", "anthropic/claude-opus-5-6")
VOICE_HEALTH_URL = os.environ.get("VELODY_VOICE_HEALTH", "http://127.0.0.1:8130/health")
TTS_BASE = os.environ.get("VELODY_TTS_URL", "http://127.0.0.1:18765").rstrip("/")
HARU_HEALTH = os.environ.get("VELODY_HARU_HEALTH", "http://127.0.0.1:8110/health")
GATEWAY_HEALTH = os.environ.get("VELODY_GATEWAY_HEALTH", "http://127.0.0.1:8121/health")
BRIEFING_DIR = Path.home() / ".local/state/velody/briefings"
FLOW_PANE_DIR = Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp")) / "flow-pane"
FLOW_SUMMARY_DIR = Path.home() / ".local/state/flow-pane"
DEFAULT_HOST = os.environ.get("VELODY_HOST", "0.0.0.0")
DEFAULT_PORT = int(os.environ.get("VELODY_PORT", "8120"))


class RexError(RuntimeError):
    pass


# ---------------------------------------------------------------------------
# small helpers


def safe_name(value) -> str:
    return re.sub(r"[^A-Za-z0-9._-]", "_", str(value or ""))


def read_json_file(path: Path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except Exception:
        return None


def run_rex(args: list[str], timeout: float = 20.0):
    env = dict(os.environ)
    env["NO_COLOR"] = "1"
    try:
        p = subprocess.run([REX, *args], capture_output=True, text=True, timeout=timeout, env=env)
    except subprocess.TimeoutExpired as e:
        raise RexError(f"rex {' '.join(args[:3])} timed out after {timeout:.0f}s") from e
    if p.returncode != 0:
        msg = (p.stderr or p.stdout or "").strip()
        raise RexError(msg[:800] or f"rex exited {p.returncode}")
    out = p.stdout.strip()
    if not out:
        return None
    try:
        return json.loads(out)
    except json.JSONDecodeError:
        return out


def clean_title(title: str) -> str:
    if not title:
        return ""
    t = re.sub(r"[\u2800-\u28ff\ue000-\uf8ff\u2190-\u21ff\u2500-\u25ff\u2b00-\u2bff\ufe0f]", " ", title)
    t = t.replace("π", " ")
    t = re.sub(r"[^\w가-힣()\[\]/:.,+\-# ]+", " ", t, flags=re.UNICODE)
    t = re.sub(r"\s+", " ", t).strip(" -:|")
    return t[:160]


def http_ok(url: str, timeout: float = 2.0) -> bool:
    try:
        with urllib.request.urlopen(url, timeout=timeout) as r:
            return 200 <= r.status < 300
    except Exception:
        return False


def voice_ok() -> bool:
    try:
        with urllib.request.urlopen(VOICE_HEALTH_URL, timeout=2.0) as r:
            data = json.loads(r.read().decode("utf-8"))
        return bool(data.get("ok"))
    except Exception:
        return False


# ---------------------------------------------------------------------------
# briefing sheets + OMP session fallback


def read_briefing_sheet(block_id: str | None, pid=None):
    if block_id:
        s = read_json_file(BRIEFING_DIR / f"block-{safe_name(block_id)}.json")
        if isinstance(s, dict):
            return s
    if pid:
        s = read_json_file(BRIEFING_DIR / f"pid-{safe_name(pid)}.json")
        if isinstance(s, dict):
            return s
    return None


def message_text(message) -> str:
    if not isinstance(message, dict):
        return ""
    content = message.get("content")
    if isinstance(content, str):
        return content.strip()
    if isinstance(content, list):
        parts = [
            b.get("text", "")
            for b in content
            if isinstance(b, dict) and b.get("type") == "text" and isinstance(b.get("text"), str)
        ]
        return "\n".join(parts).strip()
    return ""


def parse_iso_ts(value: str) -> float:
    try:
        return datetime.fromisoformat(str(value).replace("Z", "+00:00")).timestamp()
    except Exception:
        return 0.0


def summarize_tool_call(name: str, args) -> str:
    if isinstance(args, dict):
        for key in ("path", "file_path", "file", "target"):
            v = args.get(key)
            if isinstance(v, str) and v.strip():
                return f"{name}: {v.strip()}"
        cmd = args.get("command")
        if isinstance(cmd, str) and cmd.strip():
            return f"{name}: {cmd.strip().splitlines()[0]}"
        query = args.get("query")
        if isinstance(query, str) and query.strip():
            return f"{name}: {query.strip()}"
        text = args.get("text")
        if isinstance(text, str) and text.strip():
            return f"{name}: {text.strip()}"
    return name or "도구 실행"


def parse_omp_session_details(session_file: str | None) -> dict:
    out = {
        "recent": [],
        "last_user": "",
        "last_assistant": "",
        "last_assistant_is_question": False,
        "tool": None,
        "tool_intent": "",
        "last_activity": "",
    }
    if not session_file:
        return out
    p = Path(session_file)
    if not p.exists():
        return out
    try:
        size = p.stat().st_size

        def scan(read_len: int):
            read_len = min(size, read_len)
            with p.open("rb") as f:
                f.seek(size - read_len)
                data = f.read(read_len)
            lines = data.decode("utf-8", "replace").splitlines()
            if read_len < size and lines:
                lines = lines[1:]
            recent = []
            last_user = ""
            last_assistant = ""
            last_tool = None
            last_intent = ""
            last_activity = ""
            last_tool_at = ""
            last_assistant_at = ""
            for line in lines:
                if not line.strip():
                    continue
                try:
                    row = json.loads(line)
                except Exception:
                    continue
                rtype = row.get("type")
                if rtype == "custom" and row.get("customType") == "tool_execution_start":
                    d = row.get("data") or {}
                    name = str(d.get("toolName") or "")
                    args = d.get("args")
                    intent = str(d.get("intent") or "").strip()
                    last_tool = name or last_tool
                    last_intent = intent
                    last_activity = intent or summarize_tool_call(name, args)
                    last_tool_at = str(row.get("timestamp") or "")
                    continue
                if rtype != "message":
                    continue
                m = row.get("message") or {}
                role = m.get("role")
                if role not in ("user", "assistant"):
                    continue
                text = message_text(m)
                if not text:
                    continue
                item = {"role": role, "text": text[:2000], "at": row.get("timestamp")}
                recent.append(item)
                if role == "user":
                    last_user = item["text"]
                else:
                    last_assistant = item["text"]
                    last_assistant_at = str(row.get("timestamp") or "")
            return {
                "recent": recent[-8:],
                "last_user": last_user,
                "last_assistant": last_assistant,
                "last_assistant_is_question": ends_with_question(last_assistant),
                "tool": last_tool,
                "tool_intent": last_intent,
                "last_activity": last_activity,
                "last_tool_at": last_tool_at,
                "last_assistant_at": last_assistant_at,
            }

        result = scan(1024 * 1024)
        if not result["last_assistant"] and size > 1024 * 1024:
            deeper = scan(4 * 1024 * 1024)
            result["last_assistant"] = deeper["last_assistant"]
            result["last_assistant_is_question"] = deeper["last_assistant_is_question"]
            result["last_assistant_at"] = deeper["last_assistant_at"]
            if not result["last_user"]:
                result["last_user"] = deeper["last_user"]
            if not result["recent"]:
                result["recent"] = deeper["recent"]
        if result["last_assistant"] and (
            not result["last_activity"]
            or parse_iso_ts(result["last_assistant_at"]) > parse_iso_ts(result["last_tool_at"])
        ):
            result["last_activity"] = result["last_assistant"][:300]
        out.update(result)
        return out
    except Exception:
        return out


def ends_with_question(text: str) -> bool:
    tail = (text or "").strip()[-400:]
    return bool(re.search(r"[?？]\s*[\"'”’)\]]*\s*$", tail))


def flow_pane_sheet(block_id: str, pid) -> dict | None:
    if not pid:
        return None
    state_path = FLOW_PANE_DIR / f"state-{pid}.json"
    flow = read_json_file(state_path)
    if not isinstance(flow, dict):
        return None
    if flow.get("anchor") and flow.get("anchor") != block_id:
        return None
    details = parse_omp_session_details(flow.get("sessionFile"))
    if not details["recent"] and not details["tool"] and not details["last_assistant"]:
        return None
    agent_state = read_json_file(FLOW_PANE_DIR / f"agents-{pid}" / "Main.json") or {}
    raw_state = str(agent_state.get("state") or "idle")
    state = {"thinking": "working", "tool": "working", "waiting": "idle"}.get(raw_state, raw_state)
    last_assistant = details["last_assistant"]
    return {
        "pid": pid,
        "rexBlock": block_id,
        "sessionId": flow.get("sessionId"),
        "sessionFile": flow.get("sessionFile"),
        "cwd": flow.get("cwd"),
        "state": state,
        "tool": agent_state.get("tool") or details["tool"],
        "toolIntent": details["tool_intent"] or None,
        "lastActivity": details["last_activity"] or last_assistant[:300],
        "pendingQuestion": None,
        "lastUser": details["last_user"],
        "lastAssistant": last_assistant,
        "lastAssistantIsQuestion": details["last_assistant_is_question"],
        "updatedAt": agent_state.get("updatedAt") or int(time.time() * 1000),
        "recent": details["recent"],
        "source": "session-jsonl",
    }


def flow_summary_for_session(session_file: str | None):
    if not session_file:
        return None
    base = Path(session_file).name
    if base.endswith(".jsonl"):
        base = base[:-6]
    data = read_json_file(FLOW_SUMMARY_DIR / f"{base}.json")
    if not isinstance(data, dict):
        return None
    s = data.get("summary")
    if not isinstance(s, dict):
        return None
    now = s.get("now") if isinstance(s.get("now"), dict) else {}
    open_items = s.get("open") if isinstance(s.get("open"), list) else []
    chapters = s.get("chapters") if isinstance(s.get("chapters"), list) else []
    return {
        "title": str(s.get("title") or ""),
        "goal": str(s.get("goal") or ""),
        "goalResult": str(s.get("goalResult") or ""),
        "status": str(s.get("status") or ""),
        "now": {
            "doing": str(now.get("doing") or ""),
            "why": str(now.get("why") or ""),
            "next": str(now.get("next") or ""),
        },
        "open": [op for op in open_items if isinstance(op, dict)][:5],
        "chapters": chapters[-2:],
        "updatedTs": data.get("updatedTs"),
        "busy": data.get("busy"),
        "sessionFile": session_file,
    }


def block_info(session_id: str, block: dict) -> dict:
    bid = block["block_id"]
    out = {
        "block_id": bid,
        "label": block.get("label") or "",
        "window_id": block.get("window_id") or "",
        "window": "",
        "title": "",
        "program_state": "idle",
        "state": "idle",
        "updated_at": "",
        "app": "",
        "owner_pid": None,
        "tool": None,
        "tool_intent": None,
        "last_activity": "",
        "last_user": "",
        "last_assistant": "",
        "last_assistant_is_question": False,
        "pending_question": "",
        "sheet_source": "none",
        "session_file": "",
        "flow": None,
        "flow_title": "",
        "flow_goal": "",
        "flow_status": "",
        "flow_now": None,
        "flow_open": [],
        "waiting_user": False,
    }
    try:
        t = run_rex(["block", "call", "-s", session_id, "-b", bid, "title", "{}"], timeout=8)
        if isinstance(t, dict):
            out["title"] = clean_title(t.get("title") or "")
    except Exception:
        pass
    try:
        st = run_rex(["block", "call", "-s", session_id, "-b", bid, "program_status", "{}"], timeout=8)
        recs = st.get("records", []) if isinstance(st, dict) else []
        if recs:
            rec = recs[-1]
            out["program_state"] = str(rec.get("state") or "idle")
            out["updated_at"] = str(rec.get("updated_at") or "")
            out["app"] = str(rec.get("app") or "")
            owner = rec.get("owner")
            if isinstance(owner, dict):
                out["owner_pid"] = owner.get("pid")
    except Exception:
        pass

    sheet = read_briefing_sheet(bid, out.get("owner_pid"))
    source = "briefing" if sheet else None
    if not sheet:
        sheet = flow_pane_sheet(bid, out.get("owner_pid"))
        if sheet:
            source = "session-jsonl"

    flow_state = read_json_file(FLOW_PANE_DIR / f"state-{out['owner_pid']}.json") if out.get("owner_pid") else None
    session_file = ""
    if isinstance(flow_state, dict) and (not flow_state.get("anchor") or flow_state.get("anchor") == bid):
        session_file = str(flow_state.get("sessionFile") or "")
    out["session_file"] = session_file
    flow = flow_summary_for_session(session_file)
    if flow:
        out["flow"] = flow
        out["flow_title"] = flow["title"]
        out["flow_goal"] = flow["goal"]
        out["flow_status"] = flow["status"]
        out["flow_now"] = flow["now"]
        out["flow_open"] = flow["open"]

    if sheet:
        out["sheet_source"] = source or "briefing"
        out["sheet_state"] = sheet.get("state")
        out["last_user"] = str(sheet.get("lastUser") or "")
        out["last_assistant"] = str(sheet.get("lastAssistant") or "")
        out["last_assistant_is_question"] = bool(sheet.get("lastAssistantIsQuestion"))
        out["pending_question"] = str(sheet.get("pendingQuestion") or "")
        out["tool"] = sheet.get("tool")
        out["tool_intent"] = sheet.get("toolIntent")
        out["last_activity"] = str(sheet.get("lastActivity") or "")
        out["sheet_updated_at"] = sheet.get("updatedAt")
        if not out["last_assistant_is_question"] and ends_with_question(out["last_assistant"]):
            out["last_assistant_is_question"] = True

    flow_status = str(out.get("flow_status") or "")
    if flow:
        now = out.get("flow_now") or {}
        out["last_activity"] = str(now.get("doing") or out["last_activity"])

    sheet_state = str(out.get("sheet_state") or "")
    program_state = out["program_state"]
    if flow_status in ("waiting_user", "waiting_external"):
        out["state"] = flow_status
    elif flow_status == "working" and program_state in ("done", "ended"):
        out["state"] = "done"
    elif flow_status in ("working", "blocked", "done"):
        out["state"] = flow_status
    elif sheet_state in ("blocked", "failed"):
        out["state"] = sheet_state
    elif program_state in ("working", "blocked", "failed"):
        out["state"] = program_state
    elif sheet_state == "working":
        out["state"] = "working"
    elif program_state in ("done", "ended") or sheet_state == "ended":
        out["state"] = "done"
    else:
        out["state"] = program_state or "idle"

    if flow_status == "waiting_user":
        open_texts = [str(op.get("text") or "").strip() for op in (out.get("flow_open") or []) if op.get("text")]
        reason = "; ".join(open_texts[:2])
        if not reason:
            now = out.get("flow_now") or {}
            reason = str(now.get("next") or now.get("doing") or "사용자 결정을 기다리고 있습니다")
        out["pending_question"] = reason
        out["waiting_user"] = True
    elif not out["pending_question"] and out["last_assistant_is_question"] and out["state"] not in ("working",):
        out["pending_question"] = out["last_assistant"]
    return out


def get_sessions_snapshot() -> list[dict]:
    data = run_rex(["ls", "--json"])
    sessions = data.get("sessions", []) if isinstance(data, dict) else []
    results: list[dict] = []
    for s in sessions:
        sid = s.get("session_id")
        if not sid:
            continue
        label = s.get("label") or ""
        try:
            block_data = run_rex(["block", "ls", "-s", sid, "--json"], timeout=10)
            blocks = block_data.get("blocks", []) if isinstance(block_data, dict) else []
        except Exception:
            blocks = []
        window_labels: dict[str, str] = {}
        try:
            view = run_rex(["api", "call", "-s", sid, "session.view", "{}"], timeout=10)
            if isinstance(view, dict):
                for w in view.get("windows", []) or []:
                    window_labels[w.get("window_id", "")] = w.get("label") or ""
        except Exception:
            pass
        infos: list[dict] = []
        if blocks:
            with ThreadPoolExecutor(max_workers=min(8, len(blocks))) as ex:
                futs = [ex.submit(block_info, sid, b) for b in blocks]
                for f in as_completed(futs):
                    try:
                        infos.append(f.result())
                    except Exception:
                        pass
        order = {b["block_id"]: i for i, b in enumerate(blocks)}
        infos.sort(key=lambda x: order.get(x["block_id"], 999))
        cleaned: list[dict] = []
        for info in infos:
            if info["label"] == "Flow" and not info["title"] and info["state"] == "idle" and info["sheet_source"] == "none":
                continue
            if not info["title"] and info["state"] == "idle" and info["sheet_source"] == "none":
                continue
            info["window"] = window_labels.get(info["window_id"], "")
            cleaned.append(info)
        results.append({"session_id": sid, "label": label, "blocks": cleaned})
    return results


def compact_snapshot(snapshot: list[dict]) -> dict:
    return {
        "sessions": [
            {
                "session_id": s["session_id"],
                "label": s["label"],
                "blocks": [
                    {
                        "block_id": b["block_id"],
                        "block_label": b["label"],
                        "window": b.get("window", ""),
                        "title": b.get("title", ""),
                        "state": b.get("state", "idle"),
                        "owner_pid": b.get("owner_pid"),
                        "last_user": b.get("last_user", "")[:300],
                        "last_assistant": b.get("last_assistant", "")[:800],
                        "last_assistant_is_question": b.get("last_assistant_is_question", False),
                        "pending_question": b.get("pending_question", "")[:500],
                        "tool": b.get("tool"),
                        "tool_intent": b.get("tool_intent"),
                        "last_activity": b.get("last_activity", "")[:500],
                        "sheet_source": b.get("sheet_source"),
                        "session_file": b.get("session_file", ""),
                        "waiting_user": b.get("waiting_user", False),
                        "flow_title": b.get("flow_title", ""),
                        "flow_goal": b.get("flow_goal", ""),
                        "flow_status": b.get("flow_status", ""),
                        "flow_now": b.get("flow_now"),
                        "flow_open": b.get("flow_open", []),
                    }
                    for b in s["blocks"]
                ],
            }
            for s in snapshot
        ]
    }


# ---------------------------------------------------------------------------
# HTTP server


class Handler(BaseHTTPRequestHandler):
    server_version = "velody-bridge/0.2"

    def log_message(self, fmt, *args):
        sys.stderr.write("%s %s\n" % (time.strftime("%H:%M:%S"), fmt % args))

    def _send(self, code: int, obj: dict):
        data = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/health":
            rex_ok = True
            try:
                run_rex(["ls", "--json"], timeout=8)
            except Exception:
                rex_ok = False
            self._send(
                200,
                {
                    "ok": True,
                    "rex": rex_ok,
                    "llm": http_ok(LLM_HEALTH),
                    "llm_model": LLM_MODEL,
                    "voice": voice_ok(),
                    "tts": http_ok(TTS_BASE + "/health"),
                    "haru": http_ok(HARU_HEALTH),
                    "gateway": http_ok(GATEWAY_HEALTH),
                },
            )
            return
        if media_route.handle(self, self.path):
            return
        if self.path == "/sessions":
            try:
                self._send(200, {"ok": True, "snapshot": compact_snapshot(get_sessions_snapshot())})
            except Exception as e:
                self._send(500, {"ok": False, "error": str(e)})
            return
        self._send(404, {"ok": False, "error": "not found"})

    def do_POST(self):
        try:
            length = int(self.headers.get("Content-Length") or "0")
            if 0 < length <= 1024 * 1024:
                self.rfile.read(length)
        except Exception:
            pass
        self._send(404, {"ok": False, "error": "not found"})


def main():
    host = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_HOST
    port = int(sys.argv[2]) if len(sys.argv) > 2 else DEFAULT_PORT
    srv = ThreadingHTTPServer((host, port), Handler)
    print(f"velody bridge listening on http://{host}:{port}", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
