#!/usr/bin/env python3
"""Fixed singleton OMP interactive session for velody.

One tmux session (`velody-agent`) runs one interactive `omp` process for the
whole life of the bridge. Prompts are pasted into that session and the final
assistant answer is read back from the pane. This keeps the agent's own
conversation context and OMP auto-compaction, and avoids creating a new Rex
tab for every voice request.
"""

from __future__ import annotations

import logging
import os
import re
import secrets
import shutil
import subprocess
import threading
import time
from pathlib import Path

TMUX = shutil.which("tmux") or "/usr/bin/tmux"
SYSTEMD_RUN = shutil.which("systemd-run")
OMP = shutil.which("omp") or "/home/feel_so_good/.local/bin/omp"
SESSION = os.environ.get("VELODY_TMUX_SESSION", "velody-agent")
CWD = os.environ.get("VELODY_AGENT_CWD", str(Path.home() / ".local/share/velody/agent-home"))
MODEL = os.environ.get("VELODY_AGENT_MODEL", "opencodex/datamaker/bunker-flash")
THINKING = os.environ.get("VELODY_AGENT_THINKING", "high")
SYSTEM_PROMPT = Path(__file__).with_name("agent_system_prompt.md")
START_S = 35.0
log = logging.getLogger("velody.agent")

_lock = threading.Lock()
_cancel_epoch = 0


def _tmux(args: list[str], input_text: str | None = None, timeout: float = 12.0) -> subprocess.CompletedProcess:
    # On a tmux server of its own: a session gets the environment of its server, and whoever has started the common one may live in
    # another home (2026-12-23: a test had, and for an hour the agent stood before a setup screen).
    return subprocess.run(
        [TMUX, "-L", SESSION, *args],
        input=input_text,
        capture_output=True,
        text=True,
        timeout=timeout,
    )


def _capture(history: int = 400) -> str:
    try:
        p = _tmux(["capture-pane", "-p", "-t", SESSION, "-S", f"-{history}"])
        return p.stdout or ""
    except Exception:
        return ""


def _alive() -> bool:
    try:
        p = _tmux(["list-panes", "-t", SESSION, "-F", "#{pane_dead} #{pane_current_command}"])
        if p.returncode != 0:
            return False
        fields = (p.stdout or "").strip().split()
        return bool(fields) and fields[0] == "0"
    except Exception:
        return False


def _kill() -> None:
    try:
        _tmux(["kill-session", "-t", SESSION], timeout=5)
    except Exception:
        pass


def ensure_session() -> bool:
    """Whether the agent is there and can take an order."""
    if _alive():
        return True
    _kill()
    Path(CWD).mkdir(parents=True, exist_ok=True)
    command = (
        f"VELODY_AGENT=1 {OMP} --model {MODEL} --thinking {THINKING} --auto-approve "
        f"--no-title --hide-thinking --motion none --append-system-prompt {SYSTEM_PROMPT}"
    )
    # In a scope of its own: as a child of the gateway's service it would be killed with its work at every restart of the gateway.
    scope = [SYSTEMD_RUN, "--user", "--scope", "--collect", "--quiet"] if SYSTEMD_RUN else []
    subprocess.run([*scope, TMUX, "-L", SESSION, "new-session", "-d", "-s", SESSION, "-x", "160", "-y", "50", "-c", CWD, command],
                   capture_output=True, timeout=10)
    deadline = time.time() + START_S
    while time.time() < deadline:
        cap = _capture(120)
        if "╰─" in cap and not re.search(r"no-model|Setup step", cap):
            return True
        time.sleep(0.4)
    log.error("the agent did not start: %s", " / ".join(line.strip() for line in _capture(0).splitlines() if re.search(r"[A-Za-z가-힣]{3}", line))[-300:])
    _kill()
    return False


def interrupt() -> dict:
    global _cancel_epoch
    _cancel_epoch += 1
    if _alive():
        try:
            _tmux(["send-keys", "-t", SESSION, "C-c"], timeout=5)
        except Exception:
            pass
    return {"ok": True, "interrupted": True, "epoch": _cancel_epoch}


def _clean_answer(raw: str) -> str:
    blocks = []
    current = []
    for line in raw.splitlines():
        s = line.strip()
        if not s:
            if current:
                blocks.append(current)
                current = []
            continue
        if re.match(r"^\d+(\.\d+)?s\s*·\s*.*tok this turn", s):
            break
        if any(ch in s for ch in "├┤│╭╰─┌└┐┘"):
            continue
        if re.match(r"^[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏]", s):
            continue
        if s.startswith(("●", "○", "✦", "⏺", "›", "❯")):
            continue
        if "tok this turn" in s or "tok/s" in s:
            continue
        if s.startswith(("VELODYEND", "VELODYREQ")):
            continue
        if re.search(r"\b(web_search|bash|rex_\w+|velody_\w+)\s*\(", s):
            continue
        if s.startswith(("{", "}", "[", "]")):
            continue
        current.append(s)
    if current:
        blocks.append(current)
    if not blocks:
        return ""
    return "\n".join(blocks[-1]).strip()


def ask(prompt: str, timeout: float = 150.0) -> dict:
    global _cancel_epoch
    with _lock:
        if not ensure_session():
            return {"ok": False, "error": "the agent did not start"}
        epoch = _cancel_epoch
        marker_start = f"VELODYREQ{secrets.token_hex(4)}"
        marker_end = f"VELODYEND{secrets.token_hex(4)}"
        # tmux passes control characters on: ESC[201~ would end the paste, and the rest would be typed, Enter included.
        prompt = re.sub(r"[\x00-\x09\x0b-\x1f\x7f-\x9f]", " ", prompt)
        full = f"[{marker_start}]\n{prompt}\n[{marker_end}]"
        try:
            _tmux(["load-buffer", "-"], input_text=full, timeout=10)
            _tmux(["paste-buffer", "-p", "-t", SESSION], timeout=5)
            _tmux(["send-keys", "-t", SESSION, "Enter"], timeout=5)
        except Exception as e:
            return {"ok": False, "error": f"tmux send failed: {e}"}
        deadline = time.time() + timeout
        last = ""
        while time.time() < deadline:
            if _cancel_epoch != epoch:
                return {"ok": False, "interrupted": True, "error": "cancelled"}
            cap = _capture(400)
            last = cap
            marker_line = f"[{marker_end}]"
            idx = cap.rfind(marker_line)
            if idx >= 0:
                tail = cap[idx + len(marker_line) :]
                if re.search(r"\n\s*\d+(\.\d+)?s\s*·\s*[^\n]*tok this turn", tail) or "tok this turn" in tail:
                    answer = _clean_answer(tail)
                    if answer:
                        return {"ok": True, "answer": answer, "session": SESSION}
            time.sleep(0.5)
        interrupt()
        return {"ok": False, "error": "agent timeout", "session": SESSION, "tail": last[-500:]}
