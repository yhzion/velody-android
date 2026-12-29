"""S10, the old side: stage/song_space.py (the writing and the chain) and stage/postcard.py, asked as their callers ask them.
The new side is velody-world-door's direction.rs; the two say their answers in the same words.

The textures are not judged: the catalogue answers with what it was asked, and a scene's surfaces are a number."""

import asyncio
import base64
import copy
import hashlib
import io
import logging
import selectors
import sys
from collections.abc import AsyncGenerator
from pathlib import Path

STAGE = Path(sys.path[0]) / "stage"
sys.path.insert(0, str(STAGE))
logging.disable(logging.CRITICAL)

import models  # noqa: E402
import painter  # noqa: E402
from PIL import Image  # noqa: E402
import postcard  # noqa: E402
import song_space  # noqa: E402

PORTS = [80, 443, 10100]
MODULES = ["song_space", "postcard"]
LIBRARY = song_space.tile_index.catalogue


def library(story):
    return f"library of <{story}>"


def reset():
    models._resting.clear()
    models._gates.clear()
    song_space.tile_index.catalogue = library


def said(error):
    if isinstance(error, ValueError) and str(error) == "the landscape is missing":
        return {"raises": "ValueError"}
    return {"raises": "raised"}


def same(value):
    """Normalize numbers and map keys, except that the page stacks forms in their insertion order."""
    if isinstance(value, bool) or value is None:
        return value
    if isinstance(value, (int, float)):
        return float(value)
    if isinstance(value, dict):
        made = {}
        for key, item in sorted(value.items(), key=lambda pair: str(pair[0])):
            if key == "forms" and isinstance(item, dict):
                made[key] = [[str(name), same(form)] for name, form in item.items()]
            else:
                made[str(key)] = same(item)
        return made
    if isinstance(value, (list, tuple)):
        return [same(v) for v in value]
    return value


def numbered(of):
    return {int(k): v for k, v in (of or {}).items()}


def asked_of(spec):
    seen = spec.get("seen")
    if seen and "scenes" in seen:
        seen = {**seen, "scenes": numbered(seen["scenes"])}
    args = (
        spec["about"],
        copy.deepcopy(spec["scenes"]),
        numbered(spec["text"]),
        spec.get("sheet", {}),
        spec.get("ink", ""),
        spec.get("palette", []),
    )
    words = {
        "seen": seen,
        "past": spec.get("past", []),
        "wishes": spec.get("wishes", ""),
        "model": spec["model"],
        "first": spec.get("first", 0),
    }
    return args, words


def item(journey, made):
    return same([journey, made])


def described(spec):
    async def run():
        yields, raised = [], None
        args, words = asked_of(spec)
        try:
            async for journey, made in song_space.described(*args, **words):
                yields.append(item(copy.deepcopy(journey), copy.deepcopy(made)))
        except OSError, ValueError, KeyError, IndexError, TypeError, ZeroDivisionError:
            raised = "raised"
        return {"yields": yields, "raised": raised}

    return asyncio.run(run())


class Virtual(asyncio.SelectorEventLoop):
    """A loop on which waiting takes no time: when nothing is ready, the clock jumps to the next timer."""

    def __init__(self):
        selector = selectors.DefaultSelector()
        super().__init__(selector)
        self.passed = 1000.0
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


def who_of(user, model):
    _, found, after = user.partition("YOUR SCENE, S")
    return f"S{after.partition(',')[0]}" if found and "," in after else model


def course(spec):
    loop = Virtual()
    log, open_ = [], set()
    began = loop.time()
    answers = spec.get("answers", {})

    def add(*what):
        log.append([round(loop.time() - began, 3), *what])

    def ask(system, question, model, stop):
        raise AssertionError("asked on the loop")

    async def scripted(system, user, model, stop):
        who = who_of(user, model)
        add("ask", who, model, system, user)
        step = answers.get(who, [1.0, "fail", "nobody"])

        async def thread():
            await asyncio.sleep(step[0])
            add("answered", who, stop.is_set())
            if step[1] == "fail":
                raise ValueError(f"{step[2]} said nothing")
            return step[2]

        task = asyncio.create_task(thread())
        open_.add(task)
        # whoever asks may leave; the thread goes on
        task.add_done_callback(lambda done: done.cancelled() or done.exception())
        return await asyncio.shield(task)

    async def to_thread(fn, *args):
        if fn is ask:
            return await scripted(*args)
        add("catalogue", *args)
        await asyncio.sleep(spec.get("catalogue", 0.0))
        return fn(*args)

    async def consumer():
        args, words = asked_of(spec)
        stream = song_space.described(*args, ask=ask, **words)
        taken = 0
        try:
            async for journey, made in stream:
                taken += 1
                add("yield", item(copy.deepcopy(journey), copy.deepcopy(made)))
                if spec.get("leave_after") == taken:
                    if not isinstance(stream, AsyncGenerator):
                        raise TypeError("the scene stream cannot be closed")
                    await stream.aclose()
                    return "left"
                # The first is taken at once: the new side writes on when it is taken, not when it is asked again.
                if taken > 1:
                    await asyncio.sleep(spec.get("consumer", 0.0))
        except asyncio.CancelledError:
            return "cancelled"
        except OSError, ValueError, KeyError, IndexError, TypeError, ZeroDivisionError:
            return "raised"
        return "done"

    async def play():
        task = asyncio.create_task(consumer())
        if spec.get("cancel") is not None:
            loop.call_at(began + spec["cancel"], task.cancel)
        add("end", await task)
        # What is still asked ends by itself, and says whether it was told to stop.
        while not all(one.done() for one in open_):
            await asyncio.sleep(1.0)

    real = asyncio.to_thread
    asyncio.to_thread = to_thread
    try:
        asyncio.set_event_loop(loop)
        loop.run_until_complete(play())
    finally:
        asyncio.to_thread = real
        asyncio.set_event_loop(None)
        loop.close()
    return log


def chain(spec):
    track, scenes = spec["track"], copy.deepcopy(spec["scenes"])
    journey, made = song_space.by_rule(track, scenes, spec.get("sheet", {}), spec.get("genre"), numbered(spec["text"]))
    told = journey["scenes"]
    for k, plan in enumerate(made):
        edit = spec.get("edits", {}).get(str(k))
        if edit is None:
            continue
        if k < len(told):
            if "link" in edit:
                told[k]["link"] = edit["link"]
            if edit.get("thing") is not None:
                told[k]["thing"] = edit["thing"]
        if edit.get("stunt") is not None:
            plan["stunt"], plan["accent"] = edit["stunt"], 0.5
        if edit.get("wet") is not None:
            plan["ground"]["wet"] = float(edit["wet"])
        if "rain" in edit:
            plan["atmosphere"] = {"kind": "rain"}
    dressed = [0]

    def dress(scene):
        dressed[0] += 1
        scene.pop("patterns", None)
        floor = scene["matters"].get("floor")
        if floor is not None:
            floor["tile"] = f"dressed {dressed[0]}"

    real, song_space.surfaces.dress = song_space.surfaces.dress, dress
    try:
        coming = list(zip(scenes, told, made))
        kept, out, at = [], [], 0
        for cut in [*spec.get("cuts", []), len(coming) + at + 10**9]:
            step, coming = coming[: max(0, cut - at)], coming[max(0, cut - at) :]
            at += len(step)
            kept = song_space.chain(kept, step)
            out.append(copy.deepcopy(kept))
    finally:
        song_space.surfaces.dress = real
    return same({"steps": out, "again": out[-1]})


def compose(description, night):
    real = painter.ask, painter.named
    painter.named = lambda kind, *what: f"{kind}|{'|'.join(map(str, what))}"
    painter.ask = lambda key, *work, **how: key
    try:
        return postcard.compose(description, night)
    finally:
        painter.ask, painter.named = real


def call(name, args, kwargs):
    if name == "space.words":
        return [song_space.JOURNEY, song_space.SCENE, postcard.BRIEF]
    if name == "space.described":
        return described(args[0])
    if name == "space.course":
        return course(args[0])
    if name == "space.chain":
        return chain(args[0])
    if name == "postcard.compose":
        return compose(*args)
    if name == "postcard.endless":
        with Image.open(io.BytesIO(base64.b64decode(args[0]))) as raw:
            try:
                picture = postcard.endless(raw.convert("RGB"))
            except ValueError as why:
                if str(why).startswith("the landscape has a frame "):
                    return {"framed": True}
                raise
            encoded = io.BytesIO()
            picture.save(encoded, "WEBP", quality=88)
            return {"webp": hashlib.sha256(encoded.getbuffer()).hexdigest()}
    raise AssertionError(name)
