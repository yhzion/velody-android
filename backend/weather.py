"""The weather as facts and as speech, from Open-Meteo and OpenStreetMap."""

from __future__ import annotations

import contextlib
import json
import re
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from datetime import date, timedelta
from urllib.parse import urlencode

from phrases import hour_ko, josa

OPEN_METEO_URL = "https://api.open-meteo.com/v1/forecast"
AIR_URL = "https://air-quality-api.open-meteo.com/v1/air-quality"
NOMINATIM_URL = "https://nominatim.openstreetmap.org"
DUST_WAIT_S = 0.4  # beyond the forecast itself
KNOWN_PLACE = 0.35  # OpenStreetMap's importance: towns are above it, shops and streets below
USER_AGENT = "velody/1.0"
TIMEOUT_S = 5.0

LABELS_KO = {
    "clear": "맑음",
    "partly_cloudy": "구름 조금",
    "cloudy": "흐림",
    "fog": "안개",
    "drizzle": "이슬비",
    "rain": "비",
    "heavy_rain": "강한 비",
    "snow": "눈",
    "thunderstorm": "천둥번개",
}
_SKY_NOW = {
    "clear": "맑고", "partly_cloudy": "구름이 조금 있고", "cloudy": "흐리고", "fog": "안개가 끼었고", "drizzle": "이슬비가 내리고",
    "rain": "비가 오고", "heavy_rain": "비가 세게 오고", "snow": "눈이 오고", "thunderstorm": "천둥번개가 치고",
}
_WET = {"drizzle": "비", "rain": "비", "heavy_rain": "비", "thunderstorm": "비", "snow": "눈"}

_WMO_CONDITIONS = {
    0: "clear",
    1: "clear",
    2: "partly_cloudy",
    3: "cloudy",
    45: "fog",
    48: "fog",
    51: "drizzle",
    53: "drizzle",
    55: "drizzle",
    56: "drizzle",
    57: "drizzle",
    61: "rain",
    63: "rain",
    65: "heavy_rain",
    66: "rain",
    67: "rain",
    71: "snow",
    73: "snow",
    75: "snow",
    77: "snow",
    80: "rain",
    81: "rain",
    82: "heavy_rain",
    85: "snow",
    86: "snow",
    95: "thunderstorm",
    96: "thunderstorm",
    99: "thunderstorm",
}


class WeatherError(RuntimeError):
    """Raised when weather data cannot be retrieved or parsed."""


@dataclass(frozen=True)
class HourPoint:
    hour: str
    temp_c: float
    precip_prob: float


@dataclass(frozen=True)
class Weather:
    temp_c: float
    feels_c: float
    humidity: float
    precip_mm: float
    wind_ms: float
    code: int
    condition: str
    is_day: bool
    hourly: list[HourPoint] = field(default_factory=list)
    label_ko: str = ""


def condition_from_code(code) -> str:
    """Map every WMO weather code 0..99 to one of ``LABELS_KO``."""
    try:
        value = int(code)
    except (TypeError, ValueError):
        return "clear"
    if value in _WMO_CONDITIONS:
        return _WMO_CONDITIONS[value]
    if 4 <= value <= 49:
        return "fog"
    if 50 <= value <= 59:
        return "drizzle"
    if 60 <= value <= 69:
        return "rain"
    if 70 <= value <= 79:
        return "snow"
    if 80 <= value <= 84:
        return "rain"
    if 85 <= value <= 89:
        return "snow"
    if 90 <= value <= 99:
        return "thunderstorm"
    return "clear"


def _http_get_json(url: str, *, headers: dict | None = None, timeout: float = TIMEOUT_S):
    request = urllib.request.Request(url, headers={"User-Agent": USER_AGENT, **(headers or {})})
    with urllib.request.urlopen(request, timeout=timeout) as response:
        return json.loads(response.read().decode("utf-8"))


def _forecast_url(lat: float, lon: float) -> str:
    return (
        f"{OPEN_METEO_URL}?latitude={lat}&longitude={lon}"
        "&current=temperature_2m,apparent_temperature,relative_humidity_2m,"
        "precipitation,weather_code,wind_speed_10m,is_day"
        "&hourly=temperature_2m,precipitation_probability,weather_code"
        "&forecast_days=7&timezone=auto&wind_speed_unit=ms"
    )


def _as_float(value, name: str) -> float:
    try:
        return float(value)
    except (TypeError, ValueError) as exc:
        raise WeatherError(f"weather response has invalid {name}") from exc


def _wind_to_ms(value: float, unit: str) -> float:
    unit = (unit or "").lower()
    if "km" in unit:
        return value / 3.6
    if "mph" in unit:
        return value * 0.44704
    if "kn" in unit or unit.endswith("kt"):
        return value * 0.514444
    return value


def _hour_label(stamp: str) -> str:
    try:
        return f"{int(stamp[11:13]):02d}시"
    except (ValueError, IndexError):
        return stamp


def current(lat: float, lon: float, fetch=None) -> Weather:
    url = _forecast_url(lat, lon)
    if fetch is None:
        def fetch(u):
            return _http_get_json(u, timeout=TIMEOUT_S)
    try:
        data = fetch(url)
    except WeatherError:
        raise
    except Exception as exc:
        raise WeatherError(f"weather request failed: {exc}") from exc
    if not isinstance(data, dict):
        raise WeatherError("weather response was not a JSON object")

    current_data = data.get("current")
    hourly_data = data.get("hourly")
    if not isinstance(current_data, dict) or not isinstance(hourly_data, dict):
        raise WeatherError("weather response missing current or hourly data")

    try:
        code = int(current_data["weather_code"])
    except (KeyError, TypeError, ValueError) as exc:
        raise WeatherError("weather response missing weather_code") from exc

    temp_c = _as_float(current_data.get("temperature_2m"), "temperature_2m")
    feels_c = _as_float(current_data.get("apparent_temperature"), "apparent_temperature")
    humidity = _as_float(current_data.get("relative_humidity_2m"), "relative_humidity_2m")
    precip_mm = _as_float(current_data.get("precipitation", 0.0), "precipitation")
    units = data.get("current_units") if isinstance(data.get("current_units"), dict) else {}
    wind_unit = str(units.get("wind_speed_10m", "m/s"))
    wind_ms = _wind_to_ms(_as_float(current_data.get("wind_speed_10m", 0.0), "wind_speed_10m"), wind_unit)
    is_day = bool(int(current_data.get("is_day", 1)))

    times = hourly_data.get("time") if isinstance(hourly_data.get("time"), list) else []
    temps = hourly_data.get("temperature_2m") if isinstance(hourly_data.get("temperature_2m"), list) else []
    probs = hourly_data.get("precipitation_probability") if isinstance(hourly_data.get("precipitation_probability"), list) else []
    stamp = str(current_data.get("time") or "")
    start = 0
    key = stamp[:13]
    if key:
        for index, entry in enumerate(times):
            if str(entry)[:13] == key:
                start = index
                break

    hourly: list[HourPoint] = []
    for index in range(start, min(start + 12, len(times))):
        entry_time = str(times[index])
        raw_temp = temps[index] if index < len(temps) and temps[index] is not None else temp_c
        raw_prob = probs[index] if index < len(probs) and probs[index] is not None else 0.0
        hourly.append(
            HourPoint(
                hour=_hour_label(entry_time),
                temp_c=_as_float(raw_temp, "hourly temperature"),
                precip_prob=_as_float(raw_prob, "hourly precipitation probability"),
            )
        )

    condition = condition_from_code(code)
    return Weather(
        temp_c=temp_c,
        feels_c=feels_c,
        humidity=humidity,
        precip_mm=precip_mm,
        wind_ms=wind_ms,
        code=code,
        condition=condition,
        is_day=is_day,
        hourly=hourly,
        label_ko=LABELS_KO[condition],
    )


WEEKDAYS = {"월요일": 0, "화요일": 1, "수요일": 2, "목요일": 3, "금요일": 4, "토요일": 5, "일요일": 6}


def day_offsets(when: str | None, today: date) -> list[int]:
    """Days from ``today`` that a spoken period refers to; [0] means "now / today" (also when unknown)."""
    when = (when or "").replace(" ", "")
    if when in ("내일", "나일"):
        return [1]
    if when in ("모레", "모래"):
        return [2]
    if when == "글피":
        return [3]
    if "주말" in when:
        to_saturday = (5 - today.weekday()) % 7
        if today.weekday() == 6:
            to_saturday = 6  # on Sunday "the weekend" is the coming one
        return [to_saturday, to_saturday + 1]
    if when in ("이번주", "일주일", "한주"):
        return list(range(7))
    for name, index in WEEKDAYS.items():
        if when.startswith(name):
            return [(index - today.weekday()) % 7 or 7]
    return [0]


@dataclass(frozen=True)
class DayForecast:
    label: str
    date: str
    temp_max: float
    temp_min: float
    precip_max: float
    peak_hour: str
    code: int
    condition: str
    is_snow: bool
    hourly: list[HourPoint] = field(default_factory=list)
    label_ko: str = ""


def forecast(lat: float, lon: float, day: int, fetch=None, today: date | None = None, label: str | None = None) -> DayForecast:
    """One day of the hourly forecast (``day`` days after ``today``), named as the boss named it."""
    url = _forecast_url(lat, lon)
    if fetch is None:
        def fetch(u):
            return _http_get_json(u, timeout=TIMEOUT_S)
    try:
        data = fetch(url)
    except WeatherError:
        raise
    except Exception as exc:
        raise WeatherError(f"weather request failed: {exc}") from exc
    hourly = data.get("hourly") if isinstance(data, dict) else None
    if not isinstance(hourly, dict):
        raise WeatherError("weather response missing hourly data")
    today = today or date.today()
    target = (today + timedelta(days=day)).isoformat()
    times = hourly.get("time") if isinstance(hourly.get("time"), list) else []
    rows = [i for i, stamp in enumerate(times) if str(stamp)[:10] == target]
    if not rows:
        raise WeatherError(f"no forecast for {target}")
    temps = hourly.get("temperature_2m") or []
    probs = hourly.get("precipitation_probability") or []
    codes = hourly.get("weather_code") or []
    points, day_codes = [], []
    for i in rows:
        points.append(HourPoint(
            hour=f"{int(str(times[i])[11:13]):02d}시",
            temp_c=_as_float(temps[i] if i < len(temps) and temps[i] is not None else 0.0, "hourly temperature"),
            precip_prob=_as_float(probs[i] if i < len(probs) and probs[i] is not None else 0.0, "hourly precipitation probability"),
        ))
        if i < len(codes) and codes[i] is not None:
            day_codes.append(int(codes[i]))
    peak = max(points, key=lambda point: point.precip_prob)
    code = max(set(day_codes), key=day_codes.count) if day_codes else 0
    condition = condition_from_code(code)
    labels = {1: "내일", 2: "모레", 3: "글피"}
    weekday = "월화수목금토일"[date.fromisoformat(target).weekday()]
    label = label or labels.get(day) or f"{target[5:7]}/{target[8:10]} ({weekday})"
    return DayForecast(
        label=label, date=target,
        temp_max=max(point.temp_c for point in points), temp_min=min(point.temp_c for point in points),
        precip_max=peak.precip_prob, peak_hour=peak.hour, code=code, condition=condition,
        is_snow=condition == "snow", hourly=points, label_ko=LABELS_KO[condition],
    )


def _reverse_url(lat: float, lon: float) -> str:
    query = urlencode(
        {
            "format": "jsonv2",
            "lat": lat,
            "lon": lon,
            "accept-language": "ko",
            "zoom": 10,
        }
    )
    return f"{NOMINATIM_URL}/reverse?{query}"


_places: dict[tuple[float, float], str] = {}  # the source allows one request a second, and towns do not move


def place_name(lat: float, lon: float, fetch=None) -> str | None:
    if fetch is not None:
        return _town(fetch, lat, lon)
    near = (round(lat, 2), round(lon, 2))
    if near not in _places and (town := _town(_http_get_json, lat, lon)):
        _places[near] = town
    return _places.get(near)


def _town(fetch, lat: float, lon: float) -> str | None:
    try:
        data = fetch(_reverse_url(lat, lon))
    except Exception:
        return None
    if not isinstance(data, dict):
        return None

    address = data.get("address")
    if isinstance(address, dict):
        primary = ""
        for key in ("city", "town", "village", "municipality", "county", "state"):
            value = address.get(key)
            if isinstance(value, str) and value.strip():
                primary = value.strip()
                break
        secondary = ""
        for key in ("city_district", "borough", "district", "suburb"):
            value = address.get(key)
            if isinstance(value, str) and value.strip():
                secondary = value.strip()
                break
        parts = []
        if primary:
            parts.append(primary)
        if secondary and secondary != primary and secondary not in primary:
            parts.append(secondary)
        if parts:
            return " ".join(parts)

    display = data.get("display_name")
    if isinstance(display, str) and display.strip():
        head = display.split(",")[0].strip()
        return head or None
    return None


def find_place(name: str, fetch=None) -> dict | None:
    """Where a town the boss named is; None when the word is no town ("바깥", "회사")."""
    if fetch is None:
        def fetch(url):
            return _http_get_json(url)
    for query in dict.fromkeys((name, name.removesuffix("도"))):
        found = fetch(f"{NOMINATIM_URL}/search?" + urlencode(
            {"q": query, "format": "jsonv2", "limit": 1, "accept-language": "ko", "layer": "address"}))
        if found and float(found[0].get("importance") or 0) >= KNOWN_PLACE:
            return {"lat": float(found[0]["lat"]), "lon": float(found[0]["lon"]), "name": name}
    return None


def air(lat: float, lon: float, fetch=None) -> dict:
    """Fine dust now, graded as the Korean environment ministry does."""
    if fetch is None:
        def fetch(url):
            return _http_get_json(url)
    now = fetch(f"{AIR_URL}?latitude={lat}&longitude={lon}&current=pm10,pm2_5&timezone=auto")["current"]
    level = max(sum(now["pm10"] > limit for limit in (30, 80, 150)), sum(now["pm2_5"] > limit for limit in (15, 35, 75)))
    return {"pm10": round(now["pm10"]), "pm2_5": round(now["pm2_5"]), "grade": ("좋음", "보통", "나쁨", "매우 나쁨")[level]}


def look(lat: float, lon: float, place: str | None = None, fetch=None) -> dict:
    """Everything known about the weather at a place, as one set of facts for screen and voice."""
    get = fetch or _http_get_json
    pool = ThreadPoolExecutor(3)
    try:
        sky = pool.submit(get, _forecast_url(lat, lon))
        named = pool.submit(place_name, lat, lon, fetch) if place is None else None
        dust = pool.submit(air, lat, lon, fetch)
        try:
            data = sky.result()
        except Exception as exc:
            raise WeatherError(f"weather request failed: {exc}") from exc
        where = place or named.result() or "여기"
        with contextlib.suppress(Exception):  # the weather is worth telling without the dust
            data["air"] = dust.result(timeout=DUST_WAIT_S)
    finally:
        pool.shutdown(wait=False)
    w = current(lat, lon, fetch=lambda _: data)
    first = date.fromisoformat(str(data["current"]["time"])[:10])
    days = []
    for offset in range(7):
        try:
            f = forecast(lat, lon, offset, fetch=lambda _: data, today=first, label="오늘" if offset == 0 else None)
        except WeatherError:
            break  # the forecast ends here
        days.append({"day": f.label, "date": f.date, "weekday": "월화수목금토일"[date.fromisoformat(f.date).weekday()] + "요일",
                     "sky": f.label_ko, "condition": f.condition, "high": round(f.temp_max), "low": round(f.temp_min),
                     "rain_chance": round(f.precip_max), "rain_peak": hour_ko(int(f.peak_hour[:-1]))})
    facts = {
        "place": re.sub(r"(?:특별자치|광역|특별)[시도]", "", where),
        "now": {"sky": w.label_ko, "condition": w.condition, "temp": round(w.temp_c), "feels": round(w.feels_c),
                "humidity": round(w.humidity), "wind_ms": round(w.wind_ms, 1), "rain_mm": w.precip_mm, "is_day": w.is_day},
        "next_hours": [{"time": hour_ko(int(p.hour[:-1])), "temp": round(p.temp_c), "rain_chance": round(p.precip_prob)}
                       for p in w.hourly],
        "days": days,
    }
    if "air" in data:
        facts["air"] = data["air"]
    return facts


def temp_ko(celsius: float) -> str:
    value = round(celsius)
    return f"영하 {-value}도" if value < 0 else f"{value}도"


def tell_now(facts: dict) -> str:
    """The weather now in one or two spoken sentences."""
    now = facts["now"]
    said = f"지금 {josa(facts['place'], '은', '는')} {_SKY_NOW[now['condition']]} {temp_ko(now['temp'])}예요."
    feels = f"체감은 {temp_ko(now['feels'])}" if abs(now["feels"] - now["temp"]) >= 2 else ""
    wettest = max(facts["next_hours"], key=lambda hour: hour["rain_chance"], default=None)
    rain = ""
    if now["condition"] not in _WET and wettest and wettest["rain_chance"] >= 30:
        rain = f"{wettest['time']}쯤 {'눈이나 비가' if wettest['temp'] <= 1 else '비가'} 올 확률이 {wettest['rain_chance']}퍼센트예요."
    if feels and rain:
        return f"{said} {feels}고, {rain}"
    return " ".join(part for part in (said, feels and f"{feels}예요.", rain) if part)


def tell_days(facts: dict, offsets: list[int]) -> str:
    """The weather of one or two coming days in spoken sentences."""
    out, rains = [], []
    for offset in offsets:
        day = facts["days"][offset]
        name = day["day"] if len(offsets) == 1 and offset <= 3 else day["weekday"]
        where = "" if out else facts["place"] + " "
        sky = re.sub(r"(오|내리|치)고$", r"\1겠고", _SKY_NOW[day["condition"]])
        out.append(f"{where}{josa(name, '은', '는')} {sky} {temp_ko(day['low'])}에서 {temp_ko(day['high'])} 사이예요.")
        if day["rain_chance"] >= 30:
            wet = _WET.get(day["condition"]) or ("눈이나 비" if day["low"] <= 0 else "비")
            when = day["rain_peak"] if len(offsets) == 1 else f"{day['weekday']} {day['rain_peak']}"
            rains.append(f"{when}쯤 {josa(wet, '이', '가')} 올 확률이 {day['rain_chance']}퍼센트예요.")
    return " ".join([*out, *(rains or ["비 소식은 없어요."])])
