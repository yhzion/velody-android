"""The boss's mail at Google, to be read, through the connector of his Claude account (``company_read``). What changes it is in ``mails.py``, on his press;
what stands in his calendar there is read in ``calendars.py``. Nothing that is read is written down here.

A search comes from ``private_read.search``, in fields; ``gmail`` puts it into Google's words."""

from __future__ import annotations

import re
from datetime import datetime

import company_read as cr

LOOKED_IN = {"inbox": "the inbox", "sent": "the sent mails", "all": "all mail but spam and trash"}


def gmail(asked: dict) -> str:
    """The search of ``private_read.search`` as Gmail understands it. Its days are given to the second, so they are the same as at Microsoft."""
    marks = [mark + word for mark, key in (("", "words"), ("from:", "from"), ("to:", "to"), ("subject:", "subject")) for word in asked[key]]
    return " ".join([*marks, *(f"{mark}:{int(asked[key].timestamp())}" for mark, key in (("after", "since"), ("before", "until")) if asked[key]), *(["is:unread"] if asked["unread"] else []),
                     *(["has:attachment"] if asked["attachments"] else []), *({"inbox": ["in:inbox"], "sent": ["in:sent"]}.get(asked["where"], []))])


def mails(asked: dict) -> dict:
    """The threads that fit, the newest first, as ``company_read.mails`` gives its mails."""
    (parts,) = cr.ask(cr.OF_GMAIL + "search_threads", [{"query": gmail(asked), "pageSize": min(asked["max"], 50), "view": "THREAD_VIEW_MINIMAL"}])
    page = next((part for part in parts if "threads" in part), {})
    found = []
    for thread in page.get("threads") or ():
        if not (said := thread.get("messages")):
            continue
        first, last = said[0], said[-1]
        found.append({"id": str(thread.get("id") or ""), "subject": first.get("subject") or "", "from": _who(last), "at": _at(last), "unread": any("UNREAD" in (one.get("labelIds") or ()) for one in said),
                      "begins": " ".join(str(last.get("snippet") or "").split())[:300]})
    return {"mails": found, "more": bool(page.get("nextPageToken")), "looked_in": LOOKED_IN[asked["where"]]}


def mail(id: str) -> dict:
    """One thread: the text of its messages, the newest first, bounded, and of what is attached the names."""
    if not re.fullmatch(r"[0-9A-Za-z]+", id):
        raise cr.Unread(text="그런 메일이 없다", of=cr.GMAIL)
    (parts,) = cr.ask(cr.OF_GMAIL + "get_thread", [{"threadId": id, "messageFormat": "PLAIN_TEXT"}])
    said = next((part["messages"] for part in parts if part.get("messages")), None)
    if not said:
        raise cr.Unread(text="그런 메일이 없다", of=cr.GMAIL)
    last = said[-1]
    text = "\n\n".join(f"{_who(one)} ({_at(one)}):\n{one.get('plaintextBody') or one.get('snippet') or ''}" for one in reversed(said))
    names = [one.get("filename") or "" for part in said for one in part.get("attachments") or ()]
    return {"id": id, "subject": said[0].get("subject") or "", "from": _who(last), "to": list(last.get("toRecipients") or ())[:20], "cc": list(last.get("ccRecipients") or ())[:20], "at": _at(last),
            "text": text[:cr.BODY_CHARS] + (" [...]" if len(text) > cr.BODY_CHARS else ""), **({"attachments": names} if names else {})}


def _who(message: dict) -> str:
    sender = str(message.get("sender") or "")
    name = next((one.get("displayName") for one in message.get("addressDisplayNames") or () if one.get("emailAddress") == sender), "")
    return cr.who(name, sender)


def _at(message: dict) -> str:
    try:
        return f"{datetime.fromisoformat(str(message.get('date') or '').replace('Z', '+00:00')).astimezone(cr.HERE):%Y-%m-%d %H:%M}"
    except ValueError:
        return ""
