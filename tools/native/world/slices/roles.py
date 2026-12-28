"""O3, the old side: roles.py and model_choice.py, asked as their callers ask them. The pools are those of ``~/roles.json`` when a
case writes one, else the tree's ``model_roles.json``."""

import importlib
import logging
import urllib.error
from collections.abc import Generator
from http.client import HTTPException, IncompleteRead
from pathlib import Path
from typing import cast

import model_choice
import roles

PORTS = [10100]
MODULES = ["roles", "model_choice"]
logging.disable(logging.CRITICAL)


def reset():
    importlib.reload(model_choice)  # what it has learnt of the models, and the list
    importlib.reload(roles)
    if (own := Path.home() / "roles.json").exists():
        roles.ROLES_PATH = own


def reason(text):
    """An attempt as both sides can say it: our words stay, a library's are named by what happened."""
    model, _, why = text.partition(": ")
    kind = why.partition(": ")[0]
    if why.startswith("network error"):
        why = "network error"
    elif (
        kind
        in (
            "JSONDecodeError",
            "UnicodeDecodeError",
            "AttributeError",
            "TypeError",
            "KeyError",
        )
        or why == "malformed response"
    ):
        why = "unreadable"
    elif kind in ("ConnectionResetError", "RemoteDisconnected"):
        why = "reset"
    elif (
        kind == "IncompleteRead"
        or why == "CutShort: the connection ended before the answer"
    ):
        why = "cut"
    return f"{model}: {why}"


def said(error):
    if isinstance(error, roles.RoleError):
        message = str(error)
        if message.startswith("cannot load model roles"):
            message = "cannot load model roles"
        elif message.startswith("all attempts failed"):
            message = message.partition(": ")[0]
        return {
            "raises": "RoleError",
            "message": message,
            "attempts": [reason(one) for one in error.attempts],
        }
    if isinstance(error, urllib.error.HTTPError):
        return {"raises": "http", "status": error.code}
    if isinstance(error, TimeoutError) or isinstance(
        getattr(error, "reason", None), TimeoutError
    ):
        return {"raises": "timeout"}
    if isinstance(error, urllib.error.URLError):
        return {"raises": "network"}
    if isinstance(error, ConnectionError):
        return {"raises": "reset"}
    if isinstance(error, IncompleteRead):
        return {"raises": "cut"}
    if isinstance(error, ValueError) and str(error).startswith("an empty answer"):
        return {"raises": "empty", "from": str(error).rpartition(" ")[2]}
    if isinstance(
        error,
        (ValueError, KeyError, TypeError, AttributeError, IndexError, HTTPException),
    ):
        return {"raises": "unreadable"}
    return {"raises": "network" if isinstance(error, OSError) else type(error).__name__}


def stream(role, messages, max_tokens, thinks=False, stop_after=None):
    """The reader of an answer: it takes piece by piece and may give up after ``stop_after`` of them."""
    out = {"pieces": [], "served": [], "raised": None}
    reading = roles.stream_role(
        role,
        messages,
        max_tokens,
        thinks=thinks,
        served=lambda model, thought: out["served"].append([model, thought]),
    )
    try:
        for piece in reading:
            out["pieces"].append(piece)
            if stop_after is not None and len(out["pieces"]) >= stop_after:
                break
    except Exception as error:  # noqa: BLE001 - which one is what is compared
        out["raised"] = said(error)
    finally:
        cast("Generator", reading).close()
    return out


def entries(role):
    """One pool as it stands now, every field named."""
    names = ("model", "reasoning_effort", "thinks_with", "finished_thought", "timeout")
    out = [{name: entry.get(name) for name in names} for entry in roles.load_roles().get(role, [])]
    for one in out:
        one["timeout"] = None if one["timeout"] is None else float(one["timeout"])
    return out


def call(name, args, kwargs):
    if name == "roles.call_role":
        result = roles.call_role(*args, **kwargs)
        return {"text": result.text, "model": result.model}
    if name == "roles.stream_role":
        return stream(*args, **kwargs)
    if name == "roles.entries":
        return entries(*args)
    return getattr(model_choice, name.removeprefix("model_choice."))(*args, **kwargs)
