"""The gateway's line to the stage server, which writes the phone's screen.

Everything sent here is fire and forget: a stage that is down or slow never delays speech. The
line reopens by itself; what was asked for while it was down is sent if it is still fresh, since
a screen that answers an old question is worse than none.
"""

from __future__ import annotations

import asyncio
import json
import logging
import os
import time
import uuid
from collections import deque
from typing import Awaitable, Callable

import websockets

log = logging.getLogger("velody.stage")

STAGE_URL = os.environ.get("VELODY_STAGE_WS", "ws://127.0.0.1:8122/control")
FRESH_S = 5.0  # how long a message waits for the line to come back
RETRY_S = 1.0
KEPT_LOOKUPS = 64
MAX_OUTBOX = 128


class StageLink:
    """Start it on the running loop with ``start``; every other call may come from that loop at any time.

    ``on_song(device, track)`` and ``on_next(device, asks)`` receive what the stage offers by itself, ``on_lesson(message)`` what
    belongs to a lesson: its sentences, news of its making, and what he touches on the board; ``on_sing(device, message)`` when
    he is asked to sing along in a song; ``on_support(device, message)`` what he does with conversation support on the screen; ``on_back()`` tells that it was away and
    has forgotten everything. The first line is told like one that comes back: what was asked for before it opened may have grown stale."""

    def __init__(self, url: str = STAGE_URL, *, on_song: Callable[[str, dict], Awaitable[None]] | None = None,
                 on_next: Callable[[str, list[str]], None] | None = None, on_lesson: Callable[[dict], None] | None = None, on_back: Callable[[], None] | None = None,
                 on_sing: Callable[[str, dict], None] | None = None, on_support: Callable[[str, dict], None] | None = None, connect=websockets.connect):
        self.url = url
        self.on_song = on_song
        self.on_next = on_next
        self.on_lesson = on_lesson
        self.on_back = on_back
        self.on_sing = on_sing
        self.on_support = on_support
        self.connected = False
        self._connect = connect
        # guard: no-bound: _send keeps it to MAX_OUTBOX, and tells whoever waits for what it drops
        self._outbox: deque[tuple[float, dict]] = deque()
        self._wake = asyncio.Event()
        self._lookups: dict[str, asyncio.Future] = {}
        self._runner: asyncio.Task | None = None
        self._songs: set[asyncio.Task] = set()

    def start(self) -> None:
        if self._runner is None:
            self._runner = asyncio.get_running_loop().create_task(self._run())

    async def close(self) -> None:
        if self._runner is not None:
            self._runner.cancel()
            await asyncio.gather(self._runner, return_exceptions=True)
            self._runner = None

    # ------------------------------------------------------- to the stage

    def show(self, device: str, ask: str, *, data: dict | None = None, look_up: bool = False, choices: list[dict] = (),
             optional: bool = False, location: dict | None = None, private: bool = False, guests: bool = False) -> str:
        """Put an answer on the phone's screen and return its id. With ``look_up`` the stage finds
        the facts itself; ``looked_up`` hands them to the voice. ``private``: it may hold what stands in his files, and the stage looks nothing up from it later. ``guests``: other people see it."""
        moment = uuid.uuid4().hex[:12]
        if look_up:
            while len(self._lookups) >= KEPT_LOOKUPS:
                self._settle(next(iter(self._lookups)), None)
            self._lookups[moment] = asyncio.get_running_loop().create_future()
        where = {"lat": location["lat"], "lon": location["lon"]} if location else None
        self._send({"type": "show", "id": moment, "device": device, "ask": ask, "data": data, "look_up": look_up,
                    "choices": list(choices), "optional": optional, "location": where, "private": private, "guests": guests})
        return moment

    def teach(self, device: str, ask: str, wait: str, location: dict | None = None, kept: str = "", before: str = "") -> str:
        """Have a lesson prepared for this phone and return its id; ``wait`` is what she has just said about it. Its sentences come to ``on_lesson``.
        ``kept``: the key of one that has been given before and is to be given again; ``before``: of one that he wants in another way."""
        moment = uuid.uuid4().hex[:12]
        where = {"lat": location["lat"], "lon": location["lon"]} if location else None
        self._send({"type": "show", "id": moment, "device": device, "ask": ask, "lesson": True, "wait": wait, "location": where, "kept": kept, "before": before})
        return moment

    def begin(self, moment: str) -> None:
        """The lesson takes the screen now."""
        self._send({"type": "begin", "id": moment})

    def saying(self, moment: str, n: int, first: int, last: int, wait: float, lasts: float) -> None:
        """The characters ``first`` to ``last`` of sentence ``n`` of a lesson sound in ``wait`` s, for ``lasts`` s."""
        self._send({"type": "saying", "id": moment, "n": n, "from": first, "to": last, "wait": round(wait, 3), "lasts": round(lasts, 3)})

    def said(self, moment: str) -> None:
        """She does not go on: everything she has told of stands there whole."""
        self._send({"type": "saying", "id": moment, "done": True})

    def answered(self, moment: str, n: int, words: str) -> None:
        """What he has answered to the question in sentence ``n``."""
        self._send({"type": "answered", "id": moment, "n": n, "said": words})

    def speech(self, device: str, to: str, occasion: str) -> str:
        """She speaks to people who are there: the screen says to whom, and is calm. Returns its id."""
        moment = uuid.uuid4().hex[:12]
        self._send({"type": "speech", "id": moment, "device": device, "to": to, "occasion": occasion})
        return moment

    def thought(self, moment: str, text: str) -> None:
        """The one thought of the speech that they are to remember."""
        self._send({"type": "speech", "id": moment, "thought": text})

    def facts(self, moment: str, data: dict, private: bool = False) -> None:
        """More true data for an answer already on screen."""
        self._send({"type": "facts", "id": moment, "data": data, "private": private})

    def outside(self, device: str, location: dict | None) -> None:
        """Only the neighbourhood is needed for the resting sky. Never forward the exact fix to the page."""
        where = None
        if location:
            lat, lon = location.get("lat"), location.get("lon")
            if isinstance(lat, (float, int)) and isinstance(lon, (float, int)) and -90 <= lat <= 90 and -180 <= lon <= 180:
                where = {"lat": round(lat, 2), "lon": round(lon, 2)}
        self._send({"type": "outside", "device": device, "location": where})

    def perform(self, device: str, track: dict) -> None:
        self._send({"type": "perform", "device": device, "track": track})

    def prepare(self, device: str, track: dict) -> None:
        self._send({"type": "prepare", "device": device, "track": track})

    def scout(self, tracks: list[dict]) -> None:
        """Songs that are proposed: their dances are looked for, cheaply, before he has chosen one."""
        self._send({"type": "scout", "tracks": [{k: t.get(k) for k in ("id", "title", "artist", "duration_ms")} for t in tracks]})

    async def dance(self, track: dict, limit: float) -> str:
        """He wants to see the dance of this song. The stage learns it with the next performance if it can, whatever kind of song it is, and
        tells what it has of it now: "known", "new" (nobody has tried yet), "failed" (it was looked for, and not learned), or "" when it is away."""
        if not self.connected:
            return ""
        moment = uuid.uuid4().hex[:12]
        self._lookups[moment] = asyncio.get_running_loop().create_future()
        self._send({"type": "dance", "id": moment, "track": {k: track.get(k) for k in ("id", "title", "artist", "duration_ms")}})
        found = await self.looked_up(moment, limit)
        self._lookups.pop(moment, None)
        return str((found or {}).get("dance") or "")

    def lyrics(self, track: dict) -> None:
        """The words of a song that was sent without them; whoever performs it, or is about to, takes them up."""
        self._send({"type": "lyrics", "track": track})

    async def wish(self, device: str, wish: dict, limit: float) -> list[str] | None:
        """What he asks of the songs while they play (stage/wishes.py): ``translation``, ``letters``, ``color``, ``text``, ``usual``, which hold for the songs that follow
        and the next session, and ``away`` and ``back`` for this song. Returns what of it cannot be done, None when the stage does not answer."""
        if not self.connected:
            return None
        moment = uuid.uuid4().hex[:12]
        self._lookups[moment] = asyncio.get_running_loop().create_future()
        self._send({"type": "wish", "id": moment, "device": device, "wish": wish})
        found = await self.looked_up(moment, limit)
        self._lookups.pop(moment, None)
        return None if found is None else list(found.get("cannot") or ())

    def support(self, device: str, state: dict) -> None:
        """How conversation support stands on this phone: the screen shows it as long as it is on."""
        self._send({"type": "support", "device": device, "state": state})

    def queue(self, device: str, jobs: list[dict]) -> None:
        """The sub-tasks of his agent that wait or run on this phone, as pills above whatever the screen shows: the whole list, each time."""
        self._send({"type": "queue", "device": device, "jobs": jobs})

    def card(self, device: str, card: dict) -> None:
        """One card of conversation support. It lies above whatever is on the screen; the stage finds what it still lacks."""
        self._send({"type": "card", "device": device, "card": card})

    def card_away(self, device: str, id: str = "") -> None:
        """He is done with the cards that lie there, or with the one that is named."""
        self._send({"type": "card_away", "device": device, "id": id})

    def navigation(self, device: str, message: dict) -> None:
        """The way he is on (``navigation.py``): its route, where he is on it, its arrival or end. Nothing of it waits for a stage that
        is away: the whole way is told again when the stage is back."""
        if self.connected:
            self._send({"type": "navigation", "device": device, **message})

    def clear(self, device: str, anew: bool = False, song: bool = False) -> None:
        """Nothing is left on the screen. ``anew``: he has asked for it, and what he has wished for the looks of songs is taken back with it. ``song``: one goes on, and its stage, too."""
        self._send({"type": "clear", "device": device, "anew": anew, "song": song})

    async def looked_up(self, moment: str, limit: float) -> dict | None:
        """The facts found for ``moment``; {} when there are none to find, None when the stage has
        not answered within ``limit`` seconds (ask again to keep waiting) or cannot."""
        found = self._lookups.get(moment)
        if found is None:
            return None
        try:
            data = await asyncio.wait_for(asyncio.shield(found), limit)
        except asyncio.TimeoutError:
            return None
        self._lookups.pop(moment, None)
        return data

    # ------------------------------------------------------------ the line

    def _send(self, message: dict) -> None:
        now = time.monotonic()
        if not self.connected and message["type"] in ("perform", "clear", "queue", "support", "outside"):
            obsolete = {message["type"]} if message["type"] != "clear" else set()
            if message["type"] == "clear" and not message.get("song"):
                obsolete.update(("perform", "prepare"))
            # guard: no-bound: less than was there
            self._outbox = deque((at, old) for at, old in self._outbox
                                 if old.get("device") != message.get("device") or old["type"] not in obsolete)
        while self._outbox and (now - self._outbox[0][0] >= FRESH_S or len(self._outbox) >= MAX_OUTBOX):
            self._settle(self._outbox.popleft()[1].get("id"), None)
        self._outbox.append((now, message))
        self._wake.set()

    def _settle(self, moment: str, data: dict | None) -> None:
        found = self._lookups.get(moment)
        if found is not None and not found.done():
            found.set_result(data)
        if data is None:
            self._lookups.pop(moment, None)

    async def _run(self) -> None:
        away = False
        while True:
            try:
                async with self._connect(self.url, max_size=2**24, open_timeout=5) as ws:
                    log.info("stage connected")
                    self.connected, away = True, False
                    if self.on_back is not None:
                        self.on_back()  # the first line too: what was asked for before it opened may have grown stale (``FRESH_S``)
                    reader = asyncio.ensure_future(self._read(ws))
                    writer = asyncio.ensure_future(self._write(ws))
                    try:
                        done, _ = await asyncio.wait({reader, writer}, return_when=asyncio.FIRST_COMPLETED)
                        for task in done:
                            task.result()
                    finally:
                        reader.cancel()
                        writer.cancel()
                        await asyncio.gather(reader, writer, return_exceptions=True)
            except Exception as exc:  # whatever goes wrong on this line, the next one starts clean
                if not away:
                    log.warning("stage is away: %s", exc or type(exc).__name__)
                away = True
            self._lost()
            await asyncio.sleep(RETRY_S)

    def _lost(self) -> None:
        """The stage forgets its work when the line drops: whoever waits for facts must look elsewhere."""
        self.connected = False
        waiting = {message.get("id") for _, message in self._outbox}
        now = time.monotonic()
        while self._outbox and now - self._outbox[0][0] > FRESH_S:
            waiting.discard(self._outbox.popleft()[1].get("id"))
        for moment in [m for m in self._lookups if m not in waiting]:
            self._settle(moment, None)

    async def _write(self, ws) -> None:
        while True:
            self._wake.clear()
            while self._outbox:
                entry = self._outbox[0]
                asked, message = entry
                if time.monotonic() - asked < FRESH_S:
                    await ws.send(json.dumps(message, ensure_ascii=False))
                else:
                    self._settle(message.get("id"), None)
                if self._outbox and self._outbox[0] is entry:
                    self._outbox.popleft()
            await self._wake.wait()

    async def _read(self, ws) -> None:
        async for raw in ws:
            try:
                message = json.loads(raw)
            except ValueError:
                continue
            kind = message.get("type")
            if kind == "facts":
                self._settle(str(message.get("id")), {} if message.get("empty") else message.get("data") or {})
            elif kind == "song" and self.on_song is not None:
                task = asyncio.ensure_future(self.on_song(str(message.get("device") or ""), message["track"]))
                self._songs.add(task)
                task.add_done_callback(self._songs.discard)
            elif kind in ("lesson", "steer") and self.on_lesson is not None:
                self.on_lesson(message)
            elif kind == "sing" and self.on_sing is not None:
                self.on_sing(str(message.get("device") or ""), message)
            elif kind == "support" and self.on_support is not None:
                self.on_support(str(message.get("device") or ""), message)
            elif kind == "next" and self.on_next is not None:
                self.on_next(str(message.get("device") or ""), [str(a) for a in message.get("asks") or []])
