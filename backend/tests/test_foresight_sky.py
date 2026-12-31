"""The sky behind her screen: where Open-Meteo would draw rain on Korea while the Korean weather service, from which he is told the
weather, sees snow, it snows."""

import json
import unittest
from unittest import mock

import test_stage_sandbox  # noqa: F401 (the stage's modules are bound to an empty home before anything takes them)

import foresight
import lookup

KMA = "기상청, 에어코리아"


class SkyTest(unittest.TestCase):
    def drawn(self, code: int, degrees: float, korean: str = "", source: str = KMA, asked: Exception | None = None) -> str:
        said = json.dumps({"current": {"weather_code": code, "temperature_2m": degrees, "wind_speed_10m": 1}}).encode()
        found = {"now": {"sky": korean}, "source": source}
        with mock.patch.object(foresight, "_get", return_value=said), mock.patch.object(lookup, "_sky", return_value=found, side_effect=asked) as self.asked:
            return foresight.effect(foresight._weather(37.57, 126.98))

    def test_it_snows_where_the_korean_service_sees_snow(self):
        for code in (53, 61, 80):
            for korean in ("눈", "눈날림", "비/눈"):
                self.assertEqual(self.drawn(code, 2.0, korean), "snow", (code, korean))

    def test_rain_stays_rain(self):
        self.assertEqual(self.drawn(53, 2.0, "비"), "rain")
        self.assertEqual(self.drawn(53, 2.0, "흐림"), "rain")

    def test_the_korean_service_is_asked_only_about_rain_in_the_cold(self):
        for code, degrees, drawn in ((53, 12.0, "rain"), (0, -3.0, "clear"), (71, -3.0, "snow")):
            self.assertEqual(self.drawn(code, degrees, "눈"), drawn)
            self.asked.assert_not_called()

    def test_without_the_korean_service_the_sky_is_as_open_meteo_has_it(self):
        self.assertEqual(self.drawn(53, 2.0, asked=OSError("away")), "rain")
        self.assertEqual(self.drawn(53, 2.0, "눈", source="Open-Meteo"), "rain")  # abroad, where it has nothing better


class ObservedSkyTest(unittest.TestCase):
    """The sky "now" of the Korean service: what it observes, not the first hour of its forecast, which lies an hour or two ahead."""

    def now(self, observed: str, forecast: str) -> str:
        page = f'<span class="hid">날씨: </span><span class="wic">{observed}</span>\n<span class="hid">기온: </span><span>-1.3<small>℃</small></span>'.encode()
        hour = {"time": "21시", "temp": "1", "chillTemp": "-2", "weatherText": forecast, "pop": "30", "pcp": "-", "sno": "-", "wsValue": "1"}
        week = [{"date": "2026-12-31", "items": [hour], **dict.fromkeys(("tmnText", "tmxText", "weatherAmKo", "popAmText", "weatherPmKo", "popPmText"), "-")}]
        ahead = ("rawDailyItems = " + json.dumps(week)).encode()
        spots = [{"latitude": 37.57, "longitude": 126.98, "dongCode": "1"}]
        with mock.patch.object(lookup, "place_name", return_value="동"), mock.patch.object(lookup, "_json", return_value=spots), \
                mock.patch.object(lookup, "_fetch", side_effect=lambda url, *_, **__: ahead if "digital-forecast" in url else page):
            return lookup._korean_sky(37.57, 126.98)["now"]["sky"]

    def test_the_sky_now_is_the_observed_one(self):
        self.assertEqual(self.now("눈", "흐림"), "눈")
        self.assertEqual(self.now("비", "눈"), "비")

    def test_where_nothing_is_observed_falling_the_forecast_says_how_the_sky_is(self):
        self.assertEqual(self.now("", "구름 많음"), "구름 많음")


if __name__ == "__main__":
    unittest.main()
