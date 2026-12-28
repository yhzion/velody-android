"""O12, the old side: job_queue.py's wire and outbox and podcast_media.py, against the tree's own velody-queue and a made-up one.
The doing stands in ``queue/ops.py``, which the Rust side starts too while it is judged, to have the old code read what it left."""

import importlib.util
import logging
import sys
from pathlib import Path

import job_queue

PORTS = [80]
MODULES = ["job_queue", "podcast_media"]
BUILDS = [["backend/queue", "velody-queue"]]
logging.disable(logging.CRITICAL)
_spec = importlib.util.spec_from_file_location("queue_ops", Path(__file__).resolve().parent / "queue/ops.py")
if _spec is None or _spec.loader is None:
    sys.exit("no queue/ops.py")
_module = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_module)
_ops = _module.Ops(Path(job_queue.__file__).resolve().parents[1])


def reset():
    _ops.end()


def call(name, args, kwargs):
    if name == "queue.ping":  # the kit holds a slice without a request to its outside server for one that was not asked
        import urllib.request

        with urllib.request.urlopen(urllib.request.Request("http://ping.example/", headers={"User-Agent": "velody/1.0"}), timeout=5) as answer:
            return answer.status
    return _ops.call(name.partition(".")[2], args)


def said(error):
    """Of our own words only the one about the proof is told apart; the kinds its callers catch are one: the line failed."""
    if isinstance(error, job_queue.FAILURES):
        words = str(error)
        return {"raises": "failed", "text": words if words == "queue proof missing or invalid" else ""}
    return {"raises": type(error).__name__}
