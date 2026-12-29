"""O7, the old side: mails.py as agent_acts and private_read call it. The connectors of his Claude account are scripted."""

import importlib
import json

import agent_reach
import company_read
import mails

PORTS = [80, 443]
MODULES = ["mails"]
SCRIPTED = True
script, calls = {}, []


def _next(key):
    answers = script.get(key)
    if not isinstance(answers, list) or not answers:
        raise company_read.Unread(text="nothing is scripted")
    answer = answers.pop(0) if len(answers) > 1 else answers[0]
    if isinstance(answer, dict) and "unread" in answer:
        raise company_read.Unread(answer.get("state", ""), text=answer["unread"], undone=answer.get("undone", False))
    return json.loads(json.dumps(answer))


def reset():
    for module in (agent_reach, company_read, mails):
        importlib.reload(module)
    script.clear()
    calls.clear()
    company_read.ask = lambda tool, inputs: (calls.append(["ask", tool, inputs]), _next("ask"))[1]


def call(name, args, kwargs):
    if name == "connector":
        script.clear()
        script.update(args[0])
        return None
    if name == "calls":
        had = list(calls)
        calls.clear()
        return had
    if name == "mails.note":
        return mails.note(args[0])
    if name == "mails.seen":
        return mails.seen(args[0])
    if name == "mails.movable":
        return mails.movable(*args)
    if name == "mails.move":
        return mails.move(*args)
    if name == "mails.send":
        return mails.send(*args)
    raise KeyError(name)


def said(error):
    if isinstance(error, agent_reach.Refused):
        return {"raises": "Refused", "text": str(error)}
    if isinstance(error, company_read.Unread):
        return {"raises": "Unread", "text": str(error)}
    return {"raises": type(error).__name__}
