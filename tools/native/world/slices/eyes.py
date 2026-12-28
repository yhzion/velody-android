"""S8, the old side: what stage/eyes.py asks of the service of tools/eyes and makes of the answer (the ``try`` of ``look``)."""

import logging
import sys
from pathlib import Path

PORTS = [8132]
MODULES = ["eyes"]
logging.disable(logging.CRITICAL)

sys.path.insert(0, str(Path(sys.path[0]) / "stage"))
import eyes  # noqa: E402


def reset():
    pass  # it keeps nothing


def call(name, args, kwargs):
    jpeg, turn, focal = args
    seen = eyes.ask(jpeg.encode(), turn)
    _held(seen)
    things, lanes = eyes.place(seen, focal)
    return {
        # a whole depth is the same number to the page as its float
        "things": [{**thing, "z": float(thing["z"])} for thing in things],
        "lanes": [[[x, float(z)] for x, z in line] for line in lanes],
        "thumb": seen.get("thumb") or None,
    }


def _number(value):
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise TypeError("not a number")


def _list(value, size=None):
    if not isinstance(value, list) or size is not None and len(value) != size:
        raise TypeError("not such a list")
    return value


def _held(seen):
    """The answer as the Rust types hold it. Python takes whatever stands where a name or a number belongs, and falls over it
    later or hands it to the page, which draws nothing of it; Rust refuses such an answer at once. Both mean: nothing is seen."""
    for value in _list(seen["size"], 2):
        _number(value)
    for found in _list(seen.get("objects") or []):
        if not isinstance(found["kind"], str) or not isinstance(found.get("light", ""), (str, type(None))):
            raise TypeError("not a word")
        _number(found["score"])
        _number(found["depth"])
        for value in _list(found["box"], 4):
            _number(value)
    for line in _list(seen.get("lanes") or []):
        for point in _list(line):
            for value in _list(point, 3):
                _number(value)


def said(error):
    """``look`` catches everything alike: the eyes are away."""
    return {"raises": "away"}
