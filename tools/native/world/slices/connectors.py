"""O7, the old side: connectors.py as the gateway calls it, agent_secrets.py as agent_reach calls it, and scripture.py with its
Bible. The connector of his Claude account and what he lets be read (means) are scripted; Microsoft is the made-up one."""

import base64
import importlib
import importlib.util
import json
import sys
import secrets
import types
from pathlib import Path

import agent_reach
import company_read
import microsoft
import means
import company
import connectors
import scripture
import agent_secrets

PORTS = [80, 443]
MODULES = ["connectors", "agent_secrets", "scripture"]
kept, decided, reads, calls = {}, {}, {}, []

_setup = importlib.util.spec_from_file_location("made_up", Path(__file__).with_name("made_up.py"))
if _setup is None or _setup.loader is None:
    sys.exit("no made_up.py")
made_up = importlib.util.module_from_spec(_setup)
_setup.loader.exec_module(made_up)


def reset():
    made_up.reset()
    for module in (agent_reach, company_read, microsoft, means, company, connectors, scripture, agent_secrets):
        importlib.reload(module)
    counted = [0]

    def token_urlsafe(n=32):
        counted[0] += 1
        return base64.urlsafe_b64encode(bytes([counted[0] % 256]) * n).rstrip(b"=").decode()

    microsoft.secrets = types.SimpleNamespace(token_urlsafe=token_urlsafe, token_hex=secrets.token_hex)
    for one in (kept, decided, reads):
        one.clear()
    calls.clear()
    kept.update(state="", there=False)
    company_read.state = lambda of=company_read.SERVER: {key: value for key, value in kept.items() if key != "there"}
    company_read.there = lambda of=company_read.SERVER: kept.get("there", False)
    company_read.look = lambda of=company_read.SERVER, again=False: calls.append(["look", again])
    means.reads_company = lambda name="calendar": reads.get(name, False)
    means.allow = lambda name, on: (calls.append(["allow", name, on]), decided.__setitem__(name, on))
    means.asked_before = lambda name: name in decided


def fixture(path):
    path = Path(path)
    if path.is_absolute() or ".." in path.parts:
        raise ValueError("file outside the case")
    return Path.home() / path


def call(name, args, kwargs):
    done, value = made_up.call(name, args)
    if done:
        return value
    got = _call(name, args)
    made_up.lines.append(json.dumps(got, ensure_ascii=False, default=str))
    return got


def _call(name, args):
    if name == "put":
        path = fixture(args[0])
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(base64.b64decode(args[1]))
        return None
    if name == "fill":  # a big file without its bytes in the case
        if not 0 <= args[1] <= 4 << 20:
            raise ValueError("invalid fixture size")
        path = fixture(args[0])
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(b"x" * args[1] + base64.b64decode(args[2]))
        return None
    if name == "claude":
        kept.clear()
        kept.update(args[0])
        return None
    if name == "decided":
        decided.update(args[0])
        return None
    if name == "reads":
        reads.update(args[0])
        return None
    if name == "calls":
        had = list(calls)
        calls.clear()
        return had
    if name == "connectors.cards":
        return connectors.cards(args[0])
    if name == "connectors.answer":
        return list(connectors.answer(*args))
    if name == "secrets.has":
        with fixture(args[0]).open("rb") as source:
            return agent_secrets.has_secret(source, args[1])
    if name == "scripture.passages":
        return [[one.book, one.chapter, one.first, one.last, one.name, scripture.verses(one)] for one in scripture.passages(args[0])]
    raise KeyError(name)


def said(error):
    made_up.lines.append(str(error))
    return {"raises": type(error).__name__}
