"""His company calendar, to be read and nothing else: the one Outlook publishes under an address only he knows.

The address lies in a file of this machine that nobody else may read (``ADDRESS``). It is a key: whoever has it reads the calendar. So it is
in no error, no log and no answer. Without the file there is no such calendar, and everything is as if this were not here.

Of an entry only its title, its place and its time are taken. What else stands in an invitation (its text, who comes, how to dial in) was
written by others and is never looked at. Nothing that is read is written down here."""

from __future__ import annotations

import io
import logging
import os
import re
import threading
import time
import urllib.error
import urllib.request
from datetime import date, datetime, timedelta
from pathlib import Path
from urllib.parse import urlsplit
from zoneinfo import ZoneInfo

from dateutil import rrule, tz

from agent_reach import line
from phrases import hour_ko
from weather import day_offsets

log = logging.getLogger("velody.calendar")
ADDRESS = Path(os.environ.get("VELODY_CALENDAR_FILE", Path.home() / ".config" / "velody" / "company-calendar.url"))
HERE = ZoneInfo("Asia/Seoul")
TIMEOUT_S = 6.0
MOST_BYTES = 30 << 20
FRESH_S = 300.0  # it is fetched again after this
RETRY_S = 60.0  # and when that fails, not at every word of his
KEPT_S = 6 * 3600.0  # so long the last copy helps out when the line is down
TITLE_CHARS, PLACE_CHARS = 80, 60
PRIVATE, UNTITLED, WHOLE_DAY = "비공개 일정", "제목 없는 일정", "하루 종일"


class Unread(Exception):
    """It cannot be read now. The text is for the mind and never holds the address."""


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
    """The calendar behind the address. The last copy is kept in memory and nowhere else."""

    def __init__(self, get=fetch, clock=time.monotonic):
        self._get, self._clock = get, clock
        self._lock = threading.Lock()
        self._url, self._at, self._text, self._tried = "", 0.0, "", None

    there = staticmethod(there)

    def warm(self) -> None:
        """He may be about to ask."""
        try:
            self._copy()
        except Unread as exc:
            log.warning("%s", exc)

    def look(self, when: str | None) -> dict:
        text, now = self._copy(), datetime.now(HERE).replace(tzinfo=None)
        return look(text, days_of(when, now.date()), now)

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


def look(text: str, days: list[date], now: datetime) -> dict:
    """What stands on these days, as one set of facts for screen and voice."""
    first, last = datetime.combine(days[0], datetime.min.time()), datetime.combine(days[-1] + timedelta(days=1), datetime.min.time())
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
            spans.append((begins, entry.here(at + entry.lasts), entry))
    found = []
    for day in days:
        opens = datetime.combine(day, datetime.min.time())
        closes, away = opens + timedelta(days=1), (day - now.date()).days
        events = []
        for begins, ends, entry in sorted(spans, key=lambda span: (not span[2].whole, span[0], span[1])):
            if not (begins < closes and ends > opens or begins == ends and opens <= begins < closes):
                continue
            a, z = max(begins, opens), min(ends, closes)
            if entry.whole or (a, z) == (opens, closes):
                when = {"time": WHOLE_DAY, "clock": WHOLE_DAY}
            elif a == z:
                when = {"time": _spoken(a), "clock": f"{a:%H:%M}"}
            else:
                when = {"time": f"{_spoken(a)}부터 {'자정' if z == closes else _spoken(z)}까지", "clock": f"{a:%H:%M}–{'24:00' if z == closes else f'{z:%H:%M}'}"}
            state = {"state": "지났다" if z <= now else "하는 중" if a <= now else "아직 안 했다"} if away == 0 and when["clock"] != WHOLE_DAY else {}
            events.append({**entry.told(), **when, **state})
        found.append({"day": {0: "오늘", 1: "내일", 2: "모레"}.get(away, f"{day.month}월 {day.day}일"), "date": day.isoformat(), "weekday": "월화수목금토일"[day.weekday()] + "요일", "events": events})
    return {"days": found}


def checked(diary: Diary) -> tuple[bool, str]:
    """Whether the address works, for the one who has just put it there. Of the entries it tells only how many there are."""
    if not there():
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
