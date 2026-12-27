"""The phone's screen and sound, handed on to the slides, unopened.

The phone (or a backup tool beside it) sends binary messages, a kind of one byte, a time of eight, then the content, and a few short
texts. The relay keeps no recording: only what a receiver that comes late needs to begin, the settings and the last whole picture
with what follows it, and that only while somebody receives. It is run alone with `python3 cast.py --port 18122`, which is how it
is tried out without the stage.

Whoever sends begins with its settings, a whole picture, its `state` and its `quiet` after it has connected and whenever `wanted`
turns true (the relay asks with `key` when it has no whole picture for a receiver that begins). When the sender that counts
changes, the relay tells the receivers that what the one before it said is over (`state` and `quiet` off), and it knows no more.
"""
from __future__ import annotations

import argparse
import asyncio
import contextlib
import json
import logging
from collections import deque
from collections.abc import Awaitable, Callable
from urllib.parse import parse_qs, urlsplit

from websockets.asyncio.server import serve
from websockets.exceptions import ConnectionClosed

log = logging.getLogger("cast")
VIDEO, WHOLE, PART, TUNE, SOUND = 1, 2, 3, 4, 5  # the kinds: video settings, a whole picture, what changed in it, sound settings, sound
HEAD = 9  # kind and time
LATE = 3_000_000  # a receiver that has this much waiting is too slow for the pictures: it begins anew with the next whole one
SLOW_S = 3  # a phone that takes a short text for so long is gone
CLOSE_S = 2  # a socket that was replaced has this long to say goodbye, then it is cut
TEXT = 4096  # a text that is longer is none of the phone's or the slides' (the real ones are a few dozen bytes)
CLOCKS = 16  # of the answers of the clock, a waiting receiver keeps this many; of `state` and `quiet` the newest
ASKED = ("hears", "key", "clock")  # what a receiver may tell the phone
ANSWERED = ("state", "quiet", "clock")  # what the phone may tell the receivers


class Sender:
    def __init__(self, ws, tool: bool):
        self.ws, self.tool, self.told = ws, tool, None  # told: the last `wanted` it was sent

    async def send(self, m: str) -> None:
        try:
            async with asyncio.timeout(SLOW_S):
                await self.ws.send(m)
        except TimeoutError:
            self.ws.transport.abort()
        except ConnectionClosed:
            pass


class Receiver:
    """A window of its own with a line of its own, so that one that is slow holds back nobody else, and not the phone."""

    def __init__(self, ws):
        # guard: no-bound: put() keeps the newest few texts of a kind, and pictures are dropped once they weigh more than LATE
        self.ws, self.line, self.weight, self.lost = ws, deque(), 0, False  # lost: pictures are dropped until a new beginning
        self.more = asyncio.Event()
        self.bare = False  # it has no whole picture yet: what changed in one is of no use to it

    def put(self, m: str | bytes, key: str = "") -> None:
        """A text is a (kind, text) in the line, of which only the newest few stay, in the order of their last words."""
        if isinstance(m, bytes):
            self.weight += len(m)
            self.line.append(m)
        else:
            same = [x for x in self.line if isinstance(x, tuple) and x[0] == key]
            for old in same[: max(0, len(same) + 1 - (CLOCKS if key == "clock" else 1))]:
                self.line.remove(old)
            self.line.append((key, m))
        self.more.set()

    def drop_pictures(self) -> None:
        # guard: no-bound: less than was there
        self.line = deque(m for m in self.line if not isinstance(m, bytes))  # what is said stays: it is small, and it is about now
        self.weight, self.lost = 0, True

    async def run(self) -> None:
        with contextlib.suppress(ConnectionClosed):
            while True:
                while not self.line:
                    self.more.clear()
                    await self.more.wait()
                m = self.line.popleft()
                self.weight -= len(m) if isinstance(m, bytes) else 0
                await self.ws.send(m if isinstance(m, bytes) else m[1])


class Cast:
    """What one device casts: its senders, of which one counts (the tool, else the app), and the receivers, of which the newest hears."""

    def __init__(self, changed: Callable[[bool], Awaitable[None]]):
        self.changed = changed  # told whether anybody receives, when that changes
        self.app: Sender | None = None
        self.tool: Sender | None = None
        self.receivers: list[Receiver] = []  # the newest is the last
        self.sending: str | None = None  # the last `state` and `quiet`, as they were said
        self.quiet: str | None = None
        self.video: bytes | None = None  # the last settings of each
        self.tune: bytes | None = None
        self.tail: list[bytes] = []  # the last whole picture and all of it that follows
        self.weight = 0
        self.idle = False  # the last receiver has gone: what is on its way from the phone is not kept
        self.closing: set[asyncio.Task] = set()

    @property
    def wanted(self) -> bool:
        return bool(self.receivers)

    @property
    def active(self) -> Sender | None:
        return self.tool or self.app

    def _forget(self) -> None:
        self.sending = self.quiet = self.video = self.tune = None
        self.tail, self.weight = [], 0

    async def _tell_wanted(self) -> None:
        for s in (self.app, self.tool):
            if s and s.told != (now := self.wanted and s is self.active):
                s.told = now
                await s.send(json.dumps({"type": "wanted", "on": now}))

    async def _switch(self, before: Sender | None) -> None:
        """Another sender counts now, or none: what the one before it had said is no more."""
        if self.active is not before:
            state, quiet = self.sending, self.quiet
            self._forget()
            if state and json.loads(state).get("on"):
                self._tell_receivers(json.dumps({"type": "state", "on": False}), "ended")  # no word of the new sender takes its place in a line
            if quiet and (said := json.loads(quiet)).get("on"):  # whatever the state was: the sound is with the phone now
                self._tell_receivers(json.dumps({"type": "quiet", "on": False, "at": said.get("at", 0)}), "quiet")
            for r in self.receivers:
                r.bare = True
        await self._tell_wanted()
        if self.active is not before and self.receivers and self.active:  # the new one begins with a whole picture
            await self.active.send(json.dumps({"type": "key"}))

    async def send_side(self, ws, tool: bool) -> None:
        """The phone's app, or the tool that stands in for it."""
        me, before = Sender(ws, tool), self.active
        older = self.tool if tool else self.app
        if tool:
            self.tool = me
        else:
            self.app = me
        if older:  # it is told so on the side: a socket that is half dead answers late, and the new one waits for nobody
            self.closing.add(task := asyncio.create_task(self._dismiss(older)))
            task.add_done_callback(self.closing.discard)
        await self._switch(before)
        log.info("%s sends", "tool" if tool else "app")
        try:
            async for raw in ws:
                if self.active is me:
                    self._take(raw)
        finally:
            before = self.active
            if self.tool is me:
                self.tool = None
            elif self.app is me:
                self.app = None
            await self._switch(before)

    async def _dismiss(self, older: Sender) -> None:
        try:
            async with asyncio.timeout(CLOSE_S):
                await older.ws.close(1000, "replaced")
        except TimeoutError:
            older.ws.transport.abort()
        except ConnectionClosed:
            pass

    def _take(self, raw: str | bytes) -> None:
        if isinstance(raw, bytes):
            if len(raw) >= HEAD and VIDEO <= raw[0] <= SOUND:
                self._keep(raw)
                self._tell_receivers(raw)
            return
        try:
            m = json.loads(raw) if len(raw) <= TEXT else None
        except ValueError:
            return
        if isinstance(m, dict) and (kind := m.get("type")) in ANSWERED:
            if kind == "state":
                self.sending = raw
            elif kind == "quiet":
                self.quiet = raw
            self._tell_receivers(raw, kind)

    def _keep(self, m: bytes) -> None:
        """What a receiver that comes late is given."""
        kind = m[0]
        if kind == TUNE:
            self.tune = m
        elif kind == VIDEO:  # a new size ends the pictures of the old one
            self.video, self.tail, self.weight = m, [], 0
        elif self.idle:
            return
        elif kind == WHOLE:
            self.tail, self.weight = [m], len(m)
        elif self.tail:  # what follows a whole picture
            self.tail.append(m)
            self.weight += len(m)
            if self.weight > LATE:  # the phone gives no whole picture: none is better than a pile that never ends
                self.tail, self.weight = [], 0

    def _tell_receivers(self, m: str | bytes, key: str = "") -> None:
        begins = isinstance(m, bytes) and m[0] in (VIDEO, WHOLE)
        for r in self.receivers:
            if isinstance(m, bytes) and (r.lost and not begins or r.bare and m[0] == PART):
                continue
            r.bare = r.bare and not begins
            if begins and (r.lost or r.weight + len(m) > LATE):  # it begins anew, with the settings that it has not got
                r.drop_pictures()
                r.lost = False
                for settings in ((m, self.tune) if m[0] == VIDEO else (self.video, self.tune, m)):
                    if settings:
                        r.put(settings)
                continue
            r.put(m, key)
            if r.weight > LATE:
                r.drop_pictures()

    async def watch_side(self, ws) -> None:
        """A window of the slides, that shows what is cast."""
        me, first = Receiver(ws), not self.receivers
        for m in (self.sending, self.quiet, self.video, self.tune, *self.tail):
            if m:
                me.put(m, "state" if m is self.sending else "quiet" if m is self.quiet else "")
        me.bare, self.idle = self.idle and not self.tail, False
        self.receivers.append(me)
        pump = asyncio.create_task(me.run())
        log.info("%d receive", len(self.receivers))
        await self._tell_wanted()
        if first and self.active and not self.tail:
            await self.active.send(json.dumps({"type": "key"}))
        if first:
            await self.changed(True)
        try:
            async for raw in ws:
                if isinstance(raw, str):
                    await self._ask(me, raw)
        finally:
            pump.cancel()
            newest = self.receivers[-1] is me
            self.receivers.remove(me)
            if not self.receivers:
                self.tail, self.weight, self.idle = [], 0, True  # the phone holds now: what it has sent before is old when somebody comes
            if newest and self.active:  # what it heard is left with the phone
                await self.active.send(json.dumps({"type": "hears", "on": False, "delayMs": 0}))
            await self._tell_wanted()
            if not self.receivers:
                await self.changed(False)

    async def _ask(self, me: Receiver, raw: str) -> None:
        try:
            m = json.loads(raw) if len(raw) <= TEXT else None
        except ValueError:
            return
        if isinstance(m, dict) and (kind := m.get("type")) in ASKED and self.active and (kind != "hears" or self.receivers[-1] is me):
            await self.active.send(raw)


CASTS: dict[str, Cast] = {}


async def _nobody(there: bool) -> None:
    """Alone, nobody is told."""


def cast(device: str) -> Cast:
    """What the device of that name casts. The stage gives each of its sessions one of its own, that tells the phone's page."""
    if device not in CASTS:
        CASTS[device] = Cast(_nobody)
    return CASTS[device]


def under_way() -> bool:
    """Whether a phone's screen is on the slides now."""
    return any(c.receivers and c.active for c in CASTS.values())


async def link(ws) -> None:
    """One socket of /cast?device=<name> (the app), /cast?device=<name>&tool=1 (the tool beside it) or /cast?watch=<name> (a receiver)."""
    asked = parse_qs(urlsplit(ws.request.path).query)
    if name := asked.get("watch", [""])[0]:
        await cast(name).watch_side(ws)
    elif name := asked.get("device", [""])[0]:
        await cast(name).send_side(ws, asked.get("tool") == ["1"])
    else:
        await ws.close(1008, "whose?")


def server(port: int):
    """No compression: pictures and sound are packed already, and the loop is shared."""
    return serve(link, "127.0.0.1", port, max_size=2**22, compression=None)


async def main(port: int) -> None:
    async with server(port):
        log.info("cast alone on 127.0.0.1:%d", port)
        await asyncio.Future()


if __name__ == "__main__":
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(levelname)s %(message)s")
    ap = argparse.ArgumentParser(description="the cast relay alone, on this machine, without the stage")
    ap.add_argument("--port", type=int, required=True)
    asyncio.run(main(ap.parse_args().port))
