import sys
import unittest
from datetime import date
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from weather import (
    HourPoint,
    Weather,
    WeatherError,
    condition_from_code,
    current,
    day_offsets,
    find_place,
    forecast,
    look,
    place_name,
)

VALID_CONDITIONS = {
    "clear",
    "partly_cloudy",
    "cloudy",
    "fog",
    "drizzle",
    "rain",
    "heavy_rain",
    "snow",
    "thunderstorm",
}


def payload(
    *,
    wind_unit="km/h",
    wind=18.0,
    code=61,
    temp=12.4,
    feels=10.1,
    humidity=78,
    precip=2.5,
    is_day=1,
    current_time="2026-12-22T14:00",
):
    times = []
    temps = []
    probs = []
    for offset in range(48):
        day = 22 + offset // 24
        hour = offset % 24
        times.append(f"2026-12-{day:02d}T{hour:02d}:00")
        temps.append(round(5 + hour * 0.5, 1))
        probs.append(hour * 4)
    return {
        "latitude": 37.5,
        "longitude": 127.0,
        "current_units": {
            "temperature_2m": "°C",
            "wind_speed_10m": wind_unit,
            "precipitation": "mm",
        },
        "current": {
            "time": current_time,
            "temperature_2m": temp,
            "apparent_temperature": feels,
            "relative_humidity_2m": humidity,
            "precipitation": precip,
            "weather_code": code,
            "wind_speed_10m": wind,
            "is_day": is_day,
        },
        "hourly": {
            "time": times,
            "temperature_2m": temps,
            "precipitation_probability": probs,
            "weather_code": [code] * 48,
        },
    }


class CurrentTest(unittest.TestCase):
    def test_parses_current_weather_and_converts_kmh(self) -> None:
        seen = []

        def fetch(url):
            seen.append(url)
            return payload()

        w = current(37.5665, 126.9780, fetch=fetch)
        self.assertIsInstance(w, Weather)
        self.assertEqual(w.temp_c, 12.4)
        self.assertEqual(w.feels_c, 10.1)
        self.assertEqual(w.humidity, 78)
        self.assertEqual(w.precip_mm, 2.5)
        self.assertAlmostEqual(w.wind_ms, 5.0)
        self.assertEqual(w.code, 61)
        self.assertEqual(w.condition, "rain")
        self.assertEqual(w.label_ko, "비")
        self.assertTrue(w.is_day)
        self.assertEqual(len(seen), 1)
        url = seen[0]
        self.assertIn("api.open-meteo.com/v1/forecast", url)
        self.assertIn("latitude=37.5665", url)
        self.assertIn("longitude=126.978", url)
        self.assertIn("timezone=auto", url)
        self.assertIn("weather_code", url)

    def test_ms_wind_unit_is_not_converted(self) -> None:
        w = current(37.5, 127.0, fetch=lambda url: payload(wind_unit="m/s", wind=4.2))
        self.assertAlmostEqual(w.wind_ms, 4.2)

    def test_hourly_starts_at_current_hour_and_has_12_points(self) -> None:
        w = current(37.5, 127.0, fetch=lambda url: payload())
        self.assertEqual(len(w.hourly), 12)
        first = w.hourly[0]
        self.assertIsInstance(first, HourPoint)
        self.assertEqual(first.hour, "14시")
        self.assertEqual(first.temp_c, 12.0)
        self.assertEqual(first.precip_prob, 56)
        last = w.hourly[-1]
        self.assertEqual(last.hour, "01시")
        self.assertEqual(last.temp_c, 5.5)
        self.assertEqual(last.precip_prob, 4)

    def test_hourly_matches_partial_minute_timestamp(self) -> None:
        w = current(37.5, 127.0, fetch=lambda url: payload(current_time="2026-12-22T14:15"))
        self.assertEqual(w.hourly[0].hour, "14시")

    def test_night_and_condition_label(self) -> None:
        w = current(37.5, 127.0, fetch=lambda url: payload(code=0, is_day=0))
        self.assertEqual(w.condition, "clear")
        self.assertFalse(w.is_day)
        self.assertEqual(w.label_ko, "맑음")

    def test_fetch_failure_raises_clear_error(self) -> None:
        def fetch(url):
            raise OSError("network down")

        with self.assertRaises(WeatherError) as ctx:
            current(37.5, 127.0, fetch=fetch)
        self.assertIn("weather", str(ctx.exception).lower())

    def test_missing_fields_raise_clear_error(self) -> None:
        with self.assertRaises(WeatherError):
            current(37.5, 127.0, fetch=lambda url: {"hourly": {}})


class WmoTableTest(unittest.TestCase):
    TABLE = {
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

    def test_known_codes(self) -> None:
        for code, expected in self.TABLE.items():
            self.assertEqual(condition_from_code(code), expected, f"code {code}")

    def test_every_code_0_to_99_maps_to_a_condition(self) -> None:
        for code in range(100):
            self.assertIn(condition_from_code(code), VALID_CONDITIONS, f"code {code}")


class PlaceNameTest(unittest.TestCase):
    def test_reverse_geocodes_to_korean_place_name(self) -> None:
        seen = []

        def fetch(url):
            seen.append(url)
            return {
                "display_name": "성남시, 경기도, 대한민국",
                "address": {"city": "성남시", "borough": "분당구", "country": "대한민국"},
            }

        self.assertEqual(place_name(37.3595, 127.1052, fetch=fetch), "성남시 분당구")
        self.assertEqual(len(seen), 1)
        url = seen[0]
        self.assertIn("nominatim.openstreetmap.org/reverse", url)
        self.assertIn("format=jsonv2", url)
        self.assertIn("lat=37.3595", url)
        self.assertIn("lon=127.1052", url)
        self.assertIn("accept-language=ko", url)
        self.assertIn("zoom=10", url)

    def test_address_fallback_to_display_name(self) -> None:
        p = place_name(37.5, 127.0, fetch=lambda url: {"display_name": "서울특별시, 대한민국"})
        self.assertEqual(p, "서울특별시")

    def test_failure_returns_none(self) -> None:
        def fetch(url):
            raise OSError("offline")

        self.assertIsNone(place_name(37.5, 127.0, fetch=fetch))
        self.assertIsNone(place_name(37.5, 127.0, fetch=lambda url: {}))


class DayOffsetTest(unittest.TestCase):
    def test_relative_days_and_weekday_names(self) -> None:
        today = date(2026, 12, 22)  # a Tuesday
        self.assertEqual(day_offsets("내일", today), [1])
        self.assertEqual(day_offsets("모레", today), [2])
        self.assertEqual(day_offsets("금요일", today), [3])
        self.assertEqual(day_offsets("화요일", today), [7], "next Tuesday, not today")
        self.assertEqual(day_offsets("오늘", today), [0])
        self.assertEqual(day_offsets("지금", today), [0])
        self.assertEqual(day_offsets(None, today), [0])
        self.assertEqual(day_offsets("올겨울", today), [0])
        self.assertEqual(day_offsets("이번 주", today), [0, 1, 2, 3, 4, 5, 6])

    def test_weekend_is_saturday_and_sunday(self) -> None:
        self.assertEqual(day_offsets("주말", date(2026, 12, 22)), [4, 5])
        self.assertEqual(day_offsets("이번 주말", date(2026, 12, 26)), [0, 1])
        self.assertEqual(day_offsets("주말", date(2026, 12, 27)), [6, 7], "on Sunday the weekend means next weekend")


class ForecastTest(unittest.TestCase):
    def test_a_day_summary_comes_from_that_days_hourly_data(self) -> None:
        seen = []

        def fetch(url):
            seen.append(url)
            return payload()

        f = forecast(37.5, 127.0, 1, fetch=fetch, today=date(2026, 12, 22))
        self.assertIn("forecast_days=7", seen[0])
        self.assertEqual(f.label, "내일")
        self.assertEqual(f.date, "2026-12-23")
        self.assertEqual(f.temp_max, 16.5)
        self.assertEqual(f.temp_min, 5.0)
        self.assertEqual(f.precip_max, 92.0)
        self.assertEqual(f.peak_hour, "23시")
        self.assertEqual(f.condition, "rain")
        self.assertEqual(len(f.hourly), 24)

    def test_a_day_without_forecast_data_is_an_error(self) -> None:
        data = payload()
        data["hourly"] = {k: v[:24] for k, v in data["hourly"].items()}
        with self.assertRaises(WeatherError):
            forecast(37.5, 127.0, 3, fetch=lambda url: data, today=date(2026, 12, 22))


class FindPlaceTest(unittest.TestCase):
    def test_a_town_is_found_and_an_ordinary_word_is_not(self) -> None:
        seen = []

        def fetch(url):
            seen.append(url)
            return [{"lat": "35.18", "lon": "129.07", "importance": 0.68}]

        self.assertEqual(find_place("부산", fetch), {"lat": 35.18, "lon": 129.07, "name": "부산"})
        self.assertIn("nominatim.openstreetmap.org/search", seen[0])
        self.assertIsNone(find_place("회사", lambda url: [{"lat": "38", "lon": "114", "importance": 0.08}]))
        self.assertIsNone(find_place("바깥", lambda url: []))

    def test_an_island_named_with_do_is_found_without_it(self) -> None:
        def fetch(url):
            return [{"lat": "33.4", "lon": "126.5", "importance": 0.6}] if url.endswith("layer=address") and "%EB%8F%84&" not in url else []

        self.assertEqual(find_place("제주도", fetch)["name"], "제주도")


class LookTest(unittest.TestCase):
    """One set of facts for the screen and the voice."""

    def fetch(self, **changes):
        def fetch(url):
            if "air-quality" in url:
                if changes.get("air") is None:
                    raise OSError("offline")
                return {"current": changes["air"]}
            if "reverse" in url:
                return {"address": {"city": "대전광역시", "borough": "유성구"}}
            return payload(**{k: v for k, v in changes.items() if k != "air"})
        return fetch

    def test_facts_name_the_place_the_hours_and_the_days_as_they_are_spoken(self) -> None:
        facts = look(37.6, 127.0, fetch=self.fetch(air={"pm10": 28.6, "pm2_5": 40.2}))
        self.assertEqual(facts["place"], "대전 유성구")
        self.assertEqual((facts["now"]["sky"], facts["now"]["temp"]), ("비", 12))
        self.assertEqual(facts["next_hours"][0], {"time": "오후 2시", "temp": 12, "rain_chance": 56})
        self.assertEqual([day["day"] for day in facts["days"]], ["오늘", "내일"], "the days the source knows")
        self.assertEqual(facts["days"][1]["rain_peak"], "오후 11시")
        self.assertEqual(facts["air"], {"pm10": 29, "pm2_5": 40, "grade": "나쁨"}, "the worse of the two decides")

    def test_a_wet_morning_of_a_dry_day_is_told_and_rain_that_is_over_is_not(self) -> None:
        # Busan on 2026-12-25 as forecast the day before: most hours are clear, and he was told that the day is.
        chance = [22, 37, 56, 71, 81, 89, 92, 90, 85, 76, 64, 49, 35, 22, 9] + [0] * 9
        codes = [2] * 4 + [51, 53, 51, 51, 51, 51, 51, 3] + [0] * 12
        times = [f"2026-12-{day}T{hour:02d}:00" for day in (24, 25) for hour in range(24)]

        def sky(now: int, today: list[int]) -> list[tuple]:
            data = payload()
            data["current"]["time"] = f"2026-12-24T{now:02d}:00"
            data["hourly"] = {"time": times, "temperature_2m": [4.0] * 48, "precipitation_probability": chance + chance, "weather_code": today + codes}
            days = look(35.2, 129.1, place="부산", fetch=lambda url: data if "air-quality" not in url else {"current": {"pm10": 1, "pm2_5": 1}})["days"]
            return [(day["sky"], day["condition"], day["rain_chance"]) for day in days]

        wet = ("오전 4시부터 오전 10시까지 이슬비, 그 밖에는 맑음", "drizzle", 92)
        self.assertEqual(sky(3, codes), [wet, wet])
        self.assertEqual(sky(15, codes), [("맑음", "clear", 0), wet])
        self.assertEqual(sky(9, codes)[0], ("오전 9시부터 오전 10시까지 이슬비, 그 밖에는 맑음", "drizzle", 76))
        self.assertEqual(sky(3, [0] * 24)[0][:2], ("맑음", "clear"))

    def test_the_weather_is_told_without_the_dust_when_that_source_is_down(self) -> None:
        facts = look(37.6, 127.0, place="서울", fetch=self.fetch())
        self.assertNotIn("air", facts)
        self.assertEqual(facts["place"], "서울")

    def test_a_dead_source_is_a_weather_error(self) -> None:
        def fetch(url):
            raise OSError("offline")

        with self.assertRaises(WeatherError):
            look(37.6, 127.0, fetch=fetch)


if __name__ == "__main__":
    unittest.main()
