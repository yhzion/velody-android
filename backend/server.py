#!/usr/bin/env python3
"""velody bridge server.

Runs on the workstation next to the Rex server, the local dmvm-flash endpoint
(Muse Glimmer 1.5) and the workstation TTS server (Libra-TTS 0.3B). The Fold8
velody app owns the integrated conversation context and sends each command
with its history and phone location. The bridge:

- reads per-tab OMP briefing sheets (~/.local/state/velody/briefings)
- answers fast management questions (sessions, briefing, decisions, latest tab)
- runs a one-shot OMP agent (dmvm-flash) in a new Rex session/tab for open-ended
  requests, giving it Rex server API tools and web search
- synthesizes the spoken answer with the workstation TTS server and serves the
  WAV over HTTP for the phone to play.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
import traceback
import urllib.error

import urllib.request
from collections import OrderedDict
from datetime import datetime
from concurrent.futures import ThreadPoolExecutor, as_completed
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import voice_features as vf
from context_monitor import ContextMonitor
import agent_tmux as atm

REX = shutil.which("rex") or "/home/feel_so_good/.local/bin/rex"
OMP = shutil.which("omp") or "/home/feel_so_good/.local/bin/omp"
LLM_HEALTH = os.environ.get("VELODY_LLM_HEALTH", "http://127.0.0.1:10100/healthz")
VOICE_HEALTH_URL = os.environ.get("VELODY_VOICE_HEALTH", "http://127.0.0.1:8130/health")
TTS_BASE = os.environ.get("VELODY_TTS_URL", "http://127.0.0.1:18765").rstrip("/")
HARU_HEALTH = os.environ.get("VELODY_HARU_HEALTH", "http://127.0.0.1:8110/health")
BRIEFING_DIR = Path.home() / ".local/state/velody/briefings"
FLOW_PANE_DIR = Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp")) / "flow-pane"
FLOW_SUMMARY_DIR = Path.home() / ".local/state/flow-pane"
AGENT_CWD = os.environ.get("VELODY_AGENT_CWD", "/home/feel_so_good/tmp")
ACK_TEXT = "네, 확인할게요."
INVESTIGATE_TEXT = "조사해보겠습니다."
REJECT_TEXT = "화자 확인에 실패했습니다. 다시 말씀해 주세요."
GAZE_REJECT_TEXT = "화면을 보고 말씀해 주세요."
LIP_REJECT_TEXT = "입 모양이 움직이지 않았습니다. 화면을 보고 말씀해 주세요."
DEFAULT_HOST = os.environ.get("VELODY_HOST", "127.0.0.1")
DEFAULT_PORT = int(os.environ.get("VELODY_PORT", "8120"))

CONTEXT_MONITOR: ContextMonitor | None = None
CONTEXT_DB = Path.home() / ".local/state/velody/context/context.db"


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


def tts_clean(text: str) -> str:
    t = re.sub(r"```.*?```", " ", text or "", flags=re.S)
    t = re.sub(r"`([^`]*)`", r"\1", t)
    t = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", t)
    t = re.sub(r"[*_#>]+", " ", t)
    t = re.sub(r"\s+", " ", t).strip()
    return t


def ensure_period(text: str) -> str:
    t = (text or "").strip()
    if not t:
        return ""
    return t if t.endswith((".", "!", "?", "…", "。")) else t + "."


def first_sentences(text: str, count: int = 2, max_chars: int = 500) -> str:
    text = tts_clean(text)
    if len(text) <= max_chars:
        return text
    parts = re.split(r"(?<=[.!?…。])\s+", text)
    out = ""
    for part in parts:
        candidate = (out + " " + part).strip()
        if len(candidate) > max_chars and out:
            break
        out = candidate
        if len([p for p in parts if p and p in out]) >= count:
            break
    return (out or text[:max_chars]).strip()


def http_post_json(url: str, payload: dict, timeout: float = 60.0) -> dict:
    req = urllib.request.Request(
        url,
        data=json.dumps(payload, ensure_ascii=False).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read().decode("utf-8"))


def http_ok(url: str, timeout: float = 2.0) -> bool:
    try:
        with urllib.request.urlopen(url, timeout=timeout) as r:
            return 200 <= r.status < 300
    except Exception:
        return False


# ---------------------------------------------------------------------------
# workstation TTS (tts-serve, Libra-TTS 0.3B)


_tts_lock = threading.Lock()
_tts_cache: dict[str, str] = {}
_audio_cache: "OrderedDict[str, bytes]" = OrderedDict()
_special_audio: dict[str, str] = {}


def tts_synth(text: str) -> str | None:
    text = (text or "").strip()
    if not text:
        return None
    with _tts_lock:
        if text in _tts_cache:
            return _tts_cache[text]
    data = http_post_json(TTS_BASE + "/synth", {"text": text}, timeout=90.0)
    url = data.get("url")
    if url:
        with _tts_lock:
            _tts_cache[text] = url
    return url


def ensure_special_audio() -> None:
    for name, text in (("ack.wav", ACK_TEXT), ("investigate.wav", INVESTIGATE_TEXT), ("reject.wav", REJECT_TEXT), ("gaze_reject.wav", GAZE_REJECT_TEXT), ("lip_reject.wav", LIP_REJECT_TEXT)):
        if name in _special_audio:
            continue
        try:
            url = tts_synth(text)
            if url:
                _special_audio[name] = url
        except Exception as e:
            sys.stderr.write(f"special tts {name} failed: {e}\n")


def fetch_tts_audio(url_path: str) -> bytes:
    with _tts_lock:
        if url_path in _audio_cache:
            _audio_cache.move_to_end(url_path)
            return _audio_cache[url_path]
    with urllib.request.urlopen(TTS_BASE + url_path, timeout=30.0) as r:
        data = r.read()
    with _tts_lock:
        _audio_cache[url_path] = data
        while len(_audio_cache) > 32:
            _audio_cache.popitem(last=False)
    return data


def attach_audio(result: dict) -> dict:
    speech = tts_clean(result.get("speech") or "")
    if speech:
        try:
            url = tts_synth(speech)
            if url:
                result["audio_url"] = url
        except Exception as e:
            result["tts_error"] = str(e)[:200]
    return result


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


def capture_block(session_id: str, block_id: str, max_chars: int = 6000) -> str:
    out = run_rex(["capture", "-s", session_id, "-b", block_id, "--trim"], timeout=12)
    text = out if isinstance(out, str) else json.dumps(out, ensure_ascii=False)
    text = re.sub(r"\x1b\[[0-9;?]*[ -/]*[@-~]", "", text)
    return text[-max_chars:]


def extract_answer_from_capture(text: str) -> str:
    out = []
    for raw in (text or "").splitlines():
        s = raw.strip()
        if not s or s == "Working...":
            continue
        if re.match(r"^[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏]", s):
            continue
        if s.startswith(("╭", "╰", "│", "─")):
            continue
        if re.search(r"\[took .*\]$", s):
            continue
        if re.match(r"^[❯$#] ", s):
            continue
        if "──" in s and ("%" in s or "context" in s.lower()):
            continue
        out.append(s)
    return "\n".join(out).strip()


# ---------------------------------------------------------------------------
# dmvm-flash summarizer (only for phrasing; facts come from briefing sheets)


def call_llm(messages: list[dict], max_tokens: int = 512, timeout: float = 45.0) -> dict:
    return vf.call_llm(messages, max_tokens=max_tokens, timeout=timeout)


ACTIVE_STATES = ("working", "waiting_user", "waiting_external", "blocked", "failed")


def block_brief_line(session_label: str, b: dict) -> str:
    title = b.get("flow_title") or b.get("title") or b.get("label") or "작업"
    status = b.get("flow_status") or b.get("state") or "idle"
    now = b.get("flow_now") or {}
    doing = first_sentences(str(now.get("doing") or b.get("last_activity") or ""), 2, 180)
    next_step = first_sentences(str(now.get("next") or ""), 1, 140)
    pending = first_sentences(b.get("pending_question") or "", 2, 160)
    line = f"- 세션 '{session_label}' / 탭 '{title}' ({status})"
    if doing:
        line += f": 지금 {doing}"
    if status == "waiting_user":
        line += f" 사용자 결정 대기: {pending or doing}"
    elif pending:
        line += f" 질문: {pending}"
    elif next_step:
        line += f" 다음: {next_step}"
    return line[:260]


def llm_briefing(snapshot: list[dict]) -> str | None:
    lines = []
    for s in snapshot:
        active = [b for b in s["blocks"] if b.get("state") in ACTIVE_STATES]
        for b in active:
            lines.append(block_brief_line(s["label"], b))
    if not lines:
        return None
    prompt = (
        "다음은 rex-flow-pane 요약(전체 세션 맥락의 라이브 요약)에서 읽은 현재 작업 중인 Rex 탭 목록이다. "
        "사용자가 이어폰으로 듣는다. 한국어로 2문장 이내, 100자 이내로 핵심만 브리핑해라. "
        "지금 무엇을 하는지, 결정이 필요한 항목, status가 blocked인 탭이 막혀 있다는 점만 짧게 말하고, 목록에 없는 내용은 지어내지 마라.\n"
        + "\n".join(lines[:16])
    )
    try:
        resp = call_llm(
            [
                {"role": "system", "content": "너는 velody다. Rex 세션을 음성으로 관리하는 한국어 매니저이며, TTS로 읽힐 짧고 자연스러운 한국어만 말한다."},
                {"role": "user", "content": prompt},
            ],
            max_tokens=1024,
            timeout=20.0,
        )
        content = (resp["choices"][0]["message"].get("content") or "").strip()
        if len(content) < 12 or content.endswith(":"):
            return None
        return content
    except Exception:
        return None


def deterministic_briefing(snapshot: list[dict]) -> str:
    active = [(s["label"], b) for s in snapshot for b in s["blocks"] if b.get("state") in ACTIVE_STATES]
    total = len(snapshot)
    if not active:
        return f"지금 작업 중인 세션은 없습니다. 세션은 모두 {total}개입니다."
    parts = []
    for label, b in active[:3]:
        title = b.get("flow_title") or b.get("title") or b.get("label") or "작업"
        now = b.get("flow_now") or {}
        doing = first_sentences(str(now.get("doing") or b.get("last_activity") or ""), 1, 100)
        parts.append(f"{label} 세션의 {title}" + (f"는 {doing}" if doing else " 작업 중"))
    sessions = {a[0] for a in active}
    decisions = collect_decisions(snapshot)
    blocked = sum(1 for s in snapshot for b in s["blocks"] if b.get("state") == "blocked")
    speech = f"현재 {len(sessions)}개 세션에서 {len(active)}개 탭이 진행 중입니다. " + "; ".join(parts) + "."
    if decisions:
        speech += f" 결정이 필요한 항목이 {len(decisions)}건 있습니다."
    if blocked:
        speech += f" 막힌 작업이 {blocked}개 있습니다."
    return speech


def collect_decisions(snapshot: list[dict]) -> list[dict]:
    items: list[dict] = []
    for s in snapshot:
        for b in s["blocks"]:
            question = (b.get("pending_question") or "").strip()
            if not question:
                continue
            if b.get("waiting_user") or b.get("flow_status") == "waiting_user" or b.get("state") not in ("working",):
                items.append(
                    {
                        "session_id": s["session_id"],
                        "session_label": s["label"],
                        "block_id": b["block_id"],
                        "title": b.get("flow_title") or b.get("title") or b.get("label") or "",
                        "state": b.get("state") or "",
                        "question": first_sentences(question, 2, 260),
                    }
                )
    return items


def deterministic_decisions(decisions: list[dict], blocked_count: int = 0) -> str:
    if not decisions:
        speech = "지금 결정을 기다리는 세션은 없습니다."
        if blocked_count:
            speech += f" 참고로 막힌 작업이 {blocked_count}개 있습니다."
        return speech
    parts = []
    for d in decisions[:3]:
        parts.append(f"{d['session_label']} 세션의 {d['title']}: {d['question']}")
    more = f" 외 {len(decisions) - 3}건이 더 있습니다." if len(decisions) > 3 else " 결정을 확인해 주세요."
    return f"결정이 필요한 항목이 {len(decisions)}건 있습니다. " + "; ".join(parts) + more


def deterministic_session_list(snapshot: list[dict]) -> str:
    labels = [s["label"] or "이름 없음" for s in snapshot]
    if not labels:
        return "세션이 없습니다."
    working = sum(1 for s in snapshot for b in s["blocks"] if b.get("state") in ("working", "waiting_external"))
    waiting = sum(1 for s in snapshot for b in s["blocks"] if b.get("state") == "waiting_user")
    blocked = sum(1 for s in snapshot for b in s["blocks"] if b.get("state") in ("blocked", "failed"))
    return f"세션은 모두 {len(labels)}개입니다: " + ", ".join(labels) + f". 작업 중 {working}개, 결정 대기 {waiting}개, 막힘 {blocked}개입니다."


def find_matching_block(snapshot: list[dict], text: str):
    stop = {
        "현재", "지금", "세션", "세션의", "탭", "탭의", "블록", "블록의", "최신", "내용", "상황",
        "알려줘", "알려", "보여줘", "보여", "무슨", "어떻게", "어디까지", "진행", "하고", "있어",
        "있니", "뭐야", "뭐지", "그거", "그", "관련", "대한", "뭐가", "있지", "알고싶어", "말해줘",
    }
    tokens = [t.lower() for t in re.findall(r"[A-Za-z0-9가-힣_]+", text) if len(t) >= 2 and t not in stop]
    if not tokens:
        return None
    session_labels = {(s["label"] or "").lower() for s in snapshot if s.get("label")}
    scored = []
    for s in snapshot:
        session_label = (s["label"] or "").lower()
        for b in s["blocks"]:
            now = b.get("flow_now") or {}
            specific = " ".join(
                str(x or "")
                for x in (
                    b.get("flow_title"),
                    b.get("flow_goal"),
                    now.get("doing"),
                    b.get("title"),
                    b.get("window"),
                    b.get("label"),
                )
            ).lower()
            score = 0
            for t in tokens:
                if t in session_labels:
                    if t == session_label:
                        score += 1
                elif t in specific:
                    score += 2
            if score > 0:
                scored.append((score, s, b))
    if not scored:
        return None
    best_score = max(x[0] for x in scored)
    return [(s, b) for score, s, b in scored if score == best_score]


def latest_content_answer(snapshot: list[dict], text: str) -> dict | None:
    matches = find_matching_block(snapshot, text)
    if not matches:
        return None

    def describe(s, b):
        title = b.get("flow_title") or b.get("title") or b.get("label") or "탭"
        status = b.get("flow_status") or b.get("state") or "idle"
        now = b.get("flow_now") or {}
        latest = first_sentences(b.get("last_assistant") or "", 3, 500)
        activity = first_sentences(b.get("last_activity") or "", 2, 300)
        pending = first_sentences(b.get("pending_question") or "", 2, 300)
        if b.get("flow"):
            doing = first_sentences(str(now.get("doing") or ""), 2, 260)
            why = first_sentences(str(now.get("why") or ""), 2, 220)
            next_step = first_sentences(str(now.get("next") or ""), 2, 220)
            if status == "waiting_user":
                speech = f"{s['label']} 세션의 {title} 탭은 사용자 결정을 기다리고 있습니다. {ensure_period(pending or doing)}"
            elif status == "blocked":
                speech = f"{s['label']} 세션의 {title} 탭은 막혀 있습니다. {ensure_period(doing)}"
                if why:
                    speech += f" 이유는 {ensure_period(why)}"
            elif status == "waiting_external":
                speech = f"{s['label']} 세션의 {title} 탭은 외부 응답을 기다리고 있습니다. {ensure_period(doing)}"
            elif status == "done":
                speech = f"{s['label']} 세션의 {title} 탭은 완료되었습니다. {ensure_period(doing or latest)}"
            else:
                speech = f"{s['label']} 세션의 {title} 탭은 작업 중입니다. 지금 {ensure_period(doing)}"
                if why:
                    speech += f" 이유는 {ensure_period(why)}"
            if next_step and status in ("working", "waiting_external"):
                speech += f" 다음은 {ensure_period(next_step)}"
            if pending and status != "waiting_user":
                speech += f" 질문: {ensure_period(pending)}"
            open_items = b.get("flow_open") or []
            open_texts = [str(op.get("text") or "").strip() for op in open_items if isinstance(op, dict) and op.get("text")]
            if status == "waiting_user" and open_texts and open_texts[0] not in speech:
                speech += f" 남은 항목은 {ensure_period(open_texts[0])}"
            speech = first_sentences(speech, 4, 700)
        elif b.get("state") == "working" and activity and activity != latest:
            speech = f"{s['label']} 세션의 {title} 탭은 현재 작업 중입니다. 최근 작업은 {activity}입니다."
            if pending:
                speech += f" 확인이 필요한 질문: {pending}"
        elif latest:
            speech = f"{s['label']} 세션의 {title} 탭 최신 내용입니다. {latest}"
            if pending and pending not in latest:
                speech += f" 확인이 필요한 질문: {pending}"
        elif pending:
            speech = f"{s['label']} 세션의 {title} 탭에서 질문을 기다리고 있습니다. {pending}"
        elif activity:
            speech = f"{s['label']} 세션의 {title} 탭은 현재 {b.get('state')} 상태이고, 최근 작업은 {activity}입니다."
        else:
            speech = f"{s['label']} 세션의 {title} 탭은 현재 {b.get('state')} 상태이고, 아직 읽을 응답 내용이 없습니다."
        detail = f"{s['label']} / {title} / {status} / flow={bool(b.get('flow'))} / sheet={b.get('sheet_source')} / activity={activity[:200]}"
        return {"ok": True, "speech": speech, "detail": detail, "actions": []}

    if len(matches) == 1:
        return describe(*matches[0])

    session_ids = {s["session_id"] for s, _ in matches}
    if len(session_ids) == 1:
        active = [(s, b) for s, b in matches if b.get("state") in ACTIVE_STATES]
        if len(active) == 1:
            return describe(*active[0])
        use = active or matches
        names = ", ".join((b.get("flow_title") or b.get("title") or b.get("label") or "탭") for _, b in use[:4])
        label = matches[0][0]["label"]
        if active:
            speech = f"{label} 세션에는 작업 중인 탭이 {len(active)}개 있습니다: {names}. 어느 탭인지 말해 주세요."
        else:
            speech = f"{label} 세션의 탭은 {names}입니다. 어느 탭인지 말해 주세요."
        return {"ok": True, "speech": speech, "detail": f"matches={len(matches)}", "actions": []}

    names = ", ".join(f"{s['label']}의 {b.get('flow_title') or b.get('title') or b.get('label')}" for s, b in matches[:3])
    return {"ok": True, "speech": f"여러 탭이 맞습니다: {names}. 어느 탭인지 말해 주세요.", "detail": "", "actions": []}


# ---------------------------------------------------------------------------
# one-shot OMP agent in a new Rex session/tab


def make_session_label(text: str) -> str:
    t = re.sub(r"[^\w가-힣 ]+", " ", text)
    t = re.sub(r"\s+", " ", t).strip()
    if not t:
        return "velody 질문"
    words = t.split()
    return " ".join(words[:4])[:18]


def build_agent_prompt(text: str, history: list[dict], location: dict | None, snapshot: list[dict], matched, summary=None) -> str:
    lines = [
        "너는 Fold8 스마트폰에서 사용자의 음성 비서 'velody'가 실행한 단발 에이전트다.",
        "규칙:",
        "- 최종 답변은 TTS로 읽히므로 1~3문장의 짧고 자연스러운 한국어로만 답한다. 마크다운 목록이나 코드 블록을 쓰지 않는다.",
        "- 대화의 앞부분만 읽고 섣불리 답하지 마라. 기존 탭에 대한 질문은 먼저 velody_flow_panes로 전체 맥락 요약을 읽고, 필요하면 velody_session_log(mode=tail 또는 grep)로 OMP 세션 로그 전체를 확인한 뒤 정확히 답하라. 추측하지 마라.",
        "- 조사가 필요하면 도구를 먼저 호출해 사실을 확인한 뒤 정확한 정보를 전달하라. 앱은 이미 사용자에게 '조사해보겠습니다'라고 알렸다.",
        "- 최신 정보가 필요하면 web_search 또는 bash의 curl을 사용한다.",
        "- Rex 세션/탭/블록을 조회하거나 조작해야 하면 rex_list_sessions, rex_session_view, rex_list_blocks, rex_block_info, rex_block_format, rex_block_input, rex_session_new, rex_hosts_list, rex_api_list, rex_api_describe, rex_api_call, rex_block_call, velody_flow_panes, velody_session_log, velody_briefings 도구를 사용한다.",
        "- 세션을 조작하기 전에 반드시 먼저 조회해 대상을 확인하라. 대상이 모호하면 사용자에게 짧은 질문을 하나만 하라.",
        "- 정보가 부족하면 지어내지 말고 사용자에게 짧은 질문을 하나만 한다.",
    ]
    if location and location.get("lat") is not None and location.get("lon") is not None:
        acc = location.get("accuracy")
        lines.append(
            f"- 스마트폰 현재 위치: 위도 {location.get('lat')}, 경도 {location.get('lon')}"
            + (f" (정확도 {acc}m)" if acc is not None else "")
            + ". 날씨나 주변 정보는 반드시 이 위치를 사용한다."
        )
    else:
        lines.append("- 스마트폰 위치 정보가 없다. 위치가 필요한 요청이면 사용자에게 어느 지역인지 짧게 묻는다.")
    summary_block = vf.summary_prompt_block(summary)
    if summary_block:
        lines.append(summary_block)

    if history:
        lines.append("- 이전 대화 맥락(앱이 보관한 전체 대화):")
        for msg in history[-200:]:
            role = "사용자" if msg.get("role") == "user" else "velody"
            content = str(msg.get("content") or "").strip().replace("\n", " ")
            if content:
                lines.append(f"  {role}: {content[:2000]}")

    active_lines = []
    for s in snapshot:
        for b in s["blocks"]:
            if b.get("state") in ACTIVE_STATES:
                active_lines.append(block_brief_line(s["label"], b))
    if active_lines:
        lines.append("- 현재 Rex 탭 요약 (rex-flow-pane 전체 맥락 요약):")
        lines.extend("  " + line for line in active_lines[:20])
    if CONTEXT_MONITOR is not None:
        context_lines = CONTEXT_MONITOR.brief_lines(12)
        if context_lines:
            lines.append("- 서버가 계속 갱신하는 Rex 컨텍스트 문서:")
            lines.extend("  " + line for line in context_lines)

    if matched:
        lines.append("- 사용자가 언급한 탭 후보:")
        for s, b in matched[:4]:
            flow = b.get("flow") or {}
            now = flow.get("now") or {}
            open_texts = [str(op.get("text") or "").strip() for op in (flow.get("open") or []) if isinstance(op, dict) and op.get("text")]
            lines.append(
                f"  - 세션 '{s['label']}' / block_id '{b['block_id']}' / 제목 '{b.get('flow_title') or b.get('title') or b.get('label')}'"
            )
            if flow:
                lines.append(f"    goal: {flow.get('goal')}")
                lines.append(f"    status: {flow.get('status')}")
                lines.append(f"    now: doing={now.get('doing')} | why={now.get('why')} | next={now.get('next')}")
                if open_texts:
                    lines.append("    open: " + "; ".join(open_texts[:3]))
            if b.get("session_file"):
                lines.append(f"    session_file: {b.get('session_file')}")
            lines.append(
                f"    이 탭에 답하기 전에 velody_flow_panes(block_id='{b['block_id']}')와 velody_session_log(block_id='{b['block_id']}', mode='grep' 또는 'tail')로 전체 맥락을 확인하라."
            )

    lines.append(f"- 현재 시각: {time.strftime('%Y-%m-%d %H:%M:%S %Z')}")
    lines.append("")
    lines.append(f"사용자 요청: {text}")
    return "\n".join(lines)


def build_agent_turn_prompt(text: str, history: list[dict], location: dict | None, snapshot: list[dict], matched, summary=None) -> str:
    lines = []
    if location and location.get("lat") is not None and location.get("lon") is not None:
        acc = location.get("accuracy")
        lines.append(
            f"- 스마트폰 현재 위치: 위도 {location.get('lat')}, 경도 {location.get('lon')}"
            + (f" (정확도 {acc}m)" if acc is not None else "")
            + ". 날씨나 주변 정보는 반드시 이 위치를 사용한다."
        )
    else:
        lines.append("- 스마트폰 위치 정보가 없다. 위치가 필요한 요청이면 사용자에게 어느 지역인지 짧게 묻는다.")
    summary_block = vf.summary_prompt_block(summary)
    if summary_block:
        lines.append(summary_block)
    active_lines = []
    for s in snapshot:
        for b in s["blocks"]:
            if b.get("state") in ACTIVE_STATES:
                active_lines.append(block_brief_line(s["label"], b))
    if active_lines:
        lines.append("- 현재 Rex 탭 요약 (rex-flow-pane 전체 맥락 요약):")
        lines.extend("  " + line for line in active_lines[:20])
    if CONTEXT_MONITOR is not None:
        context_lines = CONTEXT_MONITOR.brief_lines(12)
        if context_lines:
            lines.append("- 서버가 계속 갱신하는 Rex 컨텍스트 문서:")
            lines.extend("  " + line for line in context_lines)
    if matched:
        lines.append("- 사용자가 언급한 탭 후보:")
        for s, b in matched[:4]:
            flow = b.get("flow") or {}
            now = flow.get("now") or {}
            lines.append(
                f"  - 세션 '{s['label']}' / block_id '{b['block_id']}' / 제목 '{b.get('flow_title') or b.get('title') or b.get('label')}'"
            )
            if flow:
                lines.append(f"    goal: {flow.get('goal')}")
                lines.append(f"    status: {flow.get('status')}")
                lines.append(f"    now: doing={now.get('doing')} | why={now.get('why')} | next={now.get('next')}")
            lines.append(
                f"    이 탭에 답하기 전에 velody_flow_panes(block_id='{b['block_id']}')와 velody_session_log(block_id='{b['block_id']}', mode='grep' 또는 'tail')로 전체 맥락을 확인하라."
            )
    recent = [m for m in (history or [])[-4:] if isinstance(m, dict) and str(m.get("content") or "").strip()]
    if recent:
        lines.append("- 앱 최근 대화(참고):")
        for msg in recent:
            role = "사용자" if msg.get("role") == "user" else "velody"
            content = str(msg.get("content") or "").strip().replace("\n", " ")
            if content:
                lines.append(f"  {role}: {content[:500]}")
    lines.append(f"- 현재 시각: {time.strftime('%Y-%m-%d %H:%M:%S %Z')}")
    lines.append("")
    lines.append(f"사용자 요청: {text}")
    return "\n".join(lines)


def run_omp_agent(text: str, history: list[dict], location: dict | None, snapshot: list[dict], matched, summary=None) -> dict:
    prompt = build_agent_turn_prompt(text, history, location, snapshot, matched, summary)
    result = atm.ask(prompt, timeout=150.0)
    if not result.get("ok"):
        if result.get("interrupted"):
            return {
                "ok": False,
                "cancelled": True,
                "speech": "요청을 취소했습니다.",
                "detail": "사용자가 끼어들어 에이전트 요청을 취소함",
                "actions": [],
            }
        raise RuntimeError(str(result.get("error") or "agent failed"))
    answer = first_sentences(str(result.get("answer") or ""), 3, 600)
    return {
        "speech": answer or "답을 만들지 못했습니다.",
        "detail": "tmux 싱글톤 OMP 세션 'velody-agent'",
        "actions": [],
        "agent_session": atm.SESSION,
    }


# ---------------------------------------------------------------------------
# command router


def handle_command(text: str, history: list[dict] | None = None, location: dict | None = None, summary=None, snapshot=None) -> dict:
    started = time.time()
    text = (text or "").strip()
    history = history or []
    if not text:
        return {"ok": False, "speech": "명령을 듣지 못했습니다.", "detail": "", "actions": []}
    low = text.lower().replace(" ", "")

    if ("벨로" in text or "밸로" in text or "velo" in low) and any(k in text for k in ("열어", "실행", "띄워", "켜줘")):
        return attach_audio(
            {
                "ok": True,
                "speech": "벨로 앱을 열게요.",
                "detail": "Velo 앱 실행",
                "actions": ["open_velo"],
                "elapsed_ms": int((time.time() - started) * 1000),
            }
        )

    snapshot = snapshot if snapshot is not None else get_sessions_snapshot()

    # Quick answer lane: direct answers from flow-pane summaries / briefing sheets.
    # Long-context lane: any question that asks for explanation, causes, full context,
    # investigation or an open-ended task goes to a one-shot OMP agent with full tools.
    deep_kw = any(
        k in text
        for k in ("왜", "어떻게", "자세히", "전체", "맥락", "설명", "분석", "조사", "찾아", "검색", "알아봐", "가르쳐", "추천", "비교", "판단", "원인")
    )

    if not deep_kw:
        if "세션" in text and any(k in text for k in ("목록", "리스트", "몇 개", "몇개", "뭐가 있")) and not any(
            k in text for k in ("만들", "생성", "보내", "명령", "실행")
        ):
            speech = deterministic_session_list(snapshot)
            detail = "\n".join(f"{s['label']}: {len(s['blocks'])}개 블록" for s in snapshot)
            return attach_audio({"ok": True, "speech": speech, "detail": detail, "actions": [], "elapsed_ms": int((time.time() - started) * 1000)})

        # "멀쩡할 것 있니" is a common Korean STT misrecognition of "결정할 것 있니".
        if any(k in text for k in ("결정", "승인", "기다리는", "내가 봐야", "멀쩡할", "멀쩡한", "걱정")) and not any(
            k in text for k in ("브리핑", "만들", "보내")
        ):
            decisions = collect_decisions(snapshot)
            blocked_count = sum(1 for s in snapshot for b in s["blocks"] if b.get("state") == "blocked")
            speech = deterministic_decisions(decisions, blocked_count)
            detail = "\n".join(f"{d['session_label']} / {d['title']} ({d['state']}): {d['question']}" for d in decisions)
            return attach_audio({"ok": True, "speech": speech, "detail": detail, "actions": [], "elapsed_ms": int((time.time() - started) * 1000)})

        latest_kw = any(k in text for k in ("최신", "어디까지", "진행 상황", "진행상황", "무슨 내용", "내용 알려"))
        if latest_kw and "브리핑" not in text:
            result = latest_content_answer(snapshot, text)
            if result is not None:
                result["elapsed_ms"] = int((time.time() - started) * 1000)
                return attach_audio(result)

        if any(k in text for k in ("브리핑", "뭐하고", "뭐 하고", "상황", "작업중", "작업 중", "요약", "정리")) or (
            "세션" in text and any(k in text for k in ("알려", "보여"))
        ):
            speech = llm_briefing(snapshot) or deterministic_briefing(snapshot)
            detail = json.dumps(compact_snapshot(snapshot), ensure_ascii=False, indent=2)[:4000]
            return attach_audio({"ok": True, "speech": speech, "detail": detail, "actions": [], "elapsed_ms": int((time.time() - started) * 1000)})

    # Long-context lane: fixed singleton OMP interactive session in tmux.
    matched = find_matching_block(snapshot, text)
    try:
        result = run_omp_agent(text, history, location, snapshot, matched, summary)
    except Exception as e:
        traceback.print_exc()
        result = {
            "ok": True,
            "speech": "지금 에이전트를 실행하지 못했습니다. 잠시 뒤 다시 시도해 주세요.",
            "detail": str(e)[:400],
            "actions": [],
        }
    if result.get("cancelled"):
        result["lane"] = "deep"
        result["elapsed_ms"] = int((time.time() - started) * 1000)
        return result
    result["ok"] = True
    result["lane"] = "deep"
    result["elapsed_ms"] = int((time.time() - started) * 1000)
    return attach_audio(result)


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

    def _send_audio(self, name: str):
        ensure_special_audio()
        if name in ("ack.wav", "investigate.wav", "reject.wav", "gaze_reject.wav", "lip_reject.wav"):
            target = _special_audio.get(name)
            if not target:
                self._send(503, {"ok": False, "error": "special audio not ready"})
                return
        elif re.fullmatch(r"[0-9a-f]{32}\.wav", name):
            target = "/audio/" + name
        else:
            self._send(404, {"ok": False, "error": "unknown audio"})
            return
        try:
            data = fetch_tts_audio(target)
        except Exception as e:
            self._send(502, {"ok": False, "error": str(e)[:200]})
            return
        start, end = 0, len(data) - 1
        status = 200
        rng = self.headers.get("Range")
        if rng:
            m = re.match(r"bytes=(\d*)-(\d*)", rng)
            if m:
                if m.group(1):
                    start = int(m.group(1))
                if m.group(2):
                    end = min(int(m.group(2)), len(data) - 1)
                if start > end or start >= len(data):
                    self.send_response(416)
                    self.send_header("Content-Range", f"bytes */{len(data)}")
                    self.end_headers()
                    return
                status = 206
        chunk = data[start : end + 1]
        self.send_response(status)
        self.send_header("Content-Type", "audio/wav")
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Length", str(len(chunk)))
        if status == 206:
            self.send_header("Content-Range", f"bytes {start}-{end}/{len(data)}")
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(chunk)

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
                    "llm": vf.llm_health(),
                    "llm_model": vf.LLM_MODEL,
                    "voice": bool(vf.voice_health().get("ok")),
                    "tts": http_ok(TTS_BASE + "/health"),
                    "haru": http_ok(HARU_HEALTH),
                },
            )
            return
        if self.path.startswith("/audio/"):
            self._send_audio(self.path[len("/audio/") :].split("?", 1)[0])
            return
        if self.path == "/sessions":
            try:
                self._send(200, {"ok": True, "snapshot": compact_snapshot(get_sessions_snapshot())})
            except Exception as e:
                self._send(500, {"ok": False, "error": str(e)})
            return
        if self.path == "/context/status":
            if CONTEXT_MONITOR is None:
                self._send(503, {"ok": False, "error": "context monitor not started"})
            else:
                self._send(200, CONTEXT_MONITOR.status())
            return
        self._send(404, {"ok": False, "error": "not found"})

    def do_POST(self):
        try:
            length = int(self.headers.get("Content-Length") or "0")
            if length > 32 * 1024 * 1024:
                self._send(413, {"ok": False, "error": "body too large"})
                return
            body = self.rfile.read(length) if length else b"{}"
            req = json.loads(body.decode("utf-8"))
            path = self.path
            if path == "/interrupt":
                self._send(200, atm.interrupt())
                return
            if path == "/voiceprint/enroll":
                self._send(200, vf.voiceprint_enroll(req))
                return
            if path == "/voiceprint/verify":
                self._send(200, vf.voiceprint_verify(req))
                return
            if path == "/stt":
                self._send(200, vf.stt(req))
                return
            if path == "/compact":
                try:
                    snap = get_sessions_snapshot()
                    tab_context = "\n".join(
                        block_brief_line(s["label"], b)
                        for s in snap
                        for b in s["blocks"]
                        if b.get("state") in ACTIVE_STATES
                    )
                except Exception:
                    tab_context = ""
                self._send(200, vf.compact_conversation(req, tab_context))
                return
            if path != "/command":
                self._send(404, {"ok": False, "error": "not found"})
                return
            source = str(req.get("source") or "text")
            raw_text = str(req.get("text") or "")
            history = req.get("history") if isinstance(req.get("history"), list) else []
            location = req.get("location") if isinstance(req.get("location"), dict) else None
            corrections = req.get("corrections") if isinstance(req.get("corrections"), list) else []
            summary = req.get("summary")
            segments = req.get("segments") if isinstance(req.get("segments"), list) else []
            loc_desc = f"{location.get('lat')},{location.get('lon')}" if location else "none"
            try:
                snapshot = get_sessions_snapshot()
            except Exception:
                snapshot = []
            if source == "voice":
                tab_context = "\n".join(
                    block_brief_line(s["label"], b)
                    for s in snapshot
                    for b in s["blocks"]
                    if b.get("state") in ACTIVE_STATES
                )
                audit, correction = vf.prepare_voice_transcript(raw_text, segments, history, location, corrections, tab_context)
                if correction:
                    result = {
                        "ok": True,
                        "speech": vf.correction_speech(correction),
                        "detail": f"교정 사전: {correction.get('wrong')} → {correction.get('right')}",
                        "actions": ["learn_correction"],
                        "correction": correction,
                        "transcript": audit,
                        "lane": "correction",
                        "elapsed_ms": 0,
                    }
                    result = attach_audio(result)
                    self._send(200, result)
                    return
                text = str(audit.get("refined_text") or raw_text)
                result = handle_command(text, history, location, summary=summary, snapshot=snapshot)
                result["transcript"] = audit
                result["raw_text"] = audit.get("raw_text")
                result["refined_text"] = audit.get("refined_text")
            else:
                text = raw_text
                result = handle_command(text, history, location, summary=summary, snapshot=snapshot)
            sys.stderr.write(
                f"CMD {text[:120]!r} loc={loc_desc} hist={len(history)} source={source} "
                f"RSP {str(result.get('speech') or '')[:160]!r} audio={bool(result.get('audio_url'))} ms={result.get('elapsed_ms')}\n"
            )
            self._send(200, result)
        except Exception as e:
            traceback.print_exc()
            self._send(500, {"ok": False, "speech": "서버에서 오류가 났습니다.", "detail": str(e)[:400], "actions": []})


def main():
    host = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_HOST
    port = int(sys.argv[2]) if len(sys.argv) > 2 else DEFAULT_PORT
    threading.Thread(target=ensure_special_audio, daemon=True).start()
    srv = ThreadingHTTPServer((host, port), Handler)
    print(f"velody bridge listening on http://{host}:{port}", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
