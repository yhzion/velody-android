import json
import random
import sys
import unittest
from datetime import datetime
from pathlib import Path
from zoneinfo import ZoneInfo

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import protocol
from scenes import scene_for
from weather import Weather

KST = ZoneInfo("Asia/Seoul")


def kst(year, month, day, hour, minute=0):
    return datetime(year, month, day, hour, minute, tzinfo=KST)


def weather(condition="clear", *, wind_ms=2.0, is_day=True, code=0):
    labels = {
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
    return Weather(
        temp_c=10.0,
        feels_c=9.0,
        humidity=50.0,
        precip_mm=1.0,
        wind_ms=wind_ms,
        code=code,
        condition=condition,
        is_day=is_day,
        hourly=[],
        label_ko=labels[condition],
    )


def params(scene):
    p = scene["palette"]
    particles = scene["particles"]
    orb = scene["orb"]
    return (
        tuple(p["bg"]),
        tuple(p["orb"]),
        p["text"],
        p["accent"],
        particles["kind"],
        round(particles["density"], 4),
        round(particles["speed"], 4),
        round(particles["wind"], 4),
        orb["shape"],
        round(orb["energy"], 4),
    )


class SceneRulesTest(unittest.TestCase):
    def assertValid(self, scene):
        self.assertEqual(protocol.validate_scene(scene), [])

    def test_christmas_date_snow_and_santa_hat(self) -> None:
        for day in (20, 25, 26):
            scene = scene_for({"now": kst(2026, 12, day, 15)}, rng=random.Random(1))
            self.assertValid(scene)
            self.assertEqual(scene["theme"], "christmas")
            self.assertEqual(scene["particles"]["kind"], "snow")
            self.assertEqual(scene["typography"]["decoration"], "santa_hat")

    def test_storm_weather_lightning(self) -> None:
        scene = scene_for(
            {"now": kst(2026, 7, 15, 15), "weather": weather("thunderstorm", wind_ms=12)},
            rng=random.Random(1),
        )
        self.assertValid(scene)
        self.assertEqual(scene["particles"]["kind"], "storm")
        self.assertTrue(scene["ambient"]["lightning"])

    def test_explicit_rain_request_in_summer(self) -> None:
        scene = scene_for(
            {"now": kst(2026, 7, 15, 14), "request": "비 오는 화면"},
            rng=random.Random(1),
        )
        self.assertValid(scene)
        self.assertEqual(scene["theme"], "rain")
        self.assertEqual(scene["particles"]["kind"], "rain")
        self.assertNotEqual(scene["typography"]["decoration"], "santa_hat")

    def test_explicit_request_wins_over_weather(self) -> None:
        scene = scene_for(
            {"now": kst(2026, 7, 15, 14), "request": "비 오는 화면", "weather": weather("thunderstorm")},
            rng=random.Random(1),
        )
        self.assertValid(scene)
        self.assertEqual(scene["particles"]["kind"], "rain")
        self.assertFalse(scene["ambient"]["lightning"])

    def test_explicit_christmas_request(self) -> None:
        scene = scene_for(
            {"now": kst(2026, 7, 15, 14), "request": "크리스마스 분위기"},
            rng=random.Random(1),
        )
        self.assertValid(scene)
        self.assertEqual(scene["theme"], "christmas")
        self.assertEqual(scene["typography"]["decoration"], "santa_hat")
        self.assertEqual(scene["particles"]["kind"], "snow")

    def test_weather_rain_density_and_wind_follow_intensity(self) -> None:
        ctx_base = {"now": kst(2026, 9, 1, 14)}
        drizzle = scene_for({**ctx_base, "weather": weather("drizzle", wind_ms=1)}, rng=random.Random(3))
        heavy = scene_for({**ctx_base, "weather": weather("heavy_rain", wind_ms=12)}, rng=random.Random(3))
        self.assertEqual(drizzle["particles"]["kind"], "rain")
        self.assertEqual(heavy["particles"]["kind"], "rain")
        self.assertGreater(heavy["particles"]["density"], drizzle["particles"]["density"])
        self.assertGreater(heavy["particles"]["wind"], drizzle["particles"]["wind"])
        self.assertValid(drizzle)
        self.assertValid(heavy)

    def test_clear_night_stars(self) -> None:
        scene = scene_for(
            {"now": kst(2026, 8, 10, 22), "weather": weather("clear", is_day=False)},
            rng=random.Random(1),
        )
        self.assertValid(scene)
        self.assertEqual(scene["particles"]["kind"], "stars")

    def test_fog_low_contrast_palette_and_vignette(self) -> None:
        scene = scene_for(
            {"now": kst(2026, 10, 10, 9), "weather": weather("fog")},
            rng=random.Random(1),
        )
        self.assertValid(scene)
        self.assertEqual(scene["theme"], "fog")
        self.assertEqual(scene["particles"]["kind"], "none")
        self.assertGreaterEqual(scene["ambient"]["vignette"], 0.5)

    def test_new_year_confetti(self) -> None:
        for now in (kst(2026, 12, 31, 20), kst(2027, 1, 1, 1)):
            scene = scene_for({"now": now}, rng=random.Random(1))
            self.assertValid(scene)
            self.assertEqual(scene["particles"]["kind"], "confetti")

    def test_autumn_leaves(self) -> None:
        for now in (kst(2026, 10, 15, 15), kst(2026, 11, 5, 15)):
            scene = scene_for({"now": now}, rng=random.Random(1))
            self.assertValid(scene)
            self.assertEqual(scene["particles"]["kind"], "leaves")

    def test_music_upbeat_vs_calm(self) -> None:
        ctx = {"now": kst(2026, 7, 15, 14)}
        upbeat = scene_for(
            {**ctx, "music": {"title": "t", "artist": "a", "mood": "신나는"}},
            rng=random.Random(5),
        )
        calm = scene_for(
            {**ctx, "music": {"title": "t", "artist": "a", "mood": "잔잔한"}},
            rng=random.Random(5),
        )
        self.assertValid(upbeat)
        self.assertValid(calm)
        self.assertIn(upbeat["particles"]["kind"], ("confetti", "fireflies"))
        self.assertGreater(upbeat["orb"]["energy"], calm["orb"]["energy"])
        self.assertLess(calm["particles"]["speed"], upbeat["particles"]["speed"])

    def test_time_of_day_palettes_differ(self) -> None:
        scenes = []
        for hour in (6, 12, 18, 23):
            scene = scene_for({"now": kst(2026, 7, 15, hour)}, rng=random.Random(1))
            self.assertValid(scene)
            scenes.append(scene)
        bgs = {tuple(s["palette"]["bg"]) for s in scenes}
        self.assertEqual(len(bgs), 4)


class SceneVariationTest(unittest.TestCase):
    def test_five_consecutive_calls_are_distinct(self) -> None:
        rng = random.Random(42)
        ctx = {"now": kst(2026, 11, 5, 21)}
        history = []
        sigs = []
        for _ in range(5):
            scene = scene_for(ctx, history=history, rng=rng)
            self.assertEqual(protocol.validate_scene(scene), [])
            sig = params(scene)
            self.assertNotIn(sig, sigs)
            sigs.append(sig)
            history.append(scene)
        self.assertEqual(len(set(sigs)), 5)
        themes = {s["theme"] for s in history}
        self.assertEqual(len(themes), 1)

    def test_history_tuple_also_respected(self) -> None:
        ctx = {"now": kst(2026, 12, 25, 12)}
        first = scene_for(ctx, rng=random.Random(7))
        second = scene_for(ctx, history=(first,), rng=random.Random(7))
        self.assertNotEqual(params(first), params(second))
        self.assertEqual(first["theme"], second["theme"])


class CreativeTest(unittest.TestCase):
    GOOD = {
        "caption": "오늘도 반짝반짝",
        "palette": {
            "bg": ["#111111", "#222222"],
            "orb": ["#333333", "#444444", "#555555"],
            "text": "#ffffff",
            "accent": "#ff00ff",
        },
    }

    def test_valid_creative_caption_and_palette(self) -> None:
        prompts = []

        def creative(prompt):
            prompts.append(prompt)
            return json.dumps(self.GOOD, ensure_ascii=False)

        scene = scene_for(
            {"now": kst(2026, 7, 15, 14)},
            rng=random.Random(2),
            creative=creative,
        )
        self.assertEqual(protocol.validate_scene(scene), [])
        self.assertEqual(scene["caption"], "오늘도 반짝반짝")
        self.assertEqual(scene["palette"], self.GOOD["palette"])
        self.assertEqual(len(prompts), 1)
        self.assertIn(scene["theme"], prompts[0])

    def test_valid_creative_with_code_fence(self) -> None:
        def creative(prompt):
            return "```json\n" + json.dumps(self.GOOD, ensure_ascii=False) + "\n```"

        scene = scene_for({"now": kst(2026, 7, 15, 14)}, rng=random.Random(2), creative=creative)
        self.assertEqual(scene["caption"], "오늘도 반짝반짝")

    def test_invalid_creative_output_falls_back(self) -> None:
        too_long = {**self.GOOD, "caption": "가" * 25}
        bad_hex = {**self.GOOD, "palette": {**self.GOOD["palette"], "accent": "#zzzzzz"}}
        missing_orb = {**self.GOOD, "palette": {"bg": ["#111111", "#222222"], "text": "#ffffff", "accent": "#ffffff"}}
        not_string_caption = {**self.GOOD, "caption": 123}

        outputs = [
            "죄송해요, JSON이 아니에요",
            json.dumps(too_long, ensure_ascii=False),
            json.dumps(bad_hex),
            json.dumps(missing_orb),
            json.dumps(not_string_caption),
            "",
        ]

        def raising(prompt):
            raise RuntimeError("creative model unreachable")

        outputs.append(raising)

        for output in outputs:
            rule = scene_for({"now": kst(2026, 7, 15, 14)}, rng=random.Random(9))
            creative = output if callable(output) else (lambda prompt, o=output: o)
            scene = scene_for({"now": kst(2026, 7, 15, 14)}, rng=random.Random(9), creative=creative)
            self.assertEqual(protocol.validate_scene(scene), [])
            self.assertIsNone(scene["caption"])
            self.assertEqual(scene, rule)


if __name__ == "__main__":
    unittest.main()
