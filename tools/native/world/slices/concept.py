"""S9, the old side: stage/song_concept.py, asked as performance.py and director.cover ask it. The model, the web, yt-dlp, the
song library and the pictures are real on both sides. The finder's part (small pictures, pictures of the web, the question to the
eyes, the numbered sheet, the twins) and the choice of the hand are made up the same way on both sides (velody-world-door
concept.rs): the finder has its own judge, and the hand is the directing's."""

import asyncio
import hashlib
import json
import logging
import os
import shutil
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.parse import quote_plus

PORTS = [80, 443, 10100]
MODULES = ["song_concept", "song_library", "song_styles", "common"]
logging.disable(logging.CRITICAL)

sys.path.insert(0, str(Path(sys.path[0]) / "stage"))
import finder  # noqa: E402
from PIL import Image  # noqa: E402
import song_concept  # noqa: E402
import song_library  # noqa: E402
import song_styles  # noqa: E402

HOME = Path(os.environ["HOME"])
DATA = HOME / ".local/share/velody/stage"

# The loop and the pools live across the calls of a case: the worker must not wait for their threads after each call.
_enumerate = threading.enumerate
threading.enumerate = lambda: [threading.current_thread()]


class Pool(ThreadPoolExecutor):
    """A pool that says whether anything runs in it."""

    def __init__(self, n):
        super().__init__(n, "pool")
        self.live, self.guard = 0, threading.Lock()

    def submit(self, fn, *args, **kwargs):
        with self.guard:
            self.live += 1
        future = super().submit(fn, *args, **kwargs)
        future.add_done_callback(self.done)
        return future

    def done(self, _):
        with self.guard:
            self.live -= 1


def digest(picture):
    return f"{picture.width}x{picture.height}:{hashlib.sha256(picture.convert('RGB').tobytes()).hexdigest()[:16]}"


def small(url):
    try:
        return finder.opened(finder.fetch(url, 2.5, 8_000_000)).convert("RGB")
    except Exception:  # noqa: BLE001 - no candidate
        return None


def web(name, query=""):
    found = json.loads(
        finder.fetch(
            f"https://web.test/web?name={quote_plus(name)}&query={quote_plus(query)}",
            5.0,
            1_000_000,
        )
    )
    if not isinstance(found, list):
        raise TypeError("no list")
    return found


def ask(question, picture=None, patience=5):
    if picture is None:
        raise TypeError("missing picture sheet")
    sha = hashlib.sha256(picture).hexdigest()[:16]
    return json.loads(
        finder.fetch(
            f"https://eyes.test/ask?q={quote_plus(question)}&picture={sha}",
            patience,
            1_000_000,
        )
    )


def sheet(pictures, columns, cell):
    return f"SHEET {columns} {cell} {' '.join(digest(p) for p in pictures)}".encode()


def choose(genre, song, looks):
    want, against = song_styles.wished(looks)
    row = [
        n
        for n in (
            song_styles.ARTWORK,
            *song_styles.GENRES.get(genre, song_styles.GENRES[song_styles.OTHER]),
        )
        if n not in against
    ]
    return want or (row[0] if row else song_styles.ARTWORK)


finder.small, finder.web, finder.ask, finder.sheet = small, web, ask, sheet
finder.arrived = lambda coming, patience=1.6: [f.result() for f in coming]
finder.twins = lambda one, other: digest(one) == digest(other)
finder.helpers = ThreadPoolExecutor(48)
song_styles.choose = choose

state = None


class State:
    def __init__(self):
        DATA.mkdir(parents=True, exist_ok=True)
        song_concept.KEPT = DATA / "heard"
        song_library.DATABASE = DATA.parent / "stage-library.sqlite3"
        song_concept._sleeves.clear()
        self.shelves = Pool(3)
        song_concept._shelves = self.shelves
        self.pool = Pool(8)
        self.loop = asyncio.new_event_loop()
        self.loop.set_default_executor(self.pool)
        threading.Thread(target=self.loop.run_forever, daemon=True).start()
        self.plays, self.covers = [], []

    def here(self, work, *args):
        """Runs ``work`` on the loop, as the stage does."""

        async def run():
            return work(*args)

        return asyncio.run_coroutine_threadsafe(run(), self.loop).result(60)

    def on_loop(self, coroutine):
        return asyncio.run_coroutine_threadsafe(coroutine, self.loop).result(60)

    def settle(self):
        while True:
            tasks = self.here(lambda: len(asyncio.all_tasks()) - 1)
            busy = self.pool.live or self.shelves.live or any(t.name.startswith("concept") for t in _enumerate())
            if not tasks and not busy:
                return
            time.sleep(0.02)


def reset():
    global state
    if state:
        state.loop.call_soon_threadsafe(state.loop.stop)
    state = State()


def shown(look):
    concept = look.concept
    found = concept.found
    if found is not None:
        ends = [(int(t * 1000 + 0.5) / 1000, digest(p)) for t, p in (found.stills[0], found.stills[-1])] if found.stills else [None, None]
        found = {
            "report": found.report(),
            "video": found.video,
            "official": found.official,
            "frames": [digest(f) for f in found.frames],
            "texts": found.texts,
            "stills": len(found.stills),
            "ends": ends,
            "length": float(found.length),
            "pictures": [
                (
                    p.kind,
                    p.caption,
                    p.source,
                    p.released,
                    p.entry or None,
                    digest(p.picture),
                )
                for p in found.pictures
            ],
        }
    return {
        "covered": concept.covered.is_set(),
        "seen": concept.seen.is_set(),
        "known": concept.known.is_set(),
        "done": concept.task.done(),
        "sheet": dict(sorted(concept.sheet.items())),
        "sleeve": concept.sleeve,
        "found": found,
    }


def until(state: State, event, limit):
    async def wait():
        try:
            await asyncio.wait_for(event.wait(), limit)
        except TimeoutError:
            return False
        return True

    return state.on_loop(wait())


def name_of(job):
    file = job.result(60)
    return file and file.name


def call(name, args, kwargs):
    if state is None:
        raise RuntimeError("the case has not been reset")
    plays = state.plays
    if name in ("look", "look_and_cancel"):
        track = dict(args[0])

        def begin():
            look = song_concept.Look(track, args[1], list(args[2]))
            if name == "look_and_cancel":  # before its task has had a turn
                look.concept.task.cancel()
            return look

        plays.append((state.here(begin), track))
        return len(plays) - 1
    if name == "state":
        return state.here(shown, plays[args[0]][0])
    if name == "wait":
        return time.sleep(args[0])
    if name == "until":
        return until(state, getattr(plays[args[0]][0].concept, args[1]), args[2])
    if name == "cancel":
        state.here(plays[args[0]][0].concept.task.cancel)
        time.sleep(0.02)
        return None
    if name == "set":
        return state.here(plays[args[0]][1].__setitem__, args[1], args[2])
    if name == "genre":
        return state.here(plays[args[0]][0].genre)
    if name == "sheet":
        return dict(sorted(state.here(plays[args[0]][0].sheet).items()))
    if name == "restyle":
        return state.here(plays[args[0]][0].restyle, list(args[1]))
    if name == "course":
        found = plays[args[4]][0].concept.found if args[4] is not None else None
        return song_concept.course(args[0], args[1], args[2], args[3], found)
    if name == "cover":
        return name_of(song_concept.coming_sleeve({"title": args[0], "artist": args[1]}))
    if name == "ask_cover":
        state.covers.append(song_concept.coming_sleeve({"title": args[0], "artist": args[1]}))
        return None
    if name == "covers":
        jobs, state.covers = state.covers, []
        out = []
        for job in jobs:
            try:
                out.append(name_of(job))
            except OSError, ValueError, TypeError, KeyError:
                out.append("failed")
        return out
    if name == "forget":
        return shutil.rmtree(song_concept.KEPT)
    if name == "release":
        kept = song_library.release(args[0])
        return kept and (
            {k: v for k, v in kept.items() if k != "image"},
            hashlib.sha256(kept["image"]).hexdigest()[:16],
        )
    if name == "pictures":  # the PNG files by their pixels, then taken away: how they are packed is each zlib's own
        out = []
        for file in sorted(song_concept.KEPT.glob("*.png")):
            with Image.open(file) as picture:
                out.append((file.name, picture.mode, digest(picture)))
            file.unlink()
        return out
    if name == "drop_library":
        there = song_library.DATABASE.exists()
        song_library.DATABASE.unlink(missing_ok=True)
        return there
    if name == "settle":
        return state.settle()
    raise LookupError(name)


def said(error):
    return {"raises": "failed"}
