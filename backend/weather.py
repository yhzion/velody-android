"""Current weather and weather card via Open-Meteo and Nominatim."""

from __future__ import annotations

import json
import urllib.request
from dataclasses import dataclass, field
from datetime import date, timedelta
from urllib.parse import urlencode

OPEN_METEO_URL = "https://api.open-meteo.com/v1/forecast"
NOMINATIM_URL = "https://nominatim.openstreetmap.org/reverse"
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
    """Map every WMO weather code 0..99 to one of the scene conditions."""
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
        "&forecast_days=7&timezone=Asia%2FSeoul&wind_speed_unit=ms"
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


def day_card(f: DayForecast, place: str | None) -> dict:
    every_third = f.hourly[::3] or f.hourly
    blocks = [
        {"type": "metric", "label": "최고", "value": f"{round(f.temp_max)}", "unit": "°C"},
        {"type": "metric", "label": "최저", "value": f"{round(f.temp_min)}", "unit": "°C"},
        {"type": "metric", "label": "강수 확률", "value": f"{round(f.precip_max)}", "unit": "%"},
        {"type": "line_chart", "points": [{"x": p.hour, "y": p.temp_c} for p in every_third], "unit": "°C"},
    ]
    if f.precip_max > 0:
        blocks.append({"type": "bar_chart", "items": [{"label": p.hour, "value": p.precip_prob} for p in every_third], "unit": "%"})
    else:
        blocks.append({"type": "text", "text": "비 소식 없어요", "size": "m"})
    return {
        "id": "forecast", "kind": "weather",
        "title": f"{place} {f.label} 날씨" if place else f"{f.label} 날씨",
        "subtitle": f.label_ko, "accent": "#7cd6f4", "blocks": blocks, "ttl_s": 600,
    }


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
    return f"{NOMINATIM_URL}?{query}"


def place_name(lat: float, lon: float, fetch=None) -> str | None:
    if fetch is None:
        def fetch(url):
            return _http_get_json(url, headers={"User-Agent": USER_AGENT}, timeout=TIMEOUT_S)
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


def weather_card(w: Weather, place: str | None) -> dict:
    title = f"{place} 날씨" if place else "날씨"
    blocks = [
        {"type": "metric", "label": "기온", "value": f"{round(w.temp_c)}", "unit": "°C"},
        {"type": "metric", "label": "체감", "value": f"{round(w.feels_c)}", "unit": "°C"},
        {"type": "metric", "label": "습도", "value": f"{round(w.humidity)}", "unit": "%"},
        {"type": "metric", "label": "바람", "value": f"{w.wind_ms:.1f}", "unit": "m/s"},
        {
            "type": "line_chart",
            "points": [{"x": point.hour, "y": float(point.temp_c)} for point in w.hourly],
            "unit": "°C",
        },
    ]
    if any(point.precip_prob > 0 for point in w.hourly):
        blocks.append({
            "type": "bar_chart",
            "items": [{"label": point.hour, "value": float(point.precip_prob)} for point in w.hourly],
            "unit": "%",
        })
    elif w.hourly:
        blocks.append({"type": "text", "text": f"앞으로 {len(w.hourly)}시간 비 소식 없어요", "size": "m"})
    return {
        "id": "weather",
        "kind": "weather",
        "title": title,
        "subtitle": w.label_ko,
        "accent": "#7cd6f4",
        "blocks": blocks,
        "ttl_s": 600,
    }
