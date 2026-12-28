"""O4, the old side: microsoft.py, called as its callers call it. What it takes for chance is counted, as the Rust door counts it."""

import base64
import importlib
import importlib.util
import json
import secrets
import subprocess
import sys
import time
import types
from datetime import datetime
from pathlib import Path

import agent_reach
import company_read
import microsoft

_setup = importlib.util.spec_from_file_location("made_up", Path(__file__).with_name("made_up.py"))
if _setup is None or _setup.loader is None:
    sys.exit("no made_up.py")
made_up = importlib.util.module_from_spec(_setup)
_setup.loader.exec_module(made_up)

PORTS = [80, 443]
MODULES = ["microsoft"]
OTHER = ("import sys, json, datetime\nsys.path.insert(0, sys.argv[1])\nimport microsoft\n"
         "first, last = (datetime.datetime.fromisoformat(at) for at in sys.argv[2:4])\n"
         "print(json.dumps(microsoft.events(first, last), ensure_ascii=False))")


def reset():
    made_up.reset()
    importlib.reload(agent_reach)
    importlib.reload(company_read)
    importlib.reload(microsoft)
    counted = [0]

    def token_urlsafe(n=32):
        counted[0] += 1
        return base64.urlsafe_b64encode(bytes([counted[0] % 256]) * n).rstrip(b"=").decode()

    microsoft.secrets = types.SimpleNamespace(token_urlsafe=token_urlsafe, token_hex=secrets.token_hex)


def asked(one):
    return dict(one, since=one["since"] and datetime.fromisoformat(one["since"]), until=one["until"] and datetime.fromisoformat(one["until"]))


def race(first, last, head_start):
    """Two programs read the calendar at once, on one token file: the one started first is another Python."""
    backend = str(Path(microsoft.__file__).parent)
    other = subprocess.Popen([sys.executable, "-c", OTHER, backend, first, last], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    time.sleep(head_start)
    try:
        mine = {"got": microsoft.events(datetime.fromisoformat(first), datetime.fromisoformat(last))}
    except Exception as error:  # noqa: BLE001 - which one is what is compared
        mine = said(error)
    out, _ = other.communicate()
    return [mine, {"got": json.loads(out or "null")}]


def call(name, args, kwargs):
    done, value = made_up.call(name, args)
    if done:
        return value
    got = _call(name, args)
    made_up.lines.append(json.dumps(got, ensure_ascii=False, default=str))
    return got


def _call(name, args):
    if name == "race":
        return race(*args)
    function = name.split(".", 1)[1]
    if function == "events":
        return microsoft.events(*(datetime.fromisoformat(at) for at in args))
    if function == "mails":
        return microsoft.mails(asked(args[0]))
    got = getattr(microsoft, function)(*args)
    if function == "state" and got not in ("unregistered", "off", "on", "expired", "admin"):
        return "other"  # a word only a hand writes into the file; to every caller it is as any other such word
    return got


def said(error):
    made_up.lines.append(str(error))
    if isinstance(error, microsoft.NotSignedIn):
        return {"raises": "NotSignedIn", "text": error.label}
    for kind in (microsoft.Shut, microsoft.Trouble):
        if isinstance(error, kind):
            return {"raises": kind.__name__, "text": str(error)}
    return {"raises": "failed"}
