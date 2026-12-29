"""S16 and S17, the old side: stage/lookup.py as its callers call it. What the other parts of the stage would answer (finder,
painter, solids, maps) is read from the case, in the same words as the Rust door (velody-world-door/src/lookup.rs)."""

import asyncio
import importlib
import logging
import os
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

PORTS = [80, 443, 10100]
MODULES = ["lookup"]
logging.disable(logging.CRITICAL)

sys.path.insert(0, str(Path(sys.path[0]) / "stage"))
import finder  # noqa: E402
import lookup  # noqa: E402
import maps  # noqa: E402
import models  # noqa: E402
import painter  # noqa: E402
import solids  # noqa: E402

says, asked = {}, []
WORK_LOG = Path(os.environ["TMPDIR"]) / "context.db"


def _ask(name, with_):
    asked.append(f"{name} {with_}")
    value = says.get(name)
    time.sleep(says.get(f"{name}_after", 0))
    if value == "fails":
        raise RuntimeError("fails")
    if value == "person":
        raise solids.Person("a person")
    return value


def _json_number(value):
    import json

    return json.dumps(value)


def _photos(en, ko="", n=3, free=True, product=False):
    return [dict(p) for p in _ask("photos", f"{en}|{ko}|{str(free).lower()}{'|product' if product else ''}") or []]


def _cut(photo, patience=4.0):
    cut = _ask("cut", photo)
    return cut if isinstance(cut, str) else f"cut-{photo}"


def _solid(en, ko=""):
    found = _ask("solid", f"{en}|{ko}")
    return found if isinstance(found, dict) else None


def _order(source):
    key = _ask("order", source)
    if key is not None and not isinstance(key, str):
        raise TypeError("not a key")
    return key


def _job(path):
    asked.append(f"making {path.name}")
    return object() if says.get("making") is True else None


def _paint(lat, lon, zoom):
    key = _ask("paint", f"{_json_number(lat)} {_json_number(lon)} {zoom}")
    if not isinstance(key, str):
        raise TypeError("no picture")
    return key


class Pool(ThreadPoolExecutor):
    """Counts what is under way, so that the pool is ended only when nothing more can be handed to it."""

    def __init__(self, size):
        super().__init__(size)
        self.open, self.count = 0, threading.Lock()

    def submit(self, fn, *args, **kwargs):
        with self.count:
            self.open += 1
        job = super().submit(fn, *args, **kwargs)
        job.add_done_callback(self._done)
        return job

    def _done(self, _job):
        with self.count:
            self.open -= 1


def _as_the_client_sends(fetch):
    """Settled here: the Rust client writes braces of an address as %7B and %7D, which no service tells apart; and on a page of
    megabytes without a space the weather's pattern for a warning takes Python minutes, so it reads the head of it alone (a page
    of one letter holds nothing either way)."""

    def fetched(url, *args, **kwargs):
        raw = fetch(url.replace("{", "%7B").replace("}", "%7D"), *args, **kwargs)
        return raw[:5_000] if "current-weather.do" in url and len(raw) > 100_000 else raw

    return fetched


def reset():
    importlib.reload(models)  # who rests, and the places at a provider
    importlib.reload(lookup)  # what it remembers, and how long the search is spent
    lookup.SEARCH_ID = "0" * 32  # uuid4 of each process
    lookup._fetch = _as_the_client_sends(lookup._fetch)
    lookup.WORK_LOG = WORK_LOG
    lookup.MATERIALS.mkdir(parents=True, exist_ok=True)
    finder.photos, finder.solid = _photos, _solid
    painter.cut = _cut
    solids.order, solids.job = _order, _job
    maps.paint = _paint
    says.clear()
    asked.clear()


def _close(*pools):
    while any(pool.open for pool in pools):
        time.sleep(0.02)
    for pool in pools:
        pool.shutdown(wait=False)


async def _collect(args):
    return [part async for part in lookup.look_up_stream(*args)]


def _call(name, args):
    if name == "lookup.stand_ins":
        says.clear()
        says.update(args[0])
        return None
    if name == "lookup.log":
        import sqlite3

        WORK_LOG.unlink(missing_ok=True)
        db = sqlite3.connect(WORK_LOG)
        try:
            # Only the disposable fixture writer skips disk flushes. The product opens its own read connection.
            db.execute("PRAGMA synchronous=OFF")
            db.executescript(args[0])
        finally:
            db.close()
        return None
    if name == "lookup.look_up":
        return lookup.look_up(*args)
    if name == "lookup.stream":
        return asyncio.run(_collect(args[:6]))
    if name == "lookup.named":
        found = lookup.named(*args)
        # Python fills it in the order in which a set of futures gives them: any order; the Rust side's is this one
        return {key: found[key] for key in ("encyclopedia", "encyclopedia_en", "web", "now") if key in found}
    if name == "lookup.money":
        wanted, sums, told, held, broken = args
        elsewhere = []

        def search(query):
            elsewhere.append(query)
            if broken:
                raise RuntimeError("broken")

        out = lookup.money_and_sums(wanted, sums, search, told, held)
        return {"out": out, "elsewhere": elsewhere}
    if name == "lookup.youtube":
        return lookup.youtube(*args)
    if name == "lookup.amounts":
        return sorted(lookup.amounts_in(args[0]))
    if name == "lookup.place_name":
        return lookup.place_name(*args)
    if name == "lookup.find_place":
        return lookup.find_place(*args)
    if name == "lookup.route":
        return lookup.route(*args)
    if name == "lookup.nearby":
        return lookup.nearby(*args)
    if name == "lookup.chart":
        return lookup.chart(*args)
    if name == "lookup.weather":
        return lookup.fetch_weather(*args)
    raise LookupError(f"not asked: {name}")


def call(name, args, kwargs):
    lookup.JOBS, lookup.LEAVES = Pool(96), Pool(32)
    del asked[:]
    try:
        value = _call(name, args)
        return {"value": value, "others": sorted(asked)}
    finally:
        # threads that go on are waited for by the worker; the pools end when their work has
        threading.Thread(target=_close, args=(lookup.JOBS, lookup.LEAVES)).start()


def said(error):
    return {"raises": "LookupError" if type(error) is LookupError else "failed", "others": sorted(asked)}
