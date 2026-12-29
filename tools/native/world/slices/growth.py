"""The nightly reader against a journalctl scripted by the sealed world."""

import importlib

growth = importlib.import_module("growth")  # The judge loads the retired reader from the verified original.

PORTS = []
MODULES = ["growth"]


def reset():
    importlib.reload(growth)


def call(name, args, kwargs):
    if name != "growth.journal":
        raise KeyError(name)
    return growth.journal(*args, **kwargs)


def said(error):
    return {"raises": type(error).__name__}
