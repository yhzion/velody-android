"""Role-based model pool: the model the boss chose first, then the fallbacks of `model_roles.json`."""

from __future__ import annotations

import json
import logging
import socket
import time
import urllib.error
import urllib.request
from collections.abc import Callable, Iterable, Iterator
from contextlib import AbstractContextManager
from dataclasses import dataclass
from pathlib import Path

import model_choice

log = logging.getLogger("velody.roles")
ROLES_PATH = Path(__file__).with_name("model_roles.json")
EAGER = "datamaker/bunker-flash"  # with effort low it thinks for up to 7 s before its first word, with none it has begun after 0.2 to 1.2
RESERVE = "anthropic/claude-opus-5-6"  # stands in where the chosen model is the one that would
REST_S = 60.0  # a model that was silent or refused is asked last for this long: he waits for it once, not at every step
AGAIN_S, INSISTS_S = 0.5, 20.0  # one that is busy is asked again after so long, and for so long at most, when nobody is left behind it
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
        for i, entry in enumerate(entries):
            if slot := entry.pop("slot", None):
                entry["model"] = chosen[slot]
                if slot == "mind" and entry["model"] == EAGER and entry.get("reasoning_effort") == "low":  # only there he waits for the first word
                    entry.update(reasoning_effort="none", thinks_with="low")
            elif any(entry["model"] == e["model"] for e in entries[:i]):  # the chosen model cannot stand in for itself
                entry["model"] = RESERVE
                if entry.get("reasoning_effort") == "none":  # which this one does not take
                    entry["reasoning_effort"] = "low"
    return data


class CutShort(ValueError):
    """The answer ends in the middle."""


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

    line_up = sorted(entries, key=lambda e: isinstance(e, dict) and _resting.get(e.get("model"), 0.0) > started)
    for place, entry in enumerate(line_up, 1):
        if not isinstance(entry, dict) or not entry.get("model"):
            attempts.append(f"invalid role entry: {entry!r}")
            continue
        model = entry["model"]
        try:
            text = _insisting(entry, line_up[place:], lambda: model_choice.ask(
                model, request_messages, max_tokens, entry.get("reasoning_effort"), entry.get("timeout", 30), transport
            ))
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


def _asks_again(exc: Exception, entry: dict, behind: list[dict], since: float) -> bool:
    """Whether a model that turned a request away is asked once more, after a moment. GLM serves a handful of an account's requests at a time and refuses
    the others within a tenth of a second (2026-12-24): no reason to leave him without an answer when everybody behind it is away as well."""
    now = time.monotonic()
    if getattr(exc, "code", None) != 429 or now + AGAIN_S > since + min(entry.get("timeout", 30), INSISTS_S):
        return False
    if any(isinstance(e, dict) and _resting.get(e.get("model"), 0.0) <= now for e in behind):
        return False
    time.sleep(AGAIN_S)
    return True


def _insisting(entry: dict, behind: list[dict], ask: Callable[[], str]) -> str:
    since = time.monotonic()
    while True:
        try:
            return ask()
        except urllib.error.HTTPError as exc:
            if not _asks_again(exc, entry, behind, since):
                raise
            exc.close()


# --- An answer as it is written ---

# The chat template of Muse Glimmer 1.5 draws this as a thought that is finished, so the model writes its answer at once (#94).
# Sent only to the model an entry names in ``finished_thought``: another one chosen for the slot gets the messages as they are.
FINISHED_THOUGHT = {"role": "assistant", "content": "", "reasoning_content": "Answer now.", "reasoning": "Answer now."}

_refused_thoughts: set[str] = set()  # models whose server does not take it (any more)

Connect = Callable[[str, dict, dict, float], AbstractContextManager[Iterable[bytes]]]


def _connect(url: str, payload: dict, headers: dict, timeout: float) -> AbstractContextManager[Iterable[bytes]]:
    data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
    return urllib.request.urlopen(urllib.request.Request(url, data=data, headers=headers, method="POST"), timeout=timeout)


def _skips_thought(entry: dict, thinks: bool) -> bool:
    return entry.get("finished_thought") == entry["model"] and not thinks and entry["model"] not in _refused_thoughts


def _effort(entry: dict, thinks: bool) -> str | None:
    return thinks and entry.get("thinks_with") or entry.get("reasoning_effort")


def _pieces(entry: dict, messages: list[dict], max_tokens: int, connect: Connect, thinks: bool = False) -> Iterator[str]:
    """What one model writes, piece by piece; "" whenever it has only been thinking."""
    model, effort, timeout = entry["model"], _effort(entry, thinks), entry.get("timeout", 30)
    if effort and (model, effort) in model_choice._refused_efforts:
        effort = None
    if _skips_thought(entry, thinks):
        messages = [*messages, FINISHED_THOUGHT]
    # Left to itself a model may think at length.
    room = model_choice.REASONING_HEADROOM.get(effort or "high", 0) if entry.get("reasoning_effort") else 0
    payload = {"model": model, "messages": messages, "max_tokens": max_tokens + room, "stream": True}
    if effort:
        payload["reasoning_effort"] = effort
    deadline = time.monotonic() + timeout
    written = finished = False
    with connect(model_choice.CHAT_URL, payload, model_choice.HEADERS, timeout) as lines:
        for line in lines:
            line = line.strip()
            if not line.startswith(b"data:"):
                if line:  # a server that only keeps the line open
                    if not written and time.monotonic() > deadline:
                        raise TimeoutError("still thinking")
                    yield ""
                continue
            line = line[5:].strip()
            if line == b"[DONE]":
                break
            event = json.loads(line)
            if event.get("error"):
                raise ValueError("malformed response")
            why = next((choice.get("finish_reason") for choice in event.get("choices") or []), None)
            if why == "length":
                raise CutShort("the answer ran into the token limit")
            finished = finished or bool(why)
            text = next((choice.get("delta", {}).get("content") for choice in event.get("choices") or []), None) or ""
            written = written or bool(text)
            if not written and time.monotonic() > deadline:
                raise TimeoutError("still thinking")
            yield text
        else:
            if not finished:
                raise CutShort("the connection ended before the answer")


def stream_role(role: str, messages: list[dict], max_tokens: int = 600, connect: Connect | None = None, thinks: bool = False,
                served: Callable[[str, bool], None] | None = None) -> Iterator[str]:
    """The answer of ``role`` while it is being written. "" means that the model is still thinking, so the caller
    can give up between two pieces. The next model is asked only as long as nothing was written: half an answer
    may already have been spoken. ``thinks``: this one needs thought, also where an entry would skip it. ``served(model, thought)`` is called before the first piece of text: who writes, and whether it was given time to think. One that breaks off raises ``RoleError`` after what there was of it."""
    entries = load_roles().get(role) or []
    now = time.monotonic()
    attempts: list[str] = []
    line_up = sorted(entries, key=lambda e: _resting.get(e["model"], 0.0) > now)
    for place, entry in enumerate(line_up, 1):
        model, effort, since = entry["model"], _effort(entry, thinks), time.monotonic()
        written = without = dropped = False
        while True:  # a request that is refused is sent again without the finished thought, then without the effort
            try:
                for text in _pieces(entry, messages, max_tokens, connect or _connect, thinks or without):
                    if text and not written and served is not None:
                        served(model, not _skips_thought(entry, thinks or without) and effort not in (None, "none"))
                    if text and without and not written and not dropped:
                        _refused_thoughts.add(model)
                        log.warning("%s refuses the finished thought: it thinks before every answer now", model)
                    written = written or bool(text)
                    yield text
                if written:
                    return
                attempts.append(f"{model}: empty content")
            except Exception as exc:
                if isinstance(exc, urllib.error.HTTPError):
                    exc.close()
                if not written and _asks_again(exc, entry, line_up[place:], since):
                    yield ""  # the caller may have given up meanwhile
                    continue
                attempts.append(f"{model}: {_reason_for(exc)}")
                wrong_request = getattr(exc, "code", None) in (400, 422)
                if isinstance(exc, OSError) and not wrong_request:
                    _resting[model] = time.monotonic() + REST_S
                if written:
                    break
                if wrong_request and not without and _skips_thought(entry, thinks):
                    without = True
                    continue
                if wrong_request and effort and (model, effort) not in model_choice._refused_efforts:
                    model_choice._refused_efforts.add((model, effort))
                    dropped = True
                    continue
            break
        if written:
            break
    raise RoleError(f"all attempts failed for role {role}: " + "; ".join(attempts), attempts=attempts)
