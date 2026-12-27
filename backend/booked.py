"""When work he has booked for later is due (#350).

The mind writes what he said of the time as ``{"in","date","end","days","time","until","every"}``; ``read`` makes a spec of it that can be stored, ``next_after``
tells when it is due next, and ``said`` how she names it to him. All times are those of this computer."""

from __future__ import annotations

import math
import re
from datetime import date, datetime, timedelta
from typing import Any

import phrases

LATE_S = 1800.0  # work that could not begin for longer than this after its time is not done any more
MIN_EVERY = 10  # so many minutes lie between two runs of the agent at least
MOST = 30  # bookings at once
TICK_S = 5.0  # so often it is looked at what is due
SAME_S = 180.0  # "30분 뒤에" said again within this time means the same booking
PASSED_M = 180  # an end that lies less than so many minutes before the beginning has just passed; one further back is that of the next day
_WEEKDAYS = "월화수목금토일"
_GROUPS = {"매일": range(7), "평일": range(5), "주말": (5, 6)}
_LOOK_DAYS = 400  # further off than this nothing repeats
_HOURS = {"time", "until", "every"}  # these say at what hours it is done, not on which days
_GARBLED = "예약 시각이 틀리게 적혀서 예약하지 못했다. 언제 할지 다시 묻는다"
NO_TIME = "몇 시에 할지 보스의 말에 없다. 몇 시인지 묻는다"
PAST = "그 시각은 이미 지났다. 언제로 할지 묻는다"


def _minutes(value: Any) -> int | None:
    """A count of minutes, at least one."""
    if value in (None, ""):
        return None
    if not isinstance(value, int) or isinstance(value, bool) or not 0 < value <= 366 * 1440:
        raise ValueError(_GARBLED)
    return value


def _clock(value: Any) -> int | None:
    """"HH:MM" as minutes of its day."""
    if value in (None, ""):
        return None
    found = re.fullmatch(r"(\d{1,2}):(\d{2})", str(value))
    if found is None or (minutes := int(found[1]) * 60 + int(found[2])) > 1440 or int(found[2]) > 59:
        raise ValueError(_GARBLED)
    return minutes  # 1440 is the midnight that ends the day


def _date(value: Any) -> date | None:
    if value in (None, ""):
        return None
    try:
        return date.fromisoformat(str(value))
    except ValueError:
        raise ValueError(_GARBLED) from None


def _days(value: Any) -> tuple[list[int], list[int]]:
    """Weekdays, Monday 0, and days of the month."""
    weekdays, monthdays = set(), set()
    for name in [value] if isinstance(value, str) else value or ():
        word = str(name).strip()
        if word in _GROUPS:
            weekdays.update(_GROUPS[word])
        elif len(day := word.removesuffix("요일")) == 1 and day in _WEEKDAYS:
            weekdays.add(_WEEKDAYS.index(day))
        elif (found := re.fullmatch(r"(\d{1,2})일", word)) and 0 < int(found[1]) <= 31:
            monthdays.add(int(found[1]))
        else:
            raise ValueError(_GARBLED)
    return sorted(weekdays), sorted(monthdays)


def read(raw: Any, now: datetime) -> dict:
    """``{"once": ts}``, ``{"anchor": ts, "every": minutes}`` (with ``first`` when he has named the first time besides) or a calendar ``{"date","end","days","monthdays","time","until","every"}``.
    ValueError tells the mind what is missing or wrong."""
    if not isinstance(raw, dict):
        raise ValueError(NO_TIME)
    later, every = _minutes(raw.get("in")), _minutes(raw.get("every"))
    clock, until = _clock(raw.get("time")), _clock(raw.get("until"))
    first, last = _date(raw.get("date")), _date(raw.get("end"))
    weekdays, monthdays = _days(raw.get("days"))
    repeats = bool(weekdays or monthdays)
    if every and clock is None and until is not None and (later or not (repeats or first or last)):  # "5분 뒤부터 6시까지", "6시까지": the hours begin from now
        start = now + timedelta(minutes=later or every)
        clock = start.hour * 60 + start.minute
        if 0 < clock - until < PASSED_M:
            raise ValueError(PAST)
    if not repeats and first is None and last is None and clock is None and until is None:
        if (wait := later or every) is None:
            raise ValueError(NO_TIME)
        start = now.timestamp() + wait * 60
        if not every:
            return {"once": start}
        return {"anchor": start, "every": every, **({"first": True} if later and later != every else {})}
    if clock is None and every is None:
        raise ValueError(NO_TIME)
    spec = {"date": first.isoformat() if first else "", "end": last.isoformat() if last else "", "days": weekdays, "monthdays": monthdays,
            "time": clock or 0, "until": until, "every": every or 0}
    if not repeats:
        if first is None and last is None and every is None and clock is not None:  # the next time the clock shows it
            start = datetime.combine(now.date(), datetime.min.time()) + timedelta(minutes=clock)
            return {"once": (start if start > now else start + timedelta(days=1)).timestamp()}
        if first is None:  # hours of one day, and no word which: the one that still has some
            today = now.date().isoformat()
            first = now.date() if next_after({**spec, "date": today, "end": last.isoformat() if last else today}, now.timestamp()) else now.date() + timedelta(days=1)
            spec["date"] = first.isoformat()
        spec["end"] = (last or first).isoformat()
    if next_after(spec, now.timestamp()) is None:
        raise ValueError(PAST)
    return spec


def moved(spec: dict, old: dict, new: Any, now: datetime) -> tuple[Any, dict]:
    """``(when, spec)`` of a booking of time ``spec``, written as ``old``, that he moves to ``new``. Where ``new`` names hours only, its days stay, and
    whether it repeats."""
    said = {key: value for key, value in new.items() if value not in (None, "")} if isinstance(new, dict) else {}
    if not said or not said.keys() <= _HOURS:
        return new, read(new, now)
    if "anchor" in spec and "until" not in said:  # an interval without end stays one: from the new time, or from the first one while that is ahead
        every = _minutes(said.get("every")) or spec["every"]
        anew = now.timestamp() + every * 60
        anchor = read({"time": said["time"]}, now)["once"] if "time" in said else spec["anchor"] if spec.get("first") and spec["anchor"] > now.timestamp() else anew
        return {"every": every}, {"anchor": anchor, "every": every, **({"first": True} if anchor != anew else {})}
    kept = {key: value for key, value in old.items() if key != "in" and value not in (None, "")}
    # The time it began at may have come of "in": it stays as the clock showed it.
    if "anchor" in spec:
        start = datetime.fromtimestamp(next_after(spec, now.timestamp()) or spec["anchor"])
        kept["time"] = f"{start:%H:%M}"
    elif "time" in spec:
        kept["time"] = f"{spec['time'] // 60:02d}:{spec['time'] % 60:02d}"
    when = {**kept, **said}
    return when, read(when, now)


def alike(one: dict, other: dict) -> bool:
    """Whether two bookings mean the same times."""
    if "anchor" in one and "anchor" in other and not (one.get("first") or other.get("first")):
        return one["every"] == other["every"]  # "30분마다", whenever it is said
    return one.keys() == other.keys() and all(abs(value - other[key]) < SAME_S if key in ("once", "anchor") else value == other[key] for key, value in one.items())


def next_after(spec: dict, after: float) -> float | None:
    """The first time it is due after ``after``; None when it never is again."""
    if "once" in spec:
        return spec["once"] if spec["once"] > after else None
    step = spec["every"] * 60
    if "anchor" in spec:
        start = spec["anchor"]
        return start if after < start else start + (math.floor((after - start) / step) + 1) * step
    first = date.fromisoformat(spec["date"]) if spec["date"] else date.min
    last = date.fromisoformat(spec["end"]) if spec["end"] else date.max
    day = max(datetime.fromtimestamp(after).date() - timedelta(days=1), first)  # the hours of the day before may pass midnight
    until = 1439 if spec["until"] is None else spec["until"]
    span = (until - spec["time"] + (1440 if until < spec["time"] else 0)) * 60
    for _ in range(_LOOK_DAYS):
        if day > last:
            break
        if not (spec["days"] or spec["monthdays"]) or day.weekday() in spec["days"] or day.day in spec["monthdays"]:
            start = (datetime.combine(day, datetime.min.time()) + timedelta(minutes=spec["time"])).timestamp()
            due = start if not step or after < start else start + (math.floor((after - start) / step) + 1) * step
            if due > after and due - start <= (span if step else 0):
                return due
        day += timedelta(days=1)
    return None


def _day(day: date, today: date) -> str:
    near = {0: "오늘", 1: "내일", 2: "모레"}.get((day - today).days)
    return near or (f"{day.year}년 " if day.year != today.year else "") + f"{day.month}월 {day.day}일"


def _hour(minutes: int) -> str:
    if minutes == 1440:
        return "밤 12시"
    hour, minute = divmod(minutes, 60)
    return phrases.hour_ko(hour) + (f" {minute}분" if minute else "")


def _span(minutes: int) -> str:
    hours, rest = divmod(minutes, 60)
    return " ".join(part for part in (f"{hours}시간" if hours else "", f"{rest}분" if rest else "") if part)


def moment(at: float, now: datetime) -> str:
    """"30분 뒤", "내일 오전 9시"."""
    ahead = at - now.timestamp()
    if 0 < ahead < 3600:
        return f"{max(1, round(ahead / 60))}분 뒤"
    then = datetime.fromtimestamp(at)
    if not (then.hour or then.minute):  # the midnight that ends the day before
        return f"{_day(then.date() - timedelta(days=1), now.date())} 밤 12시"
    return f"{_day(then.date(), now.date())} {_hour(then.hour * 60 + then.minute)}"


def said(spec: dict, now: datetime) -> str:
    """The time of a booking as she says it: "매일 오전 9시에", "30분마다"."""
    if "once" in spec:
        return f"{moment(spec['once'], now)}에"
    if "anchor" in spec:
        begins = f"{moment(spec['anchor'], now)}부터 " if spec.get("first") and spec["anchor"] > now.timestamp() else ""
        return f"{begins}{_span(spec['every'])}마다"
    words = []
    days, monthdays = spec["days"], spec["monthdays"]
    if days or monthdays:
        first, last = (date.fromisoformat(spec[key]) if spec[key] else None for key in ("date", "end"))
        if first and first > now.date():
            words.append(f"{_day(first, now.date())}부터")
        if last:
            words.append(f"{_day(last, now.date())}까지")
        if monthdays:
            words.append(f"매달 {', '.join(f'{day}일' for day in monthdays)}")
        if days:
            group = next((name for name, of in _GROUPS.items() if list(of) == days), "")
            words.append(("매일" if group == "매일" else f"{group}마다") if group else f"매주 {', '.join(f'{_WEEKDAYS[day]}요일' for day in days)}")
    else:
        first, last = date.fromisoformat(spec["date"]), date.fromisoformat(spec["end"])  # ``read`` gives both
        words.append(_day(first, now.date()) if first == last else f"{_day(first, now.date())}부터 {_day(last, now.date())}까지 매일")
    if not spec["every"]:
        words.append(f"{_hour(spec['time'])}에")
    else:
        if spec["time"] or spec["until"] is not None:
            words.append(f"{_hour(spec['time'])}부터" + (f" {_hour(spec['until'])}까지" if spec["until"] is not None else ""))
        words.append(f"{_span(spec['every'])}마다")
    return " ".join(words)
