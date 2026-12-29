"""Measure the learning catalogue with a case clock and no inter-group pause on either side."""

import importlib
import logging
import sys
import types
from pathlib import Path

sys.path.insert(1, str(Path(sys.path[0]) / "stage"))

import catalog  # noqa: E402

PORTS = [443]
MODULES = ["catalog"]
logging.disable(logging.CRITICAL)


def reset():
    importlib.reload(catalog)
    catalog.KEPT = Path.home() / "catalog.json"
    catalog.PACE_S = 0.0


def call(name, args, kwargs):
    if name == "catalog.members":
        return catalog.members(*args)
    if name != "catalog.wanted":
        raise KeyError(name)
    catalog.time = types.SimpleNamespace(time=lambda: args[0], sleep=lambda _: None)
    return catalog.wanted()


def said(error):
    return {"raises": type(error).__name__}
