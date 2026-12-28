"""O8, the old side: senses.py, as support and recall call it. Sound goes in and vectors come out as the hex of their bytes."""

import logging

import numpy as np

import senses

PORTS = [8131]
MODULES = ["senses"]
logging.disable(logging.CRITICAL)


def reset():
    pass  # it keeps nothing


def _share(value):
    """A share as the Rust type holds it. Python hands on whatever the answer names and falls over it later, when the shares are
    added up; Rust refuses such an answer at once. Both mean: nobody can tell what the place sounds like."""
    if isinstance(value, (int, float)):
        return float(value)
    raise TypeError("no share")


def call(name, args, kwargs):
    if name == "senses.sound":
        found = senses.sound(np.frombuffer(bytes.fromhex(args[0]), "<f4"))
        if not isinstance(found, dict):
            raise TypeError("no shares")
        return {kind: _share(value) for kind, value in found.items()}
    rows = senses.mean(args[0], args[1], args[2])
    return {"rows": len(rows), "vectors": rows.astype("<f4").tobytes().hex()}


def said(error):
    """recall goes on with the letters after ``OSError``, ``ValueError`` and ``KeyError``; anything else fails the search."""
    return {"raises": "letters" if isinstance(error, (OSError, ValueError, KeyError)) else "failed"}
