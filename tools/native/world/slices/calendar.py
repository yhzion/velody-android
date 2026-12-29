"""O5, the old side: company.py, company_calendar.py and calendars.py, called as their callers call them. The connectors of his
Claude account (company_read.py) are not of this slice: a case says what they answer, on both sides."""

import importlib
import importlib.util
import json
import sys
import threading
import time
from datetime import date, datetime
from pathlib import Path
from typing import Any

import agent_reach
import company_read
import microsoft
import means
import company
import company_calendar
import calendars

_setup = importlib.util.spec_from_file_location("made_up", Path(__file__).with_name("made_up.py"))
if _setup is None or _setup.loader is None:
    sys.exit("no made_up.py")
made_up = importlib.util.module_from_spec(_setup)
_setup.loader.exec_module(made_up)

PORTS = [80, 443, 8765]
MODULES = ["company", "company_calendar", "calendars"]
script, calls, allowed = {}, [], {}
diary: Any = None


def _next(key):
    answers = script.get(key)
    if not isinstance(answers, list) or not answers:
        raise company_read.Unread(text="nothing is scripted")
    answer = answers.pop(0) if len(answers) > 1 else answers[0]
    if isinstance(answer, dict) and "unread" in answer:
        raise company_read.Unread(state=answer.get("state", ""), text=answer["unread"], undone=answer.get("undone") is True)
    return json.loads(json.dumps(answer))


def reset():
    global diary
    made_up.reset()
    for module in (agent_reach, company_read, microsoft, means, company, company_calendar, calendars):
        importlib.reload(module)
    script.clear()
    calls.clear()
    allowed.clear()
    company_read.there = lambda of=company_read.SERVER: of in script.get("there", [])
    company_read.look = lambda of=company_read.SERVER, again=False: calls.append(["look", of])

    def events(first, last):
        # The one behind, that reads the next copy while the old one is told, races the telling; a real run of Claude takes
        # seconds and loses that race, so the made-up one does too.
        if threading.current_thread() is not threading.main_thread():
            time.sleep(0.05)
        calls.append(["events", first.isoformat(), last.isoformat()])
        return _next("events")

    company_read.events = events
    company_read.mails = lambda asked: (calls.append(["mails", asked["words"]]), _next("mails"))[1]
    company_read.mail = lambda id: (calls.append(["mail", id]), _next("mail"))[1]
    company_read.ask = lambda tool, inputs: (calls.append(["ask", tool, inputs]), _next("ask"))[1]
    means.reads_company = lambda name="calendar": allowed.get(name, False)
    diary = None  # made by the first call that needs it, so that the making is seen among what a case enters


def asked(one):
    return dict(one, since=one["since"] and datetime.fromisoformat(one["since"]), until=one["until"] and datetime.fromisoformat(one["until"]))


def way(module):
    return None if module is None else "microsoft" if module is microsoft else "claude"


def call(name, args, kwargs):
    done, value = made_up.call(name, args)
    if done:
        return value
    got = _call(name, args)
    made_up.lines.append(json.dumps(got, ensure_ascii=False, default=str))
    return got


def _call(name, args):
    if name == "connector":
        script.clear()
        script.update(args[0])
        return None
    if name == "calls":
        had = list(calls)
        calls.clear()
        return had
    module, function = name.split(".")
    when = datetime.fromisoformat
    global diary
    if module == "diary" and diary is None:
        diary = company_calendar.Diary()
    if module == "company":
        if function == "way":
            return way(company.way(args[0]))
        if function == "reads":
            allowed[args[0]] = args[1]
            return company.reads(args[0])
        if function == "consents":
            allowed.update(args[0])
            return company.consents()
        if function == "events":
            return company.events(when(args[0]), when(args[1]))
        if function == "mails":
            return company.mails(asked(args[0]))
        return getattr(company, function)(*args)
    if module == "diary":
        if function == "checked":
            return company_calendar.checked(diary)
        return getattr(diary, function)(*args)
    if function == "entries":
        return calendars.entries(args[0], date.fromisoformat(args[1]), date.fromisoformat(args[2]), args[3])
    if function == "busy":
        return calendars.busy(args[0], when(args[1]), when(args[2]), args[3])
    return getattr(calendars, function)(*args)


def said(error):
    made_up.lines.append(str(error))
    if isinstance(error, microsoft.NotSignedIn):
        return {"raises": "NotSignedIn", "text": error.label}
    for kind in (microsoft.Shut, microsoft.Trouble):
        if isinstance(error, kind):
            return {"raises": kind.__name__, "text": str(error)}
    if isinstance(error, (company_read.Unread, company_calendar.Unread)):
        return {"raises": "Unread", "text": str(error)}
    if isinstance(error, agent_reach.Refused):
        return {"raises": "Refused", "text": str(error)}
    return {"raises": "failed"}
