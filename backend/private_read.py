"""What a job that reads his mail or calendar may ask for, and from which of his accounts: his own at Google (``google_read``, and ``calendars`` for what
stands in his calendar there) and that of his company (``company``). Each account is asked only when he lets it be read; the job is told which account
each thing comes from. What it has read of mail can be moved later (``mails``), and of the calendar changed, only by what was shown to it here.
Anything that does not belong to a way to read reaches neither account, without a word about it: it is refused."""

from __future__ import annotations

import json
import re
from datetime import date, datetime, time, timedelta

import calendars
import company
import company_calendar
from company_read import Unread
import google_read
import mails
from agent_reach import Refused

TOOLS = {"mail_search": ("mail", "company_mail"), "mail_read": ("mail", "company_mail"), "calendar_events": ("calendar", "company")}  # the consent each account needs (``means``)
GOOGLE, COMPANY = "보스의 구글 계정", "회사 마이크로소프트 계정"
CHARS = 60_000  # of each account
DAYS = 62
WHERE = ("inbox", "sent", "all")
_OPERATOR_RE = re.compile(r"(?i)(?<![\w@.])(?:in|is|has|from|to|cc|bcc|subject|label|category|filename|newer(?:_than)?|older(?:_than)?|after|before|received|hasattachments?)\s*[:=<>]")
_WEEKDAYS = ("mon", "tue", "wed", "thu", "fri", "sat", "sun")


def read(tool: str, given: dict, may: list[str]) -> str:
    """The answer for the agent; ``Refused`` when none of the accounts he allows has one."""
    own, his = (consent in may for consent in TOOLS[tool])
    if tool == "mail_search":
        given = search(given)
    elif tool == "calendar_events":
        first, last = span(given)
    elif str(given.get("id") or "").startswith(company.IDS):
        own = False
    else:
        his = False
    told, failed = [], []
    for account, allowed, ask in ((GOOGLE, own, _own), (COMPANY, his, _company)):
        if not allowed:
            continue
        try:
            found = ask(tool, given, (first, last) if tool == "calendar_events" else ())
        except Unread as exc:
            failed.append((account, f"{exc}."))
            continue
        if tool != "calendar_events":
            mails.note(found["mails"] if tool == "mail_search" else [found])
        told.append((account, json.dumps(found, ensure_ascii=False)))
    if not told:
        raise Refused(" ".join(text for _, text in failed) or "보스가 이 계정을 읽도록 허용하지 않았다")
    if not his:
        return told[0][1]
    return "\n\n".join([*(f"[{account}]\n{text[:CHARS]}" for account, text in told), *(f"[{account}] 읽지 못했다: {text}" for account, text in failed)])


def _own(tool: str, given: dict, days: tuple) -> dict:
    if tool == "calendar_events":
        return calendars.entries(calendars.OWN, *days, str(given.get("query") or ""))
    return google_read.mails(given) if tool == "mail_search" else google_read.mail(str(given.get("id") or ""))


def _company(tool: str, given: dict, days: tuple) -> dict:
    if tool == "calendar_events":
        return calendars.entries(calendars.COMPANY, *days, str(given.get("query") or ""))
    return company.mails(given) if tool == "mail_search" else company.mail(given["id"])


def search(given: dict) -> dict:
    """What a search for mail is made of, for both accounts: words that must all stand there, days, and what is left out."""
    asked = {}
    for key in ("words", "from", "to", "subject"):
        text = str(given.get(key) or "")
        if _OPERATOR_RE.search(text):
            raise Refused(f"{key}에는 찾을 말만 쓴다. in:, is:, from:, newer_than: 같은 검색 문법은 쓸 수 없고, from, to, subject, days, after, before, unread, attachments, where로 나누어 적는다")
        terms = (term.strip("-+.'&") for term in re.findall(r"[\w@.+&'-]+", text[:200]))
        asked[key] = [term.lower() if term in ("AND", "OR", "NOT", "NEAR", "AROUND") else term for term in terms if term]
    now = datetime.now(company_calendar.HERE)
    after, before = (_midnight(given[key], key) if given.get(key) else None for key in ("after", "before"))
    days = _number(given, "days", 3650)
    if days is None and not (after or before or any(asked.values())):
        days = 1
    asked |= {"since": max(filter(None, (after, days and now - timedelta(days=days))), default=None), "until": before}
    asked["where"] = str(given.get("where") or "inbox")
    if asked["where"] not in WHERE:
        raise Refused(f"where는 {', '.join(WHERE)} 가운데 하나다")
    return asked | {"unread": given.get("unread") is True, "attachments": given.get("attachments") is True, "max": _number(given, "max", 50) or 20}


def span(given: dict) -> tuple[date, date]:
    """The days from ``from`` to ``to``, both of them included."""
    first = _day(str(given.get("from") or "today"), "from")
    last = _day(str(given.get("to") or "tomorrow"), "to")
    if not first <= last <= first + timedelta(days=DAYS):
        raise Refused(f"to는 from과 같거나 뒤이고, 한 번에 {DAYS}일까지 볼 수 있다")
    return first, last


def _day(said: str, key: str) -> date:
    today, said = datetime.now(company_calendar.HERE).date(), said.strip().lower()
    if said in ("yesterday", "today", "tomorrow"):
        return today + timedelta(days=("yesterday", "today", "tomorrow").index(said) - 1)
    if re.fullmatch(r"(?:mon|tues?|wed(?:nes)?|thu(?:rs?)?|fri|sat(?:ur)?|sun)(?:day)?", said):
        return today + timedelta(days=(_WEEKDAYS.index(said[:3]) - today.weekday()) % 7)
    try:
        at = datetime.fromisoformat(said)
    except ValueError:
        raise Refused(f"{key}는 2026-12-24 같은 날짜나 today, tomorrow, 요일의 영어 이름이다") from None
    return (at.astimezone(company_calendar.HERE) if at.tzinfo else at).date()


def _midnight(said, key: str) -> datetime:
    return datetime.combine(_day(str(said), key), time(), company_calendar.HERE)


def _number(given: dict, key: str, most: int) -> int | None:
    try:
        return min(max(int(given[key]), 1), most) if given.get(key) else None
    except (TypeError, ValueError):
        raise Refused(f"{key}는 수다") from None
