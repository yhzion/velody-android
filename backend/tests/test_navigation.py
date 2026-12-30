"""The way he is on: what she says at which turn, when he has left it or arrived, and how a request starts and ends it."""

import asyncio
import math
import threading
import unittest
from unittest import mock
from urllib.error import URLError
from urllib.parse import parse_qs, urlsplit

from test_actions import ActionsCase, FakeStage
from test_gateway_faults import FaultCase
from test_support import until

import navigation

START = (37.5000, 127.0000)
NORTH = 111_195.0  # metres to a degree of latitude
EAST = NORTH * math.cos(math.radians(37.5))


def at(north: float, east: float = 0.0) -> tuple[float, float]:
    return START[0] + north / NORTH, START[1] + east / EAST


def osrm(steps: list[tuple], corners: list[tuple[float, float]]) -> dict:
    """An answer of the router: ``steps`` as (type, modifier, road, metres, place), ``corners`` of the line in metres north and east."""
    line = [at(*c) for c in corners]
    return {
        "code": "Ok",
        "routes": [
            {
                "distance": sum(s[3] for s in steps),
                "duration": 180.0,
                "geometry": {"coordinates": [[lon, lat] for lat, lon in line]},
                "legs": [
                    {
                        "steps": [
                            {"maneuver": {"type": kind, "modifier": modifier, "location": [at(*place)[1], at(*place)[0]]}, "name": road, "distance": metres}
                            for kind, modifier, road, metres, place in steps
                        ]
                    }
                ],
            }
        ],
    }


# 500 m north, then 1000 m east along 세종대로, on whose way its name changes.
CORNER = osrm(
    [("depart", "straight", "", 500, (0, 0)), ("turn", "right", "세종대로", 500, (500, 0)), ("new name", "straight", "종로", 500, (500, 500)), ("arrive", "right", "종로", 0, (500, 1000))],
    [(0, 0), (500, 0), (500, 500), (500, 1000)],
)


def guide(walk: bool = False, data: dict = CORNER) -> navigation.Guide:
    return navigation.Guide(navigation.parse_route(data), walk)


def fix(g: navigation.Guide, north: float, east: float = 0.0, **more):
    return g.update(*at(north, east), **{"accuracy": 8.0, **more})


class RouteTest(unittest.TestCase):
    def test_only_what_he_has_to_do_is_a_step(self):
        route = navigation.parse_route(CORNER)
        self.assertEqual([(s.icon, s.label, s.road) for s in route.steps], [("right", "우회전", "세종대로"), ("arrive", "도착", "종로")])
        self.assertAlmostEqual(route.steps[0].at, 500, delta=3)
        self.assertAlmostEqual(route.length, 1500, delta=5)

    def test_each_maneuver_has_its_own_spoken_label_and_screen_sign(self):
        for kind, modifier, number, expected in (
            ("arrive", "", None, ("arrive", "도착", "Arrive")),
            ("roundabout", "right", 2, ("roundabout", "2번째 출구", "Exit 2")),
            ("roundabout", "right", None, ("roundabout", "회전교차로", "Roundabout")),
            ("rotary", "left", 3, ("roundabout", "3번째 출구", "Exit 3")),
            ("rotary", "left", None, ("roundabout", "회전교차로", "Roundabout")),
            ("off ramp", "slight left", None, ("slight-left", "왼쪽 출구", "Exit left")),
            ("off ramp", "slight right", None, ("slight-right", "오른쪽 출구", "Exit right")),
            ("on ramp", "left", None, ("slight-left", "왼쪽 진입로", "Ramp left")),
            ("on ramp", "right", None, ("slight-right", "오른쪽 진입로", "Ramp right")),
            ("fork", "left", None, ("slight-left", "왼쪽 길", "Keep left")),
            ("fork", "right", None, ("slight-right", "오른쪽 길", "Keep right")),
            ("merge", "left", None, ("merge", "합류", "Merge")),
            ("depart", "right", None, None),
            ("turn", "", None, None),
            ("continue", "straight", None, None),
            ("turn", "uturn", None, ("uturn", "유턴", "U-turn")),
            ("continue", "slight left", None, ("slight-left", "왼쪽 방향", "Bear left")),
            ("turn", "slight right", None, ("slight-right", "오른쪽 방향", "Bear right")),
            ("roundabout turn", "sharp left", None, ("sharp-left", "좌회전", "Turn left")),
            ("turn", "sharp right", None, ("sharp-right", "우회전", "Turn right")),
            ("end of road", "left", None, ("left", "좌회전", "Turn left")),
            ("turn", "right", None, ("right", "우회전", "Turn right")),
        ):
            with self.subTest(kind=kind, modifier=modifier, exit=number):
                self.assertEqual(navigation._turn(kind, modifier, number), expected)


class GuideTest(unittest.TestCase):
    def test_a_turn_is_told_ahead_and_again_when_it_is_there_and_never_twice(self):
        g = guide()
        said = [fix(g, north).say for north in (0, 100, 250, 260, 450, 460)]
        self.assertEqual(said, [None, None, "250미터 앞에서 우회전해서 세종대로로 가세요.", None, "곧 우회전해서 세종대로로 가세요.", None])

    def test_a_road_that_ends_in_a_consonant_takes_the_other_particle(self):
        data = osrm([("depart", "straight", "", 100, (0, 0)), ("end of road", "left", "남산", 100, (100, 0)), ("arrive", None, "", 0, (100, -100))], [(0, 0), (100, 0), (100, -100)])
        self.assertEqual(fix(guide(data=data), 60).say, "곧 좌회전해서 남산으로 가세요.")

    def test_two_turns_close_together_are_told_together(self):
        data = osrm(
            [("depart", "straight", "", 200, (0, 0)), ("turn", "right", "", 30, (200, 0)), ("turn", "left", "", 200, (200, 30)), ("arrive", None, "", 0, (400, 30))],
            [(0, 0), (200, 0), (200, 30), (400, 30)],
        )
        self.assertEqual(fix(guide(data=data), 150).say, "곧 우회전하세요. 이어서 바로 좌회전이에요.")

    def test_where_he_is_on_it_and_where_he_is_headed(self):
        g = guide()
        first = fix(g, 100, 4)  # a few metres beside the road
        self.assertAlmostEqual(first.at["lon"], START[1], places=5)
        self.assertAlmostEqual(first.at["heading"], 0, delta=1)
        self.assertEqual((first.at["step"], first.at["to_step"]), (0, 400))
        self.assertAlmostEqual(first.at["left_m"], 1400, delta=5)
        self.assertAlmostEqual(first.at["left_s"], 168, delta=2)
        later = fix(g, 500, 200)
        self.assertAlmostEqual(later.at["heading"], 90, delta=1)
        self.assertEqual(later.at["step"], 1)

    def test_a_long_stretch_after_a_turn_is_told(self):
        data = osrm([("depart", "straight", "", 200, (0, 0)), ("turn", "right", "", 2000, (200, 0)), ("arrive", None, "", 0, (200, 2000))], [(0, 0), (200, 0), (200, 2000)])
        g = guide(data=data)
        fix(g, 160)
        self.assertEqual(fix(g, 200, 30).say, "2킬로미터 동안 직진하세요.")

    def test_he_has_left_the_way_only_when_three_fixes_say_so(self):
        g = guide()
        fix(g, 100)
        self.assertEqual([fix(g, 150, -200).off, fix(g, 200).off], [False, False])  # one wild fix is nothing
        self.assertEqual([fix(g, 200, -200).off, fix(g, 250, -220).off, fix(g, 300, -240).off], [False, False, True])

    def test_a_poor_fix_says_nothing_and_leaves_nothing(self):
        g = guide()
        poor = [fix(g, 460, -300, accuracy=400.0) for _ in range(4)]
        self.assertEqual({(f.say, f.off, f.arrived) for f in poor}, {(None, False, False)})

    def test_the_end_of_the_way_is_an_arrival(self):
        g = guide()
        self.assertFalse(fix(g, 500, 900).arrived)
        self.assertTrue(fix(g, 500, 985).arrived)


class DestinationTest(unittest.TestCase):
    def find(self, to: str, nearest: bool, *answers) -> tuple[dict, list[str]]:
        with mock.patch.object(navigation, "_get", side_effect=answers) as asked:
            return navigation.destination(to, nearest, HERE), [call.args[0].split("?")[0] for call in asked.call_args_list]

    def test_a_named_place_is_the_renowned_one_and_else_the_one_written_another_way(self):
        found, asked = self.find("해운대", False, [{"lat": "35.16", "lon": "129.16"}])
        self.assertEqual((found, asked), ({"name": "해운대", "lat": 35.16, "lon": 129.16}, ["https://nominatim.openstreetmap.org/search"]))
        found, asked = self.find("광화문 교보문고", False, [], {"features": [{"geometry": {"coordinates": [126.97, 37.57]}, "properties": {"name": "교보문고 광화문점"}}]})
        self.assertEqual((found, asked[1]), ({"name": "광화문 교보문고", "lat": 37.57, "lon": 126.97}, "https://photon.komoot.io/api/"))

    def test_the_closest_of_a_kind_is_looked_for_around_him(self):
        elements = [{"lat": 37.52, "lon": 127.0, "tags": {"name": "먼 주유소"}}, {"center": {"lat": 37.501, "lon": 127.0}, "tags": {"name": "가까운 주유소"}}]
        found, asked = self.find("주유소", True, {"elements": []}, {"elements": elements})
        self.assertEqual((found, asked), ({"name": "가까운 주유소", "lat": 37.501, "lon": 127.0}, [navigation.OVERPASS] * 2))

    PHOTON_ONE = {"features": [{"geometry": {"coordinates": [126.97, 37.57]}, "properties": {"name": "해운대"}}]}

    def test_a_named_place_is_found_all_the_same_when_the_first_service_is_away(self):
        for away in (URLError("503"), TimeoutError()):
            with self.subTest(away=away):
                found, asked = self.find("해운대", False, away, self.PHOTON_ONE)
                self.assertEqual((found, asked[-1]), ({"name": "해운대", "lat": 37.57, "lon": 126.97}, "https://photon.komoot.io/api/"))

    def test_a_service_that_is_away_is_not_told_as_a_place_that_does_not_exist(self):
        with self.assertRaises(URLError):
            self.find("해운대", False, URLError("503"), {"features": []})
        with self.assertRaises(URLError):
            self.find("주유소", True, TimeoutError(), URLError("503"))

    def test_the_closest_of_a_kind_is_found_all_the_same_when_the_first_service_is_away(self):
        tagged = [{"lat": "37.52", "lon": "127.0", "name": "먼 주유소"}, {"lat": "37.501", "lon": "127.0", "name": ""}]
        for away in (URLError("down"), {"elements": [], "remark": "runtime error: Query timed out"}):
            with self.subTest(away=away), mock.patch.object(navigation, "_get", side_effect=(away, [], tagged)) as asked:
                self.assertEqual(navigation.destination("가까운 주유소", True, HERE), {"name": "가까운 주유소", "lat": 37.501, "lon": 127.0})
                query = parse_qs(urlsplit(asked.call_args.args[0]).query)
                self.assertEqual((query["q"], query["bounded"]), (["[amenity=fuel]"], ["1"]))

    def test_no_such_place_is_an_error(self):
        with self.assertRaises(LookupError):
            self.find("없는곳", False, [], {"features": []})


PLAN = {"template": "navigate", "action": {"to": "서울역"}, "say": "네."}
GOAL = {"name": "서울역", "lat": at(3000, 1000)[0], "lon": at(3000, 1000)[1]}  # too far to walk to unasked
HERE = {"lat": START[0], "lon": START[1], "accuracy": 8.0}


class Stage(FakeStage):
    def shown(self):
        return [m for kind, _, *rest in self.sent if kind == "navigation" for m in rest]


class Navigating(ActionsCase):
    def setUp(self):
        super().setUp()
        for name, value in (("destination", GOAL), ("fetch", navigation.parse_route(CORNER))):
            patch = mock.patch.object(navigation, name, return_value=value)
            setattr(self, name, patch.start())
            self.addCleanup(patch.stop)

    async def began(self, plan=PLAN, **about):
        a = self.make(plan, stage=Stage())
        session = self.phone(a, location=HERE, **about)
        session.context["can_follow"] = True
        await self.say(a, session, "서울역까지 안내해 줘")
        return a, session

    def told(self, session, kind="navigation"):
        return [m for m in session.sent if m.get("type") == kind]


class NavigateTest(Navigating):
    def test_a_request_puts_the_way_on_the_screen_and_has_the_phone_follow(self):
        async def day():
            a, session = await self.began()
            self.assertEqual(self.destination.call_args.args, ("서울역", False, HERE))
            self.assertEqual(self.fetch.call_args.args, (START, (GOAL["lat"], GOAL["lon"]), False))
            route = a.stage.shown()[0]["route"]
            self.assertEqual((route["to"]["name"], [s["icon"] for s in route["steps"]]), ("서울역", ["right", "arrive"]))
            self.assertEqual([s["label"] for s in route["steps"]], ["Turn right", "Arrive"])
            self.assertEqual(self.told(session), [{"type": "navigation", "on": True}])
            self.assertEqual(session.reports, ["서울역까지 1.5킬로미터, 차로 약 3분 걸리는 길로 안내할게요."])
            self.assertNotIn("show", [sent[0] for sent in a.stage.sent])  # no drawn answer lies over the map

        asyncio.run(day())

    def test_what_the_phone_reports_moves_the_map_and_she_tells_the_turns_and_the_arrival(self):
        async def day():
            a, session = await self.began()
            for north, east in ((250, 0), (500, 500), (500, 990)):
                await a.on_control(session, {"type": "location", "lat": at(north, east)[0], "lon": at(north, east)[1], "accuracy": 8.0})
                await asyncio.sleep(0.05)
            self.assertEqual(session.reports[1:], ["250미터 앞에서 우회전해서 세종대로로 가세요.", "서울역에 도착했어요. 길 안내를 마칠게요."])
            self.assertEqual([next(iter(m)) for m in a.stage.shown()], ["route", "at", "at", "at", "arrived"])
            self.assertEqual(self.told(session)[-1], {"type": "navigation", "on": False})
            self.assertEqual(a.navigator.trips, {})

        asyncio.run(day())

    def test_a_way_left_is_found_anew_from_where_he_is(self):
        async def day():
            a, session = await self.began()
            for north in (200, 250, 300):
                await a.on_control(session, {"type": "location", "lat": at(north, -200)[0], "lon": at(north, -200)[1], "accuracy": 8.0})
            await until(lambda: session.reports[-1:] == ["길을 벗어나서 새 길로 안내할게요."])
            self.assertEqual(self.fetch.call_args.args[0], at(300, -200))
            self.assertEqual(session.reports[-1], "길을 벗어나서 새 길로 안내할게요.")
            self.assertEqual([m for m in a.stage.shown() if "route" in m][1:], [a.stage.shown()[0]])

        asyncio.run(day())

    def test_it_ends_by_his_word_and_by_the_button_of_the_screen(self):
        async def by_word():
            a, session = await self.began()
            a.roles.plan = {"template": "navigate", "action": {"do": "stop"}, "say": "길 안내를 껐어요."}
            await self.say(a, session, "안내 그만해")
            return a, session

        async def by_button():
            a, session = await self.began()
            a.on_support(session.device, {"do": "nav_stop"})
            await asyncio.sleep(0.05)
            return a, session

        for how in (by_word, by_button):
            with self.subTest(how.__name__):
                a, session = asyncio.run(how())
                self.assertEqual(a.navigator.trips, {})
                self.assertEqual(a.stage.shown()[-1], {"off": True})
                self.assertEqual(self.told(session)[-1], {"type": "navigation", "on": False})

    def test_no_way_without_knowing_where_he_is_or_where_to(self):
        async def day(location, failure):
            a = self.make(PLAN, stage=Stage())
            session = self.phone(a, location=location)
            self.destination.side_effect = failure
            await self.say(a, session, "서울역까지 안내해 줘")
            return a, session

        for location, failure in ((None, None), (HERE, LookupError("no place"))):
            with self.subTest(location=location):
                a, session = asyncio.run(day(location, failure))
                self.assertEqual((a.navigator.trips, a.stage.shown(), self.told(session)), ({}, [], []))
                self.assertEqual(session.reports, [a.roles.refusal])

    def test_no_way_from_where_he_was_some_other_time(self):
        async def day():
            a = self.make(PLAN, stage=Stage())
            a.state["location"] = {"lat": 35.0, "lon": 129.0, "ts": 0}  # kept from another day; this phone has not said yet
            session = self.phone(a)
            await self.say(a, session, "서울역까지 안내해 줘")
            self.assertEqual((a.navigator.trips, a.stage.shown(), self.destination.call_count), ({}, [], 0))
            self.assertEqual(session.reports, [a.roles.refusal])

        asyncio.run(day())

    def held_back(self, name: str) -> threading.Event:
        """The place ``name`` is not found before the event is set."""
        gate = threading.Event()

        def find(to, nearest, here):
            if to == name:
                gate.wait(5)
            return {**GOAL, "name": to}

        self.destination.side_effect = find
        return gate

    def test_the_place_he_asked_for_last_is_the_way_even_when_an_earlier_one_is_found_later(self):
        async def day():
            gate = self.held_back("부산역")
            a = self.make({**PLAN, "action": {"to": "부산역"}}, stage=Stage())
            session = self.phone(a, location=HERE)
            session.context["can_follow"] = True
            first = asyncio.create_task(self.say(a, session, "부산역까지 안내해 줘"))
            await asyncio.sleep(0.1)
            a.roles.plan = PLAN
            await self.say(a, session, "아니 서울역까지 안내해 줘")
            gate.set()
            await first
            await until(lambda: "fold" in a.navigator.trips and session.reports)
            self.assertEqual(a.navigator.trips["fold"].goal["name"], "서울역")
            self.assertEqual(session.reports, ["서울역까지 1.5킬로미터, 차로 약 3분 걸리는 길로 안내할게요."])

        asyncio.run(day())

    def test_ending_the_way_also_ends_the_one_that_is_still_looked_for(self):
        async def day():
            gate = self.held_back("서울역")
            a = self.make(stage=Stage())
            session = self.phone(a, location=HERE)
            first = asyncio.create_task(a.navigator.start(session, "서울역", False, ""))
            await until(lambda: "fold" in a.navigator._asked)
            self.assertTrue(a.navigator.stop("fold"))
            gate.set()
            self.assertEqual((await first, a.navigator.trips, a.stage.shown()), ("", {}, []))
            self.assertFalse(a.navigator.stop("fold"))

        asyncio.run(day())

    def test_a_phone_that_cannot_follow_is_told_so(self):
        async def day():
            a = self.make(PLAN, stage=Stage())
            session = self.phone(a, location=HERE)
            await a.on_control(session, {"type": "hello", "device": "fold"})
            await self.say(a, session, "서울역까지 안내해 줘")
            self.assertIn("업데이트", session.reports[-1])

        asyncio.run(day())

    def test_a_phone_that_still_follows_a_way_nobody_knows_is_told_to_stop(self):
        async def day():
            a = self.make(stage=Stage())
            session = self.phone(a)
            await a.on_control(session, {"type": "hello", "device": "fold", "navigation": True, "navigating": True})
            await until(lambda: self.told(session))
            self.assertEqual(self.told(session), [{"type": "navigation", "on": False}])

        asyncio.run(day())


class ModeTest(Navigating):
    """By car or on foot: told by the car and by how fast he goes, unless he says which."""

    async def going(self, plan=PLAN, goal=GOAL, car=False):
        self.destination.return_value = goal
        a = self.make(plan, stage=Stage())
        session = self.phone(a, location=HERE)
        session.context["can_follow"] = True
        session.in_car = car
        await self.say(a, session, "서울역까지 안내해 줘")
        return a, session

    async def move(self, a, session, speed, n, car=False):
        for _ in range(n):
            await a.on_control(session, {"type": "location", "lat": START[0], "lon": START[1], "accuracy": 8.0, "speed": speed, "car": car})
        await asyncio.sleep(0.1)

    def walked(self):
        return [call.args[2] for call in self.fetch.call_args_list]

    def test_a_near_place_is_walked_to_and_a_far_one_or_one_from_the_car_driven_to(self):
        near = {"name": "편의점", "lat": at(300)[0], "lon": at(300)[1]}
        for goal, car, walk in ((near, False, True), (near, True, False), ({**GOAL, "lat": at(5000)[0]}, False, False)):
            with self.subTest(goal=goal["name"], car=car):
                asyncio.run(self.going(goal=goal, car=car))
                self.assertEqual(self.walked()[-1], walk)

    def test_a_car_that_the_phone_reported_before_he_asked_counts(self):
        async def day():
            self.destination.return_value = {"name": "편의점", "lat": at(300)[0], "lon": at(300)[1]}
            a = self.make(PLAN, stage=Stage())
            session = self.phone(a, location=HERE)
            await a.on_control(session, {"type": "location", **HERE, "car": True})
            await self.say(a, session, "편의점까지 안내해 줘")
            self.assertEqual(self.walked(), [False])

        asyncio.run(day())

    def test_what_a_left_behind_line_of_the_phone_says_does_not_count(self):
        async def day():
            self.destination.return_value = {"name": "편의점", "lat": at(300)[0], "lon": at(300)[1]}
            a = self.make(PLAN, stage=Stage())
            left, session = self.phone(a, location=HERE), self.phone(a, location=HERE)
            await a.on_control(left, {"type": "location", **HERE, "speed": 15.0, "car": True})
            await self.say(a, session, "편의점까지 안내해 줘")
            self.assertEqual(self.walked(), [True])

        asyncio.run(day())

    def test_what_he_says_counts_and_is_not_changed_by_how_he_moves(self):
        async def day():
            a, session = await self.going({**PLAN, "action": {"to": "서울역", "walk": True}})
            await self.move(a, session, 15.0, 8, car=True)
            self.assertEqual(self.walked(), [True])

        asyncio.run(day())

    def test_getting_into_the_car_or_going_fast_changes_the_way_to_the_road(self):
        for speed, n, car in ((0.0, 1, True), (8.0, 4, False)):

            async def day():
                a, session = await self.going(goal={**GOAL, "lat": at(900)[0], "lon": at(900)[1]})
                await self.move(a, session, speed, n, car)
                self.assertEqual(self.walked()[-2:], [True, False])
                self.assertIn("자동차 길", session.reports[-1])
                self.assertFalse(a.stage.shown()[-1]["route"]["walk"])

            with self.subTest(speed=speed, car=car):
                asyncio.run(day())

    def test_a_car_that_stands_in_traffic_stays_a_car(self):
        async def day():
            a, session = await self.going(car=True)
            await self.move(a, session, 0.0, 40, car=True)
            await self.move(a, session, 1.5, 40, car=True)
            self.assertEqual(self.walked(), [False])

        asyncio.run(day())

    def far(self, metres: int) -> dict:
        """The router answers with a straight way of ``metres``; returns its goal."""
        self.fetch.return_value = navigation.parse_route(osrm([("depart", "straight", "", metres, (0, 0)), ("arrive", None, "", 0, (metres, 0))], [(0, 0), (metres, 0)]))
        return {"name": "서울역", "lat": at(metres)[0], "lon": at(metres)[1]}

    def test_a_crawl_on_a_way_by_car_is_not_taken_for_walking(self):
        for speed, metres in ((2.0, 5000), (2.0, 2000), (1.5, 10000)):

            async def day():
                a, session = await self.going(goal=self.far(metres))
                await self.move(a, session, speed, 40)
                self.assertEqual(self.walked()[-1], False)
                self.assertFalse(a.navigator.trips["fold"].walk)

            with self.subTest(speed=speed, metres=metres):
                asyncio.run(day())

    def test_walking_on_a_way_a_man_can_walk_changes_it_to_the_path(self):
        async def day():
            a, session = await self.going(goal=self.far(2000))
            await self.move(a, session, 1.3, 40)
            self.assertEqual(self.walked(), [False, True])

        asyncio.run(day())

    def test_getting_out_of_the_car_and_walking_on_changes_the_way_to_the_path(self):
        async def day():
            a, session = await self.going(car=True)
            await self.move(a, session, 10.0, 3, car=True)
            await self.move(a, session, 1.3, 12)
            self.assertEqual(self.walked(), [False, True])
            self.assertIn("걷는 길", session.reports[-1])

        asyncio.run(day())

    def test_the_switch_on_the_screen_decides_from_then_on(self):
        async def day():
            a, session = await self.going(car=True)
            a.on_support(session.device, {"do": "nav_mode", "value": "walk"})
            await asyncio.sleep(0.1)
            await self.move(a, session, 15.0, 8, car=True)
            self.assertEqual(self.walked(), [False, True])

        asyncio.run(day())


class SwitchTest(Navigating):
    """The switch on the screen, touched while a new way is still looked for."""

    def held_back(self, walk: bool) -> threading.Event:
        """A way on foot (``walk``) or by car is not found before the event is set, once the first way is there."""
        gate, route = threading.Event(), navigation.parse_route(CORNER)

        def find(start, end, on_foot):
            if on_foot == walk and self.fetch.call_count > 1:
                gate.wait(5)
            return route

        self.fetch.side_effect = find
        return gate

    async def touch(self, a, session, *ways):
        for way in ways:
            a.on_support(session.device, {"do": "nav_mode", "value": way})
            await asyncio.sleep(0.05)

    def ends(self, a, session, walk: bool):
        routes = [m["route"]["walk"] for m in a.stage.shown() if "route" in m]
        self.assertEqual((a.navigator.trips["fold"].walk, routes[-1]), (walk, walk))
        self.assertFalse([words for words in session.reports[1:] if ("걷는 길" if not walk else "자동차 길") in words])

    def test_the_last_touch_counts(self):
        for ways, walk in ((("walk", "drive"), False), (("walk", "drive", "walk"), True)):

            async def day():
                gate = self.held_back(walk=True)
                a, session = await self.began()
                await self.touch(a, session, *ways)
                gate.set()
                await asyncio.sleep(0.1)
                self.ends(a, session, walk)

            with self.subTest(ways=ways):
                asyncio.run(day())

    def test_a_touch_while_a_way_left_is_found_anew_counts(self):
        async def day():
            gate = self.held_back(walk=False)
            a, session = await self.began()
            for north in (200, 250, 300):
                await a.on_control(session, {"type": "location", "lat": at(north, -200)[0], "lon": at(north, -200)[1], "accuracy": 8.0})
            await asyncio.sleep(0.05)
            await self.touch(a, session, "walk")
            gate.set()
            await asyncio.sleep(0.1)
            self.ends(a, session, True)
            self.assertEqual(self.fetch.call_args.args[0], at(300, -200))

        asyncio.run(day())


class GatewayTest(FaultCase):
    async def test_a_word_on_the_way_leaves_a_muted_conversation_muted(self):
        phone = await self.phone(mode="idle")
        session = self.session()
        await session.report("곧 우회전하세요.", passing=True)
        self.assertEqual((phone.said(), session.mode), (["곧 우회전하세요."], "idle"))
        self.assertFalse(session.held)
        self.assertFalse(session.quiet)
        await phone.drop()

    async def test_the_phone_can_end_the_way_itself(self):
        phone = await self.phone()
        self.actions.navigator.trips["fold"] = navigation.Trip("fold", GOAL, False, guide())
        await phone.send(type="navigation", on=False)
        await self.until(lambda: not self.actions.navigator.trips)
        self.assertEqual(self.actions.navigator.trips, {})
        await phone.drop()


if __name__ == "__main__":
    unittest.main()
