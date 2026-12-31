"""The phone's camera on a way (#349): what it sees is found by the service of ``tools/eyes``, placed around him in metres, followed
from picture to picture, and told the page, which builds the reality view of it (``web/reality.js``). Every so often the service of
``tools/reality`` makes the picture itself into his surroundings in 3D, which the page draws in place of the figures (#480). Nothing of
the camera is kept.

The phone sends frames on ``/eyes`` while he is on a way and the app is in front: 4 bytes big-endian length of a JSON header
{"focal": pixels of the upright picture, "turn": degrees the picture must be turned clockwise to stand upright}, then the JPEG."""
from __future__ import annotations

import asyncio
import json
import logging
import math
import os
import struct
import time
import urllib.request

log = logging.getLogger("eyes")

EYES_URL = os.environ.get("VELODY_EYES_URL", "http://127.0.0.1:8132")
REALITY_URL = os.environ.get("VELODY_REALITY_URL", "http://127.0.0.1:8133")
SURFACE_S = 0.5  # his surroundings are made anew no more often: each is about 120 KB to the phone
ABSENT_S = 10  # a reality service that is not there is asked again after so long
NEAR_M, FAR_M = 1.0, 70.0  # closer it is the bonnet or the hand that holds the phone; farther the depth is a guess
LARGEST = 1_000_000  # bytes of a frame
CYCLES = ("bicycle", "motorcycle")
VEHICLES = ("car", "truck", "bus")  # one thing is often taken for two of these
KEPT_S = 0.7  # a thing missed for this long is gone
SMOOTH = 0.5  # of a new place that is taken at once
ONCOMING_MS = -3.0  # its own speed along his way, from which it is coming toward him


def place(seen: dict, focal: float) -> tuple[list[dict], list[list[list[float]]]]:
    """(things, lane lines) around him: x metres to the right, z metres ahead, from what the service found in one picture."""
    width, height = seen["size"]

    def at(u: float, depth: float) -> float:
        return round((u - width / 2) * depth / focal, 1)

    found: list[dict] = []
    for o in sorted(seen.get("objects") or (), key=lambda o: -o["score"]):
        if o["kind"] in VEHICLES and _own(o["box"], width, height):
            continue
        if NEAR_M <= o["depth"] <= FAR_M and not (o["kind"] in VEHICLES and any(f["kind"] in VEHICLES and _covers(f["box"], o["box"]) > 0.7 for f in found)):
            found.append(o)
    riders = set()
    for cycle in (o for o in found if o["kind"] in CYCLES):
        for n, person in enumerate(found):
            if person["kind"] == "person" and n not in riders and abs(person["depth"] - cycle["depth"]) < 2 and _covers(cycle["box"], person["box"]) > 0.2:
                riders.add(n)
                cycle["rider"] = True
                break
    things = [{"kind": o["kind"], "x": at((o["box"][0] + o["box"][2]) / 2, o["depth"]), "z": round(o["depth"], 1),
               **{k: o[k] for k in ("light", "rider") if o.get(k)}} for n, o in enumerate(found) if n not in riders]
    lanes = [[[at(u, depth), round(depth, 1)] for u, _, depth in line if NEAR_M <= depth <= FAR_M] for line in seen.get("lanes") or ()]
    return things, [line for line in lanes if len(line) > 1]


def _own(box: list[float], width: float, height: float) -> bool:
    """Whether a vehicle is the bonnet of his own car: from side to side along the foot of the picture, and all of it below the middle. One
    that stands close before him reaches higher."""
    return box[3] > 0.95 * height and box[2] - box[0] > 0.8 * width and box[1] > 0.5 * height


def _covers(a: list[float], b: list[float]) -> float:
    """How much of box ``b`` lies in box ``a``."""
    x = max(0.0, min(a[2], b[2]) - max(a[0], b[0]))
    y = max(0.0, min(a[3], b[3]) - max(a[1], b[1]))
    return x * y / ((b[2] - b[0]) * (b[3] - b[1]) or 1)


class Tracks:
    """Follows each thing: it keeps its id and moves smoothly, stays for a moment when it is missed, and a car that comes faster than
    he goes faces him."""

    def __init__(self):
        self.live: list[dict] = []
        self.next = 0

    def update(self, things: list[dict], now: float, speed: float) -> list[dict]:
        pairs = sorted((math.hypot(t["x"] - o["x"], t["z"] - o["z"]), i, j) for i, t in enumerate(self.live) for j, o in enumerate(things) if t["kind"] == o["kind"])
        taken, matched = set(), {}
        for gap, i, j in pairs:
            if i not in taken and j not in matched and gap < max(2.5, 0.2 * things[j]["z"]):
                taken.add(i)
                matched[j] = self.live[i]
        for j, o in enumerate(things):
            if (track := matched.get(j)) is None:
                self.next += 1
                self.live.append({**o, "id": self.next, "seen": now, "vz": 0.0, "count": 0})
                continue
            dt = max(now - track["seen"], 0.05)
            z = track["z"] + SMOOTH * (o["z"] - track["z"])
            track["vz"] += 0.4 * ((o["z"] - track["at"]) / dt - track["vz"]) if "at" in track else 0.0
            if "at" not in track:
                track["vz"] = (o["z"] - track["z"]) / dt
            track.update(o, x=round(track["x"] + SMOOTH * (o["x"] - track["x"]), 1), z=round(z, 1), at=o["z"], seen=now, count=track["count"] + 1)
        self.live = [t for t in self.live if now - t["seen"] <= KEPT_S]
        return [{k: t[k] for k in ("id", "kind", "x", "z", "light", "rider") if k in t} | ({"facing": 180} if self._oncoming(t, speed) else {}) for t in self.live]

    @staticmethod
    def _oncoming(track: dict, speed: float) -> bool:
        return track["kind"] in ("car", "truck", "bus", "motorcycle") and track["count"] >= 3 and track["vz"] + speed < ONCOMING_MS


def ask(jpeg: bytes, turn: int) -> dict:
    """What the service finds in one picture."""
    request = urllib.request.Request(f"{EYES_URL}/see", data=jpeg, headers={"Content-Type": "image/jpeg", "X-Turn": str(turn)})
    with urllib.request.urlopen(request, timeout=5) as answer:
        return json.load(answer)


def surface(jpeg: bytes, turn: int, focal: float) -> dict:
    """One picture as his surroundings in 3D."""
    headers = {"Content-Type": "image/jpeg", "X-Turn": str(turn), "X-Focal": str(focal)}
    with urllib.request.urlopen(urllib.request.Request(f"{REALITY_URL}/surface", data=jpeg, headers=headers), timeout=5) as answer:
        return json.load(answer)


def _frame(raw: object) -> tuple[bytes, float, int] | None:
    if not isinstance(raw, bytes) or not 4 < len(raw) <= LARGEST:
        return None
    (length,) = struct.unpack_from(">I", raw)
    try:
        head = json.loads(raw[4:4 + length])
        focal, turn = float(head["focal"]), int(head["turn"])
    except (ValueError, KeyError, TypeError):
        return None
    return (raw[4 + length:], focal, turn) if focal > 0 and len(raw) > 4 + length else None


async def link(ws, session) -> None:
    """The camera of one phone. Only the newest frame is looked at: while one is looked at, the ones between are passed over. The things
    on the road and his surroundings are each made of the newest, at their own pace."""
    latest: list = []
    new = asyncio.Event()
    around: list = []
    turned = asyncio.Event()

    async def surround() -> None:
        away = False
        while True:
            await turned.wait()
            turned.clear()
            jpeg, focal, turn, at = around.pop()
            if at is None or session.table.way is None or not session.pages:
                continue
            try:
                made = {**await asyncio.to_thread(surface, jpeg, turn, focal), "at": at}
            except Exception as exc:  # noqa: BLE001 - the figures on the map stand without it
                if not away:
                    log.warning("no reality view: %s", repr(exc)[:160])
                away = True
                await asyncio.sleep(ABSENT_S)
                continue
            away = False
            await session.table.surroundings(made)
            await asyncio.sleep(SURFACE_S)

    async def look() -> None:
        tracks, away = Tracks(), False
        while True:
            await new.wait()
            new.clear()
            jpeg, focal, turn = latest.pop()
            latest.clear()
            if (way := session.table.way) is None:
                continue
            try:
                seen = await asyncio.to_thread(ask, jpeg, turn)
                things, lanes = place(seen, focal)
            except Exception as exc:  # noqa: BLE001 - the map goes on without the camera's things
                if not away:
                    log.warning("the eyes are away: %s", repr(exc)[:160])
                    session.table.scene({"away": True})
                away = True
                continue
            away = False
            speed = float((way.get("at") or {}).get("speed") or 0)
            session.table.scene({"objects": tracks.update(things, time.monotonic(), speed), "lanes": lanes})

    looking = session.spawn(look())
    surrounding = session.spawn(surround())
    try:
        async for raw in ws:
            if frame := _frame(raw):
                way = session.table.way
                latest[:] = [frame]
                around[:] = [(*frame, way.get("at") if way else None)]  # where he is as the camera takes it
                new.set()
                turned.set()
    finally:
        looking.cancel()
        surrounding.cancel()
