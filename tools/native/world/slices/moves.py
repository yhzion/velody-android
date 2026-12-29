"""S10, second half, the old side: choreo, sing_along, song_styles, song_acting and taste as their callers use them. Models answer
over the real line, or as a script says on a loop whose clock jumps; the listener for tastes is a stand-in on both sides."""

import asyncio
import importlib
import logging
import selectors
import sys
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(1, str(Path(sys.path[0]) / "stage"))  # pyworker put the tree's backend first

import choreo  # noqa: E402
import models  # noqa: E402
import sing_along  # noqa: E402
import song_acting  # noqa: E402
import song_styles  # noqa: E402
import taste  # noqa: E402

PORTS = [10100]
MODULES = ["choreo", "sing_along", "song_styles", "taste"]
logging.disable(logging.CRITICAL)
PALATE = taste.palate
NEVER = 1e5  # far enough, and a float of the loop still tells a moment from the next


def reset():
    importlib.reload(models)  # who rests, and the gates
    importlib.reload(choreo)
    importlib.reload(sing_along)
    importlib.reload(song_styles)
    importlib.reload(song_acting)
    importlib.reload(taste)
    taste.palate = PALATE


def said(error):
    return {"raises": "failed"}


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


def asked(which, args):
    if which == "plan":
        track, sections, text, sheet, beats = args
        return choreo.plan(track, sections, {int(n): words for n, words in text.items()}, sheet, beats)
    track, lines, beats, sheet = args
    return sing_along.choose(track, lines, beats, sheet)


class Script:
    def __init__(self, loop):
        self.loop, self.log, self.began = loop, [], loop.time()

    def add(self, what):
        self.log.append([round(self.loop.time() - self.began, 3), what])

    def cancel_at(self, at, task):
        if at is not None:
            self.loop.call_at(self.began + at, task.cancel)


def run(play):
    """`play(script)` on a clock that jumps; what it noted, in the order it happened."""
    loop = Virtual()
    script = Script(loop)
    try:
        loop.run_until_complete(play(script))
    finally:
        for task in asyncio.all_tasks(loop):
            task.cancel()
        loop.run_until_complete(asyncio.sleep(0))
        loop.close()
    return script.log


def course(spec):
    async def play(script):
        calls, behind = {}, []
        scripts = spec.get("models", {})

        async def stream_model(model, system, user, on_text, stop, max_tokens=14000, opened=None, taken=None, effort=None, hurried=False):
            n = calls.get(model, 0)
            calls[model] = n + 1
            script.add(["call", model, max_tokens, effort, [system, user]])
            all_ = scripts.get(model)
            for step in all_[min(n, len(all_) - 1)] if all_ else []:
                await asyncio.sleep(step[0])
                kind = step[1]
                if kind == "refused":
                    raise models.Refused(500, "no")
                elif kind == "hang":
                    await asyncio.sleep(NEVER)
                elif stop.is_set():
                    script.add(["stopped", model])
                    return
                elif kind == "text":
                    on_text(step[2])
                elif kind == "end":
                    return
                elif kind == "cut":
                    raise ConnectionResetError("cut")
                else:
                    raise ValueError("odd")

        def to_thread(function, *args, **kwargs):  # a thread goes on whoever stops waiting for it
            behind.append(script.loop.create_task(function(*args, **kwargs)))
            return asyncio.shield(behind[-1])

        real = asyncio.to_thread
        models.stream_model, asyncio.to_thread = stream_model, to_thread
        clock = SimpleNamespace(monotonic=script.loop.time)
        choreo.time = sing_along.time = clock
        try:
            task = asyncio.create_task(asked(spec["which"], spec["args"]))
            script.cancel_at(spec.get("cancel"), task)
            await asyncio.wait([task])
            if task.cancelled():
                result = {"got": "cancelled"}
            elif task.exception():
                result = said(task.exception())
            else:
                result = {"got": task.result()}
            script.add(["result", result])
            await asyncio.gather(*behind, return_exceptions=True)
        finally:
            asyncio.to_thread = real

    return run(play)


def taste_course(spec):
    async def play(script):
        track = dict(spec["track"])
        answers, asked_ = spec["palate"], []

        class Tongue:
            async def ask(self, last, patience, **question):
                n = len(asked_)
                asked_.append(question)
                script.add(["ask", question])
                after, answer = answers[min(n, len(answers) - 1)]
                await asyncio.sleep(NEVER if answer == "hang" else after)
                if answer is None or answer == "hang":
                    return
                if not isinstance(answer, dict):
                    raise ValueError("expected a taste reply")
                if "error" in answer:
                    raise RuntimeError(answer["error"])
                yield {"id": n, "took": 0.4, **answer}

        async def beats():
            script.add(["beats asked"])
            found = spec.get("beats")
            await asyncio.sleep(found[0] if found else NEVER)
            script.add(["beats"])
            return dict(found[1])

        taste.palate = Tongue()
        taste.time = SimpleNamespace(monotonic=script.loop.time)
        singing = None if spec.get("singing") is None else asyncio.create_task(asyncio.sleep(spec["singing"]))

        async def consume():
            count = 0
            async for told in taste.of(track, beats, singing):
                script.add(["told", told])
                count += 1
                if spec.get("leave") and count >= spec["leave"]:
                    return
            script.add(["end"])

        task = asyncio.create_task(consume())
        script.cancel_at(spec.get("cancel"), task)
        if spec.get("late"):
            script.loop.call_at(script.began + spec["late"][0], track.update, spec["late"][1])
        await asyncio.wait([task])
        if task.cancelled():
            script.add(["cancelled"])
        elif task.exception():
            script.add(["raised"])
        await asyncio.sleep(3 * NEVER)  # what would still be asked after the end would be a fault

    return run(play)


def styles(plays):
    song_styles.random = SimpleNamespace(choice=lambda row: row[0])
    return [song_styles.choose(genre, song, looks) for genre, song, looks in plays]


def call(name, args, kwargs):
    if name == "moves.by_rule":
        return choreo.by_rule(*args)
    if name == "moves.made":
        return choreo.made(*args)
    if name == "moves.plan":
        return asyncio.run(asked("plan", args))  # it returns when the threads it left have ended
    if name == "moves.choose":
        return asyncio.run(asked("choose", args))
    if name == "moves.styles":
        return styles(*args)
    if name == "moves.genres":  # as song_concept.py writes them into the prompt of a sheet
        return ", ".join(f"{g} ({song_styles.MEANT[g]})" if g in song_styles.MEANT else g for g in song_styles.GENRES)
    if name == "moves.feelings":
        return song_acting.feelings()
    if name == "moves.course":
        return course(*args)
    if name == "moves.taste":
        return taste_course(*args)
    raise KeyError(name)
