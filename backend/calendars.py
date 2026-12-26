"""Both of his calendars, the company's and his own at Google, as entries an agent may name again: reading them is as it was, and an entry is put in,
moved or taken out only through a frozen proposal that he has pressed for (``agent_acts``), by one run of Claude Code per thing (``company_read``).

The marks by which the agent names an entry (``c1``, ``g2``) live here, in the memory of the one process that reads for the job, and go when it goes.
Of an entry that is not for everybody only its time is told, here as everywhere; and nothing that was read is written down."""

from __future__ import annotations

import re
from datetime import date, datetime, time, timedelta
from itertools import count

import company
import company_calendar as cc
import company_read as cr
from agent_reach import Refused

HERE = cr.HERE
ZONE = "Asia/Seoul"
COMPANY, OWN = "company", "google"
TITLE = {COMPANY: "회사 일정", OWN: "구글 일정"}
AT = re.compile(r"\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2})?(?:\.\d{1,7})?(?:Z|[+-]\d{2}:?\d{2})?)?")
LONGEST = timedelta(days=60)  # an entry longer than this is nobody's meeting
LATER = timedelta(days=370)
_marks: dict[str, dict] = {}  # what a mark names: the account, the entry as it stood when the job read it
_n = {COMPANY: count(1), OWN: count(1)}


def readable(name: str) -> bool:
    """Whether this calendar of his is connected now: the company's by either of its ways, his own only through Claude."""
    if name == COMPANY:
        return company.way("calendar") is not None
    cr.look(cr.GOOGLE)  # never looked at, or he may have connected it again since; ``look`` itself lets a failure rest
    return cr.there(cr.GOOGLE)


# ------------------------------------------------------------------- reading


def entries(name: str, first: date, last: date, words: str = "") -> dict:
    """What stands on these days, as the agent asks for it: each entry under the mark that names it again, and nothing that may not be told."""
    events = _raw(name, *cc.edges([first, last]))
    raws = {str(event.get("id")): event for event in events}
    days = cc.entries(events, first, last, words, keys=True)["days"]
    for day in days:
        for told in day["events"]:
            if key := told.get("id"):  # one without a key of its account cannot be named again
                told["id"] = _mark(name, key, raws.get(key, {}))
    return {"days": days}


def busy(name: str, first: datetime, last: datetime, keep: str = "") -> list[dict]:
    """What stands in the way then, told as it may be told; the entry itself out, when it is the one being moved."""
    events = [event for event in _raw(name, first, last) if str(event.get("id")) != keep]
    days = cc.on_days(cc._spans_of(events), [first.date()], datetime.now(HERE).replace(tzinfo=None))["days"]
    return [event for day in days for event in day["events"]]


def _raw(name: str, first: datetime, last: datetime) -> list[dict]:
    """The entries of one of his calendars that touch this time, every one as its account gives it."""
    if name == COMPANY:
        return company.events(first, last)
    about, pages = {"startTime": _go(first), "endTime": _go(last), "pageSize": 100}, []
    for _ in range(cr.PAGES):
        (parts,) = cr.ask(cr.OF_GOOGLE + "list_events", [about])
        page = next((part for part in parts if isinstance(part.get("events"), list)), {})
        pages += [_own(event) for event in page.get("events") or () if event.get("status") != "cancelled"]
        if not (about := {**about, "pageToken": page.get("nextPageToken") or ""}).get("pageToken"):
            return pages
    return pages


def _own(event: dict) -> dict:
    """One entry of Google as its account gives it, in the names of the company's: the times as they are on this clock."""
    def at(key):
        one = event.get(key) or {}
        if "date" in one:  # a whole day, from one midnight to the next
            return {"dateTime": f"{one['date']}T00:00:00.0000000", "timeZone": ZONE, "ianaTimeZone": ZONE}
        try:
            said = datetime.fromisoformat(str(one.get("dateTime", "")).replace("Z", "+00:00"))
            here = said.astimezone(HERE) if said.tzinfo else said.replace(tzinfo=HERE)
        except ValueError:
            return {}
        return {"dateTime": f"{here:%Y-%m-%dT%H:%M:%S}", "timeZone": ZONE, "ianaTimeZone": ZONE}

    return {"id": str(event.get("id") or ""), "subject": str(event.get("summary") or ""), "start": at("start"), "end": at("end"),
            "location": str(event.get("location") or ""), "isAllDay": "date" in (event.get("start") or {}),
            "isCancelled": event.get("status") == "cancelled", "private": event.get("visibility") in ("private", "confidential"),
            "isOrganizer": bool((event.get("organizer") or {}).get("self")),
            "attendees": [one for one in event.get("attendees") or () if not one.get("self")],
            "recurring": bool(event.get("recurringEventId"))}


def told(event: dict) -> str:
    """What may be said of an entry: of one that is not for everybody, only that it is not."""
    if event.get("private") is not False:
        return cc.PRIVATE
    return cc._plain(str(event.get("subject") or ""), cc.TITLE_CHARS) or cc.UNTITLED


def at_of(event: dict, key: str) -> datetime | None:
    """When an entry as it was read begins or ends, as it is on this clock; None when it cannot be read."""
    try:
        said = datetime.fromisoformat(str((event.get(key) or {}).get("dateTime", "")).replace("Z", "+00:00"))
    except (ValueError, AttributeError):
        return None
    return (said.astimezone(HERE) if said.tzinfo else said.replace(tzinfo=HERE)).replace(tzinfo=None)


# ------------------------------------------------------------------- what the agent writes


def when(value, what: str) -> datetime:
    """A time of an entry as the agent has written it, as it is on this clock: 2026-12-25T15:00, with an offset or without."""
    said = str(value or "").strip()
    if not AT.fullmatch(said):
        raise Refused(f"{what}: 2026-12-25T15:00 꼴의 시각으로 적는다. {said[:40]}는 시각이 아니다" if said else f"{what}: 시각이 적혀 있지 않다")
    try:
        at = datetime.fromisoformat(said.replace(" ", "T").replace("Z", "+00:00"))
    except ValueError:
        raise Refused(f"{what}: 시각을 읽을 수 없다") from None
    return (at.astimezone(HERE) if at.tzinfo else at.replace(tzinfo=HERE)).replace(tzinfo=None, second=0, microsecond=0)


def span(given: dict, what: str, whole: bool | None = None) -> tuple[datetime, datetime, bool]:
    """The start and the end of an entry as the agent has written them, and whether it is for a whole day; ``Refused`` says what is wrong with them."""
    begins, ends = when(given.get("start"), f"{what}의 시작"), when(given.get("end"), f"{what}의 끝")
    if whole is None:  # not said: two bare dates are a whole day, and nothing else is
        whole = "T" not in str(given.get("start") or "").upper() and "T" not in str(given.get("end") or "").upper()
    if whole:
        begins, ends = begins.replace(hour=0, minute=0), ends.replace(hour=0, minute=0)
        if begins.time() != ends.time() != time() or ends <= begins:
            raise Refused(f"{what}: 하루 종일인 일정의 시작과 끝은 날짜의 0시이고, 끝은 마지막 날의 다음 날이다")
    if not begins < ends:
        raise Refused(f"{what}: 끝이 시작보다 뒤여야 한다")
    if ends - begins > LONGEST:
        raise Refused(f"{what}: {LONGEST.days}일가까운 일정은 하나가 아니다. 나눠서 적는다")
    return begins, ends, whole


def told_at(begins: datetime, ends: datetime, whole: bool = False) -> str:
    """When an entry is, as it is said here: 12월 25일(목) 오후 3시부터 4시까지, or 12월 25일부터 12월 27일까지 하루 종일."""
    def said(at):
        return f"{at.month}월 {at.day}일({'월화수목금토일'[at.weekday()]})"

    if whole:
        return said(begins) + (f"부터 {ends - timedelta(days=1):%m월 %d일}까지" if (ends - begins).days > 1 else "") + " 하루 종일"
    out = said(begins) + " " + cc._spoken(begins)
    if begins.date() != ends.date():
        return out + f"부터 {said(ends)} {cc._spoken(ends)}까지"
    return out + (f"부터 {cc._spoken(ends)}까지" if ends.time() != time() else "")


def stamp(at: datetime) -> str:
    """A time as it goes into a frozen proposal, and back out of one."""
    return f"{at:%Y-%m-%dT%H:%M}"


# ------------------------------------------------------------------- changing


def put(name: str, what: dict) -> None:
    """An entry into one of his calendars: one run, with the input that was frozen. The connectors answer a write in words; an error says it is not done."""
    begins, ends = when(what["start"], "시작"), when(what["end"], "끝")
    if name == COMPANY:
        given = {"subject": what["title"], "start": _ms(begins), "end": _ms(ends), **({"location": what["place"]} if what.get("place") else {})}
        if what.get("whole"):
            given["isAllDay"] = True
        cr.ask(cr.OF_SERVER + cr.PUT, [given])
        return
    given = {"summary": what["title"], "startTime": _go(begins), "endTime": _go(ends), "timeZone": ZONE, **({"location": what["place"]} if what.get("place") else {})}
    if what.get("whole"):
        given["allDay"] = True
    cr.ask(cr.OF_GOOGLE + "create_event", [given])


def change(name: str, key: str, changes: dict) -> None:
    """What was frozen changed in an entry of his, by the key its account knows it by."""
    if name == COMPANY:
        given = {"eventId": key, **({"subject": changes["title"]} if changes.get("title") else {}), **({"location": changes["place"]} if changes.get("place") else {}),
                 **({"start": _ms(when(changes["start"], "시작"))} if "start" in changes else {}), **({"end": _ms(when(changes["end"], "끝"))} if "end" in changes else {})}
        if "whole" in changes:
            given["isAllDay"] = changes["whole"] is True
        cr.ask(cr.OF_SERVER + cr.MOVE, [given])
        return
    given = {"eventId": key, "timeZone": ZONE, **({"summary": changes["title"]} if changes.get("title") else {}), **({"location": changes["place"]} if changes.get("place") else {}),
             **({"startTime": _go(when(changes["start"], "시작"))} if "start" in changes else {}), **({"endTime": _go(when(changes["end"], "끝"))} if "end" in changes else {})}
    if "whole" in changes:
        given["allDay"] = changes["whole"] is True
    cr.ask(cr.OF_GOOGLE + "update_event", [given])


def rid(name: str, key: str) -> None:
    """An entry out of one of his calendars, by the key its account knows it by."""
    cr.ask(cr.OF_SERVER + cr.RID if name == COMPANY else cr.OF_GOOGLE + "delete_event", [{"eventId": key}])


def _ms(at: datetime) -> dict:
    return {"dateTime": f"{at:%Y-%m-%dT%H:%M:%S}", "timeZone": ZONE}


def _go(at: datetime) -> str:
    return f"{at:%Y-%m-%dT%H:%M:%S}"


# ------------------------------------------------------------------- the marks


def _mark(name: str, key: str, event: dict) -> str:
    """The short name the agent uses for this entry, and what it stands for: kept in memory, and nowhere else."""
    mark = f"{'c' if name == COMPANY else 'g'}{next(_n[name])}"
    _marks[mark] = {"account": name, "id": key, "event": event}
    return mark


def entry(mark) -> dict:
    """What a mark stands for: the account, and the entry as the job read it. ``Refused`` when it names one it was never given."""
    found = _marks.get(str(mark or "").strip())
    if found is None or not found["id"]:
        raise Refused("그 번호의 일정이 없다. calendar_events로 먼저 찾는다")
    return found
