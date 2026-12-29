"""Exercise the stage's vector service caller, including job lifetime and final files."""

import importlib
import logging
import sys
import threading
from pathlib import Path

sys.path.insert(0, str(Path(sys.path[0]) / "stage"))

import vectors  # noqa: E402

PORTS = [8192]
MODULES = ["vectors"]
logging.disable(logging.CRITICAL)
seen = {}


def reset():
    vectors.drawers.shutdown(wait=True)
    importlib.reload(vectors)
    # The judge joins threads created during a call. Pool threads live until the next reset.
    ready = threading.Barrier(4, timeout=10)
    workers = [vectors.drawers.submit(ready.wait) for _ in range(3)]
    ready.wait()
    for worker in workers:
        worker.result(timeout=10)
    vectors.MATERIALS.mkdir(parents=True, exist_ok=True)
    seen.clear()


def call(name, args, kwargs):
    if name == "v.trace":
        return vectors.trace(args[0], tuple(args[1]))
    if name == "v.drawings":
        cue = vectors.order_drawings(args[0])
        seen.update(vectors.drawing)
        return cue
    if name == "v.job":
        return vectors.job(vectors.MATERIALS / args[0]) is not None
    if name == "p.wait":
        job = seen.get(args[0])
        if job is None:
            return "none"
        try:
            job.result(args[1])
        except TimeoutError:
            if not job.done():
                return "waiting"
            raise
        return "made"
    if name == "w.full":
        path = Path.home() / args[0]
        if path.parent != vectors.MATERIALS or path.suffix != ".part":
            raise ValueError("not a temporary drawing")
        path.symlink_to("/dev/full")
        return None
    raise KeyError(name)


def said(error):
    return {"raises": type(error).__name__}
