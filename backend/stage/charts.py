"""Charts: drawn by code out of true values, and by nobody else.

A model that is asked to draw a quantity draws something that looks like one: the wind he asked about was shown as a bent line of temperatures.
So no hand draws a chart. ``of`` finds what in the facts of an answer can be measured and compared, ``cue`` draws it: every value stands where
its number says, on an axis that is written beside it, with its source. Nothing is smoothed, filled in or guessed; bars begin at nought. Where
the facts hold no row of values there is no chart at all. ``fake`` knows a drawing of a model that looks like a chart, and it is thrown away.

``words`` says the same facts in words, at once: for a question about nothing but a figure nobody has to wait for a model."""
from __future__ import annotations

import math
import re
from dataclasses import dataclass
from datetime import date, datetime, timedelta
from html import escape

from cues import MARK, attr, words as read

FACE = "'IBM Plex Sans KR'"
MOST_BARS, MOST_PANELS = 10, 3
LEAST = 4  # so few values are no course of anything
MINUS = "−"

WIND = re.compile(r"바람|풍속|강풍|태풍")
WET = re.compile(r"비(?!교|슷|싸|행|밀|빔|타)|우산|강수|소나기|장마|눈(?!물|썹|빛|치)|폭설")
HEAT = re.compile(r"날씨|기온|온도|몇\s*도|춥|추[워운울위]|덥|더[워운울위]|쌀쌀|따뜻|포근|체감|영하|하늘")
NO_ROW = re.compile(r"습도|습해|습한|미세|먼지|공기|자외선|일출|일몰|해\s*(?:가|는)?\s*(?:언제|몇)|해\s*[뜨지]")  # known for this moment only
WEEK = re.compile(r"이번\s*주|다음\s*주|일주일|주간|주말|며칠|한\s*주|열흘|\d\s*일간|모레까지")
MORE_THAN_A_FIGURE = re.compile(r"왜|까닭|이유|입[을고지어]|옷|추천|가도|할까|해도|괜찮|좋을|비교|보다|전망|살까|팔까|사도|팔아도|언제|바꿀|바꾸|예측|오를까|내릴까|뉴스")
# what may be laid side by side as bars: things there are more or less of. A rank, a date or a time of day is none.
UNITS = ("세", "살", "cm", "mm", "km", "m", "kg", "g", "톤", "명", "만 명", "만명", "원", "만 원", "만원", "억 원", "억원", "조 원", "조원", "달러", "%", "점", "골", "개", "대",
         "시간", "분", "초", "km/h", "㎡", "km²", "㎢", "층", "편", "kcal", "℃")
NAMED_AMOUNT = re.compile(r"(.{1,16}?)\s*[:(]?\s+(?:약\s*|만\s*(?=\d+\s*세))?(\d[\d,]*(?:\.\d+)?)\s*(" + "|".join(map(re.escape, sorted(UNITS, key=len, reverse=True))) + ")")
AMOUNT = re.compile(r"(?:약\s*|만\s*(?=\d+\s*세))?(\d[\d,]*(?:\.\d+)?)\s*(" + "|".join(map(re.escape, sorted(UNITS, key=len, reverse=True))) + ")")


@dataclass(frozen=True)
class Panel:
    """One chart: ``line`` (a moment and its value), ``bars`` (a name and its value) or ``spans`` (a name, its lowest and its highest)."""
    title: str
    unit: str
    kind: str
    points: tuple
    scale: tuple[float, float] | None = None  # what the axis has to cover in any case
    days: bool = False  # its moments are whole days


@dataclass(frozen=True)
class Chart:
    panels: tuple[Panel, ...]
    source: str = ""


def said(v: float) -> str:
    """A number as it stands in the facts."""
    return f"{v:,.10g}".replace("-", MINUS)


# ------------------------------------------------------------------ what can be measured in the facts

def of(ask: str, data: dict) -> Chart | None:
    """The chart that belongs to an answer, or None: there is none without a row of true values that is about what he asked."""
    return _weather(ask, data) or _money(data) or _compared(data)


def _skies(data: dict) -> list[dict]:
    found = data.get("weather")
    return [w for w in (found if isinstance(found, list) else [found]) if isinstance(w, dict)]


def _row(ask: str) -> tuple[str, tuple[str, ...], str, tuple[float, float] | None] | None:
    """What of the sky he wants to know: its name, where the facts keep it, its unit, and the scale it needs."""
    if WIND.search(ask):
        return "바람", ("wind",), "m/s", (0, 4)
    if WET.search(ask):
        return "비나 눈이 올 확률", ("rain_chance", "rain_prob"), "%", (0, 100)
    return None if NO_ROW.search(ask) else ("기온", ("temp",), "℃", None)


def _day(stamp) -> date | None:
    try:
        return date.fromisoformat(str(stamp)[:10])
    except ValueError:
        return None


def _moment(stamp: str, first: date) -> datetime | None:
    """"2026-12-26T06:00", "12-26 06:00", or "06:00" of the day it belongs to."""
    m = re.fullmatch(r"(?:(?:(\d{4})-)?(\d\d)-(\d\d)[T ])?(\d\d):(\d\d)", stamp)
    if not m:
        return None
    month, day = int(m[2] or first.month), int(m[3] or first.day)
    return datetime(int(m[1] or first.year + (month < first.month)), month, day, int(m[4]), int(m[5]))


def _hours(sky: dict, keys: tuple[str, ...]) -> tuple[str, list[tuple[datetime, float]]]:
    """The hours he means, and what day that is: those of the day he asked about, otherwise the next ones."""
    days = [d for d in sky.get("days") or () if isinstance(d, dict)]
    first = _day(days[0].get("date")) if days else None
    if first is None:
        return "", []
    asked = sky.get("asked_day") or next((d for d in days if d.get("day") in (sky.get("asked_days") or ())), None)
    day = _day(asked.get("date")) if asked else first
    if sky.get("by_hour"):
        rows = [r for r in sky["by_hour"] if day == first or str(r.get("time"))[:10] == str(day)]
    else:
        rows = asked.get("hours") or [] if asked and day != first else sky.get("next_hours") or []
    base = day if rows and rows is not sky.get("next_hours") else first
    found = {}
    for r in rows:
        value = next((r[k] for k in keys if isinstance(r.get(k), int | float)), None)
        if value is not None and (at := _moment(str(r.get("time")), base)):
            found[at] = value
    named = {0: "", 1: "내일 ", 2: "모레 "}.get((day - first).days, f"{day.month}월 {day.day}일 ")
    return named, sorted(found.items())[:25]


def _weather(ask: str, data: dict) -> Chart | None:
    skies = _skies(data)
    if not skies or not (row := _row(ask)):
        return None
    name, keys, unit, scale = row
    panels = []
    for sky in skies[:MOST_PANELS]:
        place = f"{sky['place']} " if sky.get("place") else ""
        if WEEK.search(ask) or len(sky.get("asked_days") or ()) > 1:
            if name == "바람":  # no source tells it by the day
                return None
            panels.append(_week(sky, place, name, keys))
        else:
            day, points = _hours(sky, keys)
            panels.append(Panel(f"{place}{day}{name}", unit, "line", tuple(points), scale) if len(points) >= LEAST else None)
    if None in panels:  # half of a comparison misleads
        return None
    if len(panels) > 1 and unit == "℃" and all(p.kind == "line" for p in panels):  # what is compared is on one scale
        values = [v for p in panels for _, v in p.points]
        panels = [Panel(p.title, p.unit, p.kind, p.points, (min(values), max(values))) for p in panels]
    return Chart(tuple(panels), _sources(skies))


def _week(sky: dict, place: str, name: str, keys: tuple[str, ...]) -> Panel | None:
    days = [d for d in sky.get("days") or () if not sky.get("asked_days") or len(sky["asked_days"]) < 2 or d.get("day") in sky["asked_days"]]
    now = (sky.get("now") or {}).get("temp")
    out = []
    for n, d in enumerate(days):
        if not (at := _day(d.get("date"))):
            return None
        label = f"{at.day}일 {'월화수목금토일'[at.weekday()]}"
        if name == "기온":
            low, high = d.get("low", d.get("min")), d.get("high", d.get("max"))
            if not all(isinstance(v, int | float) for v in (low, high)):
                continue
            if n == 0 and isinstance(now, int | float) and not low - 1 <= now <= high + 1:  # the service only tells what is left of today
                continue
            out.append((label, low, high))
        else:
            parts = [d, d.get("morning") or {}, d.get("afternoon") or {}]
            chances = [p[k] for p in parts for k in keys if isinstance(p.get(k), int | float)]
            if chances:
                out.append((label, max(chances)))
    if len(out) < 2:
        return None
    return Panel(f"{place}날마다 {'최저와 최고 기온' if name == '기온' else name}", "℃" if name == "기온" else "%", "spans" if name == "기온" else "columns", tuple(out),
                 None if name == "기온" else (0, 100))


def _won(unit: str) -> str:
    return {"KRW": "원", "USD": "달러", "JPY": "엔", "EUR": "유로", "CNY": "위안"}.get(unit, unit)


def _called(quote: dict) -> str:
    """"1달러", "100엔", or the name of a share."""
    from lookup import COINS
    if "currency" not in quote:
        return str(quote.get("name") or "")
    coin = {code: name for name, code in COINS.items() if len(name) > 1 or name.isalpha()}.get(quote["currency"], quote["currency"])
    return f"{quote.get('for_units', 1)}{coin}"


def _money(data: dict) -> Chart | None:
    """How a listed value has come to where it is now, one chart for each."""
    panels = []
    for quote in (data.get("money") or ())[:MOST_PANELS]:
        course = {at: value for day, value in quote.get("history") or () if (at := _day(day)) and isinstance(value, int | float)}
        if (today := _day(quote.get("at"))) and isinstance(quote.get("value"), int | float):
            course[today] = quote["value"]
        if len(course) < LEAST:
            return None
        points = tuple((datetime(d.year, d.month, d.day), v) for d, v in sorted(course.items()))
        panels.append(Panel(_called(quote), _won(str(quote.get("unit") or "")), "line", points, days=True))
    return Chart(tuple(panels), _sources(data["money"])) if panels else None


def _sources(rows) -> str:
    return ", ".join(dict.fromkeys(str(r["source"]) for r in rows if r.get("source")))


def _compared(data: dict) -> Chart | None:
    """Two things or more of which the facts tell the same amount: heights, ages, numbers of people."""
    facts = [f for f in (data.get("web") or {}).get("facts") or () if isinstance(f, dict)]
    for f in facts:  # "가을 24세, 안유진 23세, 레이 22세"
        parts = [p.strip() for p in re.split(r",\s+|\s*[·/;]\s*|,(?=\D)", str(f.get("value") or "")) if p.strip()]
        found = [NAMED_AMOUNT.fullmatch(p) for p in parts]
        if len(parts) >= 2 and all(found) and (panel := _bars(str(f.get("what") or ""), [(m[1].strip(), m[2], m[3]) for m in found])):
            return Chart((panel,), _sources([f]))
    alone: dict[tuple[str, str], list[tuple[str, str, str, dict]]] = {}
    for f in facts:  # "손흥민 키: 183cm" and "이강인 키: 173cm"
        *name, what = str(f.get("what") or "").split() or [""]
        if name and (m := AMOUNT.fullmatch(str(f.get("value") or "").strip())):
            alone.setdefault((what, m[2]), []).append((" ".join(name), m[1], m[2], f))
    for (what, _), rows in alone.items():
        if len({y[0] for *_, f in rows if (y := re.match(r"\d{4}", str(f.get("at") or "")))}) > 1:
            continue  # of different years, which is no comparison
        if panel := _bars(what, [row[:3] for row in rows]):
            return Chart((panel,), _sources([f for *_, f in rows]))
    return None


def _bars(title: str, rows: list[tuple[str, str, str]]) -> Panel | None:
    units = {unit.replace(" ", "") for *_, unit in rows}
    names = [name for name, *_ in rows]
    if not 2 <= len(rows) <= MOST_BARS or len(units) != 1 or len(set(names)) != len(names):
        return None
    return Panel(title, rows[0][2], "bars", tuple((name, float(value.replace(",", ""))) for name, value, _ in rows))


# ------------------------------------------------------------------ how it is drawn

def ticks(low: float, high: float, most: int = 5) -> list[float]:
    """Round values that hold everything between these two."""
    if high <= low:
        low, high = low - 1, high + 1
    rough = (high - low) / (most - 1)
    size = 10 ** math.floor(math.log10(rough))
    step = next(s * size for s in (1, 2, 5, 10) if s * size >= rough * 0.999)
    first, last = math.floor(low / step + 1e-9), math.ceil(high / step - 1e-9)
    return [round(n * step, 10) for n in range(first, last + 1)]


def at_foot(steps: list[float], low: float) -> bool:
    return low - steps[0] < 0.12 * (steps[-1] - steps[0])


def _wide(text: str) -> float:
    """How wide a text is, in its own size."""
    return sum(1.0 if ord(c) > 0x1100 else 0.6 for c in text)


def cue(chart: Chart, name: str, place: str, size: tuple[int, int]) -> str:
    """The chart as a cue of the stage, drawn for a place of so many px. ``data-chart`` is how a chart of the program is known; no model may write it."""
    w, h = size
    letter = max(15.0, min(24.0, min(w, h) / 20))
    foot = letter * 1.7 if chart.source else 0
    each = (h - foot) / len(chart.panels)
    body = "".join(f'<g transform="translate(0 {n * each:.1f})">{_panel(p, w, each - (letter * 0.8 if n + 1 < len(chart.panels) else 0), letter)}</g>' for n, p in enumerate(chart.panels))
    if chart.source:
        body += _text(w, h - letter * 0.4, f"출처 {chart.source}", max(15.0, letter * 0.8), "end", 0.75)
    return (f'<cue id="{name}" place="{place}"><svg data-chart="1" viewBox="0 0 {w} {h}" font-family="{FACE}" '
            f'style="color:var(--ink);font-variant-numeric:tabular-nums">{body}</svg></cue>')


def _text(x: float, y: float, text: str, size: float, anchor: str = "start", strength: float = 1, weight: int = 500) -> str:
    return (f'<text x="{x:.1f}" y="{y:.1f}" font-size="{size:.1f}" font-weight="{weight}" text-anchor="{anchor}" fill="currentColor"'
            f'{f" opacity=\"{strength}\"" if strength < 1 else ""}>{escape(text)}</text>')


def _rule(x: float, y: float, x2: float, y2: float, strength: float) -> str:
    return f'<line x1="{x:.1f}" y1="{y:.1f}" x2="{x2:.1f}" y2="{y2:.1f}" stroke="currentColor" stroke-width="1" opacity="{strength}"/>'


def _panel(p: Panel, w: float, h: float, letter: float) -> str:
    head = _text(0, letter * 1.1, f"{p.title} ({p.unit})" if p.unit else p.title, letter * 1.05, weight=700)
    top = letter * 2.9
    if p.kind == "bars":
        return head + _bar_rows(p, w, top - letter * 0.9, h, letter)
    values = [v for _, *vs in p.points for v in vs]
    steps = ticks(min([*values, *(p.scale or ())]), max([*values, *(p.scale or ())]), 5 if h > letter * 14 else 3)
    if p.kind == "line" and not p.scale and at_foot(steps, min(values)):  # room below for the figure of the lowest
        steps = [round(steps[0] - (steps[1] - steps[0]), 10), *steps]
    left, bottom = max(_wide(said(t)) for t in steps) * letter * 0.92 + letter * 0.6, h - letter * 1.7

    def at(v: float) -> float:
        return bottom - (v - steps[0]) / (steps[-1] - steps[0]) * (bottom - top)
    grid = "".join(_rule(left, at(t), w, at(t), 0.55 if t == 0 else 0.2) + _text(left - letter * 0.5, at(t) + letter * 0.32, said(t), letter * 0.92, "end", 0.85) for t in steps)
    return head + grid + (_line(p, w, left, bottom, at, letter) if p.kind == "line" else _columns(p, w, left, bottom, at, letter))


def _line(p: Panel, w: float, left: float, bottom: float, at, letter: float) -> str:
    """Every value at its own moment, straight from one to the next. Where a moment is missing the line is, too."""
    begin, end = p.points[0][0], p.points[-1][0]
    inset = letter * 0.8
    span = (end - begin).total_seconds()

    def x(t: datetime) -> float:
        return left + inset + (t - begin).total_seconds() / span * (w - left - 2 * inset)
    gap = min(b[0] - a[0] for a, b in zip(p.points, p.points[1:])) * (5.5 if p.days else 1.5)  # a market is closed over a long weekend
    path, last = "", None
    for t, v in p.points:
        path += f"{'M' if last is None or t - last > gap else 'L'}{x(t):.1f} {at(v):.1f}"
        last = t
    dots = "".join(f'<circle cx="{x(t):.1f}" cy="{at(v):.1f}" r="{letter * 0.17:.1f}" fill="currentColor"/>' for t, v in p.points) if len(p.points) <= 32 else ""
    out = f'<path d="{path}" fill="none" stroke="currentColor" stroke-width="{letter * 0.16:.1f}" stroke-linejoin="round" stroke-linecap="round"/>{dots}'
    # its moments, as many as can be read
    wanted = max(2, int((w - left) / (letter * 4.6)))
    if p.days:
        every = max(1, math.ceil(len(p.points) / wanted))
        marks = [(t, f"{t.month}/{t.day}") for n, (t, _) in enumerate(reversed(p.points)) if n % every == 0]
    else:
        every = next((n for n in (1, 2, 3, 6, 12) if span / 3600 / n <= wanted), 24)
        marks = [(t, f"{t.day}일 0시" if t.hour == 0 else f"{t.hour}시") for t, _ in p.points if t.hour % every == 0]
    for t, text in marks:
        half = _wide(text) * letter * 0.46
        out += _rule(x(t), bottom, x(t), bottom + letter * 0.35, 0.5) + _text(min(max(x(t), left + half * 0.6), w - half), bottom + letter * 1.4, text, letter * 0.92, "middle", 0.85)
    # its highest and its lowest in numbers, and where it stands now when that is neither
    values = [v for _, v in p.points]
    spots = {values.index(max(values)): -1, values.index(min(values)): 1}
    if p.days and len(values) - 1 not in spots and all(abs(x(p.points[n][0]) - x(end)) > letter * 5 for n in spots):
        spots[len(values) - 1] = -1
    for n, side in spots.items():
        t, v = p.points[n]
        text = said(v)
        half = _wide(text) * letter * 0.62
        out += f'<circle cx="{x(t):.1f}" cy="{at(v):.1f}" r="{letter * 0.34:.1f}" fill="currentColor"/>'
        below = side > 0 and at(v) + letter * 1.7 < bottom
        out += _text(min(max(x(t), left + half), w - half), at(v) + (letter * 1.45 if below else -letter * 0.75), text, letter * 1.25, "middle", weight=700)
    return out


def _columns(p: Panel, w: float, left: float, bottom: float, at, letter: float) -> str:
    """One upright bar for each day: from nought to its value, or from its lowest to its highest."""
    each = (w - left) / len(p.points)
    thick = min(each * 0.44, letter * 2)
    small = min(letter, each / 2.9)
    out = ""
    for n, (name, *ends) in enumerate(p.points):
        low, high = ends if len(ends) == 2 else (0, ends[0])
        x = left + (n + 0.5) * each
        out += (f'<rect x="{x - thick / 2:.1f}" y="{at(high):.1f}" width="{thick:.1f}" height="{max(at(low) - at(high), 0.5):.1f}" rx="{letter * 0.2:.1f}" fill="currentColor" opacity=".8"/>'
                + _text(x, at(high) - letter * 0.4, said(high), max(small, 15), "middle", weight=700)
                + (_text(x, at(low) + max(small, 15) * 1.05, said(low), max(small, 15), "middle", weight=700) if len(ends) == 2 else ""))
        day, _, weekday = name.partition(" ")
        out += _text(x, bottom + letter * 1.4, name if each > letter * 3.4 else weekday or day, max(small, 15) * 0.95, "middle", 0.85)
    return out


def _bar_rows(p: Panel, w: float, top: float, h: float, letter: float) -> str:
    """One lying bar for each name, all from nought, as long as its value."""
    each = min((h - top) / len(p.points), letter * 3.4)
    size = min(letter * 1.1, each * 0.6)
    names = min(max(_wide(name) for name, _ in p.points) * size, w * 0.36)
    room = w - names - size - max(_wide(f"{said(v)}{p.unit}") for _, v in p.points) * size * 1.1 - size
    most = max(v for _, v in p.points) or 1
    out = ""
    for n, (name, value) in enumerate(p.points):
        y = top + (n + 0.5) * each
        long, start = value / most * room, names + size
        out += (_text(names, y + size * 0.36, name, min(size, size * names / (_wide(name) * size)), "end")
                + f'<rect x="{start:.1f}" y="{y - each * 0.3:.1f}" width="{max(long, 0.5):.1f}" height="{each * 0.6:.1f}" rx="{letter * 0.2:.1f}" fill="currentColor" opacity=".8"/>'
                + _text(start + long + size * 0.5, y + size * 0.38, f"{said(value)}{p.unit}", size * 1.1, weight=700))
    return out + _rule(names + size, top, names + size, top + each * len(p.points), 0.55)


# ------------------------------------------------------------------ the same in words

def words(ask: str, data: dict) -> list[str] | None:
    """What he asked, in one to three lines with the figure in <b>, when he asked for nothing but a figure that is known. Otherwise a model has to say it."""
    if MORE_THAN_A_FIGURE.search(ask) or data.get("pending") or data.get("not_found"):
        return None
    rest = {k for k, v in data.items() if v} - {"now", "asked"}
    if rest == {"weather"} and len(skies := _skies(data)) == 1:
        return _sky_words(ask, skies[0])
    if rest == {"money"} and len(data["money"]) == 1:
        return _price_words(data["money"][0])
    return None


def _open_end(word: str) -> bool:
    """Whether a word ends without a consonant, for the particle behind it."""
    return not ("가" <= word[-1:] <= "힣" and (ord(word[-1]) - 0xAC00) % 28)


def _is(sky: str) -> str:
    whole = {"맑음": "맑아요", "대체로 맑음": "대체로 맑아요", "흐림": "흐려요", "구름 많음": "구름이 많아요", "구름많음": "구름이 많아요", "구름 조금": "구름이 조금 있어요", "안개": "안개가 꼈어요",
             "비": "비가 와요", "눈": "눈이 와요", "이슬비": "이슬비가 와요", "소나기": "소나기가 와요", "약한 비": "약한 비가 와요", "강한 비": "강한 비가 와요", "약한 눈": "약한 눈이 와요", "강한 눈": "강한 눈이 와요",
             "뇌우": "천둥 번개가 쳐요"}
    return whole.get(sky, "")


def _degrees(v: float) -> str:
    return f"{'영하 ' if v < 0 else ''}{said(abs(v))}도"


def _clock(t: datetime) -> str:
    return f"{'오전' if t.hour < 12 else '오후'} {t.hour % 12 or 12}시"


def _sky_words(ask: str, sky: dict) -> list[str] | None:
    now, place = sky.get("now") or {}, str(sky.get("place") or "")
    row = _row(ask)
    if WEEK.search(ask) or len(sky.get("asked_days") or ()) > 1 or not row or not (WIND.search(ask) or WET.search(ask) or HEAT.search(ask)):
        return None
    name, keys, _, _ = row
    day, points = _hours(sky, keys)
    if not day:
        wind = next((now[k] for k in ("wind_ms", "wind") if isinstance(now.get(k), int | float)), None)
        if name == "바람" and wind is not None:  # in the words of the weather service
            how = "약한" if wind < 4 else "약간 강한" if wind < 9 else "강한" if wind < 14 else "매우 강한"
            feels = now.get("feels")
            return [f"지금은 {how} 바람이 불어요", f"<b>초속 {said(wind)}m</b>", *([f"체감 온도는 {_degrees(feels)}예요"] if isinstance(feels, int | float) else [])]
        if name == "기온" and isinstance(now.get("temp"), int | float):
            how = _is(str(now.get("sky") or ""))
            feels = now.get("feels")
            return [f"{place}{'는' if _open_end(place) else '은'} 지금 {how}" if place and how else f"지금 {place}".strip(), f"<b>{said(now['temp'])}°</b>",
                    *([f"체감 온도는 {_degrees(feels)}예요"] if isinstance(feels, int | float) else [])]
    if not points:
        return None
    if name == "기온":
        low, high = min(v for _, v in points), max(v for _, v in points)
        known = sky.get("asked_day") or next((d for d in sky.get("days") or () if _day(d.get("date")) == points[0][0].date()), {})
        low, high = (known.get(a, known.get(b, v)) for a, b, v in (("low", "min", low), ("high", "max", high)))
        t = points[0][0]
        return [f"{day}{t.month}월 {t.day}일 {place}" if day.strip() in ("내일", "모레") else f"{day}{place}", f"<b>{said(low)}° ~ {said(high)}°</b>", "최저와 최고 기온이에요"]
    at, most = max(points, key=lambda p: p[1])
    if name == "바람":
        return [f"{day}가장 세게 불 때", f"<b>초속 {said(most)}m</b>", f"{_clock(at)}쯤이에요"]
    begin = _is(str(now.get("sky") or "")) if not day else ""
    return [f"지금은 {begin}" if begin else f"{day}비나 눈이 올 확률은", f"<b>{'비나 눈이 올 확률 ' if begin else ''}{said(most)}%</b>",
            *([f"{_clock(at)}쯤 가장 높아요"] if most else [])]


def _price_words(quote: dict) -> list[str] | None:
    value, unit, change = quote.get("value"), _won(str(quote.get("unit") or "")), quote.get("change")
    if not isinstance(value, int | float) or not unit:
        return None
    lines = [f"{_called(quote)}{'에' if 'currency' in quote else ''}", f"<b>{said(value)}{unit}</b>"]
    if isinstance(change, int | float):
        share = quote.get("change_percent")
        lines.append("전날과 같아요" if not change else f"전날보다 {said(abs(change))}{unit} {'올랐어요' if change > 0 else '내렸어요'}"
                     + (f" ({said(abs(share))}%)" if isinstance(share, int | float) else ""))
    return lines


# ------------------------------------------------------------------ what only looks like one

DRAWN = re.compile(r"\b(?:charts?|graphs?|histograms?|infographics?|bar\s+graph|line\s+graph|pie\s+chart|plots?|gauges?|thermometers?|barometers?|speedometers?|statistics|data\s+(?:curve|line|points?)"
                   r"|(?:rising|falling|climbing|descending|temperature|price|trend)\s+(?:curves?|lines?|bars?|columns?))\b|차트|그래프|도표|눈금|온도계|계기판", re.I)
NUMBERS = re.compile(r"-?\d*\.?\d+(?:e-?\d+)?")
SHAPE = re.compile(r"<(path|polyline|rect|text|line)\b((?:[^>\"']|\"[^\"]*\"|'[^']*')*)>", re.I)


def asks_for_one(brief: str) -> bool:
    """Whether a hand or the painter is told to draw something that measures."""
    return DRAWN.search(brief) is not None


def _attrs(text: str) -> dict[str, str]:
    return {m[1].lower(): m[2] if m[2] is not None else m[3] for m in re.finditer(r"""([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')""", text)}


def _nodes(kind: str, a: dict[str, str]) -> tuple[list[tuple[float, float]], bool]:
    """The points a line goes through, and whether it is straight between them."""
    if kind == "polyline":
        n = [float(v) for v in NUMBERS.findall(a.get("points", ""))]
        return list(zip(n[::2], n[1::2])), True
    out: list[tuple[float, float]] = []
    x = y = 0.0
    straight = True
    for letter, rest in re.findall(r"([a-zA-Z])([^a-zA-Z]*)", re.sub(r"(?<=\d)e(?=-?\d)", "E0", a.get("d", ""))):
        n, low = [float(v) for v in NUMBERS.findall(rest)], letter.lower()
        size = {"m": 2, "l": 2, "t": 2, "h": 1, "v": 1, "q": 4, "s": 4, "c": 6, "a": 7}.get(low)
        if low == "z" or not size:
            return [], False  # closed: an area, no line
        straight = straight and low in "mlhv"
        for i in range(0, len(n) - size + 1, size):
            part = n[i:i + size]
            nx, ny = (part[0], None) if low == "h" else (None, part[0]) if low == "v" else part[-2:]
            relative = letter.islower() and not (low == "m" and not out)
            x = x if nx is None else x + nx if relative else nx
            y = y if ny is None else y + ny if relative else ny
            out.append((x, y))
    return out, straight


def fake(cue: str) -> bool:
    """Whether a model has drawn something that would be read as a chart: a row of points that goes on to the right, upright bars on one ground, or a mark that only the program sets."""
    if "data-chart" in cue or any(DRAWN.search(p) for p in re.findall(r"""data-(?:picture|edit|world)\s*=\s*["']([^"']*)""", cue)):
        return True
    figures = 0
    lines: list[tuple[list[tuple[float, float]], bool]] = []
    bars: list[tuple[float, float, float, float]] = []
    for m in SHAPE.finditer(cue):
        kind, a = m[1].lower(), _attrs(m[2])
        if kind == "text":
            figures += bool(re.search(r"\d", MARK.sub("", cue[m.end():cue.find("</text", m.end())])))
        elif kind == "rect":
            try:
                bars.append(tuple(float(a.get(k, 0)) for k in ("x", "y", "width", "height")))
            except ValueError:
                pass  # in percent, or worked out by a style
        elif kind in ("path", "polyline") and (a.get("fill") == "none" or re.search(r"fill\s*:\s*none", a.get("style", "")) or _unfilled(cue, m.start())):
            lines.append(_nodes(kind, a))
    for points, straight in lines:
        if len(points) < 4 or any(b[0] <= a[0] for a, b in zip(points, points[1:])):
            continue
        heights = {round(y) for _, y in points}
        if len(heights) >= 3 and (straight and len(points) >= 5 or figures >= 2):
            return True
    for x, y, w, h in bars:  # of one width on one ground, and of different heights
        alike = [b for b in bars if abs(b[2] - w) <= 0.06 * w and abs(b[1] + b[3] - y - h) <= 0.02 * max(h, 1) + 0.5 and b[3] > b[2] * 0.2]
        if len(alike) >= 3 and len({round(b[3] / max(h, 1), 1) for b in alike}) >= 3 and len({round(b[0]) for b in alike}) == len(alike):
            return True
    sizes = re.findall(r"(?:^|[;\"'\s])(?:width|height)\s*:\s*(\d+(?:\.\d+)?)%[^\"']*background", cue)
    return len(sizes) >= 3 and len(set(sizes)) >= 3 or "conic-gradient" in cue and "%" in read(cue)


def _unfilled(cue: str, at: int) -> bool:
    """Whether the group around a shape says that nothing in it is filled."""
    opened = [m for m in re.finditer(r"<(/?)g\b([^>]*)>", cue[:at])]
    depth = 0
    for m in reversed(opened):
        if m[1]:
            depth += 1
        elif depth:
            depth -= 1
        elif "fill" in _attrs(m[2]):
            return _attrs(m[2])["fill"] == "none"
    return False


# ------------------------------------------------------------------ words that a program sets

def typeset(cue: str | list[str], place: str, size: tuple[int, int], fonts: dict[str, str]) -> str:
    """The first part of an answer: its lines as large as the place allows, the great word of it larger. A model that only has to name them
    is done in half the time it needs to write how they look."""
    lines, font, accent = cue, "", ""
    if isinstance(cue, str):
        font, accent = attr(cue, "font") or "", attr(cue, "accent") or ""
        inner = re.sub(r"<style\b.*?(?:</style>|$)", "", cue[cue.index(">") + 1:].removesuffix("</cue>"), flags=re.S | re.I)
        inner = re.sub(r"<(/?)strong\b[^>]*>", r"<\1b>", inner, flags=re.I)
        inner = re.sub(r"</(?:div|p|h\d|li)>|<br\s*/?>", "\n", inner, flags=re.I)
        inner = MARK.sub(lambda m: m[0].lower() if m[0].lower() in ("<b>", "</b>") else "", inner)
        lines = [re.sub(r"\s+", " ", line).strip() for line in inner.split("\n")]
    lines = [line for line in lines if MARK.sub("", line).strip()][:4]
    if fonts.get(font) in (None, "latin"):
        font = FACE.strip("'")
    w, h = size
    great = [2.3 if re.fullmatch(r"<b>.*</b>", line) and len(lines) > 1 else 1.0 for line in lines]

    def tall(fs: float) -> float:
        return sum(math.ceil(_wide(MARK.sub("", line)) * g * fs / (w * 0.96)) * g * fs * 1.3 for line, g in zip(lines, great))
    fs = float(min(h * 0.6, 150))
    while fs > 15 and (tall(fs) > h or any(_wide(max(MARK.sub("", line).split(), key=len, default="")) * g * fs > w * 0.96 for line, g in zip(lines, great))):
        fs *= 0.96
    color = f"color-mix(in oklab,var(--c{accent}) 45%,var(--ink))" if accent in tuple("12345") else "var(--ink)"
    rows = "".join(f'<div style="font-size:{g}em">{_bold(line, color)}</div>' for line, g in zip(lines, great))
    return (f'<cue id="lead" layer="text" place="{place}"><div style="width:{w}px;font:600 {fs:.1f}px/1.3 \'{font}\',{FACE};color:var(--ink);text-align:center;'
            f'word-break:keep-all;text-wrap:balance;letter-spacing:-.02em">{rows}</div></cue>')


def _bold(line: str, color: str) -> str:
    text = "".join(part if part in ("<b>", "</b>") else escape(part.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")) for part in re.split(r"(</?b>)", line))
    text += "</b>" * (text.count("<b>") - text.count("</b>"))
    whole = ";white-space:nowrap" if all(_wide(b) <= 8 for b in re.findall(r"<b>(.*?)</b>", text)) else ""  # "영하 12도" is one word to the eye
    return text.replace("<b>", f'<b style="font-weight:800;color:{color}{whole}">')
