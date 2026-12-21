"""Scene director: deterministic rule scene followed by per-call variation."""

from __future__ import annotations

import colorsys
import copy
import json
import random
import re
from datetime import datetime
from zoneinfo import ZoneInfo

KST = ZoneInfo("Asia/Seoul")
ORB_SHAPES = ("sphere", "blob", "ribbon", "swarm")
_HEX_RE = re.compile(r"^#[0-9a-fA-F]{6}$")

PALETTES = {
    "dawn": {
        "bg": ["#2b1b4d", "#7a3b69"],
        "orb": ["#ffb4a2", "#ffd6a5", "#e5989b"],
        "text": "#fff1f2",
        "accent": "#ffb4a2",
    },
    "day": {
        "bg": ["#0b2545", "#134074"],
        "orb": ["#8ecae6", "#a5d8ff", "#ffffff"],
        "text": "#f1f7ff",
        "accent": "#8ecae6",
    },
    "golden_hour": {
        "bg": ["#3b1f2b", "#8a4b2a"],
        "orb": ["#ffb703", "#fb8500", "#ffd166"],
        "text": "#fff4e0",
        "accent": "#ffb703",
    },
    "night": {
        "bg": ["#05060a", "#0c1330"],
        "orb": ["#7cd6f4", "#9b8cff", "#ff9ec7"],
        "text": "#f2f4ff",
        "accent": "#7cd6f4",
    },
    "rain": {
        "bg": ["#0d1b2a", "#1b263b"],
        "orb": ["#6c8ead", "#a9c1d9", "#e0fbfc"],
        "text": "#e8f1f8",
        "accent": "#7fb3d5",
    },
    "storm": {
        "bg": ["#07070d", "#1a1a2e"],
        "orb": ["#8b8fa3", "#c4c9d6", "#f1f1f1"],
        "text": "#eef1f7",
        "accent": "#f2c14e",
    },
    "snow": {
        "bg": ["#1a2433", "#2c3e50"],
        "orb": ["#e8f1ff", "#cfe3ff", "#ffffff"],
        "text": "#f4f8ff",
        "accent": "#bcd9ff",
    },
    "christmas": {
        "bg": ["#0e2e1d", "#3b0a0f"],
        "orb": ["#ff4d4d", "#ffd166", "#2ecc71"],
        "text": "#fff7e6",
        "accent": "#ffd166",
    },
    "fog": {
        "bg": ["#3a3f44", "#565d63"],
        "orb": ["#9aa0a6", "#b8bec4", "#8a9196"],
        "text": "#e3e6e8",
        "accent": "#aeb6bd",
    },
    "stars": {
        "bg": ["#02030a", "#0a1226"],
        "orb": ["#c7d2fe", "#93c5fd", "#fbcfe8"],
        "text": "#eef2ff",
        "accent": "#c7d2fe",
    },
    "leaves": {
        "bg": ["#2d1b0e", "#5a2d0c"],
        "orb": ["#e07a5f", "#f2cc8f", "#81b29a"],
        "text": "#fdf0d5",
        "accent": "#e07a5f",
    },
    "spring": {
        "bg": ["#2b1a2e", "#5a2d48"],
        "orb": ["#ffc2d1", "#ffe5ec", "#a2d2ff"],
        "text": "#fff5f8",
        "accent": "#ffc2d1",
    },
    "confetti": {
        "bg": ["#1a1033", "#3b1c5a"],
        "orb": ["#ff6ec7", "#ffd93d", "#6bcbff"],
        "text": "#fff7ff",
        "accent": "#ff6ec7",
    },
    "fireflies": {
        "bg": ["#06121a", "#0d2b24"],
        "orb": ["#f6e27a", "#b8f2a1", "#7fffd4"],
        "text": "#effff5",
        "accent": "#f6e27a",
    },
}

_REQUEST_KEYWORDS = (
    ("christmas", ("크리스마스", "성탄", "산타", "christmas", "xmas")),
    ("storm", ("폭풍", "뇌우", "천둥", "번개", "storm", "thunder")),
    ("rain", ("비 오는", "비오는", "소나기", "장마", "우산", "빗소리", "빗방울", "rain")),
    ("snow", ("눈 오는", "눈오는", "폭설", "눈이", "snow", "겨울", "winter")),
    ("stars", ("별", "밤하늘", "은하", "우주", "stars", "starry", "night sky")),
    ("confetti", ("축제", "파티", "축하", "생일", "confetti", "party", "celebration")),
    ("fireflies", ("반딧불", "여름밤", "fireflies", "firefly")),
    ("spring", ("벚꽃", "봄", "cherry blossom", "spring")),
    ("leaves", ("가을", "낙엽", "단풍", "autumn", "leaves")),
    ("fog", ("안개", "fog", "mist")),
    ("clear", ("맑은", "화창", "맑음", "맑게", "clear sky", "sunny")),
    ("rain", ("비",)),
    ("snow", ("눈",)),
)

_UPBEAT_WORDS = (
    "신나", "신남", "신나는", "upbeat", "happy", "행복", "energetic", "energy",
    "dance", "댄스", "party", "파티", "축제", "fast", "빠른", "흥", "lively",
    "pop", "팝", "rock", "락", "힙합", "hip hop", "hiphop", "edm", "페스티벌",
    "festival", "exciting", "설레", "텐션",
)
_CALM_WORDS = (
    "잔잔", "조용", "차분", "calm", "slow", "느린", "relax", "편안", "ballad",
    "발라드", "lofi", "lo-fi", "lo fi", "acoustic", "어쿠스틱", "piano", "피아노",
    "sleep", "수면", "자장", "study", "공부", "집중", "focus", "chill", "mellow",
    "soft", "부드러",
)


def _palette(name: str) -> dict:
    return copy.deepcopy(PALETTES[name])


def _clamp01(value: float) -> float:
    return max(0.0, min(1.0, float(value)))


def _resolve_now(value) -> datetime:
    if value is None:
        return datetime.now(KST)
    if value.tzinfo is None:
        return value.replace(tzinfo=KST)
    return value.astimezone(KST)


def _time_key(hour: int) -> str:
    if 5 <= hour < 8:
        return "dawn"
    if 8 <= hour < 17:
        return "day"
    if 17 <= hour < 20:
        return "golden_hour"
    return "night"


def _wget(weather, key: str, default=None):
    if isinstance(weather, dict):
        return weather.get(key, default)
    return getattr(weather, key, default)


def _wind_from_ms(wind_ms: float, base: float) -> float:
    return round(_clamp01(base + float(wind_ms or 0.0) * 0.035), 3)


def _apply_theme(scene: dict, theme: str, now: datetime, is_day: bool = True) -> None:
    scene["theme"] = theme
    scene["id"] = theme
    scene["typography"] = {"font": "sans", "decoration": "none"}
    if theme == "christmas":
        scene["palette"] = _palette("christmas")
        scene["particles"] = {"kind": "snow", "density": 0.7, "speed": 0.3, "wind": 0.15}
        scene["orb"] = {"shape": "sphere", "energy": 0.6}
        scene["typography"] = {"font": "rounded", "decoration": "santa_hat"}
        scene["ambient"] = {"lightning": False, "vignette": 0.3}
    elif theme == "storm":
        scene["palette"] = _palette("storm")
        scene["particles"] = {"kind": "storm", "density": 0.9, "speed": 0.85, "wind": 0.6}
        scene["orb"] = {"shape": "swarm", "energy": 0.75}
        scene["ambient"] = {"lightning": True, "vignette": 0.5}
    elif theme == "rain":
        scene["palette"] = _palette("rain")
        scene["particles"] = {"kind": "rain", "density": 0.55, "speed": 0.6, "wind": 0.2}
        scene["orb"] = {"shape": "blob", "energy": 0.45}
        scene["ambient"] = {"lightning": False, "vignette": 0.4}
    elif theme == "snow":
        scene["palette"] = _palette("snow")
        scene["particles"] = {"kind": "snow", "density": 0.65, "speed": 0.3, "wind": 0.2}
        scene["orb"] = {"shape": "sphere", "energy": 0.5}
        scene["ambient"] = {"lightning": False, "vignette": 0.3}
    elif theme == "stars":
        scene["palette"] = _palette("stars")
        scene["particles"] = {"kind": "stars", "density": 0.5, "speed": 0.05, "wind": 0.0}
        scene["orb"] = {"shape": "sphere", "energy": 0.4}
        scene["ambient"] = {"lightning": False, "vignette": 0.35}
    elif theme == "confetti":
        scene["palette"] = _palette("confetti")
        scene["particles"] = {"kind": "confetti", "density": 0.7, "speed": 0.55, "wind": 0.1}
        scene["orb"] = {"shape": "ribbon", "energy": 0.65}
        scene["ambient"] = {"lightning": False, "vignette": 0.25}
    elif theme == "fireflies":
        scene["palette"] = _palette("fireflies")
        scene["particles"] = {"kind": "fireflies", "density": 0.45, "speed": 0.22, "wind": 0.05}
        scene["orb"] = {"shape": "blob", "energy": 0.5}
        scene["ambient"] = {"lightning": False, "vignette": 0.35}
    elif theme == "leaves":
        scene["palette"] = _palette("leaves")
        scene["particles"] = {"kind": "leaves", "density": 0.5, "speed": 0.32, "wind": 0.35}
        scene["orb"] = {"shape": "ribbon", "energy": 0.45}
        scene["ambient"] = {"lightning": False, "vignette": 0.35}
    elif theme == "spring":
        scene["palette"] = _palette("spring")
        scene["particles"] = {"kind": "leaves", "density": 0.45, "speed": 0.28, "wind": 0.25}
        scene["orb"] = {"shape": "blob", "energy": 0.5}
        scene["ambient"] = {"lightning": False, "vignette": 0.3}
    elif theme == "fog":
        scene["palette"] = _palette("fog")
        scene["particles"] = {"kind": "none", "density": 0.0, "speed": 0.1, "wind": 0.0}
        scene["orb"] = {"shape": "sphere", "energy": 0.35}
        scene["ambient"] = {"lightning": False, "vignette": 0.6}
    elif theme == "clear":
        night = (not is_day) or not (6 <= now.hour < 20)
        if night:
            _apply_theme(scene, "stars", now, is_day)
            scene["theme"] = "clear"
            scene["id"] = "clear"
        else:
            scene["palette"] = _palette("day")
            scene["particles"] = {"kind": "none", "density": 0.0, "speed": 0.2, "wind": 0.0}
            scene["orb"] = {"shape": "sphere", "energy": 0.55}
            scene["ambient"] = {"lightning": False, "vignette": 0.25}


def _match_request(request: str) -> str | None:
    text = (request or "").casefold()
    if not text:
        return None
    for theme, keywords in _REQUEST_KEYWORDS:
        if any(keyword in text for keyword in keywords):
            return theme
    return None


def _music_mood(text: str) -> str | None:
    lowered = (text or "").casefold()
    if any(word in lowered for word in _UPBEAT_WORDS):
        return "upbeat"
    if any(word in lowered for word in _CALM_WORDS):
        return "calm"
    return None


def _base_scene(now: datetime) -> dict:
    key = _time_key(now.hour)
    return {
        "id": key,
        "theme": key,
        "palette": _palette(key),
        "particles": {"kind": "none", "density": 0.0, "speed": 0.2, "wind": 0.0},
        "orb": {"shape": "sphere", "energy": 0.5},
        "typography": {"font": "sans", "decoration": "none"},
        "ambient": {"lightning": False, "vignette": 0.3},
        "caption": None,
    }


def _signature(scene: dict) -> tuple:
    if not isinstance(scene, dict):
        return ()
    palette = scene.get("palette") or {}
    particles = scene.get("particles") or {}
    orb = scene.get("orb") or {}
    return (
        tuple(palette.get("bg") or []),
        tuple(palette.get("orb") or []),
        palette.get("text"),
        palette.get("accent"),
        particles.get("kind"),
        round(float(particles.get("density", 0.0) or 0.0), 4),
        round(float(particles.get("speed", 0.0) or 0.0), 4),
        round(float(particles.get("wind", 0.0) or 0.0), 4),
        orb.get("shape"),
        round(float(orb.get("energy", 0.0) or 0.0), 4),
    )


def _rgb_to_hex(rgb) -> str:
    return "#" + "".join(f"{max(0, min(255, int(round(channel)))):02x}" for channel in rgb)


def _shift_color(color: str, shift_deg: float, sat_mul: float = 1.0, val_mul: float = 1.0) -> str:
    if not isinstance(color, str) or not _HEX_RE.match(color):
        return color
    red, green, blue = (int(color[i : i + 2], 16) / 255.0 for i in (1, 3, 5))
    hue, sat, val = colorsys.rgb_to_hsv(red, green, blue)
    hue = (hue + shift_deg / 360.0) % 1.0
    sat = max(0.0, min(1.0, sat * sat_mul))
    val = max(0.0, min(1.0, val * val_mul))
    red, green, blue = colorsys.hsv_to_rgb(hue, sat, val)
    return _rgb_to_hex((red * 255.0, green * 255.0, blue * 255.0))


def _vary(scene: dict, rng: random.Random, history_sigs: set[tuple]) -> dict:
    for attempt in range(80):
        candidate = copy.deepcopy(scene)
        shift = rng.uniform(-18.0, 18.0)
        sat = 1.0 + rng.uniform(-0.08, 0.08)
        val = 1.0 + rng.uniform(-0.08, 0.08)
        palette = scene["palette"]
        candidate["palette"] = {
            "bg": [_shift_color(color, shift, sat, val) for color in palette["bg"]],
            "orb": [_shift_color(color, shift, sat, val) for color in palette["orb"]],
            "text": palette["text"],
            "accent": _shift_color(palette["accent"], shift, sat, val),
        }
        particles = candidate["particles"]
        density_delta = rng.uniform(-0.12, 0.12)
        speed_delta = rng.uniform(-0.1, 0.1)
        wind_delta = rng.uniform(-0.08, 0.08)
        if particles["kind"] != "none":
            density_scale = 0.5 if attempt == 0 else 1.0
            particles["density"] = _clamp01(float(particles.get("density", 0.5)) + density_delta * density_scale)
            particles["speed"] = _clamp01(float(particles.get("speed", 0.5)) + speed_delta)
            particles["wind"] = _clamp01(float(particles.get("wind", 0.0)) + wind_delta)
        elif attempt > 0:
            particles["speed"] = _clamp01(float(particles.get("speed", 0.2)) + speed_delta)
        particles["density"] = round(float(particles.get("density", 0.0)), 3)
        particles["speed"] = round(float(particles.get("speed", 0.2)), 3)
        particles["wind"] = round(float(particles.get("wind", 0.0)), 3)
        candidate["orb"]["shape"] = rng.choice(ORB_SHAPES)
        candidate["orb"]["energy"] = round(
            _clamp01(float(scene["orb"].get("energy", 0.5)) + rng.uniform(-0.08, 0.08)), 3
        )
        if _signature(candidate) not in history_sigs:
            return candidate
    # Deterministic fallback: shift hue and brightness by history count.
    candidate = copy.deepcopy(scene)
    step = len(history_sigs) + 1
    shift = (step * 23) % 360
    val = 1.0 + 0.04 * (step % 7)
    palette = scene["palette"]
    candidate["palette"] = {
        "bg": [_shift_color(color, shift, 1.0, val) for color in palette["bg"]],
        "orb": [_shift_color(color, shift, 1.0, val) for color in palette["orb"]],
        "text": palette["text"],
        "accent": _shift_color(palette["accent"], shift, 1.0, val),
    }
    return candidate


def _extract_json_object(raw: str) -> dict | None:
    text = raw.strip()
    if text.startswith("```"):
        text = re.sub(r"^```[A-Za-z]*\s*", "", text)
        text = re.sub(r"\s*```$", "", text)
    start = text.find("{")
    end = text.rfind("}")
    if start == -1 or end == -1 or end < start:
        return None
    try:
        data = json.loads(text[start : end + 1])
    except (json.JSONDecodeError, ValueError):
        return None
    return data if isinstance(data, dict) else None


def _valid_palette(palette) -> bool:
    if not isinstance(palette, dict):
        return False
    for key, length in (("bg", 2), ("orb", 3)):
        colors = palette.get(key)
        if not isinstance(colors, list) or len(colors) != length:
            return False
        if not all(isinstance(color, str) and _HEX_RE.match(color) for color in colors):
            return False
    for key in ("text", "accent"):
        color = palette.get(key)
        if not isinstance(color, str) or not _HEX_RE.match(color):
            return False
    return True


def _apply_creative(scene: dict, creative, history_sigs: set[tuple]) -> dict | None:
    prompt = (
        f"지금 벨로디 화면의 테마는 '{scene['theme']}'입니다. "
        "짧고 장난스러운 한국어 캡션(20자 이내)과 어울리는 팔레트를 아래 JSON 형식으로만 답하세요.\n"
        '{"caption": "...", "palette": {"bg": ["#rrggbb", "#rrggbb"], '
        '"orb": ["#rrggbb", "#rrggbb", "#rrggbb"], "text": "#rrggbb", "accent": "#rrggbb"}}'
    )
    try:
        raw = creative(prompt)
    except Exception:
        return None
    if not isinstance(raw, str):
        return None
    data = _extract_json_object(raw)
    if data is None:
        return None
    caption = data.get("caption")
    palette = data.get("palette")
    if not isinstance(caption, str):
        return None
    caption = caption.strip()
    if not caption or len(caption) > 20:
        return None
    if not _valid_palette(palette):
        return None
    candidate = copy.deepcopy(scene)
    candidate["caption"] = caption
    candidate["palette"] = {
        "bg": [color.lower() for color in palette["bg"]],
        "orb": [color.lower() for color in palette["orb"]],
        "text": palette["text"].lower(),
        "accent": palette["accent"].lower(),
    }
    if _signature(candidate) in history_sigs:
        for step in range(1, 25):
            shift = 7.0 * step
            candidate["palette"] = {
                "bg": [_shift_color(color, shift) for color in candidate["palette"]["bg"]],
                "orb": [_shift_color(color, shift) for color in candidate["palette"]["orb"]],
                "text": candidate["palette"]["text"],
                "accent": _shift_color(candidate["palette"]["accent"], shift),
            }
            if _signature(candidate) not in history_sigs:
                break
    return candidate


def scene_for(ctx: dict | None = None, history=(), rng=None, creative=None) -> dict:
    ctx = dict(ctx or {})
    now = _resolve_now(ctx.get("now"))
    random_source = rng if rng is not None else random.Random()
    scene = _base_scene(now)
    is_day_guess = 6 <= now.hour < 20
    weather = ctx.get("weather")
    request = str(ctx.get("request") or "").strip()

    matched_theme = _match_request(request)
    if matched_theme is not None:
        _apply_theme(scene, matched_theme, now, is_day_guess)
    else:
        weather_theme_applied = False
        if weather is not None:
            condition = str(_wget(weather, "condition", "") or "")
            is_day = bool(_wget(weather, "is_day", True))
            wind_ms = float(_wget(weather, "wind_ms", 0.0) or 0.0)
            if condition == "thunderstorm":
                _apply_theme(scene, "storm", now, is_day)
                scene["particles"]["wind"] = _wind_from_ms(wind_ms, 0.6)
                weather_theme_applied = True
            elif condition in ("rain", "heavy_rain", "drizzle"):
                _apply_theme(scene, "rain", now, is_day)
                density, speed, wind_base = {
                    "drizzle": (0.3, 0.4, 0.1),
                    "rain": (0.6, 0.6, 0.25),
                    "heavy_rain": (0.95, 0.85, 0.5),
                }[condition]
                scene["particles"] = {
                    "kind": "rain",
                    "density": density,
                    "speed": speed,
                    "wind": _wind_from_ms(wind_ms, wind_base),
                }
                weather_theme_applied = True
            elif condition == "snow":
                _apply_theme(scene, "snow", now, is_day)
                scene["particles"]["wind"] = _wind_from_ms(wind_ms, 0.15)
                weather_theme_applied = True
            elif condition == "fog":
                _apply_theme(scene, "fog", now, is_day)
                weather_theme_applied = True
            elif condition == "clear" and not is_day:
                _apply_theme(scene, "stars", now, is_day)
                weather_theme_applied = True

        is_christmas = now.month == 12 and 20 <= now.day <= 26
        if is_christmas:
            if scene["particles"]["kind"] not in ("rain", "storm"):
                scene["particles"] = {
                    "kind": "snow",
                    "density": 0.7,
                    "speed": 0.3,
                    "wind": max(0.15, float(scene["particles"].get("wind", 0.0))),
                }
            scene["theme"] = "christmas"
            scene["id"] = "christmas"
            scene["palette"] = _palette("christmas")
            scene["typography"] = {"font": "rounded", "decoration": "santa_hat"}
            scene["ambient"] = {
                "lightning": scene["ambient"]["lightning"],
                "vignette": max(0.3, float(scene["ambient"]["vignette"])),
            }
        elif not weather_theme_applied:
            is_new_year = (now.month == 12 and now.day == 31) or (now.month == 1 and now.day == 1)
            if is_new_year:
                if scene["particles"]["kind"] == "none":
                    _apply_theme(scene, "confetti", now, is_day_guess)
            elif now.month in (10, 11) and scene["particles"]["kind"] == "none":
                _apply_theme(scene, "leaves", now, is_day_guess)

        music = ctx.get("music")
        mood_text = ""
        if isinstance(music, dict):
            mood_text = str(music.get("mood") or "")
        elif isinstance(music, str):
            mood_text = music
        if ctx.get("mood"):
            mood_text = f"{mood_text} {ctx['mood']}".strip()
        if mood_text:
            mood = _music_mood(mood_text)
            if mood == "upbeat":
                had_particles = scene["particles"]["kind"] != "none"
                if not had_particles:
                    theme = "confetti" if 8 <= now.hour < 18 else "fireflies"
                    _apply_theme(scene, theme, now, is_day_guess)
                scene["orb"]["energy"] = min(1.0, float(scene["orb"]["energy"]) + 0.25)
                if had_particles:
                    scene["particles"]["speed"] = min(1.0, float(scene["particles"]["speed"]) * 1.2)
            elif mood == "calm":
                scene["orb"]["energy"] = max(0.05, float(scene["orb"]["energy"]) - 0.2)
                if scene["particles"]["kind"] == "none":
                    scene["particles"] = {"kind": "fireflies", "density": 0.25, "speed": 0.15, "wind": 0.03}
                else:
                    scene["particles"]["speed"] = max(0.03, float(scene["particles"]["speed"]) * 0.5)
                    scene["particles"]["density"] = max(0.05, float(scene["particles"]["density"]) * 0.8)

    history_sigs = {_signature(item) for item in (history or ()) if isinstance(item, dict)}
    scene = _vary(scene, random_source, history_sigs)
    if creative is not None:
        creative_scene = _apply_creative(scene, creative, history_sigs)
        if creative_scene is not None:
            scene = creative_scene
    return scene
