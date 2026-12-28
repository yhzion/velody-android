"""The way he is on: the route there (OpenStreetMap, routed by FOSSGIS), where he is on it, and what she says of it.

The stage draws it as a map that follows him (``stage/web/nav.js``); the phone reports where it is about once a second for as long
as ``{"type":"navigation","on":true}`` stands."""
from __future__ import annotations

import asyncio
import json
import logging
import math
import time
import urllib.request
from dataclasses import dataclass, field
from urllib.parse import urlencode


import protocol

log = logging.getLogger("velody.navigation")

ROUTERS = {False: "https://routing.openstreetmap.de/routed-car/route/v1/driving/", True: "https://routing.openstreetmap.de/routed-foot/route/v1/foot/"}
CALLER = {"User-Agent": "velody/1.0 (https://github.com/yhzion/velody-android; personal voice assistant)"}
NOMINATIM = "https://nominatim.openstreetmap.org/search?"
PHOTON = "https://photon.komoot.io/api/?"
OVERPASS = "https://overpass-api.de/api/interpreter"
# What he asks the closest one of, as OpenStreetMap tags it.
KINDS = {"주유소": "amenity=fuel", "충전소": "amenity=charging_station", "편의점": "shop=convenience", "카페": "amenity=cafe", "약국": "amenity=pharmacy",
         "화장실": "amenity=toilets", "주차장": "amenity=parking", "병원": "amenity~'hospital|clinic'", "식당": "amenity=restaurant", "은행": "amenity=bank",
         "마트": "shop=supermarket", "지하철역": "station=subway"}
NOMINATIM_TAGS = {"amenity~'hospital|clinic'": "amenity=hospital", "station=subway": "railway=station"}  # where Nominatim knows a kind by another tag
METRES = 111_195.0  # to a degree of latitude
ROUGH_M = 100.0  # a fix less exact than this moves the dot and nothing else
STRAYS = 3  # fixes in a row beside the way, before it is found anew
PASSED_M = 10.0  # this far behind him a turn is done
AGAIN_S = 10.0  # not sooner is a way found anew once more
# By car or on foot, when he has not said: a car is known by the phone being connected to it, or by how fast he goes.
NEAR_M = 1200.0  # without a sign of a car, a place this close is walked to
MOVING_S = 30.0  # for so long does a speed tell how he is going
DRIVES_MS, WALKS_MS = 4.0, 2.2  # from the first on he is driven; up to the second a man walks
STROLL_MS, WALKABLE_M = 1.8, 3000.0  # never in a car: up to this pace, and with no more than this left, it is not taken for a crawl of traffic
SURE_DRIVES, SURE_LEFT, SURE_WALKS = 4, 10, 30  # fixes in a row: fast on a way on foot, slow out of the car, walking on a way by car without one


class NoWay(Exception):
    """Why he cannot be guided, in words the mind can tell him."""


@dataclass(frozen=True)
class Pace:
    early: float  # metres before a turn at which it is told,
    now: float  # and told again
    stray: float  # beside the way from here on
    there: float  # this close to the end is arrived
    long: float  # a stretch worth telling of


DRIVE, FAST, WALK = Pace(300, 60, 50, 30, 1500), Pace(700, 150, 60, 40, 1500), Pace(80, 20, 35, 20, 500)
FAST_MS = 20.0  # from this speed on he is on a highway


@dataclass(frozen=True)
class Step:
    at: float  # metres along the way
    icon: str
    label: str
    sign: str  # the screen's wording
    road: str  # the road that is taken there
    lat: float
    lon: float


@dataclass
class Route:
    line: list[tuple[float, float]]  # (lat, lon)
    seconds: float
    steps: list[Step] = field(default_factory=list)

    def __post_init__(self):
        self.along = [0.0]
        for a, b in zip(self.line, self.line[1:]):
            self.along.append(self.along[-1] + between(a, b))
        self.length = self.along[-1]


def between(a: tuple[float, float], b: tuple[float, float]) -> float:
    """Metres between two near places."""
    return math.hypot((b[0] - a[0]) * METRES, (b[1] - a[1]) * METRES * math.cos(math.radians(a[0])))


def _turn(kind: str, modifier: str, exit: int | None) -> tuple[str, str, str] | None:
    """(icon, label, sign) of what he has to do there; None when there is nothing to do."""
    direction, side = ("left", "왼쪽") if "left" in modifier else ("right", "오른쪽")
    slight = f"slight-{direction}"
    if kind == "arrive":
        return "arrive", "도착", "Arrive"
    if kind in ("roundabout", "rotary"):
        return ("roundabout", f"{exit}번째 출구", f"Exit {exit}") if exit else ("roundabout", "회전교차로", "Roundabout")
    if kind == "off ramp":
        return slight, f"{side} 출구", f"Exit {direction}"
    if kind == "on ramp":
        return slight, f"{side} 진입로", f"Ramp {direction}"
    if kind == "fork":
        return slight, f"{side} 길", f"Keep {direction}"
    if kind == "merge":
        return "merge", "합류", "Merge"
    if kind not in ("turn", "end of road", "continue", "roundabout turn") or modifier in ("", "straight"):
        return None
    if modifier == "uturn":
        return "uturn", "유턴", "U-turn"
    if modifier.startswith("slight"):
        return slight, f"{side} 방향", f"Bear {direction}"
    icon = "sharp-" if modifier.startswith("sharp") else ""
    return icon + direction, "좌회전" if direction == "left" else "우회전", f"Turn {direction}"


def parse_route(data: dict) -> Route:
    """The router's answer (OSRM with ``steps`` and a GeoJSON line)."""
    found = data["routes"][0]
    route = Route([(lat, lon) for lon, lat in found["geometry"]["coordinates"]], found["duration"])
    gone, whole = 0.0, found["distance"] or 1.0
    for step in found["legs"][0]["steps"]:
        do = step["maneuver"]
        if turn := _turn(do.get("type", ""), do.get("modifier") or "", do.get("exit")):
            icon, label, sign = turn
            lon, lat = do["location"]
            route.steps.append(Step(route.length if icon == "arrive" else gone / whole * route.length, icon, label, sign, step.get("name") or "", lat, lon))
        gone += step["distance"]
    return route


def _get(url: str, form: dict | None = None):
    request = urllib.request.Request(url, data=urlencode(form).encode() if form else None, headers=CALLER)
    with urllib.request.urlopen(request, timeout=8) as response:
        return json.load(response)


def fetch(start: tuple[float, float], end: tuple[float, float], walk: bool) -> Route:
    return parse_route(_get(f"{ROUTERS[walk]}{start[1]},{start[0]};{end[1]},{end[0]}?overview=full&geometries=geojson&steps=true"))


def _around(tag: str, here: tuple[float, float]) -> list[tuple]:
    """(lat, lon, name) of what carries ``tag`` around him, by Overpass, which knows all of it."""
    for radius in (2000, 15000):
        answer = _get(OVERPASS, {"data": f"[out:json][timeout:6];nwr[{tag}](around:{radius},{here[0]},{here[1]});out center;"})
        if found := answer["elements"]:
            return [(float(spot["lat"]), float(spot["lon"]), spot["tags"].get("name")) for one in found if (spot := {**one, **one.get("center", {})})]
        if "runtime error" in answer.get("remark", ""):  # it gave up, and says so beside an empty list
            raise OSError(answer["remark"])
    return []


def _nominatim(here: tuple[float, float], half: float, **asked) -> list[dict]:
    """Nominatim's answer, with what lies ``half`` degrees around him first."""
    box = f"{here[1] - half},{here[0] + half},{here[1] + half},{here[0] - half}"
    return _get(NOMINATIM + urlencode({**asked, "format": "jsonv2", "accept-language": "ko", "viewbox": box}))


def _tagged(tag: str, here: tuple[float, float]) -> list[tuple]:
    """As ``_around``, by Nominatim: it names no more than some dozens, so it is asked close by first."""
    for half in (0.02, 0.15):
        if found := _nominatim(here, half, q=f"[{NOMINATIM_TAGS.get(tag, tag)}]", bounded=1, limit=40):
            return [(float(spot["lat"]), float(spot["lon"]), spot.get("name")) for spot in found]
    return []


def destination(to: str, nearest: bool, location: dict) -> dict:
    """The named place, or the closest one of a kind ("주유소"), as OpenStreetMap knows them: Nominatim ranks by renown, so that "해운대" is
    the beach and not a restaurant of that name next door; Photon finds what is written another way; Overpass what is closest of a kind.
    When one of them is away the next is asked. LookupError when there is no such place."""
    here = (location["lat"], location["lon"])
    if nearest and (tag := next((tag for kind, tag in KINDS.items() if kind in to), None)):
        try:
            places = _around(tag, here)
        except Exception as exc:  # noqa: BLE001 - Nominatim knows the tags, too
            log.warning("Overpass is away: %r", exc)
            places = _tagged(tag, here)
            if not places:
                raise exc
        if not places:
            raise LookupError(f"no {to} near here")
        lat, lon, name = min(places, key=lambda p: between(here, p[:2]))
        return {"name": name or to, "lat": lat, "lon": lon}
    away = None
    if not nearest:
        try:
            found = _nominatim(here, 0.3, q=to, limit=1)  # what is around him goes first; what is not is found all the same
        except Exception as exc:  # noqa: BLE001 - Photon may know it
            log.warning("Nominatim is away: %r", exc)
            away, found = exc, []
        if found:
            return {"name": to, "lat": float(found[0]["lat"]), "lon": float(found[0]["lon"])}
    features = _get(PHOTON + urlencode({"q": to, "lat": here[0], "lon": here[1], "limit": 10}))["features"]
    spots = [(*reversed(f["geometry"]["coordinates"]), f["properties"].get("name")) for f in features]
    if not spots:
        if away:  # it was not looked for everywhere: that is no word about the place
            raise away
        raise LookupError(f"no place called {to}")
    lat, lon, name = min(spots, key=lambda p: between(here, p[:2])) if nearest else spots[0]
    return {"name": name or to if nearest else to, "lat": lat, "lon": lon}



# ------------------------------------------------------------------ in words


def spoken_distance(metres: float) -> str:
    if metres >= 995:
        return f"{metres / 1000:.1f}".removesuffix(".0") + "킬로미터"
    step = 10 if metres < 100 else 50
    return f"{max(10, round(metres / step) * step)}미터"


def spoken_duration(seconds: float) -> str:
    hours, minutes = divmod(max(1, round(seconds / 60)), 60)
    return " ".join(([f"{hours}시간"] if hours else []) + ([f"{minutes}분"] if minutes else []))


def _by(word: str) -> str:
    """로 or 으로, as the last syllable takes it."""
    last = word[-1:]
    return "으로" if "가" <= last <= "힣" and (ord(last) - 0xAC00) % 28 not in (0, 8) else "로"


def _order(step: Step) -> str:
    """"우회전해서 세종대로로 가세요": what he is to do there."""
    deed, going = {"좌회전": ("좌회전하세요", "좌회전해서"), "우회전": ("우회전하세요", "우회전해서"), "유턴": ("유턴하세요", "유턴해서"), "합류": ("합류하세요", "합류해서")}.get(step.label) or (
        (f"{step.label}로 나가세요", f"{step.label}로 나가") if step.label.endswith("출구")
        else (f"{step.label}로 들어가세요", f"{step.label}로 들어가") if step.label.endswith("진입로")
        else (f"{step.label}{_by(step.label)} 가세요", f"{step.label}{_by(step.label)} 틀어"))
    if step.icon == "roundabout":
        deed, going = f"회전교차로에서 {step.label}로 나가세요", f"회전교차로에서 {step.label}로 나가"
    return f"{going} {step.road}{_by(step.road)} 가세요" if step.road else deed


# ------------------------------------------------------------------ on the way


@dataclass
class Fix:
    at: dict  # where he is, for the map
    say: str | None = None
    arrived: bool = False
    off: bool = False


class Guide:
    """Follows one way. Every turn is told once from afar and once when it is there."""

    def __init__(self, route: Route, walk: bool):
        self.route, self.walk = route, walk
        self.along = 0.0
        self.heading = self._bearing(0)
        self._strays = 0
        self._step = 0
        self._early: set[int] = set()
        self._now: set[int] = set()

    def update(self, lat: float, lon: float, accuracy: float | None = None, speed: float | None = None, heading: float | None = None) -> Fix:
        here, route = (lat, lon), self.route
        pace = WALK if self.walk else FAST if (speed or 0) > FAST_MS else DRIVE
        good = accuracy is None or accuracy <= ROUGH_M
        along, beside, segment = self._snap(here, pace.stray)
        stray = beside > max(pace.stray, accuracy or 0.0)
        if good and not stray:
            self.along, self._strays = along, 0
        elif good:
            self._strays += 1
        off = self._strays >= STRAYS
        if off:
            self._strays = 0
        if speed is not None and speed > 1.5 and heading is not None:
            self.heading = heading
        elif good and not stray:
            self.heading = self._bearing(segment)
        last = len(route.steps) - 1
        i = next((i for i, step in enumerate(route.steps) if step.at > self.along - PASSED_M), last)
        to_step = max(0.0, route.steps[i].at - self.along) if last >= 0 else 0.0
        left = max(0.0, route.length - self.along)
        dot = self._point(segment, self.along) if good and not stray else here
        fix = Fix({"lat": round(dot[0], 6), "lon": round(dot[1], 6), "heading": round(self.heading, 1), "speed": round(speed or 0.0, 1), "along": round(self.along), "left_m": round(left),
                   "left_s": round(route.seconds * left / (route.length or 1)), "step": i, "to_step": round(to_step)}, off=off)
        if not good or stray:
            return fix
        fix.arrived = left < 150 and (left < pace.there or between(here, route.line[-1]) < pace.there)
        passed, self._step = i != self._step, i
        if fix.arrived or last < 0:
            return fix
        step = route.steps[i]
        if passed and to_step > pace.long:
            fix.say = f"{spoken_distance(to_step)} 동안 직진하세요."
        elif to_step <= pace.now and i not in self._now:
            self._now.add(i)
            self._early.add(i)
            if step.icon != "arrive":
                fix.say = f"곧 {_order(step)}."
                if i < last and (following := route.steps[i + 1]).icon != "arrive" and following.at - step.at < 2 * pace.now:
                    self._early.add(i + 1)
                    fix.say += f" 이어서 바로 {following.label}이에요."
        elif to_step <= pace.early and i not in self._early:
            self._early.add(i)
            fix.say = f"{spoken_distance(to_step)} 앞에서 {_order(step)}." if step.icon != "arrive" else f"목적지가 {spoken_distance(to_step)} 앞이에요."
        return fix

    def _snap(self, here: tuple[float, float], stray: float) -> tuple[float, float, int]:
        """(metres along, metres beside, segment) of the closest place of the way: near where he was, or anywhere when that is far."""
        line = self.route.line
        near = range(*self._window(self.along - 50, self.along + 600))
        best = self._closest(here, near)
        if best[1] > stray:
            anywhere = self._closest(here, range(len(line) - 1))
            if anywhere[1] < stray:
                return anywhere
        return best if best[2] >= 0 else (self.along, between(here, line[-1]), max(0, len(line) - 2))

    def _window(self, first: float, last: float) -> tuple[int, int]:
        import bisect

        along, end = self.route.along, len(self.route.line) - 1
        return max(0, bisect.bisect_right(along, first) - 1), min(end, bisect.bisect_left(along, last) + 1)

    def _closest(self, here: tuple[float, float], segments: range) -> tuple[float, float, int]:
        line, along = self.route.line, self.route.along
        east = METRES * math.cos(math.radians(here[0]))
        best = (0.0, math.inf, -1)
        for n in segments:
            (ay, ax), (by, bx) = line[n], line[n + 1]
            x, y = (ax - here[1]) * east, (ay - here[0]) * METRES
            dx, dy = (bx - ax) * east, (by - ay) * METRES
            t = max(0.0, min(1.0, -(x * dx + y * dy) / (dx * dx + dy * dy or 1.0)))
            if (off := math.hypot(x + t * dx, y + t * dy)) < best[1]:
                best = (along[n] + t * (along[n + 1] - along[n]), off, n)
        return best

    def _point(self, segment: int, along: float) -> tuple[float, float]:
        line = self.route.line
        if segment + 1 >= len(line):
            return line[-1]
        a, b = line[segment], line[segment + 1]
        t = max(0.0, min(1.0, (along - self.route.along[segment]) / (self.route.along[segment + 1] - self.route.along[segment] or 1.0)))
        return a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t

    def _bearing(self, segment: int) -> float:
        line = self.route.line
        if segment + 1 >= len(line):
            return 0.0
        a, b = line[segment], line[segment + 1]
        return math.degrees(math.atan2((b[1] - a[1]) * math.cos(math.radians(a[0])), b[0] - a[0])) % 360


# ------------------------------------------------------------------ for every phone


@dataclass
class Trip:
    device: str
    goal: dict
    walk: bool
    guide: Guide
    said: int = 0  # the number of the last thing that was to be said: what is overtaken is not said
    rerouting: bool = False
    rerouted: float = -math.inf
    auto: bool = False  # by car or on foot is told by how he moves; False once he has said it
    had_car: bool = False  # the phone has been connected to a car on this way
    top: float = 0.0  # the fastest he has been on it
    streak: int = 0  # fixes in a row that tell of the other way of going
    here: tuple[float, float] | None = None
    choice: bool | None = None  # on foot or by car, as the switch on the screen was last touched

    def other_way(self, speed: float | None, car: bool) -> bool:
        """Whether he has changed between car and feet (``auto``), as this fix and those before it tell."""
        self.had_car |= car
        self.top = max(self.top, speed or 0.0)
        if not self.auto:
            return False
        if self.walk:
            self.streak = self.streak + 1 if speed is not None and speed >= DRIVES_MS + 1 else 0
            return car or self.streak >= SURE_DRIVES
        if car:
            self.streak = 0
            return False
        if self.had_car:  # out of the car, and no longer rolling
            self.streak = self.streak + 1 if speed is not None and speed <= WALKS_MS + 0.3 else 0
            return self.streak >= SURE_LEFT
        self.streak = self.streak + 1 if speed is not None and 0.6 <= speed <= STROLL_MS else 0  # a car that stands does not walk
        return self.top < DRIVES_MS and self.guide.route.length - self.guide.along <= WALKABLE_M and self.streak >= SURE_WALKS


class Navigator:
    """The ways that are being gone, one to a phone. ``actions`` (``actions.Actions``) is how the phone and the screen are reached."""

    def __init__(self, actions):
        self.actions = actions
        self.trips: dict[str, Trip] = {}
        self._speeds: dict[str, tuple[float, float]] = {}  # device -> when, and how fast it was
        self._cars: set[str] = set()  # the phones that are connected to a car, as their last fix told
        self._asked: dict[str, object] = {}  # device -> the request whose way is looked for now; a later one, or an end, takes it away

    async def start(self, session, to: str, nearest: bool, mode: str) -> str:
        """Guide him to ``to`` and return what she says of it; "" when he has asked for another way or ended it while this one was looked
        for. ``mode``: "walk" or "drive" as he said it, "" to tell it. Raises ``NoWay``."""
        here = session.location  # where this phone says it is: what is kept of another day is no place to set out from
        if not here or here.get("lat") is None:
            raise NoWay("지금 계신 곳을 아직 받지 못해서 안내를 시작하지 못했다. 잠시 뒤 다시 말해 달라고 한다")
        device = session.device
        asked = self._asked[device] = object()
        try:
            goal = await asyncio.to_thread(destination, to, nearest, here)
            walk = mode == "walk" or not mode and not self._drives(session, here, goal)
            route = await asyncio.to_thread(fetch, (here["lat"], here["lon"]), (goal["lat"], goal["lon"]), walk)
        except LookupError as exc:
            log.info("no place %r: %s", to[:40], exc)
            raise NoWay(f"'{to}'이라는 곳을 찾지 못해서 길을 안내할 수 없다") from exc
        except Exception as exc:
            log.warning("no way: %r", exc)
            raise NoWay("길 찾기 서비스가 대답하지 않아 안내를 시작하지 못했다") from exc
        else:
            if self._asked.get(device) is not asked:
                return ""
        finally:
            if self._asked.get(device) is asked:
                del self._asked[device]
        if old := self.trips.get(device):
            old.said += 1
        trip = self.trips[device] = Trip(device, goal, walk, Guide(route, walk), auto=not mode, had_car=self._in_car(session),
                                         here=(here["lat"], here["lon"]))
        self._draw(trip)
        self._follow(device, True)
        way = f"{goal['name']}까지 {spoken_distance(route.length)}, {'걸어서' if walk else '차로'} 약 {spoken_duration(route.seconds)} 걸리는 길"
        if not session.context.get("can_follow"):
            return f"{way}을 띄웠는데, 따라가며 안내하려면 앱 업데이트가 필요해요."
        return f"{way}로 안내할게요."

    def _in_car(self, session) -> bool:
        return bool(getattr(session, "in_car", False)) or session.device in self._cars

    def _drives(self, session, here: dict, goal: dict) -> bool:
        when, speed = self._speeds.get(session.device, (-math.inf, 0.0))
        fast = time.monotonic() - when < MOVING_S and speed >= DRIVES_MS
        return self._in_car(session) or fast or between((here["lat"], here["lon"]), (goal["lat"], goal["lon"])) > NEAR_M

    def set_mode(self, device: str, mode: str) -> None:
        """He has said by the switch on the screen how he goes."""
        if (trip := self.trips.get(device)) is None or mode not in ("walk", "drive"):
            return
        trip.auto, trip.choice = False, mode == "walk"
        self._as_chosen(trip)

    def _as_chosen(self, trip: Trip) -> None:
        """Finds the way anew when the switch was last touched for the other way of going; while one is looked for, that follows it."""
        if trip.choice in (None, trip.walk) or trip.rerouting:
            return
        trip.rerouting = True
        self.actions.spawn(self._reroute(trip, trip.here, trip.choice, "걷는 길로 바꿨어요." if trip.choice else "자동차 길로 바꿨어요."))

    def stop(self, device: str) -> bool:
        looked_for = self._asked.pop(device, None) is not None
        if (trip := self.trips.pop(device, None)) is None:
            return looked_for
        trip.said += 1
        self.actions.stage.navigation(device, {"off": True})
        self._follow(device, False)
        return True

    def position(self, session, data: dict) -> None:
        """Where the phone is now, on a way or not: how fast, and whether in a car, is remembered for the next way."""
        if self.actions.phones.get(session.device, session) is not session:  # a line the phone has left says nothing of it any more
            return
        speed, car = data.get("speed"), data.get("car") is True
        speed = float(speed) if isinstance(speed, (int, float)) else None
        if speed is not None:
            self._speeds[session.device] = (time.monotonic(), speed)
        if "lat" in data:  # a phone says with every fix whether it is in a car
            (self._cars.add if car else self._cars.discard)(session.device)
        if (trip := self.trips.get(session.device)) is None:
            return
        if data.get("off"):
            self.stop(trip.device)
            return self._say(trip, "위치를 알 수 없어서 길 안내를 마칠게요.")
        lat, lon = data.get("lat"), data.get("lon")
        if not isinstance(lat, (int, float)) or not isinstance(lon, (int, float)):
            return
        trip.here = (lat, lon)
        fix = trip.guide.update(lat, lon, *(v if isinstance(v := data.get(k), (int, float)) else None for k in ("accuracy", "speed", "heading")))
        self.actions.stage.navigation(trip.device, {"at": fix.at})
        if fix.arrived:
            del self.trips[trip.device]
            self.actions.stage.navigation(trip.device, {"arrived": {"name": trip.goal["name"]}})
            self._follow(trip.device, False)
            self._say(trip, f"{trip.goal['name']}에 도착했어요. 길 안내를 마칠게요.")
        elif trip.other_way(speed, car) and not trip.rerouting:
            trip.streak, trip.rerouting = 0, True
            walk = not trip.walk
            words = "걸어가시는 것 같아 걷는 길로 바꿨어요." if walk else "차로 이동하시는 것 같아 자동차 길로 바꿨어요."
            self.actions.spawn(self._reroute(trip, (lat, lon), walk, words))
        elif fix.off and not trip.rerouting and time.monotonic() - trip.rerouted >= AGAIN_S:
            trip.rerouting = True
            self.actions.spawn(self._reroute(trip, (lat, lon), trip.walk, "길을 벗어나서 새 길로 안내할게요."))
        elif fix.say:
            self._say(trip, fix.say)

    def about(self, device: str) -> str:
        """What the mind knows of the way, so that "얼마나 남았어?" is answered at once."""
        if (trip := self.trips.get(device)) is None:
            return ""
        route, along = trip.guide.route, trip.guide.along
        left = max(0.0, route.length - along)
        following = next((step for step in route.steps if step.at > along), None)
        turn = f". Next: {following.label} in {spoken_distance(following.at - along)}" if following and following.icon != "arrive" else ""
        return (f"to {trip.goal['name']} {'on foot' if trip.walk else 'by car'}, {spoken_distance(left)} and about "
                f"{spoken_duration(route.seconds * left / (route.length or 1))} left (traffic not counted){turn}")

    def phone_arrived(self, session, hello: dict) -> None:
        """A phone says hello: whether it can follow a way, and whether it is still doing so."""
        session.context["can_follow"] = hello.get("navigation") is True
        if session.device in self.trips:
            self._follow(session.device, True)
        elif hello.get("navigating"):
            self._follow(session.device, False)

    def stage_is_back(self) -> None:
        for trip in self.trips.values():
            self._draw(trip)

    def _draw(self, trip: Trip) -> None:
        route = trip.guide.route
        self.actions.stage.navigation(trip.device, {"route": {
            "line": [[round(lon, 6), round(lat, 6)] for lat, lon in route.line], "to": trip.goal, "walk": trip.walk,
            "length": round(route.length), "seconds": round(route.seconds),
            "steps": [{"at": round(s.at), "icon": s.icon, "label": s.sign, "road": s.road, "point": [s.lon, s.lat]} for s in route.steps]}})

    def _follow(self, device: str, on: bool) -> None:
        if session := self.actions.phones.get(device):
            self.actions.spawn(self.actions.send(session, protocol.msg("navigation", on=on)))

    async def _reroute(self, trip: Trip, here: tuple[float, float], walk: bool, words: str) -> None:
        route = None
        try:
            route = await asyncio.to_thread(fetch, here, (trip.goal["lat"], trip.goal["lon"]), walk)
        except Exception as exc:  # the old way stays on the screen, and is left again if he is still away from it
            log.warning("no new way: %r", exc)
        finally:
            trip.rerouting, trip.rerouted = False, time.monotonic()
        if self.trips.get(trip.device) is not trip:
            return
        if trip.choice is not None and trip.choice != walk:  # the switch was touched for the other way meanwhile: this one is not wanted
            return self._as_chosen(trip)
        if route is None:
            trip.choice = None  # it cannot be had now: the way he is on is still found anew when he leaves it
            return
        trip.walk, trip.guide = walk, Guide(route, walk)
        self._draw(trip)
        self._say(trip, words)

    def _say(self, trip: Trip, words: str) -> None:
        trip.said += 1
        self.actions.spawn(self._speak(trip, trip.said, words))

    async def _speak(self, trip: Trip, number: int, words: str) -> None:
        if (session := self.actions.phones.get(trip.device)) is None:
            return
        async with self.actions.floor(session):
            phone = self.actions.phone(session)
            if number == trip.said and not phone.closed:  # a turn that was overtaken while she spoke is not told any more
                await phone.report(words, again=True, passing=True)
