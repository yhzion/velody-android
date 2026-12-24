"""His company calendar, to be read and nothing else: of his company account (``company.py``), or else the one Outlook publishes under an
address only he knows.

The address lies in a file of this machine that nobody else may read (``ADDRESS``). It is a key: whoever has it reads the calendar. So it is
in no error, no log and no answer. Without the file and without the account there is no such calendar, and everything is as if this were not here.

Of an entry only its title, its place and its time are taken. What else stands in an invitation (its text, who comes, how to dial in) was
written by others and is never looked at. Nothing that is read is written down here."""

from __future__ import annotations

import io
import logging
import math
import os
import re
import threading
import time
import urllib.error
import urllib.request
from datetime import date, datetime, timedelta
from pathlib import Path
from typing import NamedTuple
from urllib.parse import urlsplit
from zoneinfo import ZoneInfo

from dateutil import rrule, tz

import company
import company_read
from agent_reach import line
from phrases import hour_ko
from weather import day_offsets

log = logging.getLogger("velody.calendar")
ADDRESS = Path(os.environ.get("VELODY_CALENDAR_FILE", Path.home() / ".config" / "velody" / "outlook-ics-url"))
HERE = ZoneInfo("Asia/Seoul")
TIMEOUT_S = 6.0
MOST_BYTES = 30 << 20
FRESH_S = 300.0  # it is fetched again after this
RETRY_S = 60.0  # and when that fails, not at every word of his
KEPT_S = 6 * 3600.0  # so long the last copy helps out when the line is down
TITLE_CHARS, PLACE_CHARS = 80, 60
QUICK_S = 60.0  # the calendar of the account is read again after this
AHEAD = 14  # days that are read at once from the account: this week and the next
AGAIN_S = 600.0  # ... and after this when it comes through Claude: every time costs him some of his Claude quota
USABLE_S = 3600.0  # so old a copy may be told while the next one is on its way
PRIVATE, UNTITLED, WHOLE_DAY = "비공개 일정", "제목 없는 일정", "하루 종일"


class Unread(Exception):
    """It cannot be read now. The text is for the mind and never holds the address."""


class Span(NamedTuple):
    """One entry at one time, as it is on this clock. ``told``: what may be told of it."""

    begins: datetime
    ends: datetime
    whole: bool
    told: dict
    key: str = ""  # by which the agent may name this entry again to have it changed: none for one of the published calendar


# ------------------------------------------------------------- the way to it


def there() -> bool:
    return ADDRESS.is_file()


def address() -> str:
    try:
        shared, text = ADDRESS.stat().st_mode & 0o077, ADDRESS.read_text().strip()
    except (OSError, ValueError):
        raise Unread("회사 일정 주소가 든 파일을 읽을 수 없다") from None
    if shared:
        raise Unread("회사 일정 주소가 든 파일을 이 컴퓨터의 다른 사람도 읽을 수 있어서 쓰지 않았다. 파일의 권한을 600으로 바꿔야 한다")
    text = re.sub(r"^webcals?://", "https://", text)
    if not re.fullmatch(r"https://[^\s/]+/\S+|http://127\.0\.0\.1:\d+/\S*", text):
        raise Unread("회사 일정 주소가 https로 시작하는 주소 한 줄이 아니라서 쓰지 않았다")
    return text


class _Straight(urllib.request.HTTPRedirectHandler):
    """It may be led on, but not onto a line others can read."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if urlsplit(newurl).scheme != "https":
            raise OSError("led away from https")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def fetch(url: str) -> str:
    request = urllib.request.Request(url, headers={"User-Agent": "calendar-reader/1.0"})
    with urllib.request.build_opener(_Straight).open(request, timeout=TIMEOUT_S) as response:
        body = response.read(MOST_BYTES + 1)
    if len(body) > MOST_BYTES:
        raise OSError("too large")
    return body.decode("utf-8-sig", "replace")


class Diary:
    """The calendar of the account, or behind the address. The last copy of each is kept in memory and nowhere else."""

    def __init__(self, get=fetch, clock=time.monotonic):
        self._get, self._clock = get, clock
        self._lock, self._reading = threading.Lock(), threading.Lock()
        self._url, self._at, self._text, self._tried = "", 0.0, "", None
        self._near: tuple[float, date, list[Span]] | None = None  # when the account was read, for the days from which day on, and what stands there

    def there(self) -> bool:
        return there() or company.way("calendar") is not None

    def forget(self) -> None:
        """An entry has been put in, moved or taken out: the copy of the account is read again when he next asks."""
        self._near = None

    def warm(self) -> None:
        """He may be about to ask."""
        try:
            company.look()
            if company.way("calendar") is not None:
                self._read()
            elif there():
                self._copy()
        except Unread as exc:
            log.warning("%s", exc)

    def look(self, when: str | None) -> dict:
        now = datetime.now(HERE).replace(tzinfo=None)
        days = days_of(when, now.date())
        if company.way("calendar") is not None:
            try:
                return on_days(self._spans(days, now.date()), days, now)
            except Unread as exc:
                if not there():
                    raise
                log.warning("the published one instead: %s", exc)
        return look(self._copy(), days, now)

    def _spans(self, days: list[date], today: date) -> list[Span]:
        """What the account says of these days. Through Claude that takes seconds: then a copy that is not too old does, and the next one is on its way."""
        if days[0] < today or days[-1] >= today + timedelta(days=AHEAD):
            return _read_days(days)
        if (age := self._age(today)) > USABLE_S:
            self._read()
        elif company.quick():
            try:
                self._read()
            except Unread as exc:
                log.warning("a copy of %.0f minutes ago instead: %s", age / 60, exc)
        elif age > AGAIN_S and not self._reading.locked():
            threading.Thread(target=self.warm, daemon=True).start()
        return self._near[2]

    def _age(self, today: date) -> float:
        return self._clock() - self._near[0] if self._near and self._near[1] >= today - timedelta(days=1) else math.inf

    def _read(self) -> None:
        with self._reading:
            today = datetime.now(HERE).date()
            if self._age(today) > (QUICK_S if company.quick() else AGAIN_S):  # else somebody has just done it
                at = self._clock()
                self._near = at, today, _read_days([today + timedelta(days=n) for n in range(AHEAD + 1)])

    def _copy(self) -> str:
        with self._lock:
            url, now = address(), self._clock()
            if url != self._url:
                self._url, self._text, self._tried = url, "", None
            if self._text and (now - self._at < FRESH_S or self._tried is not None and now - self._tried < RETRY_S and now - self._at < KEPT_S):
                return self._text
            self._tried = now
            try:
                text, why = self._get(url), "회사 일정 주소에서 일정이 아닌 것이 왔다. 주소를 다시 확인해야 한다"
                if "BEGIN:VCALENDAR" in text[:1000]:
                    self._text, self._at, self._tried = text, now, None
                    return text
                log.warning("what came is no calendar")
            except urllib.error.HTTPError as exc:
                log.warning("not fetched: HTTP %d", exc.code)
                why = "회사 일정 주소가 열리지 않는다. 게시가 꺼졌거나 주소가 바뀌었을 수 있다" if exc.code in (401, 403, 404, 410) else "회사 일정에 지금은 닿지 못했다"
            except Exception as exc:  # its words may hold the address
                log.warning("not fetched: %s", type(exc).__name__)
                why = "회사 일정에 지금은 닿지 못했다"
            if self._text and now - self._at < KEPT_S:
                return self._text
        raise Unread(why)


def _read_days(days: list[date]) -> list[Span]:
    try:
        return _spans_of(company.events(*edges(days)))
    except company_read.Unread as exc:
        raise Unread(str(exc)) from None


# ------------------------------------------------------------ what stands in it

_LINE_RE = re.compile(r'([A-Za-z-]+)((?:;[A-Za-z-]+=(?:"[^"]*"|[^";:]*))*):(.*)')
_OFF_RE = re.compile(r"\s*(?:cancell?ed|취소됨|취소)\s*:", re.I)
_LINK_RE = re.compile(r"<?(?:https?://|www\.|mailto:|tel:)\S+|\S+@\S+")
_RULE_RE = re.compile(r"FREQ=(?:DAILY|WEEKLY|MONTHLY|YEARLY)\b")


def days_of(when: str | None, today: date) -> list[date]:
    """The days a spoken period refers to; today when it is none."""
    said = (when or "").replace(" ", "")
    try:
        return [date.fromisoformat(said)]
    except ValueError:
        pass
    if said in ("이번주", "다음주"):
        monday = today - timedelta(today.weekday()) + timedelta(7 * (said == "다음주"))
        return [day for n in range(7) if (day := monday + timedelta(n)) >= today]
    return [today + timedelta(n) for n in day_offsets(when, today)]


def _plain(text: str, limit: int) -> str:
    text = re.sub(r"\\(.)", lambda m: " " if m[1] in "nN" else m[1], text)
    return line(_LINK_RE.sub(" ", text), limit).strip(" ;,|·-")


def _zones(text: str) -> dict:
    """The time zones the calendar brings along, by the names it gives them (Outlook's are those of Windows)."""
    found = {}
    for block in re.findall(r"BEGIN:VTIMEZONE.*?END:VTIMEZONE", text, re.S):
        try:
            own = tz.tzical(io.StringIO(block))
            found.update({name: own.get(name) for name in own.keys()})
        except ValueError:
            continue
    return found


class _Entry:
    """One VEVENT. Times are those of its own zone until ``here`` tells them as they are on this clock."""

    def __init__(self, block: str, zones: dict):
        self.zones, self.fields, self.out = zones, {}, []
        for row in re.sub(r"BEGIN:VALARM.*?END:VALARM", "", block, flags=re.S).splitlines():
            if (found := _LINE_RE.fullmatch(row)) is None:
                continue
            name, about, value = found[1].upper(), dict(part.split("=", 1) for part in re.findall(r';([^=;]+=(?:"[^"]*"|[^";:]*))', found[2])), found[3]
            if name == "EXDATE":
                self.out += [(about, one) for one in value.split(",")]
            else:
                self.fields.setdefault(name, (about, value))
        about, value = self.fields["DTSTART"]
        self.whole = len(value.strip()) == 8
        self.zone = self._zone(about, value)
        self.start = self._own(about, value)
        self.lasts = self._lasts()

    def text(self, name: str) -> str:
        return self.fields.get(name, ({}, ""))[1].strip()

    def _zone(self, about: dict, value: str):
        name = about.get("TZID", "").strip('"')
        if value.strip().endswith("Z"):
            return tz.UTC
        if not name or name in self.zones:
            return self.zones.get(name, HERE)
        try:
            return ZoneInfo(name)
        except (KeyError, ValueError, OSError):
            return HERE  # a name nobody has explained

    def _own(self, about: dict, value: str) -> datetime:
        """A time in this entry's own zone, without it; a day begins at midnight."""
        value = value.strip()
        if len(value) == 8:
            return datetime.strptime(value, "%Y%m%d")
        at, zone = datetime.strptime(value.rstrip("Z"), "%Y%m%dT%H%M%S"), self._zone(about, value)
        return at if zone is self.zone else at.replace(tzinfo=zone).astimezone(self.zone).replace(tzinfo=None)

    def _lasts(self) -> timedelta:
        if "DTEND" in self.fields:
            return max(self._own(*self.fields["DTEND"]) - self.start, timedelta(0))
        if long := re.fullmatch(r"P(?:(\d+)W)?(?:(\d+)D)?(?:T(?:(\d+)H)?(?:(\d+)M)?(?:\d+S)?)?", self.text("DURATION")):
            weeks, days, hours, minutes = (int(part or 0) for part in long.groups())
            return timedelta(weeks=weeks, days=days, hours=hours, minutes=minutes)
        return timedelta(days=self.whole)

    def here(self, at: datetime) -> datetime:
        return at if self.whole else at.replace(tzinfo=self.zone).astimezone(HERE).replace(tzinfo=None)

    def stands_for(self) -> tuple[str, datetime] | None:
        """Which one of a series it takes the place of."""
        return (self.text("UID"), self.here(self._own(*self.fields["RECURRENCE-ID"]))) if "RECURRENCE-ID" in self.fields else None

    def starts(self, first: datetime, last: datetime) -> list[datetime]:
        """When it begins, for all of it that touches the time from ``first`` to ``last``; a day more on both sides, for the zones."""
        rule, after, before = self.text("RRULE").upper(), first - self.lasts - timedelta(days=1), last + timedelta(days=1)
        if not rule:
            return [self.start] if after <= self.start <= before else []
        if not _RULE_RE.search(rule) or re.search(r"BY(?:HOUR|MINUTE|SECOND)=", rule):
            raise ValueError("no such series")
        rule = re.sub(r"UNTIL=(\w+)", lambda m: f"UNTIL={self._until(m[1]):%Y%m%dT%H%M%S}", rule)
        gone = {self._own(about, one) for about, one in self.out}
        return [at for at in rrule.rrulestr(rule, dtstart=self.start).between(after, before, inc=True) if at not in gone]

    def _until(self, value: str) -> datetime:
        return self._own({}, value) + timedelta(days=1, seconds=-1) if len(value) == 8 else self._own({}, value) if value.endswith("Z") else datetime.strptime(value, "%Y%m%dT%H%M%S")

    def told(self) -> dict:
        if self.text("CLASS").upper() in ("PRIVATE", "CONFIDENTIAL"):
            return {"title": PRIVATE}
        place = _plain(self.text("LOCATION"), PLACE_CHARS)
        return {"title": _plain(self.text("SUMMARY"), TITLE_CHARS) or UNTITLED, **({"place": place} if place else {})}


def _read(text: str) -> list[_Entry]:
    text = re.sub(r"\r?\n[ \t]", "", text)
    zones, entries, bad = _zones(text), [], 0
    for block in re.findall(r"BEGIN:VEVENT\r?\n(.*?)END:VEVENT", text, re.S):
        try:
            entries.append(_Entry(block, zones))
        except (KeyError, ValueError, OverflowError):
            bad += 1
    if bad:
        log.warning("%d entries cannot be read", bad)
    return entries


def _spoken(at: datetime) -> str:
    return hour_ko(at.hour) + (f" {at.minute}분" if at.minute else "")


def edges(days: list[date]) -> tuple[datetime, datetime]:
    """When the first of these days begins and the last one ends."""
    return datetime.combine(days[0], datetime.min.time()), datetime.combine(days[-1] + timedelta(days=1), datetime.min.time())


def look(text: str, days: list[date], now: datetime) -> dict:
    """What a published calendar says of these days."""
    first, last = edges(days)
    entries = _read(text)
    instead = {one for entry in entries if (one := entry.stands_for())}
    spans = []
    for entry in entries:
        if entry.text("STATUS").upper() == "CANCELLED" or _OFF_RE.match(entry.text("SUMMARY")):
            continue
        try:
            starts = entry.starts(first, last)
        except (ValueError, OverflowError):
            log.warning("a series cannot be read")
            continue
        for at in starts:
            begins = entry.here(at)
            if entry.stands_for() is None and (entry.text("UID"), begins) in instead:
                continue
            spans.append(Span(begins, entry.here(at + entry.lasts), entry.whole, entry.told()))
    return on_days(spans, days, now)


def _spans_of(events: list[dict]) -> list[Span]:
    """The entries of the account (``company.events``), by the same rule: title, place, time; of one that is not for everybody only the time."""
    spans, bad = [], 0
    for event in events:
        title = event.get("subject") or ""
        if _OFF_RE.match(title):
            continue
        whole = event.get("isAllDay") is True
        try:
            begins, ends = (_here(event[key], whole) for key in ("start", "end"))
        except (KeyError, ValueError, TypeError, OSError):
            bad += 1
            continue
        if event.get("private") is not False:
            told = {"title": PRIVATE}
        else:
            place = _plain(event.get("location") or "", PLACE_CHARS)
            told = {"title": _plain(title, TITLE_CHARS) or UNTITLED, **({"place": place} if place else {})}
        spans.append(Span(begins, ends, whole, told, str(event.get("id") or "")))
    if bad:
        log.warning("%d entries cannot be read", bad)
    return spans


def _here(at: dict, whole: bool) -> datetime:
    """A whole day is that day wherever one is."""
    return datetime.fromisoformat(at["dateTime"]) if whole else company_read.here(at)


def entries(events: list[dict], first: date, last: date, words: str = "", keys: bool = False) -> dict:
    """The entries of the account on these days for the agent; with ``words``, those that show one of them; ``keys``: and the mark each is named by. Days without any are left out."""
    days = on_days(_spans_of(events), [first + timedelta(days=n) for n in range((last - first).days + 1)], datetime.now(HERE).replace(tzinfo=None), keys=keys)["days"]
    asked = words.lower().split()
    for day in days:
        day["events"] = [event for event in day["events"] if not asked or any(word in f"{event['title']} {event.get('place', '')}".lower() for word in asked)]
    return {"days": [day for day in days if day["events"]]}


def on_days(spans: list[Span], days: list[date], now: datetime, keys: bool = False) -> dict:
    """What stands on these days, as one set of facts for screen and voice; ``keys``: and by which mark the agent may name each one again."""
    found = []
    for day in days:
        opens = datetime.combine(day, datetime.min.time())
        closes, away = opens + timedelta(days=1), (day - now.date()).days
        events = []
        for begins, ends, whole, told, key in sorted(spans, key=lambda span: (not span.whole, span.begins, span.ends)):
            if not (begins < closes and ends > opens or begins == ends and opens <= begins < closes):
                continue
            a, z = max(begins, opens), min(ends, closes)
            if whole or (a, z) == (opens, closes):
                when = {"time": WHOLE_DAY, "clock": WHOLE_DAY}
            elif a == z:
                when = {"time": _spoken(a), "clock": f"{a:%H:%M}"}
            else:
                when = {"time": f"{_spoken(a)}부터 {'자정' if z == closes else _spoken(z)}까지", "clock": f"{a:%H:%M}–{'24:00' if z == closes else f'{z:%H:%M}'}"}
            state = {"state": "지났다" if z <= now else "하는 중" if a <= now else "아직 안 했다"} if away == 0 and when["clock"] != WHOLE_DAY else {}
            events.append({**told, **when, **state, **({"id": key} if keys and key else {})})
        found.append({"day": {0: "오늘", 1: "내일", 2: "모레"}.get(away, f"{day.month}월 {day.day}일"), "date": day.isoformat(), "weekday": "월화수목금토일"[day.weekday()] + "요일", "events": events})
    return {"days": found}


def checked(diary: Diary) -> tuple[bool, str]:
    """Whether the address works, for the one who has just put it there. Of the entries it tells only how many there are."""
    if not diary.there():
        return False, f"주소를 넣은 파일이 없습니다: {ADDRESS}"
    try:
        today, week = (sum(len(day["events"]) for day in diary.look(when)["days"]) for when in ("오늘", "이번 주"))
    except Unread as exc:
        return False, f"읽지 못했습니다. {exc}."
    return True, f"회사 일정을 읽었습니다. 오늘 일정 {today}개, 오늘부터 일요일까지 {week}개입니다."


if __name__ == "__main__":
    good, words = checked(Diary())
    print(words)
    raise SystemExit(not good)
