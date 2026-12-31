"""Language models behind the stage, through the local OpenCodeX endpoint.

Everything that is written on a screen goes through `speak`: it decides who may talk to a provider next, and when a model
is refused, silent or gone it lets the next one take over at once.
"""
from __future__ import annotations

import asyncio
import http.client
import itertools
import json
import logging
import math
import socket
import sys
import threading
import time
from pathlib import Path
from urllib.parse import urlsplit

sys.path.append(str(Path(__file__).resolve().parent.parent))  # model_choice is shared with the gateway
import model_choice  # noqa: E402

log = logging.getLogger("models")
CHAT_URL = "http://127.0.0.1:10100/v1/chat/completions"
API_KEY = "opencodex-loopback"
LIMITS = {"local": 16, "anthropic": 16, "coralbricks": 1, "datamaker": 16, "opencode-go": 10, "zai": 2}  # streams at once that a provider serves at full speed
EFFORT = {"anthropic": "minimal", "zai": "minimal"}  # the fastest start; the others take "none", and "low" works everywhere
FALLBACKS = ("zai/glm-5.4", "anthropic/claude-opus-5-6", "anthropic/claude-sonnet-5-6",
             "opencode-go/gemini-4-argon", "opencode-go/kimi-k3.1-pro",
             model_choice.DMVM_FLASH, model_choice.DMVM_NANO)

HANDS, RICHER, AHEAD = range(3)  # who goes first: what the person waits for, what makes it better, what he may ask next
BACKGROUND = 2  # streams at once that prepare something nobody has asked for
ANSWER_S = 8.0  # a model that has not even taken the call after so long gets a rival
THINK_S = 14.0  # one that has may think for so long before its first word
EAGER_S = 1.3  # where he waits for the first word: a model that begins at once has begun by now, so it is asked a second time
SILENCE_S = 9.0  # one that stops in the middle for so long is gone
UNHURRIED_S = 90.0  # what is prepared ahead may be thought about


class Refused(RuntimeError):
    def __init__(self, status: int, text: str, retry_after: float | None = None):
        super().__init__(f"{status} {text[:160]}")
        self.status, self.retry_after = status, retry_after


class Declined(RuntimeError):
    """The provider's own filter turned the request down. That is an answer, not a failure: no other model is asked instead."""


def provider(model: str) -> str:
    return model.split("/")[0] if "/" in model else "gpt"


# ------------------------------------------------------------------ which model

_resting: dict[str, float] = {}


def rest(model: str, why: Exception | str, seconds: float = 25) -> None:
    """A model that just failed is asked last for a while."""
    if isinstance(why, Refused):
        seconds = why.retry_after or {429: 60, 402: 900, 401: 900, 403: 900, 404: 900}.get(why.status, seconds)
    seconds = min(seconds, 900)  # a limit may be lifted earlier than announced
    _resting[model] = time.monotonic() + seconds
    log.warning("%s rests for %.0fs: %s", model, seconds, str(why)[:160])


def line_up(model: str) -> list[str]:
    """The chosen model and those that stand in for it, the ones known to be in trouble last."""
    now = time.monotonic()
    return sorted(dict.fromkeys((model, *FALLBACKS)), key=lambda m: _resting.get(m, 0) > now)


# ------------------------------------------------------------------ whose turn

class Gate:
    """The places at one provider. The lowest rank goes first; what is prepared ahead never fills more than two of them."""

    def __init__(self, places: int):
        self.places = places
        self.inside: list = []
        self.waiting: list[tuple] = []
        self.order = itertools.count()

    def join(self, who) -> asyncio.Future:
        """Takes a place in the line at once; what comes back is done when `who` is inside."""
        turn = asyncio.get_running_loop().create_future()
        self.waiting.append((who, next(self.order), turn))
        self.admit()
        return turn

    def withdraw(self, who, turn: asyncio.Future) -> None:
        if turn.done() and not turn.cancelled():
            self.leave(who)
        else:
            self.waiting = [w for w in self.waiting if w[2] is not turn]

    async def enter(self, who, turn: asyncio.Future) -> None:
        try:
            await turn
        except asyncio.CancelledError:
            self.withdraw(who, turn)
            raise

    def next_in(self, waiting: list[tuple]) -> tuple | None:
        """Which of those waiting goes in now."""
        if not waiting or len(self.inside) >= self.places:
            return None
        first = min(waiting, key=lambda w: (w[0].rank, w[1]))
        if first[0].rank == AHEAD and sum(w.rank == AHEAD for w in self.inside) >= min(BACKGROUND, self.places - 1 or 1):
            return None
        return first

    def lets_in(self, who) -> bool:
        """Whether `who` would be inside at once if he joined now, behind all who wait."""
        he = (who, math.inf, None)
        return self.next_in([*self.waiting, he]) is he

    def admit(self) -> None:
        while first := self.next_in(self.waiting):
            self.waiting.remove(first)
            if not first[2].done():
                self.inside.append(first[0])
                first[2].set_result(None)

    def leave(self, who) -> None:
        self.inside.remove(who)
        self.admit()


_gates: dict[str, Gate] = {}


def gate(model: str) -> Gate:
    name = provider(model)
    if name not in _gates:
        _gates[name] = Gate(LIMITS.get(name, 4))
    return _gates[name]


def promoted() -> None:
    """Somebody who was waiting has become more urgent."""
    for g in _gates.values():
        g.admit()


# ------------------------------------------------------------------ one call

def stream_model(model: str, system: str, user: str, on_text, stop: threading.Event, max_tokens: int = 14000,
                 opened=None, taken=None, effort: str | None = None, hurried: bool = False) -> None:
    """Blocking. `opened` receives the socket, so that somebody else can end the call by shutting it down; `taken` is called
    when the model has accepted the call, which is long before its first word if it thinks. `hurried`: ahead of others at a provider that sells such places."""
    effort = effort or EFFORT.get(provider(model), "none")
    payload = model_choice.shaped({"model": model, "max_tokens": max_tokens, "stream": True, "reasoning_effort": effort,
                                   **({"service_tier": "priority"} if hurried and provider(model) == "gpt" else {}),
                                   "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}]})
    url = urlsplit(CHAT_URL)
    conn = http.client.HTTPConnection(url.hostname, url.port, timeout=90)
    try:
        conn.connect()
        if opened:
            opened(conn.sock)
        conn.request("POST", url.path, json.dumps(payload).encode(),
                     {"Content-Type": "application/json", "Authorization": f"Bearer {API_KEY}"})
        r = conn.getresponse()
        if r.status != 200:
            text = r.read(4000).decode("utf-8", "ignore")
            if r.status == 400 and effort != "low":  # providers do not say what they reject; it is nearly always this
                stream_model(model, system, user, on_text, stop, max_tokens, opened, taken, "low", hurried)
                return
            after = r.getheader("Retry-After", "")
            raise Refused(r.status, text, float(after) if after.isdigit() else None)
        if taken:
            taken()
        ended = False
        for raw in r:
            if stop.is_set():
                return
            line = raw.decode("utf-8", "ignore").strip()
            if not line.startswith("data:"):
                continue
            if line[5:].strip() == "[DONE]":
                return
            j = json.loads(line[5:])
            if j.get("error"):
                raise Refused(502, str(j["error"]))
            choice = (j.get("choices") or [{}])[0]
            if choice.get("finish_reason") == "content_filter":
                raise Declined(f"{model} declined")
            ended = ended or bool(choice.get("finish_reason"))
            text = (choice.get("delta") or {}).get("content")
            if text:
                on_text(text)
        if not ended and not stop.is_set():  # a line that is cut between two pieces looks just like the end
            raise ConnectionResetError(f"{model} was cut off")
    finally:
        conn.close()


def complete(model: str, system: str, user: str, max_tokens: int = 1200, effort: str | None = None, stop: threading.Event | None = None) -> str:
    """The whole reply at once, for code that runs in a thread."""
    for m in line_up(model):
        out: list[str] = []
        try:
            stream_model(m, system, user, out.append, stop or threading.Event(), max_tokens, effort=effort)
            return "".join(out)
        except (Refused, OSError, http.client.HTTPException) as exc:
            rest(m, exc)
            error = exc
    raise error


class _Voice:
    """One model trying to answer: takes its turn, then sends what it says to `heard` as (voice, what)."""

    SENT, TAKEN, END = object(), object(), object()

    def __init__(self, model: str, who, prompt: str, heard: asyncio.Queue):
        self.model, self.sock = model, None
        self.place: Gate | None = None  # where it is one of those inside
        self.who = who
        self.turn = gate(model).join(who)  # now, not when the task begins: whoever chooses next has to see it
        self.begun = False
        self.task = asyncio.create_task(self._run(who, prompt, heard))
        self.task.add_done_callback(self._never_began)

    async def _run(self, who, prompt: str, heard: asyncio.Queue) -> None:
        tell = asyncio.get_running_loop().call_soon_threadsafe
        g = gate(self.model)
        asked = time.monotonic()
        self.begun = True
        await g.enter(who, self.turn)
        self.place = g
        who.queued += time.monotonic() - asked
        try:
            heard.put_nowait((self, self.SENT))
            await asyncio.to_thread(stream_model, self.model, who.system, prompt,
                                    lambda text: tell(heard.put_nowait, (self, text)), who.stop, who.limit,
                                    lambda sock: setattr(self, "sock", sock), lambda: tell(heard.put_nowait, (self, self.TAKEN)), hurried=who.hurried)
            tell(heard.put_nowait, (self, self.END))  # the way the words went: a quick thread is done before they are in line
        except Exception as exc:  # noqa: BLE001 - whatever ends a model, the next one has to know
            tell(heard.put_nowait, (self, exc))
        finally:
            self.give_way()

    def _never_began(self, _task: asyncio.Task) -> None:
        if not self.begun:
            gate(self.model).withdraw(self.who, self.turn)

    def give_way(self) -> None:
        if self.place:
            self.place.leave(self.who)
            self.place = None

    def close(self) -> None:
        self.task.cancel()
        if self.sock:
            try:
                self.sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass  # already closed


def passing_over(chain: list[str], who) -> int:
    """Whose turn it is in `chain`, by its place there: the first, but one that only stands in is passed over while `who` would have to
    wait for a place at its provider and a later one, not in trouble, has one free. The chosen model is waited for."""
    if chain[0] == who.model or gate(chain[0]).lets_in(who):
        return 0
    now = time.monotonic()
    return next((n for n, model in enumerate(chain) if _resting.get(model, 0) <= now and gate(model).lets_in(who)), 0)


async def speak(who):
    """Yields what a model says to `who` (model, system, prompt(), rank, stop, limit, eager). None means: another model has taken
    over and starts anew from who.prompt(). Whoever is passed over for want of a place stays in the line and may be asked later."""
    heard: asyncio.Queue = asyncio.Queue()
    chain = line_up(who.model)
    voices: list[_Voice] = []
    speaking: _Voice | None = None
    patience: float | None = None  # nobody is late before his turn has come
    eager = who.eager

    def call_next(why: Exception | None = None) -> None:
        if chain:
            voices.append(_Voice(chain.pop(passing_over(chain, who)), who, who.prompt(), heard))
        elif not voices:
            raise why or TimeoutError("no model answers")

    call_next()
    try:
        while True:
            try:
                async with asyncio.timeout(UNHURRIED_S if patience and who.rank == AHEAD else patience):
                    voice, what = await heard.get()
            except TimeoutError:
                if who.stop.is_set():
                    return
                if patience == EAGER_S:  # it reasons; the same model asked once more often does not, and whoever speaks first wins
                    voices.append(_Voice(voices[-1].model, who, who.prompt(), heard))
                    eager, patience = False, THINK_S
                    continue
                if speaking:  # gone in the middle of a sentence
                    rest(speaking.model, "fell silent")
                    speaking.close()
                    voices.remove(speaking)
                    speaking = None
                    yield None
                elif not chain:
                    raise TimeoutError("no model answers") from None
                else:
                    if patience == ANSWER_S:
                        rest(voices[-1].model, "does not take the call")
                    for silent in voices:  # their rival may be of the same provider and must not stand in line behind them
                        silent.give_way()
                patience = None
                call_next()  # if the first one is only slow, whoever speaks first wins
                continue
            if voice not in voices:
                continue
            if what is _Voice.SENT:
                patience = ANSWER_S
            elif what is _Voice.TAKEN:
                patience = EAGER_S if eager and len(voices) == 1 else THINK_S
            elif what is _Voice.END:
                return
            elif isinstance(what, Declined):
                raise what
            elif isinstance(what, Exception):
                if who.stop.is_set():
                    return
                rest(voice.model, what)
                voices.remove(voice)
                if voice is speaking:
                    speaking = None
                    yield None
                if not voices:
                    patience = None
                    call_next(what)
            else:
                if speaking is None:
                    speaking, who.spoken_by, patience = voice, voice.model, SILENCE_S
                    for other in voices:
                        if other is not voice:
                            other.close()
                    voices[:] = [voice]
                yield what
    finally:
        for v in voices:
            v.close()
