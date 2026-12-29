"""O2, the old side: stage/models.py and lookup._said, over the real line or as a script says on a loop whose clock jumps."""

import asyncio
import importlib
import logging
import sys
import threading
from collections.abc import Callable
from http.client import HTTPException
from pathlib import Path
from types import SimpleNamespace
from typing import Any, cast

sys.path.insert(
    1, str(Path(sys.path[0]) / "stage")
)  # pyworker put the tree's backend first

import lookup  # noqa: E402
import models  # noqa: E402

PORTS = [10100]
MODULES = ["models"]
logging.disable(logging.CRITICAL)
USUAL = [[0.53, "taken"], [0.53, "text", "ok"], [0.13, "end"]]


def reset():
    importlib.reload(
        models
    )  # who rests, the gates, and what a script put in the place of the clock


def said(error):
    if isinstance(error, models.Refused):
        return {
            "raises": "refused",
            "status": error.status,
            "retry_after": error.retry_after,
        }
    if isinstance(error, models.Declined):
        return {"raises": "declined"}
    if str(error) == "no model answers":
        return {"raises": "silent"}
    if str(error) == "no language model answered":
        return {"raises": "nobody"}
    if isinstance(error, (OSError, HTTPException)):
        return {"raises": "network"}
    return {"raises": "unreadable"}


class Who:
    def __init__(self, spec):
        self.name, self.model = spec["who"], spec["model"]
        self.system, self.limit = spec.get("system", ""), spec.get("limit", 100)
        self.eager, self.hurried = spec.get("eager", False), spec.get("hurried", False)
        self.rank, self.queued, self.spoken_by, self.heard = (
            spec.get("rank", 0),
            0.0,
            self.model,
            0,
        )
        self.stop = threading.Event()

    def prompt(self):
        return f"{self.name}:{self.heard}"


async def play(spec, log, timed):
    """Several who ask at their own times, with what is done to them meanwhile."""
    loop = asyncio.get_running_loop()
    began = loop.time()

    def add(who, what):
        log.append((round(loop.time() - began, 3), who, what))

    async def until(at):
        await asyncio.sleep(max(0.0, began + at - loop.time()))

    async def stop(who, at):
        await until(at)
        who.stop.set()

    async def promote(who, at):
        await until(at)
        who.rank = 0
        models.promoted()

    async def probe(at, model):
        await until(at)
        add("~", ["line_up", models.line_up(model)])

    async def ask(who, at, cancel):
        await until(at)
        if cancel is not None:
            loop.call_at(began + cancel, cast("asyncio.Task", asyncio.current_task()).cancel)
        ended = None
        try:
            async for text in models.speak(who):
                if text is None:
                    add(who.name, ["anew"])
                    continue
                if not isinstance(text, str):
                    raise TypeError("what reads the words falls over this")
                who.heard += 1
                add(who.name, ["text", text])
        except asyncio.CancelledError:
            ended = "cancelled"
        except Exception as error:  # noqa: BLE001 - which one is what is compared
            ended = said(error)
        add(who.name, ["end", ended, who.spoken_by, round(who.queued, 3) if timed else 0.0])

    running = []
    for one in spec.get("askers", []):
        who = Who(one)
        if one.get("stop") is not None:
            running.append(asyncio.create_task(stop(who, one["stop"])))
        if one.get("promote") is not None:
            running.append(asyncio.create_task(promote(who, one["promote"])))
        running.append(
            asyncio.create_task(ask(who, one.get("at", 0.0), one.get("cancel")))
        )
    for at, model in spec.get("probes", []):
        running.append(asyncio.create_task(probe(at, model)))
    await asyncio.gather(*running)


def told(log, timed):
    log.sort(key=lambda entry: (entry[0] if timed else 0, entry[1]))
    return [[at if timed else 0.0, who, what] for at, who, what in log]


class Virtual(asyncio.SelectorEventLoop):
    """A loop on which waiting takes no time: when nothing is ready, the clock jumps to the next timer."""

    def __init__(self):
        super().__init__()
        self.passed = 1000.0
        selector = vars(self)["_selector"]
        ready = selector.select

        def select(timeout=None):
            events = ready(0)
            if not events:
                if timeout is None:
                    raise RuntimeError("nothing will ever happen")
                self.passed += max(timeout, 0.0)
            return events

        selector.select = select

    def time(self):
        return self.passed


def script(spec):
    loop = Virtual()
    log, calls, began = [], {}, loop.time()
    scripts = spec.get("models", {})

    async def stream_model(
        model,
        system,
        user,
        on_text,
        stop,
        max_tokens=14000,
        opened=None,
        taken=None,
        effort=None,
        hurried=False,
    ):
        who = user.partition(":")[0]
        # Which of the model's calls this is: of all, or of this asker alone, where two that come in the same instant must not
        # depend on which of them came first.
        key = (model, who) if spec.get("own") else model
        n = calls.get(key, 0)
        calls[key] = n + 1
        if spec.get("own"):
            n += int(who[1:])
        log.append((round(loop.time() - began, 3), who, ["call", model, user]))
        all_ = scripts.get(model)
        for step in all_[min(n, len(all_) - 1)] if all_ else USUAL:
            # every call slower than the one before it: two of one script must not end in the same instant
            await asyncio.sleep(step[0] + n / 10)
            kind = step[1]
            if kind == "taken":
                cast("Callable", taken)()
            elif kind == "refused":
                raise models.Refused(step[2], "no", step[3])
            elif kind == "hang":
                await asyncio.sleep(1e7)
            elif stop.is_set():
                return
            elif kind == "text":
                on_text(step[2])
            elif kind == "end":
                return
            elif kind == "cut":
                raise ConnectionResetError("cut")
            elif kind == "declined":
                raise models.Declined(f"{model} declined")
            else:
                raise ValueError("odd")

    async def to_thread(function, *args, **kwargs):
        await function(*args, **kwargs)

    real = asyncio.to_thread
    models.stream_model, models.time = (
        stream_model,
        SimpleNamespace(monotonic=loop.time),
    )
    asyncio.to_thread = to_thread
    try:
        loop.run_until_complete(play(spec, log, True))
    finally:
        asyncio.to_thread = real
        for task in asyncio.all_tasks(loop):
            task.cancel()
        loop.run_until_complete(asyncio.sleep(0))
        loop.close()
        reset()
    return told(log, True)


def stream(model, system, user, max_tokens=100, effort=None, hurried=False):
    pieces, taken, raised = [], [], None
    try:
        models.stream_model(
            model,
            system,
            user,
            pieces.append,
            threading.Event(),
            max_tokens,
            None,
            lambda: taken.append(1),
            effort,
            hurried=hurried,
        )
    except Exception as error:  # noqa: BLE001 - which one is what is compared
        raised = said(error)
    # Every reader of these falls over a piece that is no text.
    odd = next(
        (n for n, piece in enumerate(pieces) if not isinstance(piece, str)), None
    )
    if odd is not None:
        pieces, raised = pieces[:odd], {"raises": "unreadable"}
    return {"pieces": pieces, "taken": len(taken), "raised": raised}


def words(names, system, user, max_tokens, patience=7.0, enough=None):
    lines, raised, text = [], None, None

    def line(fields):
        lines.append(fields)
        return enough is not None and len(lines) >= enough

    try:
        text = lookup._said(
            tuple(names), system, user, max_tokens, line, patience=patience
        )
    except Exception as error:  # noqa: BLE001 - which one is what is compared
        raised = said(error)
    return {"text": text, "lines": lines, "raised": raised}


def call(name, args, kwargs):
    if name == "models.stream":
        return stream(*args)
    if name == "models.complete":
        model, system, user, max_tokens, effort = cast("list[Any]", [*args, None][:5])
        return models.complete(model, system, user, max_tokens, effort)
    if name == "models.line_up":
        return models.line_up(*args)
    if name == "models.together":
        log = []
        asyncio.run(play({"askers": args[0]}, log, False))
        return told(log, False)
    if name == "models.script":
        return script(*args)
    return words(*args)
