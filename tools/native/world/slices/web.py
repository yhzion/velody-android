"""O1, the old side: what stage/lookup.py and agent_reach.Web ask of the web, called as their callers call them."""

import importlib
import logging
import sys
import urllib.error
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

PORTS = [80, 443]
MODULES = ["lookup", "agent_reach"]
logging.disable(logging.CRITICAL)

sys.path.insert(0, str(Path(sys.path[0]) / "stage"))
import agent_reach  # noqa: E402
import lookup  # noqa: E402

job = None


def reset():
    global job
    importlib.reload(lookup)  # what it remembers, and how long the search is spent
    importlib.reload(agent_reach)
    lookup.SEARCH_ID = "0" * 32  # uuid4 of each process
    job = None


def _words(value):
    """As the Rust types hold it: the words of a page are words. Python passes on whatever stands there."""
    if value is not None and not isinstance(value, str):
        raise TypeError("not a text")
    return value


def _pages(pages):
    return [
        {key: _words(page[key]) for key in ("name", "title", "date", "text")}
        for page in pages
    ]


def _shown(raw: bytes):
    end = lambda part: part.decode("utf-8", "replace")
    return {"len": len(raw), "head": end(raw[:200]), "tail": end(raw[-100:])}


def call(name, args, kwargs):
    global job
    lookup.JOBS, lookup.LEAVES = (
        ThreadPoolExecutor(96),
        ThreadPoolExecutor(32),
    )  # threads that end when their work has
    try:
        if name == "lookup._fetch":
            url, headers, body, patience, stranger = args
            return _shown(lookup._fetch(url, headers or None, body, patience, stranger))
        if name == "lookup.wikipedia":
            page = lookup.wikipedia(*args)
            return page and {
                key: _words(page[key]) for key in ("title", "text", "source", "edited")
            }
        if name == "lookup._search":
            return _pages(lookup._search(*args))
        if name == "lookup._naver":
            shown, links = lookup._naver(*args)
            return [_pages([shown])[0], links]
        if name == "lookup._pages":
            return _pages(lookup._pages(*args))
        if name == "lookup.sources":
            return _pages(lookup.sources(*args))
        if name == "lookup.news":
            return [
                {key: _words(one[key]) for key in ("title", "source", "at")}
                for one in lookup.news(*args)
            ]
        if name == "web.new":
            job = agent_reach.Web(*args)
            return None
        if job is None:  # no call of a job comes before web.new, and no other name is known
            raise LookupError(name)
        if name == "web.search":
            return job.search(*args)
        if name == "web.open":
            return job.open(args[0], Path.home() / "shared")
        if name == "web.little":
            return job.little()
        if name == "web.check":
            return job.check(*args)
        raise LookupError(name)
    finally:
        lookup.JOBS.shutdown(wait=False)
        lookup.LEAVES.shutdown(wait=False)


def said(error):
    """The kinds its callers tell apart: a refusal with its words for the model, the search that is spent or says no, the status of a
    server (429 spends the search), anything else."""
    if isinstance(error, agent_reach.Refused):
        return {"raises": "Refused", "text": str(error)}
    if isinstance(error, urllib.error.HTTPError):
        return {"raises": "HTTPError", "status": error.code}
    if type(error) is RuntimeError and str(error) == "the open search is spent for now":
        return {"raises": "Spent"}
    if type(error) is RuntimeError and str(error).startswith("search refused"):
        return {"raises": "SearchRefused"}
    return {"raises": "failed"}
