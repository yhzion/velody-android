"""Role-based model pool over the local OpenCodeX chat-completions endpoint."""

from __future__ import annotations

import json
import socket
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

CHAT_URL = "http://127.0.0.1:10100/v1/chat/completions"
API_KEY = "opencodex-loopback"
ROLES_PATH = Path(__file__).with_name("model_roles.json")
JSON_HINT = "Respond with exactly one JSON object and nothing else. No markdown fences."

Transport = Callable[[str, dict, dict, float], dict]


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
    target = ROLES_PATH if path is None else path
    with open(target, "r", encoding="utf-8") as f:
        data = json.load(f)
    if not isinstance(data, dict):
        raise RoleError("model roles file must contain a JSON object")
    return data


def _default_transport(url: str, payload: dict, headers: dict, timeout: float) -> dict:
    data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
    request = urllib.request.Request(url, data=data, headers=headers, method="POST")
    with urllib.request.urlopen(request, timeout=timeout) as response:
        raw = response.read().decode("utf-8")
    return json.loads(raw)


def _response_text(response: dict) -> str:
    try:
        content = response["choices"][0]["message"]["content"]
    except (KeyError, IndexError, TypeError) as exc:
        raise ValueError("malformed response") from exc
    if content is None:
        return ""
    if not isinstance(content, str):
        raise ValueError("malformed response")
    return content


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


# Reasoning models spend completion tokens on thinking first; without headroom a
# short answer budget (e.g. a 60-token title) comes back as empty content.
REASONING_HEADROOM = {"low": 1024, "medium": 2048, "high": 4096, "max": 8192}


def call_role(
    role: str,
    messages: list[dict],
    max_tokens: int = 600,
    json_mode: bool = False,
    transport: Transport | None = None,
) -> RoleResult:
    started = time.monotonic()
    try:
        pools = load_roles()
    except Exception as exc:
        raise RoleError(f"cannot load model roles: {exc}", attempts=[]) from exc
    entries = pools.get(role)
    if not isinstance(entries, list) or not entries:
        raise RoleError(f"unknown or empty role: {role}", attempts=[])

    send = transport or _default_transport
    request_messages = list(messages)
    if json_mode:
        request_messages = [{"role": "system", "content": JSON_HINT}, *request_messages]
    headers = {"Content-Type": "application/json", "Authorization": f"Bearer {API_KEY}"}
    attempts: list[str] = []

    for entry in entries:
        if not isinstance(entry, dict) or not entry.get("model"):
            attempts.append(f"invalid role entry: {entry!r}")
            continue
        model = entry["model"]
        timeout = entry.get("timeout", 30)
        payload: dict = {
            "model": model,
            "messages": request_messages,
            "max_tokens": max_tokens + REASONING_HEADROOM.get(entry.get("reasoning_effort") or "", 0),
        }
        if entry.get("reasoning_effort"):
            payload["reasoning_effort"] = entry["reasoning_effort"]
        try:
            response = send(CHAT_URL, payload, headers, timeout)
            text = _response_text(response).strip()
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

    raise RoleError(
        f"all attempts failed for role {role}: " + "; ".join(attempts),
        attempts=attempts,
    )
