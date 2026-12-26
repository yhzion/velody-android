"""Charts are drawn from true values by code, or not at all."""
import asyncio
import re
import unittest
from unittest import mock

from PIL import Image
from test_stage_sandbox import STAGE, lookup
from test_stage_walls import HELLO, SessionCase

import charts
import cues
import painter
import streams

DAYS = [{"day": "오늘", "date": "2026-12-25", "sky": "맑음", "high": 4, "low": -6, "rain_chance": 0}, {"day": "내일", "date": "2026-12-26", "sky": "맑음", "high": -6, "low": -12, "rain_chance": 30},
        {"day": "모레", "date": "2026-12-27", "sky": "눈", "high": 0, "low": -10, "rain_chance": 60}]
TEMPS = [-2, -3, -4, -4, -5, -6, -8, -9, -9, -10]
NEXT = [{"time": f"2026-12-{25 + (18 + n) // 24}T{(18 + n) % 24:02}:00", "temp": v, "rain_chance": n, "wind": 6.2 - n / 10} for n, v in enumerate(TEMPS)]
SKY = {"place": "대전 동구", "now": {"sky": "맑음", "temp": -2, "feels": -8, "wind_ms": 6.2}, "days": DAYS, "by_hour": NEXT, "asked_days": ["오늘"], "source": "Open-Meteo"}
DOLLAR = {"name": "미국 USD", "currency": "USD", "value": 1337, "unit": "KRW", "at": "2026-12-25 17:32", "source": "하나은행", "change": -1.5, "change_percent": -0.11,
          "history": [["2026-12-21", 1335.5], ["2026-12-22", 1338.5], ["2026-12-23", 1338.5], ["2026-12-24", 1337]]}


def ages(value: str) -> dict:
    return {"web": {"facts": [{"what": "아이브 멤버 나이", "value": value, "source": "가요위키"}]}}


def plotted(svg: str) -> list[float]:
    """The values that the dots of a line stand for, read back from the picture by its own axis."""
    axis = [(float(y), float(t.replace("−", "-").replace(",", ""))) for y, t in re.findall(r'<line [^>]*y1="([\d.]+)"[^>]*/><text [^>]*text-anchor="end"[^>]*>([−\d.,]+)</text>', svg)]
    (y0, v0), (y1, v1) = axis[0], axis[-1]
    small = min(float(r) for r in re.findall(r'<circle [^>]*r="([\d.]+)"', svg))
    return [v0 + (float(y) - y0) / (y1 - y0) * (v1 - v0) for y, r in re.findall(r'<circle cx="[\d.]+" cy="([\d.]+)" r="([\d.]+)"', svg) if float(r) == small]


class ChartTest(unittest.TestCase):
    def test_every_value_stands_where_its_number_says(self) -> None:
        for ask, want in (("오늘 날씨 어때?", TEMPS), ("지금 바람 세지?", [r["wind"] for r in NEXT]), ("우산 챙길까?", [r["rain_chance"] for r in NEXT])):
            with self.subTest(ask):
                chart = charts.of(ask, {"weather": SKY})
                seen = plotted(charts.cue(chart, "main", "0 0 1 1", (600, 400)))
                self.assertEqual(len(seen), len(want))
                for value, true in zip(seen, want):
                    self.assertAlmostEqual(value, true, delta=0.6 if max(want) > 10 or min(want) < -5 else 0.1)

    def test_what_he_asked_is_what_is_measured(self) -> None:
        """He asked for the wind and was shown a line of temperatures (2026-12-25)."""
        self.assertEqual([p.unit for p in charts.of("지금 바람 세지?", {"weather": SKY}).panels], ["m/s"])
        self.assertIsNone(charts.of("지금 바람 세지?", {"weather": {**SKY, "by_hour": [{k: v for k, v in r.items() if k != "wind"} for r in NEXT]}}))
        self.assertIsNone(charts.of("미세먼지 어때?", {"weather": SKY}))

    def test_without_a_row_of_true_values_there_is_no_chart(self) -> None:
        for data in ({}, {"web": {"facts": [{"what": "이강인 키", "value": "173cm"}]}}, ages("가을, 안유진, 레이"), ages("가을 24세, 안유진 23cm"), {"money": [{**DOLLAR, "history": []}]},
                     {"web": {"facts": [{"what": "서울 인구", "value": "933만 명", "at": "2026"}, {"what": "부산 인구", "value": "325만 명", "at": "2019"}]}},
                     {"encyclopedia": {"text": "키 183cm"}}, {"weather": {**SKY, "by_hour": NEXT[:2]}}):
            with self.subTest(data):
                self.assertIsNone(charts.of("알려줘", data))

    def test_things_are_compared_from_nought(self) -> None:
        chart = charts.of("아이브 멤버들 나이", ages("가을 24세, 안유진 23세, 레이 22세, 이서 12세"))
        self.assertEqual(chart.panels[0].points, (("가을", 24.0), ("안유진", 23.0), ("레이", 22.0), ("이서", 12.0)))
        wide = [float(w) for w in re.findall(r'<rect [^>]*width="([\d.]+)"', charts.cue(chart, "main", "0 0 1 1", (600, 400)))]
        self.assertAlmostEqual(wide[3] / wide[0], 0.5, delta=0.01)
        two = {"web": {"facts": [{"what": "손흥민 키", "value": "183cm"}, {"what": "이강인 키", "value": "173cm"}]}}
        self.assertEqual([p[0] for p in charts.of("누가 더 커?", two).panels[0].points], ["손흥민", "이강인"])

    def test_a_missing_hour_is_no_line(self) -> None:
        svg = charts.cue(charts.of("오늘 기온", {"weather": {**SKY, "by_hour": NEXT[:4] + NEXT[7:]}}), "main", "0 0 1 1", (600, 400))
        self.assertEqual(re.search(r'<path d="([^"]*)"', svg)[1].count("M"), 2)

    def test_a_price_ends_where_it_is_now(self) -> None:
        points = charts.of("환율", {"money": [DOLLAR]}).panels[0].points
        self.assertEqual((points[-1][0].day, points[-1][1], len(points)), (25, 1337, 5))

    def test_figures_are_said_as_they_stand_in_the_facts(self) -> None:
        self.assertEqual(charts.words("달러 환율 얼마야?", {"money": [DOLLAR]}), ["1달러에", "<b>1,337원</b>", "전날보다 1.5원 내렸어요 (0.11%)"])
        self.assertEqual(charts.words("오늘 날씨 어때?", {"weather": SKY})[:2], ["대전 동구는 지금 맑아요", "<b>−2°</b>"])
        self.assertIn("<b>−12° ~ −6°</b>", charts.words("내일 기온은?", {"weather": {**SKY, "asked_days": ["내일"], "by_hour": [{**r, "time": r["time"].replace("-25T", "-26T")} for r in NEXT[:5]]}}))

    def test_whoever_asks_for_more_than_a_figure_is_answered_by_a_model(self) -> None:
        for ask in ("내일 뭐 입을까?", "오늘 왜 추워?", "세차해도 돼?"):
            self.assertIsNone(charts.words(ask, {"weather": SKY}), ask)
        self.assertIsNone(charts.words("지금 달러 사도 될까?", {"money": [DOLLAR]}))
        self.assertIsNone(charts.words("오늘 날씨 어때?", {"weather": SKY, "web": {"facts": [{"what": "a", "value": "b"}]}}))


class FakeTest(unittest.TestCase):
    def test_a_drawing_that_reads_like_a_chart_is_known(self) -> None:
        for cue in ('<cue id="main"><svg><path d="M0,86 50,133 101,156 151,180 201,180 251,203" fill="none" stroke="#fff"/><text>오후 5시 0°</text></svg></cue>',
                    '<cue id="main"><svg><g fill="none"><polyline points="0,9 10,4 20,7 30,1 40,3"/></g></svg></cue>',
                    '<cue id="main"><svg><rect x="0" y="50" width="20" height="50"/><rect x="30" y="20" width="20" height="80"/><rect x="60" y="70" width="20" height="30"/></svg></cue>',
                    '<cue id="aside"><figure data-picture="a glowing bar chart of prices"></figure></cue>', '<cue id="main"><svg data-chart="1"></svg></cue>'):
            self.assertTrue(charts.fake(cue), cue)

    def test_other_drawings_are_left_alone(self) -> None:
        for cue in ('<cue id="main"><svg><path d="M0 689Q153 705 237 821H0Z"/><path d="M10 10Q20 0 30 10T50 10" fill="none"/></svg></cue>',
                    '<cue id="main"><svg><rect width="100" height="100"/><rect x="10" y="10" width="20" height="50"/></svg></cue>',
                    '<cue id="aside"><figure data-picture="a quokka nibbling a leaf"></figure></cue>', '<cue id="lead">1달러에 <b>1,337원</b></cue>'):
            self.assertFalse(charts.fake(cue), cue)


class WordsTest(unittest.TestCase):
    def test_a_model_only_names_the_words_and_nothing_else_comes_through(self) -> None:
        cue = charts.typeset('<cue id="lead" font="Jua" accent="2">1 < 2 &amp; 3\n<b>1,337원</b><img src=x><script>x</script></cue>', "0 0 1 .3", (600, 200), {"Jua": "display"})
        self.assertIn("'Jua'", cue)
        self.assertIn("var(--c2)", cue)
        self.assertNotIn("<img", cue)
        self.assertNotIn("<script", cue)
        self.assertEqual(cues.lines(cue)[0], "1 &lt; 2 &amp; 3")
        self.assertNotIn("Comic", charts.typeset('<cue id="lead" font="Comic Sans">가</cue>', "0 0 1 .3", (600, 200), {}))


class AnswerTest(SessionCase):
    def answer(self, ask: str, data: dict, speak=None) -> tuple[streams.Answer, list[str]]:
        asked = []

        async def nothing(who):
            asked.append(who.id.split("-")[-1])
            for text in (speak(who) if speak else ()):
                yield text

        async def day() -> streams.Answer:
            a = streams.Answer("q1", "fake/one", ask, data, HELLO)
            await a.run()
            return a
        with mock.patch.object(streams.models, "speak", nothing):
            return asyncio.run(day()), asked

    def test_a_figure_waits_for_no_model(self) -> None:
        a, asked = self.answer("오늘 날씨 어때?", {"weather": SKY})
        self.assertIn("−2°", a.now["lead"])
        self.assertIn("data-chart", a.now["main"])
        self.assertNotIn("open", asked)

    def test_no_hand_puts_a_chart_of_its_own_on_the_screen(self) -> None:
        line = '<svg><path d="M0,86 50,133 101,156 151,180 201,180 251,203" fill="none" stroke="#fff"/></svg>'

        def speak(who):
            yield {"light": '<cue id="scene" op="scene" lead="0 0 1 .3" main="0 .4 1 .4"></cue><cue op="hand" id="main">a falling temperature curve</cue>',
                   "open": '<cue id="lead">추워요</cue>'}.get(who.id.split("-")[-1], f'<cue id="main">{line}</cue>')
        a, _ = self.answer("왜 추워?", {"설명": "찬 공기"}, speak)
        self.assertNotIn(line, "".join(a.now.values()))
        a, _ = self.answer("내일 뭐 입을까?", {"weather": SKY}, speak)
        self.assertIn("data-chart", a.now["main"])
        self.assertNotIn(line, "".join(a.now.values()))


class RetrievedTest(SessionCase):
    """What was looked up is shown as it was found; a painter is for what nobody can photograph."""

    PHOTO = {"key": "cut-abc.webp", "kind": "photo", "of": "치타", "source": "Wikipedia"}
    FOUND = {"web": {"facts": [{"what": "최고 속도", "value": "시속 110km", "source": "위키", "at": ""}]}, "materials": [PHOTO]}
    answer = AnswerTest.answer

    def speak(self, who):
        yield {"light": '<cue id="scene" op="scene" lead="0 0 1 .3" main="0 .4 1 .4"></cue><cue op="hand" id="main">a cheetah running</cue>',
               "open": '<cue id="lead">빨라요</cue>'}.get(who.id.split("-")[-1], '<cue id="main"><figure data-picture="a cheetah, studio light"></figure></cue>'
                                                       '<cue id="thing"><figure data-material="cut-abc.webp"></figure><figure data-picture="a savanna"></figure></cue>')

    def test_the_photo_is_the_great_picture_and_nothing_is_painted_of_it(self) -> None:
        with mock.patch.object(painter, "picture") as painted:
            a, asked = self.answer("치타 얼마나 빨라?", self.FOUND, self.speak)
        self.assertIn('data-material="cut-abc.webp"', a.now["thing"])
        self.assertNotIn("main", a.now)
        painted.assert_not_called()
        self.assertNotIn("data-picture", "".join(a.now.values()))

    def test_an_idea_may_still_be_painted(self) -> None:
        with mock.patch.object(painter, "picture", return_value="pic-idea.webp") as painted:
            a, _ = self.answer("엔트로피가 뭐야?", {"설명": "흩어지는 정도"}, self.speak)
        painted.assert_called()
        self.assertIn('data-material="pic-idea.webp"', a.now["main"])


class MatterTest(unittest.TestCase):
    def test_every_surface_has_its_square_in_the_order_the_page_expects(self) -> None:
        """Without the file, or in another order, the space of a song silently looks as it did before, or wood like snow."""
        tool = (STAGE.parents[1] / "tools/stage/matter.py").read_text()
        painted = re.findall(r'^    "(\w+)": "', tool[tool.index("SURFACES"):tool.index("def closed")], re.M)
        page = (STAGE / "web/space.js").read_text()
        self.assertEqual(re.findall(r"'(\w+)'", re.search(r"const SKINS = \[(.*?)\]", page)[1]), painted)
        side = int(re.search(r"const SKIN = (\d+)", page)[1])
        with Image.open(STAGE / "web/matter.webp") as sheet:
            self.assertEqual(sheet.size, (side, side * len(painted)))


class GroundedSumTest(unittest.TestCase):
    def total(self, ask: str, expr: str, unit: str) -> tuple[dict, list[str]]:
        elsewhere = []
        return lookup.money_and_sums([], [{"what": "차이", "expr": expr, "unit": unit}], elsewhere.append, ask), elsewhere

    def test_numbers_from_a_models_memory_are_not_subtracted(self) -> None:
        """"손흥민이랑 이강인 키 누가 더 커?" was answered with 7 cm, out of 183 and 176 that no source had told (2026-12-25)."""
        found, elsewhere = self.total("손흥민이랑 이강인 키 누가 더 커?", "183-176", "cm")
        self.assertNotIn("calculated", found)
        self.assertEqual(elsewhere, ["차이"])
        self.assertNotIn("calculated", self.total("손흥민 나이", "age(date(1992,7,8))", "살")[0])

    def test_numbers_he_said_are(self) -> None:
        self.assertEqual(self.total("183에서 176 빼면?", "183-176", "cm")[0]["calculated"][0]["value"], "7 cm")
        self.assertIn("calculated", self.total("1992년 7월 8일생이면 몇 살?", "age(date(1992,7,8))", "살")[0])
        self.assertIn("calculated", self.total("100파운드는 몇 킬로", "100*0.45359237", "kg")[0])


if __name__ == "__main__":
    unittest.main()
