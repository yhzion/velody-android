"""Role-based model pool: the model the boss chose first, then the fallbacks of `model_roles.json`."""

from __future__ import annotations

import json
import socket
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path

import model_choice

ROLES_PATH = Path(__file__).with_name("model_roles.json")
REST_S = 60.0  # a model that was silent or refused is asked last for this long: he waits for it once, not at every step
_resting: dict[str, float] = {}
JSON_HINT = "Respond with exactly one JSON object and nothing else. No markdown fences."


@dataclass
class RoleResult:
    text: str
    model: str
    elapsed_ms: int


class RoleError(Exception):
    def __init__(self, message: str, attempts: list[str] | None = None):
        super().__init__(message)
        self.attempts = list(attempts or [])


def load_roles(path: str | Path | None = None) -> dict[str, list[dict]]:
    """The pools, with the entry `{"slot": "mind"}` standing for the model chosen for it."""
    target = ROLES_PATH if path is None else path
    with open(target, "r", encoding="utf-8") as f:
        data = json.load(f)
    if not isinstance(data, dict):
        raise RoleError("model roles file must contain a JSON object")
    chosen = model_choice.current()
    for entries in data.values():
        for entry in entries:
            if "slot" in entry:
                entry["model"] = chosen[entry.pop("slot")]
    return data


def extract_json_object(text: str) -> dict | None:
    """Return the first JSON object embedded in text, or None."""
    if not text:
        return None
    decoder = json.JSONDecoder()
    index = 0
    while True:
        index = text.find("{", index)
        if index < 0:
            return None
        try:
            obj, _ = decoder.raw_decode(text, index)
        except json.JSONDecodeError:
            index += 1
            continue
        if isinstance(obj, dict):
            return obj
        index += 1


def _reason_for(exc: Exception) -> str:
    if isinstance(exc, urllib.error.HTTPError):
        return f"HTTP {exc.code}"
    if isinstance(exc, (TimeoutError, socket.timeout)):
        return "timeout"
    if isinstance(exc, urllib.error.URLError):
        reason = exc.reason
        if isinstance(reason, (TimeoutError, socket.timeout)):
            return "timeout"
        return f"network error: {str(reason)[:120]}"
    if isinstance(exc, ValueError) and str(exc) == "malformed response":
        return "malformed response"
    return f"{type(exc).__name__}: {str(exc)[:120]}"


def call_role(
    role: str,
    messages: list[dict],
    max_tokens: int = 600,
    json_mode: bool = False,
    transport: model_choice.Transport | None = None,
) -> RoleResult:
    started = time.monotonic()
    try:
        pools = load_roles()
    except Exception as exc:
        raise RoleError(f"cannot load model roles: {exc}", attempts=[]) from exc
    entries = pools.get(role)
    if not isinstance(entries, list) or not entries:
        raise RoleError(f"unknown or empty role: {role}", attempts=[])

    request_messages = list(messages)
    if json_mode:
        request_messages = [{"role": "system", "content": JSON_HINT}, *request_messages]
    attempts: list[str] = []

    for entry in sorted(entries, key=lambda e: isinstance(e, dict) and _resting.get(e.get("model"), 0.0) > started):
        if not isinstance(entry, dict) or not entry.get("model"):
            attempts.append(f"invalid role entry: {entry!r}")
            continue
        model = entry["model"]
        try:
            text = model_choice.ask(
                model, request_messages, max_tokens, entry.get("reasoning_effort"), entry.get("timeout", 30), transport
            )
            if not text:
                attempts.append(f"{model}: empty content")
                continue
            if json_mode:
                obj = extract_json_object(text)
                if obj is None:
                    attempts.append(f"{model}: invalid json")
                    continue
                text = json.dumps(obj, ensure_ascii=False)
            elapsed_ms = int((time.monotonic() - started) * 1000)
            return RoleResult(text=text, model=model, elapsed_ms=elapsed_ms)
        except Exception as exc:
            attempts.append(f"{model}: {_reason_for(exc)}")
            if isinstance(exc, OSError) and getattr(exc, "code", None) not in (400, 422):  # else it is the request that was wrong
                _resting[model] = time.monotonic() + REST_S

    raise RoleError(
        f"all attempts failed for role {role}: " + "; ".join(attempts),
        attempts=attempts,
    )
