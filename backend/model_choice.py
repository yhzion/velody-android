"""Which language model does what for Velody, chosen by the boss role by role from the live OpenCodeX catalogue."""

from __future__ import annotations

import base64
import functools
import json
import os
import re
import struct
import threading
import time
import urllib.error
import urllib.request
import zlib
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path
from typing import Callable

BASE_URL = "http://127.0.0.1:10100/v1"
CHAT_URL = f"{BASE_URL}/chat/completions"
HEADERS = {"Content-Type": "application/json", "Authorization": "Bearer opencodex-loopback"}
PATH = Path.home() / ".config" / "velody" / "models.json"
BUNKER, OPUS, SONNET = "datamaker/bunker-flash", "anthropic/claude-opus-5-6", "anthropic/claude-sonnet-5-6"
DMVM_FLASH = "local/dmvm-flash"  # Mistral 5 Nano on this workstation
DMVM_NANO = "local/dmvm-nano"  # Muse Glimmer 1.5 on this workstation
DMVM_MODELS = {DMVM_FLASH, DMVM_NANO}
GLM = "zai/glm-5.4"  # stands in first, before any Claude model; the models of this workstation come last
_DMVM_FALLBACKS = (DMVM_FLASH, DMVM_NANO)


@dataclass(frozen=True)
class Role:
    """A part of Velody's work that a language model does."""

    title: str
    about: str  # what he reads under the title when he chooses
    default: str = BUNKER
    stand_ins: tuple[str, ...] = ()  # asked in this order when the chosen one fails; `mind` has its own in model_roles.json
    effort: str = "low"  # what it is asked with when it is tried
    within: float = 8  # seconds: an answer that takes longer is of no use here
    sees: bool = False  # it is shown pictures


ROLES = {  # in the order in which he sees them
    "mind": Role("Conversation and decisions", "Understands your requests, decides what to do and replies."),
    "fast": Role("Quick decisions", "Distinguishes side conversations and summarizes results. Must respond within 2 seconds.", stand_ins=(GLM, SONNET, *_DMVM_FALLBACKS), effort="none", within=2),
    "screen": Role("Screen design", "Draws a screen for each reply.", stand_ins=(GLM, *_DMVM_FALLBACKS)),
    "lesson": Role("Lessons", "Writes and checks step-by-step lessons.", SONNET, stand_ins=(GLM, *_DMVM_FALLBACKS), within=30),
    "speech": Role("Public speaking", "Prepares remarks while Velody greets the audience. Slower models can work here.", OPUS, stand_ins=(GLM, *_DMVM_FALLBACKS), within=30),
    "eyes": Role("Image and video review", "Selects images and stage videos. Must interpret images within 4 seconds.", stand_ins=(GLM, OPUS, *_DMVM_FALLBACKS), effort="none", within=4, sees=True),
    # What others say around him: whoever he chooses, nobody outside this workstation stands in.
    "support": Role("Conversation support", "Listens to nearby conversations and selects helpful cards.", DMVM_FLASH, stand_ins=_DMVM_FALLBACKS, effort="none", within=7),
    "cards": Role("Support cards", "Reads sources and writes cards using the question and recent conversation.", SONNET, stand_ins=(GLM, *_DMVM_FALLBACKS)),
    "notes": Role("Conversation summaries", "Turns transcripts into meeting notes.", DMVM_FLASH, stand_ins=_DMVM_FALLBACKS, effort="none", within=90),
    "song": Role("Song scenes", "Directs scenes and writes new songs. Changes take effect on the next track.", stand_ins=(GLM, *_DMVM_FALLBACKS)),
    "dance": Role("Choreography", "Plans dance movements for songs.", stand_ins=(GLM, OPUS, *_DMVM_FALLBACKS), effort="none"),
    "lyrics": Role("Lyrics translation", "Translates lyrics into Korean.", stand_ins=(GLM, OPUS, SONNET, *_DMVM_FALLBACKS), effort="none"),
    "agent": Role("Tasks", "Handles research, file organization and other requests.", stand_ins=(GLM, OPUS, *_DMVM_FALLBACKS), within=30),
    "app": Role("App development", "Adds features and fixes Velody.", stand_ins=(GLM, *_DMVM_FALLBACKS), within=30),
    # It reads his words and the journal: nobody outside this workstation stands in. It should be of another family than the one that writes.
    "review": Role("App review", "Two reviewers check changes independently. Velody tries one fix and always asks before applying changes.", DMVM_FLASH, stand_ins=_DMVM_FALLBACKS, within=30),
}
DEFAULTS = {id: role.default for id, role in ROLES.items()}

Transport = Callable[[str, dict, dict, float], dict]


# --- One answer from one model ---

# Reasoning models spend completion tokens on thinking first; without headroom a
# short answer budget (e.g. a 60-token title) comes back as empty content.
REASONING_HEADROOM = {"low": 1024, "medium": 2048, "high": 4096, "xhigh": 8192, "max": 8192}
_refused_efforts: set[tuple[str, str]] = set()

# The chat template of Muse Glimmer 1.5 draws this as a thought that is finished, so the model writes its answer at once (#94).
FINISHED_THOUGHT = {"role": "assistant", "content": "", "reasoning_content": "Answer now.", "reasoning": "Answer now."}


HEADER_TOKENS = 8  # a turn without a thought still begins with its own header (`` to=user``), paid from the same budget as the answer
DMVM_NANO_TEMPERATURE = 0.3  # at its own 1.0 it misreads dates and makes things up while it talks (tests/real_grounded.py)


def shaped(payload: dict) -> dict:
    """The request as its model takes it. Muse Glimmer 1.5 (DMVM nano) cannot be told not to think."""
    if payload.get("reasoning_effort") == "none" and payload["model"].startswith("anthropic/"):
        return {**payload, "reasoning_effort": "minimal", "max_tokens": payload["max_tokens"] + REASONING_HEADROOM["low"]}
    if payload["model"] != DMVM_NANO:
        return payload
    skips = payload.get("reasoning_effort") in (None, "none", "minimal")
    plain = dict(payload)
    # one answer taken whole without a thought is a verdict or a pick: sampled, the ear took others' words for his
    plain.setdefault("temperature", 0 if skips and not plain.get("stream") else DMVM_NANO_TEMPERATURE)
    if not skips:
        return plain
    plain.pop("reasoning_effort", None)
    plain["max_tokens"] += HEADER_TOKENS
    if plain["messages"][-1] != FINISHED_THOUGHT:
        plain["messages"] = [*plain["messages"], FINISHED_THOUGHT]
    return plain


def post(url: str, payload: dict, headers: dict, timeout: float) -> dict:
    data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
    request = urllib.request.Request(url, data=data, headers=headers, method="POST")
    with urllib.request.urlopen(request, timeout=timeout) as response:
        return json.loads(response.read().decode("utf-8"))


def ask(
    model: str,
    messages: list[dict],
    max_tokens: int,
    effort: str | None = None,
    timeout: float = 30,
    send: Transport | None = None,
) -> str:
    """The model's answer. A model that does not know this effort value answers with its own."""
    send = send or post
    payload = {"model": model, "messages": messages}
    if effort and (model, effort) not in _refused_efforts:
        payload["max_tokens"] = max_tokens + REASONING_HEADROOM.get(effort, 0)
        payload["reasoning_effort"] = effort
        try:
            return _text(send(CHAT_URL, shaped(payload), HEADERS, timeout))
        except urllib.error.HTTPError as exc:
            if exc.code not in (400, 422):
                raise
            exc.close()
        del payload["reasoning_effort"]
    # Left to itself a model may think at length.
    payload["max_tokens"] = max_tokens + (REASONING_HEADROOM["high"] if effort else 0)
    text = _text(send(CHAT_URL, shaped(payload), HEADERS, timeout))
    if effort:
        _refused_efforts.add((model, effort))
    return text


REST_S = 60  # so long a model that has turned a request away is asked last
_rests: dict[str, float] = {}  # until when


def answer(role: str, messages: list[dict], max_tokens: int, within: float) -> str:
    """The first answer for ``role`` in ``within`` seconds, of the chosen model or of the next one that stands in for it. A model that has just failed is asked last;
    one that is only slow has had its time, and nobody else is asked."""
    until, failed = time.monotonic() + within, None
    for model in sorted(pool(role), key=lambda model: _rests.get(model, 0) > time.monotonic()):
        if (left := until - time.monotonic()) <= 0:
            break
        try:
            if said := ask(model, messages, max_tokens, ROLES[role].effort, left):
                _rests.pop(model, None)
                return said
            failed = ValueError(f"an empty answer from {model}")
        except (OSError, ValueError) as exc:
            failed = exc
        _rests[model] = time.monotonic() + REST_S
    raise failed or TimeoutError(f"nobody has answered for {role}")


def _text(response: dict) -> str:
    try:
        content = response["choices"][0]["message"]["content"]
    except (KeyError, IndexError, TypeError) as exc:
        raise ValueError("malformed response") from exc
    if content is None:
        return ""
    if not isinstance(content, str):
        raise ValueError("malformed response")
    return content.strip()


# --- The catalogue ---

# The gateway lists every model as text in, text out, so what a model really is shows only in its name.
NOT_FOR_TALK = re.compile(
    r"embed|bge-|rerank|whisper|transcri|tts|voice|speech|kokoro|sonic|realtime"  # vectors, ears, mouths
    r"|image|banana|seedream|flux\b|imagen|video|veo-|sora|minimax-h"  # pictures
    r"|decision|\bjev|\bclef|guard|moderation"  # judges: they grade, they do not talk
)
MIN_CONTEXT = 32_000  # Velody's own instructions and memory have to fit

# Best standing first; a provider not named here follows them.
PROVIDERS = {
    "local": "This workstation",
    "anthropic": "Anthropic",
    "openai": "OpenAI",
    "datamaker": "Datamaker",
    "zai": "Z.AI",
    "opencode-go": "OpenCode Go",
    "coralbricks": "Coral Bricks",
    "hydra-gw": "Hydra",
    "opencode-console": "OpenCode Console",
    "fold8-npu": "Fold8",
}
# Makers name their sizes; the words order a provider's models without a table of models to keep up to date.
SIZES = (
    {"mythos", "fable", "astra"},
    {"opus", "argon"},
    set(),  # everything that does not say
    {"haiku", "luna", "terra", "flash", "lite", "turbo", "mini", "nano", "fast", "free", "highspeed", "35b"},
)

SPELLING = {
    "gpt": "GPT", "glm": "GLM", "deepseek": "DeepSeek", "minimax": "MiniMax", "mimo": "MiMo", "longcat": "LongCat",
    "subq": "SubQ", "vl": "VL", "abliterated": "Uncensored",
}

CATALOG_SECONDS = 600
PROBE_SECONDS = 2.5
_catalog: list[dict] = []
_catalog_at = 0.0
_catalog_lock = threading.Lock()


def catalog() -> list[dict]:
    """Models that can talk, `{"id", "name", "provider"}`, provider by provider, the best that answers now first.

    Empty only when OpenCodeX has never been reachable.
    """
    global _catalog, _catalog_at
    with _catalog_lock:
        if _catalog and time.monotonic() - _catalog_at < CATALOG_SECONDS:
            return _catalog
        try:
            listed = _fetch_models()
        except (OSError, ValueError):
            return _catalog
        by_provider: dict[str, list[str]] = {}
        for model in listed:
            if _can_talk(model):
                by_provider.setdefault(_provider(model["id"]), []).append(model["id"])
        for ids in by_provider.values():
            ids.sort(key=_standing)
        resting = _resting({provider: ids[-1] for provider, ids in by_provider.items()})
        known = list(PROVIDERS)
        order = sorted(by_provider, key=lambda p: (p in resting, known.index(p) if p in known else len(known), p))
        _catalog = [
            {"id": id, "name": readable(id), "provider": PROVIDERS.get(provider) or _spell(provider.split("-"))}
            for provider in order
            for id in by_provider[provider]
        ]
        _catalog_at = time.monotonic()
        return _catalog


def _fetch_models() -> list[dict]:
    request = urllib.request.Request(f"{BASE_URL}/models", headers=HEADERS)
    with urllib.request.urlopen(request, timeout=10) as response:
        return json.loads(response.read().decode("utf-8"))["data"]


def _can_talk(model: dict) -> bool:
    abilities = model.get("capabilities") or {}
    return (
        "text" in (abilities.get("input_modalities") or ["text"])
        and (abilities.get("context_length") or MIN_CONTEXT) >= MIN_CONTEXT
        and not NOT_FOR_TALK.search(model["id"].lower())
    )


def _provider(id: str) -> str:
    return id.split("/")[0] if "/" in id else "openai"  # OpenCodeX lists its native models bare


def _standing(id: str) -> tuple:
    """Sort key: size first, then family by family, the newest first."""
    words = id.split("/")[-1].lower().split("-")
    size = next((n for n, names in enumerate(SIZES) if names.intersection(words)), SIZES.index(set()))
    family = re.match(r"[a-z]*", words[0]).group()
    version = [-int(n) for n in re.findall(r"\d+", id.split("/")[-1])] + [0]  # 3 comes after 3.1
    return id != DEFAULTS["mind"], size, family, version, id


def readable(id: str) -> str:
    """`anthropic/claude-opus-5-6` is "Claude Opus 5.6"."""
    if id == DMVM_FLASH:
        return "Mistral 5 Nano"
    if id == DMVM_NANO:
        return "Muse Glimmer 1.5"
    tail = re.sub(r"-(\d{8}|value)$", "", id.split("/")[-1])
    tail = re.sub(r"(?<=-\d)-(?=\d\b)", ".", tail)
    name = _spell(tail.split("-"))
    return re.sub(r"^(GPT|GLM) (?=\d)", r"\1-", name)


def _spell(words: list[str]) -> str:
    return " ".join(
        SPELLING.get(word) or (word.upper() if re.fullmatch(r"a?\d+[bm]|a\d+b", word) else word[:1].upper() + word[1:])
        for word in words
    )


def _resting(cheapest: dict[str, str]) -> set[str]:
    """Providers that turn every request away now: out of credit, over their limit or unreachable."""

    def turns_away(model: str) -> bool:
        payload = {"model": model, "messages": [{"role": "user", "content": "안녕"}], "max_tokens": 16}
        try:
            post(CHAT_URL, payload, HEADERS, PROBE_SECONDS)
        except urllib.error.HTTPError as exc:
            exc.close()
            return exc.code in (401, 402, 403, 429) or exc.code >= 500
        except (OSError, ValueError):
            pass  # slow is not absent
        return False

    with ThreadPoolExecutor(max(1, len(cheapest))) as pool:
        return {provider for provider, away in zip(cheapest, pool.map(turns_away, cheapest.values())) if away}


# --- The choice ---

_choice_lock = threading.Lock()
TILES = "GBYBRYGBBGYRYBRG"  # four rows of coloured tiles, for a model that has to see


@functools.cache
def _sheet() -> str:
    """As large as the sheets of pictures it will get: with one small picture a model passed that takes twice the time there is for a sheet, and he saw no picture any more (#259)."""
    colours = {"R": (220, 30, 30), "G": (30, 160, 60), "B": (40, 70, 210), "Y": (235, 200, 40)}
    side = 256
    lines = b"".join((b"\0" + b"".join(bytes(colours[tile]) * side for tile in TILES[row * 4:row * 4 + 4])) * side for row in range(4))

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 4 * side, 4 * side, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(lines)) + chunk(b"IEND", b"")
    return "data:image/png;base64," + base64.b64encode(png).decode()


def current() -> dict[str, str]:
    """The model id in use for every role."""
    try:
        return {**DEFAULTS, **json.loads(PATH.read_text(encoding="utf-8"))}
    except FileNotFoundError:
        return dict(DEFAULTS)


def chosen(role: str) -> str:
    return current()[role]


def pool(role: str) -> list[str]:
    """The chosen model, then those that stand in for it."""
    return list(dict.fromkeys((chosen(role), *ROLES[role].stand_ins)))


def offered() -> list[dict]:
    """The roles as he sees them, `{"id", "title", "about"}`."""
    return [{"id": id, "title": role.title, "about": role.about} for id, role in ROLES.items()]


def choose(slot: str, id: str) -> str | None:
    """Use this model for a role from now on. On failure, return the reason without changing the selection."""
    if slot not in ROLES:
        raise ValueError(f"unknown role: {slot}")
    if not any(item["id"] == id for item in catalog()):
        return "This model isn't listed right now."
    if why := _unfit(id, ROLES[slot]):
        return f"Couldn't switch to {readable(id)}. {why}"
    with _choice_lock:
        PATH.parent.mkdir(parents=True, exist_ok=True)
        fresh = PATH.with_suffix(".new")
        fresh.write_text(json.dumps({**current(), slot: id}, indent=2) + "\n", encoding="utf-8")
        os.replace(fresh, PATH)
    return None


def _unfit(id: str, role: Role) -> str | None:
    """Tries the model the way this role will use it."""
    ask_it = "하늘은 무슨 색이야? 한 단어로 답해."
    if role.sees:
        ask_it = [{"type": "image_url", "image_url": {"url": _sheet()}},
                  {"type": "text", "text": 'A sheet of 4 by 4 pictures, numbered 1 to 16 from left to right and from the top down. Which of them are red? Answer with JSON only: {"best": [numbers]}'}]
    messages = [{"role": "system", "content": "한국어로 아주 짧게 답한다."}, {"role": "user", "content": ask_it}]
    try:
        said = ask(id, messages, 60, role.effort, role.within)
    except Exception as exc:
        return _why(exc, role)
    if not said:
        return "The reply was empty."
    if role.sees and [int(n) for n in re.findall(r"\d+", said)] != [n for n, tile in enumerate(TILES, 1) if tile == "R"]:
        return "The model didn't recognize the image."
    return None


def _why(exc: Exception, role: Role) -> str:
    if isinstance(exc, urllib.error.HTTPError):
        with exc:
            detail = exc.read().decode("utf-8", "replace")
        if exc.code == 402:
            return "No credits left."
        if exc.code == 429:
            until = re.search(r"resets at (\d{4}-\d\d-\d\dT[\d:]+Z)", detail)
            if until:
                return f"Usage limit reached. It resets on {_moment(until.group(1))}."
            return "Too many requests. Try again shortly."
        if exc.code in (401, 403):
            return "You're signed out."
        if exc.code < 500:
            return "The model can't see images." if role.sees else "The model doesn't accept chat requests."
        return "No response. Try again shortly."
    if isinstance(exc, TimeoutError) or isinstance(getattr(exc, "reason", None), TimeoutError):
        return f"Too slow for this role. The model didn't reply within {role.within:g} seconds."
    if isinstance(exc, OSError):
        return "Couldn't connect to the model server."
    return "The reply was unreadable."


def _moment(utc: str) -> str:
    at = datetime.fromisoformat(utc).astimezone()
    return at.strftime(f"%b {at.day}, {at.hour % 12 or 12}:%M %p")
