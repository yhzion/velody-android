"""The stage server: turns what the boss says into a living screen.

The gateway tells it over /control what to answer; every phone page listens on /ws. A device has one screen, whatever comes
and goes on it: its Session keeps what is on the board, so that a page that returns finds the screen as it was. Requests that
come close together share the screen, each in a room of its own; a later one transforms all of it.
"""

from __future__ import annotations

import asyncio
import base64
import contextlib
import functools
import gzip
import hashlib
import hmac
import ipaddress
import json
import logging
import mimetypes
import os
import re
import sys
import time
from collections import deque
from concurrent.futures import ThreadPoolExecutor
from html import escape
from http.cookies import SimpleCookie
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit

from websockets.asyncio.server import serve
from websockets.datastructures import Headers
from websockets.exceptions import ConnectionClosed
from websockets.http11 import Response

sys.path.append(str(Path(__file__).resolve().parent.parent))  # model_choice is shared with the gateway
import access
import basemap

import cast
import eyes
import painter
import solids
import vectors
import cards
import paper
import podcast_media
import lesson
import prompts
import song_concept
from common import DATA, DEFAULT_MODEL, MATERIALS, NAS_TEXTURES, PORT, RECORDINGS, SONGS, TILES, TOKEN_FILE, WEB
from cues import FULL, TAG, attr, box, into, outline, share, spot, with_attr
from streams import AHEAD, Answer, is_look
from phrases import in_3d

log = logging.getLogger("director")
TOGETHER_S = 8  # requests this close together are answered side by side
ROOMS = 4
NEARLY_S = 2.5  # the drawing begins with the facts there are when nothing has been added for this long
KEPT_S = 900  # whoever looks again, on a new page or after a while, finds the last screen for this long
LOOPBACK = ("127.0.0.1", "::1")
PAGE_S = 8  # a phone that is just opening its page has a screen by then
TOUCHED_CHARS = 120  # a question that a big screen passes on is no longer than this
LINE_S = 3  # a socket that takes nothing for so long belongs to nobody any more
START = int(time.time())  # numbers begin here, so that a page never takes what a new server says for what it already has
PICTURED = re.compile(
    r'data-material="(cut-(?:real-)?[0-9a-f]{12}\.webp|[0-9a-f]{12}\.(?:jpg|png|webp)|3d-[0-9a-f]{12}\.glb)"'
)  # a cut-out, a photograph or a thing in 3D; painted scenes and maps are no things


def _chosen(slot: str) -> str:
    if DEFAULT_MODEL:
        return DEFAULT_MODEL
    import model_choice

    return model_choice.current()[slot]


def screen_model() -> str:
    return _chosen("screen")


def cards_model() -> str:
    """Who writes the cards of conversation support: they are waited for while people talk, a screen may take longer."""
    return _chosen("cards")


def song_model() -> str:
    """Who writes her songs and stages every song."""
    return _chosen("song")


def known(data: dict) -> bool:
    """Whether a look-up has found anything at all."""
    return bool(data.keys() - {"now", "asked", "not_found", "pending", "goods"})


@functools.cache
def store():
    import foresight

    return foresight.Store()


def says(cue: str) -> bool:
    """Whether there is something in a cue to be read or seen: the words, or the thing itself."""
    return (attr(cue, "id") in ("lead", "thing") or 'data-material="map-' in cue or "<div data-day " in cue or "<svg data-chart=" in cue) and attr(cue, "op") in (None, "add")


def _large(name: str, text: str, size: float, place: str, shade: float = 1.0) -> str:
    """A few words to be read from some way off."""
    return (
        f'<cue id="{name}" layer="text" place="{place}" align="center middle"><p style="margin:0;text-align:center;text-wrap:balance;word-break:keep-all;opacity:{shade};'
        f"font:700 {size}em/1.25 'Gowun Dodum','Noto Sans KR'\">{escape(text[:40])}</p></cue>"
    )


def on_screen(board: dict[tuple, dict]) -> list[str]:
    """The pictures of things that stand on the screen, the great one first and then the newest: what he means by "this"."""
    cues = [msg["xml"] for msg in reversed(board.values()) if msg["type"] == "cue"]
    cues.sort(key=lambda cue: attr(cue, "id") != "thing")
    return list(dict.fromkeys(key for cue in cues for key in PICTURED.findall(cue)))


class Session:
    """One device: its screen, and the pages that show it, of which the last counts: the newest, but the phone's own before any other."""

    def __init__(self, device: str):
        self.device = device
        self.pages: list = []
        self.apps = 0  # so many of them, at the end, are the page inside the phone's app
        self.watchers: set[asyncio.Queue] = set()  # the big screens that show what this device shows, each with what is still to be sent
        self.on_air = False  # he lets those big screens see it
        self.cast = cast.CASTS[device] = cast.Cast(self.receiving)  # what the phone sends to the slides, which are there when one receives
        self.cast_there = False
        self.hello: dict = {}
        self.there = asyncio.Event()  # the size of the screen is known
        self.location: dict | None = None
        self.neighbourhood: dict | None = None
        self.outside_until = 0.0
        self.sky_task: asyncio.Task | None = None
        self.answers: list[Answer] = []
        self.play: asyncio.Task | None = None  # the song that is performed, or was last
        self.making: asyncio.Task | None = None  # a song of her own, from the wish on; questions do not end it before it is on the stage
        self.tasks: set[asyncio.Task] = set()
        self.board: dict[tuple, dict] = {}  # the messages that make up the present screen
        self.screen: dict[str, str] = {}  # the same for a model: id -> one line
        self.seqs: dict[str, int] = {}
        self.moment = START  # the number of the present screen: a page that comes back tells which one it still shows
        self.past = ""  # what the last screen was like
        self.data: dict = {}  # the facts of the last answer, which a follow-up is about
        self.said = ""
        self.n = START
        self.at = 0.0
        self.resting = True
        self.rest_region: str | None = None
        self.inherited = False  # the page still shows what the stage before this one had sent
        self.away: dict[str, set[str]] = {}  # a song -> what he wants off its screen: "velody", "letters"
        self.sending = asyncio.Lock()  # what several answers put up reaches the page in order
        self.line = asyncio.Lock()  # what a page has missed reaches it before anything newer
        self.lecture: lesson.Lecture | None = None  # the one on the screen, prepared or given
        self.lectures: dict[str, lesson.Lecture] = {}  # those the voice may begin
        self.speaks_in = None  # the speech whose words are on the screen
        self.quiet: asyncio.Event | None = None
        self.ready: dict[str, str] = {}  # key of a predicted follow-up -> its question
        self.rec = None
        self.t0 = time.monotonic()
        self.asked_now: dict | None = None  # the question with buttons that waits for the boss, above whatever the screen shows
        self.asked_until = 0.0  # when it expires: the gateway may be gone before it can say so itself
        self.table = cards.Table(self)  # conversation support, above whatever the screen shows

    def spawn(self, work) -> asyncio.Task:
        task = asyncio.create_task(work)
        self.tasks.add(task)
        task.add_done_callback(self.tasks.discard)
        task.add_done_callback(lambda t: t.cancelled() or t.exception() and log.error("%s", self.device, exc_info=t.exception()))
        return task

    # -- the board

    async def send(self, msg: dict, of: int | None = None) -> int:
        """Puts a message on the screen; returns the number of the present one. `of`: the one that the message belongs to. When that is over nothing of it comes any more."""
        async with self.line:
            kind = msg["type"]
            if of not in (None, self.moment):
                return self.moment
            if kind in ("moment", "clear"):
                self.board.clear()
                self.screen = {}
                self.moment += 1
                msg["id"] = self.moment
                self.keep_question()
            elif kind == "stream":
                self.board[("stream", msg["id"])] = msg
            elif kind in ("data", "play", "dance"):  # without what she dances a page that comes back in a song shows her without her dance
                self.board[(kind, msg.get("key"))] = msg
            elif kind in ("lesson", "saying"):  # of what she says only the last counts for a page that comes back
                self.board.pop(kind, None)
                self.board[kind] = msg
            elif kind == "cue":
                sid = msg["stream"]
                msg["seq"] = self.seqs[sid] = self.seqs.get(sid, START) + 1
                self._pin(sid, msg)
            elif kind == "question":
                if msg.get("done"):
                    self.board.pop(("question", msg.get("id")), None)
                else:
                    self.board[("question", msg.get("id"))] = msg
            self.at = time.monotonic()
            if self.rec and kind != "question" and not any(a.private for a in self.answers):  # a file is kept: nothing in it that stands in his files
                with contextlib.suppress(OSError):  # a full disk costs the recording, not the screen
                    line = json.dumps({"dt": round(time.monotonic() - self.t0, 3), **msg}, ensure_ascii=False)
                    self.rec.write(re.sub(r"([?&]token=)[\w-]+", r"\1", line) + "\n")  # a file is kept and passed on, the key is not
                    self.rec.flush()
            self.show_watchers(msg)
            if self.pages:
                await self._pass_on(self.pages[-1], msg)
            return self.moment

    # -- a big screen beside the phone

    def show_watchers(self, *msgs: dict) -> None:
        """What happens on the phone, for the big screens: only as long as he sends it there."""
        if self.on_air:
            self._tell_watchers(*msgs)

    def _tell_watchers(self, *msgs: dict) -> None:
        """Never waits: a big screen on a bad line must not hold up the phone. Written down at once, because the board changes its messages."""
        for m in msgs if self.watchers else ():
            line = json.dumps(m, ensure_ascii=False)
            for news in self.watchers:
                news.put_nowait(line)

    def shape(self) -> dict:
        return {"type": "shape", **{k: self.hello.get(k) for k in ("w", "h", "dpr")}, "here": self.on_air and bool(self.pages), "seen": self.hello.get("seen", True)}

    def snapshot(self) -> list[dict]:
        """What brings a big screen to where the phone is. Off the air it is an empty screen."""
        shown = list(self.board.values()) if self.on_air else []
        stands = any(m["type"] == "cue" for m in shown)
        return [self.shape(), {"type": "moment" if stands else "clear", "id": self.moment}, *shown]

    def air(self, on: bool) -> bool:
        """He sends this screen to the big screens, or stops. True when that is news."""
        if on == self.on_air:
            return False
        self.on_air = on
        self._tell_watchers(*self.snapshot())
        return True

    async def watch(self, news: asyncio.Queue, on: bool) -> None:
        """A big screen comes, and gets what stands on the phone, or goes. The phone's page tells what only it knows as long as one is there."""
        if on:
            for m in self.snapshot():  # what it showed before its line broke is past
                news.put_nowait(json.dumps(m, ensure_ascii=False))
            self.watchers.add(news)
        else:
            self.watchers.discard(news)
        await self.tell_page_who_looks()

    def looked_at(self) -> bool:
        """Slides look on, or receive the phone's screen."""
        return bool(self.watchers) or self.cast_there

    async def tell_page_who_looks(self) -> None:
        if self.pages:
            await self._pass_on(self.pages[-1], {"type": "watched", "on": self.looked_at()})

    async def receiving(self, there: bool) -> None:
        self.cast_there = there
        await self.tell_page_who_looks()

    def _pin(self, sid: str, msg: dict):
        """The board holds the last form of every cue."""
        cue = msg["xml"]
        op, cid = attr(cue, "op") or "add", attr(cue, "id") or str(msg["seq"])
        key = ("cue", sid, cid)
        old = self.board.pop(key, None)
        if op == "remove":
            self.screen.pop(cid, None)
            if old:
                self.board[key] = msg  # a page that is away just now still has to take it off
            return
        if old and op in ("patch", "velody") and TAG.sub("", cue, 1).startswith("</cue>") and attr(old["xml"], "op") != "hand":  # only some of its attributes change
            for name in ("place", "mood", "feel", "gesture", "palette", "shape", "align", "until"):
                if value := attr(cue, name):
                    old["xml"] = with_attr(old["xml"], name, value)
            msg = {**msg, "xml": old["xml"]}
        self.board[key] = msg
        if op not in ("next", "hand"):
            self.screen[cid] = outline(msg["xml"])

    def keep_question(self) -> None:
        """The waiting question is not part of any one screen: every new screen and every page that comes
        back gets it again, until it has expired."""
        if self.asked_now and time.monotonic() >= self.asked_until:
            self.question({"id": self.asked_now["id"], "done": True})
        if self.asked_now:
            self.board[("question", self.asked_now["id"])] = self.asked_now

    def question(self, req: dict) -> None:
        """A question with buttons from the gateway (#86). It stays above the screen until it is done: by the
        gateway's word, which counts only for the question it names, or by its own expiry."""
        if req.get("done"):
            if self.asked_now is not None and self.asked_now.get("id") == req.get("id"):
                self.asked_now = None
                self.board.pop(("question", req.get("id")), None)
                self.spawn(self.send({"type": "question", "id": req.get("id"), "done": True}))
            return
        self.asked_now = {"type": "question", **{k: req[k] for k in ("id", "text", "buttons")}}
        self.asked_until = time.monotonic() + float(req.get("ttl_s") or 180.0)
        self.spawn(self.send(dict(self.asked_now)))
        self.spawn(self._question_expires(self.asked_now["id"], self.asked_until))

    async def _question_expires(self, question_id: str, until: float) -> None:
        await asyncio.sleep(max(0.0, until - time.monotonic()))
        self.keep_question()

    @staticmethod
    async def _pass_on(link, msg: dict) -> bool:
        """A phone that has gone without a word holds nobody up: its line is cut, and it gets everything when it is back. Returns whether the line has taken it."""
        try:
            async with asyncio.timeout(LINE_S):
                await link.send(json.dumps(msg, ensure_ascii=False))
        except TimeoutError:
            link.transport.abort()
        except ConnectionClosed:
            pass
        else:
            return True
        return False

    async def tell(self, msg: dict):
        """To the gateway."""
        for link in list(CONTROLS):
            await self._pass_on(link, msg)

    async def arrive(self, page, hello: dict):
        """A page says how large it is. If it is new or was away, it gets what it has missed."""
        if page is not self.pages[-1]:
            return
        again = hello.get("seen") and not self.hello.get("seen", True)
        self.hello = hello
        self.there.set()
        if hello.get("app"):  # only the phone's page has the switch; it keeps it, and a server that has started anew learns it again from there
            self.air(bool(hello.get("onair")))
        if self.watchers:
            self.show_watchers(self.shape())
        if self.looked_at():
            await self._pass_on(page, {"type": "watched", "on": True})
        have = hello.get("have") or {}
        if again and self.over() and not self.resting:
            return await self.clear()
        if not self.at and have.keys() - {"rest"}:  # this server is new, the answer on the page is not over
            self.resting, self.inherited = False, True
        if not have and self.over():
            self.board.clear()
            self.resting = True
            self.keep_question()
            self.show_watchers({"type": "clear"}, *self.board.values())  # a big screen must not keep what the phone has given up
        cleared = (
            self.resting and have.keys() - {"rest"} and not any(msg["type"] == "cue" for msg in self.board.values())
        )  # while it was away, and nothing has come since that its past could give way to
        if self.board or cleared:
            async with self.line:
                if have and hello.get("moment") != self.moment:  # what it shows is the past of the present screen
                    have = {}
                    await self._pass_on(page, {"type": "clear" if cleared else "moment", "id": self.moment})
                await self._catch_up(page, have)
        elif self.resting and (world := self.world()):
            await self.rest(world)

    async def _catch_up(self, page, have: dict):
        """Everything of the present screen that a page does not have."""
        for msg in list(self.board.values()):
            if msg["type"] != "cue" or msg["seq"] > have.get(msg["stream"], 0):
                await self._pass_on(page, msg)

    def over(self) -> bool:
        """What stands on the screen is an answer of long ago: "now" in it is not now any more."""
        return bool(self.board) and time.monotonic() - self.at > KEPT_S and not self.busy()

    def busy(self) -> bool:
        return self.singing() or any(not a.done.is_set() for a in self.answers)

    def singing(self) -> bool:
        return any(song and not song.done() for song in (self.play, self.making))

    def watched(self) -> bool:
        """Whether somebody can see it: a page lives on in a pocket and through the night."""
        return bool(self.pages) and self.hello.get("seen", True)

    def nearby(self) -> dict | None:
        return self.neighbourhood if time.monotonic() < self.outside_until else None

    def world(self):
        import foresight

        return store().world(self.hello, foresight.region(self.nearby()))

    def outside(self, where: dict | None) -> None:
        self.location = where
        if where and where == self.nearby() and self.sky_task and not self.sky_task.done():
            self.outside_until = time.monotonic() + 15 * 60
            return
        self.neighbourhood = where
        self.outside_until = time.monotonic() + 15 * 60 if where else 0
        self.refresh_sky()

    def refresh_sky(self) -> None:
        if self.sky_task:
            self.sky_task.cancel()
        if self.watched():
            self.sky_task = self.spawn(self._sky())

    async def _sky(self) -> None:
        import foresight

        while self.watched():
            here = self.nearby()
            weather = await foresight.forecast(here, store()) if here else {}
            if not self.watched() or here is not self.nearby():
                return
            sky = {
                "type": "outside",
                "effect": foresight.effect(weather) if weather else "",
                "wind": weather.get("wind_speed_10m", 0),
                "rise": weather.get("sunrise"),
                "set": weather.get("sunset"),
                "ttl": min(600, max(0, self.outside_until - time.monotonic())),
            }
            await self._pass_on(self.pages[-1], sky)
            if not self.watched() or here is not self.nearby():
                return
            if self.resting and self.rest_region != foresight.region(here):
                if world := self.world():
                    await self.rest(world)
                elif self.rest_region is not None:
                    self.rest_region = None
                    await self.send({"type": "clear"})
            store().seen.set()
            if not here:
                self.neighbourhood = None
                return
            await asyncio.sleep(min(foresight.SKY_INTERVAL, max(0, self.outside_until - time.monotonic())))

    def record(self, name: str, model: str):
        old, self.rec = self.rec, None
        with contextlib.suppress(OSError):
            if old:
                old.close()
            self.rec = open(RECORDINGS / f"{name}-{time.strftime('%m%d-%H%M%S')}-{re.sub(r'\W+', '_', self.device)}-{model.split('/')[-1]}.jsonl", "w")
        self.t0 = time.monotonic()

    def performing(self) -> bool:
        """A song is on the stage, and still being performed."""
        return self.play is not None and not self.play.done()

    # -- moments

    def settle(self, but: Answer | None = None):
        """The hands of every answer but ``but`` stop."""
        for a in self.answers:
            if a is not but:
                a.stop.set()
                a.task.cancel()
        self.answers = [but] if but else []

    def leave(self, but: Answer | None = None):
        """The hands of everything that was asked before stop."""
        self.speaks_in = None
        self.settle(but)
        if self.lecture:
            if self.lecture.begun and not self.lecture.over:
                self.spawn(self.tell({"type": "lesson", "id": self.lecture.req, "dropped": True}))
            self.lecture = None
        if self.play:
            self.play.cancel()
            self.play = None

    async def clear(self, song: bool = False):
        """Nothing of before is left. `song`: one is playing, and its stage is set up anew at the place where it is."""
        if song and self.performing():
            async with self.line:
                self.show_watchers({"type": "clear"}, {"type": "moment", "id": self.moment}, *self.board.values())
                if self.pages:
                    page = self.pages[-1]  # it may leave meanwhile
                    await self._pass_on(page, {"type": "clear"})
                    await self._pass_on(page, {"type": "moment", "id": self.moment})
                    await self._catch_up(page, {})
            return
        self.leave()
        self.resting = True
        await self.send({"type": "clear"})
        await self.table.away(kind=cards.REPLY)  # what he asked while a song was on
        if self.resting and self.hello and (world := self.world()):
            await self.rest(world)

    async def rest(self, world):
        """Her own world, when nobody has asked anything."""
        self.rest_region = world.region
        now = await self.send({"type": "moment"})
        await self.send({"type": "stream", "id": "rest", "state": "start"}, now)
        for cue in world.cues:
            await self.send({"type": "cue", "stream": "rest", "xml": cue}, now)
        await self.send({"type": "stream", "id": "rest", "state": "end"}, now)

    async def ask(self, req: dict):
        """Puts one request on the screen; returns when all of it is drawn."""
        self.location = req.get("location") or self.location
        ask = str(req.get("ask") or "").strip()[:500] or self.ready.get(req.get("key") or "", "")
        if not ask:
            return
        if not self.hello:
            try:
                async with asyncio.timeout(PAGE_S):
                    await self.there.wait()
            except TimeoutError:  # there is no screen, but the voice still waits for its facts
                if req.get("lesson"):
                    return await self.tell({"type": "lesson", "id": req.get("id"), "failed": "no page is open"})
                if req.get("look_up"):
                    from lookup import look_up

                    data = await asyncio.to_thread(look_up, ask, screen_model(), self.data, self.location, self.said, bool(req.get("guests")))
                    await self.tell({"type": "facts", "id": req.get("id"), "data": data, "empty": not known(data)})
                    if data.get("song"):
                        self._sing(data["song"])
                return
        if req.get("lesson"):
            return await self.teach(ask, req)
        if req.get("optional") and (self.lecture and self.lecture.begun and not self.lecture.over or self.singing() or any(not (x.done.is_set() or x.optional) for x in self.answers)):
            return  # the voice says it; he is looking at what he asked for
        shown = on_screen(self.board)  # before anything of it leaves
        model = req.get("model") or screen_model()
        self.n += 1
        a = Answer(f"q{self.n}", model, ask, req.get("data"), self.hello, choices=req.get("choices"), optional=bool(req.get("optional")), past=self.past)
        # guard: no-bound: the cues of one answer, which goes with it
        a.req, a.begun, a.held, a.private = req.get("id") or a.id, False, deque(), bool(req.get("private"))
        a.guests = bool(req.get("guests"))
        a.task = asyncio.current_task()
        beside = [x for x in self.answers if not (x.done.is_set() or x.optional or x.pop) and time.monotonic() - x.asked < TOGETHER_S]
        if beside and not a.optional and not self.singing() and len(beside) < ROOMS:
            self.answers = [*beside, a]
            await self._share(a)
        elif not a.optional and self.performing():  # a song is on the stage: the answer lies above it, and the song goes on
            self.settle()
            self.answers = [a]
            a.pop = cards.Popup(self.table, a)
        else:
            a.before = list(self.screen.values())
            if not a.optional:
                self.leave()
            self.answers.append(a)
        if req.get("look_up"):
            a.sure = asyncio.Event()  # that this answer is needed, and nothing prepared takes its place; or that nobody waits for it now
            a.task.add_done_callback(lambda _, sure=a.sure: sure.set())
            a.facts = asyncio.get_running_loop().create_future()
            a.looking = self.spawn(self._look(a, a.facts, shown))  # beside the search for a prepared answer, which takes a second
        else:
            await asyncio.sleep(0.12)  # what was said in one breath arrives together, and then shares the screen from the start
        store().tidy(self.location)  # what was prepared elsewhere is not true here
        async with store().answering(ask if req.get("look_up") and a.room == FULL and not a.in_3d else "", self.hello) as ready:
            if ready:
                a = await self._instead(a, ready)
            elif req.get("look_up"):
                a.sure.set()
            await self._perform(a)
        if a.data and not a.optional and not a.private:
            self.data, self.said = a.data, ask
            store().answered(ask, a.data, a.nexts)

    async def teach(self, ask: str, req: dict):
        """Prepares a lesson. What he asks meanwhile is answered on the same screen; the lesson waits until the voice begins it."""
        from lookup import look_up

        self.n += 1
        model = req.get("model") or screen_model()
        lecture = self.lectures[req.get("id") or ""] = lesson.Lecture(self, f"q{self.n}", req.get("id") or "")
        while len(self.lectures) > ROOMS:
            del self.lectures[next(iter(self.lectures))]
        before, said, where = self.data, self.said, self.location

        async def look() -> dict:
            self.data, self.said = await asyncio.to_thread(look_up, ask, model, before, where, said), ask
            return self.data

        await lecture.prepare(ask, req, look)

    async def _look(self, a: Answer, first: asyncio.Future, shown: list[str]):
        """Looks up what is true. The drawing begins with the first facts that are there. The voice gets all of them at once, but
        waits for no picture: that appears on the screen by itself."""
        from lookup import look_up_stream

        begin = None
        told = False
        found: dict = {}
        try:
            have = {**self.data, "on_screen": shown} if a.in_3d else self.data
            async for found in look_up_stream(a.ask, a.model, have, self.location, self.said, a.guests):
                shaping = found.pop("shape", False)
                if shaping:
                    if a not in self.answers:
                        break
                    a.in_3d = True
                if first.done() and (materials := found.get("materials")):
                    a.see(materials)
                pending = found.get("pending") or ()
                facts = known({k: v for k, v in found.items() if k != "materials"})  # a picture alone gives the words nothing to say
                if (facts or (known(found) or shaping and "pending" in found) and not pending) and all(map(is_look, pending)):
                    late = first.done() and not told
                    if not first.done():
                        first.set_result(found)
                    if not told:
                        told = True
                        await a.sure.wait()
                        if late and a in self.answers:  # it began with less than this
                            self.spawn(self._learn(a, found, a.add))
                        await self._tell_facts(a, {k: v for k, v in found.items() if k != "pending"})
                elif facts and not first.done():  # what is nearly there may still come along
                    if begin:
                        begin.cancel()
                    begin = asyncio.get_running_loop().call_later(NEARLY_S, lambda now=found: first.done() or first.set_result(now))
        except Exception as exc:  # noqa: BLE001 - what is true is not known now: the screen says so, and the voice hears of it
            log.warning("look-up failed: %s", str(exc)[:200])
            found = {"not_found": [a.ask]}
        if begin:
            begin.cancel()
        await a.sure.wait()
        if found.get("song"):
            await self.tell({"type": "facts", "id": a.req, "data": found, "empty": False})
            if not first.done():
                first.set_result(None)
            self._sing(found["song"])
            return
        if not told:
            await self._tell_facts(a, found)
        if not first.done():
            first.set_result(found)
        elif a in self.answers:  # it is on its way with less than this
            await self._learn(a, found, a.add)
            if a.in_3d and not a.private and not a.optional and self.answers == [a] and self.said == a.ask and "materials" in found:
                self.data["materials"] = found["materials"]

    async def _tell_facts(self, a: Answer, data: dict):
        await self.tell({"type": "facts", "id": a.req, "data": data, "empty": not known(data)})

    async def _instead(self, a: Answer, ready) -> Answer:
        """What he asks has been prepared: that is his answer, or at least its facts are."""
        a.looking.cancel()
        await self._tell_facts(a, ready.data)
        if not (ready.fits(self.hello) and a.room == FULL):  # drawn for another screen, or he has asked for something more meanwhile
            ready.stream.stop.set()
            a.data, a.facts = ready.data, None
            return a
        b = ready.stream
        b.wanted()
        b.pop = a.pop
        if b.pop is not None:
            b.pop.answer = b
        b.before = a.before
        # guard: no-bound: the cues of one answer, which goes with it
        b.id, b.req, b.begun, b.held, b.task, b.asked = a.id, a.req, False, deque(), a.task, a.asked
        self.answers = [b if x is a else x for x in self.answers]
        return b

    async def _perform(self, a: Answer):
        if a.running or a.done.is_set():  # prepared, or just being prepared
            await self._relay(a, a.subscribe())
        await self._draw(a)
        if a.pop is None and "lead" in a.now:
            self.past = prompts.composition(a.now, a.great)

    async def _show(self, stream: str, cue: str) -> None:
        """One cue of an answer; before words that are bodies go the shapes of their letters."""
        if 'layer="letters"' in cue:
            import type_direction

            cue, shapes = await asyncio.to_thread(type_direction.ready, cue)
            if shapes:
                await self.send(shapes)
        await self.send({"type": "cue", "stream": stream, "xml": cue})

    async def _draw(self, a: Answer):
        q = a.subscribe(replay=False)
        drawing = asyncio.create_task(a.run())
        try:
            await self._relay(a, q)
        finally:
            drawing.cancel()

    async def _relay(self, a: Answer, q: asyncio.Queue):
        while (cue := await q.get()) is not None:
            if attr(cue, "op") == "next" and (key := attr(cue, "key")) and (ask := attr(cue, "ask")):
                self.ready[key] = ask
            a.held.append(cue)
            if not (a.begun or a.optional or any(x.begun for x in self.answers)) and not says(cue):
                continue  # the old answer stays until something of the new one is there to be read or seen
            await self._put_up(a)
        if a.held and a.opened and a.now.keys() - {"velody"}:  # it has no words; when nobody could draw anything the old answer stays
            await self._put_up(a)
        if a.begun:
            await self.send({"type": "stream", "id": a.id, "state": "error" if a.error else "end"})

    async def _put_up(self, a: Answer):
        """Sends what an answer has written so far. With the first thing that says something the screen turns away from what it showed; of
        those that share it, whoever is first does this for all."""
        async with self.sending:
            if a not in self.answers:
                return
            if a.pop is not None:
                return await a.pop.put()
            if a.optional and not a.begun:
                self.leave(but=a)
            if not any(x.begun for x in self.answers):
                self.record("ask", a.model)
                self.resting = False
                await self.send({"type": "moment"})
            for x in sorted(self.answers, key=lambda x: x.kid):  # the light comes with her, not with a child
                if x.held and not x.begun:
                    x.begun = True
                    await self.send({"type": "say", "text": x.ask})
                    await self.send({"type": "stream", "id": x.id, "state": "start", "model": x.model})
                while x.held:
                    await self._show(x.id, self._placed(x, x.held.popleft()))

    # -- sharing the screen

    async def _share(self, new: Answer):
        """Makes room for one more: those who are there move together at once and then say the same in less space."""
        new.kid, new.host = True, self.answers[0]
        rooms = share(len(self.answers), self.hello.get("w", 475) > self.hello.get("h", 751))
        for a, room in zip(self.answers, rooms):
            a.room = room
            if a is new:
                continue
            a.change("The screen is now shared with other answers and your room has become much smaller. Say the same in it, with fewer and larger things.")
            for cue in list(a.now.values()):
                if a.begun:
                    op = "velody" if attr(cue, "op") == "velody" else "patch"
                    moved = f'<cue op="{op}" id="{attr(cue, "id")}" place="{attr(cue, "place") or "full"}"></cue>'
                    await self.send({"type": "cue", "stream": a.id, "xml": self._placed(a, moved)})

    @staticmethod
    def _placed(a: Answer, cue: str) -> str:
        """Every answer writes as if it had the screen for itself; here it gets its room."""
        if a.room == FULL or attr(cue, "op") in ("scene", "next", "remove"):
            return cue
        own = box(attr(cue, "place"))
        return with_attr(cue, "place", spot(into(own or FULL, a.room)))

    async def more(self, req: dict):
        """More true facts for something that is on the screen."""
        a = next((x for x in self.answers if x.req == req.get("id")), None)
        if a:
            a.private = a.private or bool(req.get("private"))
            told = {k: v for k, v in (req.get("data") or {}).items() if k != "materials"}  # those are found here; what a model calls so is none
            await self._learn(a, {**a.data, **told})

    async def _learn(self, a: Answer, data: dict, take_up=None):
        news = {k for k, v in data.items() if k not in ("pending", "goods") and a.data.get(k) != v}  # the names of goods tell nothing new
        if "materials" in news:  # a picture finds its place by itself
            a.see(data["materials"])
            news.discard("materials")
        a.data = data
        if news:
            if take_up:
                take_up()
            else:
                a.change("More has become known since; what is true above includes it.")
        elif a.up == prompts.shown(a.data, a.thing):
            return
        if a.done.is_set():
            a.task = asyncio.current_task()
            await self._draw(a)

    # -- people who are there

    async def speech(self, req: dict):
        """She speaks to them (backend/speech.py). They look at a phone from some way off: whom she speaks to, and then the one thought they are to remember."""
        if not self.hello:
            return
        wide = self.hello.get("w", 475) > self.hello.get("h", 751)
        now = self.moment
        if "thought" in req:
            if self.speaks_in != req.get("id"):
                return  # something else has taken the screen meanwhile
            cues = [
                f'<cue op="patch" id="velody" place="{"0.36 0.04 0.28 0.32" if wide else "0.3 0.6 0.4 0.26"}" mood="happy"></cue>',
                _large("lead", str(req["thought"]), 2.6, "0.08 0.4 0.84 0.4" if wide else "0.07 0.14 0.86 0.42"),
            ]
        else:
            self.leave()
            self.n += 1
            self.speaks_in, self.resting = req.get("id"), False
            self.data, self.said, self.past = {}, "", ""  # they see the screen: nothing they ask goes on from what he had asked before
            now = await self.send({"type": "moment"})
            await self.send({"type": "stream", "id": f"q{self.n}", "state": "start", "model": ""}, now)
            cues = [
                lesson.SCENE,
                f'<cue op="velody" id="velody" place="{"0.3 0.06 0.4 0.6" if wide else "0.18 0.16 0.64 0.42"}" mood="talk" palette="#ffd479 #ff9fb2 #8ec5ff" shape="0.3"></cue>',
                _large("lead", str(req.get("to") or ""), 1.7, "0.08 0.7 0.84 0.16" if wide else "0.07 0.64 0.86 0.14"),
            ]
            if occasion := str(req.get("occasion") or ""):
                cues.append(_large("occasion", occasion, 1.0, "0.08 0.87 0.84 0.08" if wide else "0.07 0.79 0.86 0.07", 0.8))
        for cue in cues:
            await self.send({"type": "cue", "stream": f"q{self.n}", "xml": cue}, now)

    # -- songs

    def _sing(self, wish: str):
        """A new song of her own. The gateway has promised it to him and has to know when it does not come."""
        import performance

        async def sing():
            try:
                await performance.sing(self, wish, song_model())
            except Exception:
                await self.tell({"type": "song", "device": self.device, "track": None})
                raise

        if self.making:
            self.making.cancel()
        self.making = self.spawn(sing())

    async def answer(self, sid: str, ask: str, data: dict, model: str, situation: str):
        """One answer in the course of something else, a song that is being recorded for instance."""
        a = Answer(sid, model, ask, data, self.hello, situation, list(self.screen.values()), past=self.past)
        # guard: no-bound: the cues of one answer, which goes with it
        a.req, a.begun, a.held = sid, False, deque()
        self.answers = [a]
        a.task = self.spawn(self._perform(a))

    def perform(self, track: dict):
        import performance

        if not track.pop("anew", False) and performance.performs(self, track["id"]):  # her own new song, which began as soon as it was recorded, or one that goes on
            return
        if self.making:
            self.making.cancel()
        self.leave()
        self.resting = False
        self.away = {song: what for song, what in self.away.items() if song == track["id"]}
        model = song_model()
        self.record("music", model)
        if self.inherited:  # nobody here could take it away line by line
            self.inherited = False
            self.spawn(self.send({"type": "clear"}))
        self.spawn(self.table.away(kind=cards.REPLY))  # what he asked while the song before was on
        self.play = self.spawn(performance.perform(self, track, model))

    # -- the person

    def signal(self, voice: str | None):
        """While he speaks, nothing is prepared: the next request needs every hand."""
        if voice == "listening" and not self.quiet:
            self.quiet = asyncio.Event()
            self.spawn(self._hush(self.quiet))
        elif voice != "listening" and self.quiet:
            self.quiet.set()
            self.quiet = None

    @staticmethod
    async def _hush(over: asyncio.Event):
        async with store().answering():
            with contextlib.suppress(TimeoutError):
                await asyncio.wait_for(over.wait(), 60)


SESSIONS: dict[str, Session] = {}
CONTROLS: set = set()


def session(device: str) -> Session:
    if device not in SESSIONS:
        SESSIONS[device] = Session(device)
    return SESSIONS[device]


# ------------------------------------------------------------------ what is ready before he asks


def present() -> list[Session]:
    """The devices, the one that was used last first."""
    return sorted((s for s in SESSIONS.values() if s.hello), key=lambda s: (bool(s.pages), s.at), reverse=True)


async def produce(ask: str, hello: dict) -> Answer | None:
    if in_3d(ask):  # making a thing takes a good part of a card: only when he asks for it
        return None
    from lookup import look_up

    s = next((s for s in present() if s.hello is hello and s.watched()), None)
    if not s:
        return None
    data = await asyncio.to_thread(look_up, ask, screen_model(), s.data, s.location, s.said, ahead=True)
    if data.get("song") or "map" in data or prompts.the_map(data):  # where he is, is true only at the moment he asks
        return None
    s.n += 1
    a = Answer(f"p{s.n}", screen_model(), ask, data, hello, past=s.past, rank=AHEAD)

    async def announce():
        await a.done.wait()
        await s.tell({"type": "next", "device": s.device, "asks": [p.ask for p in store().ready if p.stream.done.is_set()]})

    s.spawn(announce())
    return a


async def inner_life():
    import foresight

    async def show(world):
        for s in present():
            if s.watched() and s.resting and s.world() is world:
                await s.rest(world)

    def screens():
        return ((s.hello, s.nearby()) for s in present() if s.watched())

    await foresight.live(store(), screens, produce, show, lambda: any(s.watched() for s in SESSIONS.values()), screen_model)


# ------------------------------------------------------------------ the two sockets


def how_it_went(m: dict) -> str:
    """One line about how smoothly a song ran on the phone, as its page counted it."""
    slow = "; ".join(f"{gap} ms ({str(what)[:90] or 'no script of the page'}, page busy {busy} ms)" for gap, what, busy in m.get("worst", [])[:6])
    steps = ", ".join(f"{k}: {share} %" for k, share in enumerate(m.get("at", [])) if share)
    return (
        f'"{str(m.get("song"))[:60]}" {m.get("w")}x{m.get("h")}@{m.get("dpr")}: {m.get("frames")} frames of {m.get("beat")} ms, {m.get("late")} late '
        f"({m.get('own')} because the page was busy), {m.get('over33')} over 33 ms, p99 {m.get('p99')} ms; time at each step of 0 (all) to 6 (least): {steps}; "
        f"{m.get('slow', 0)} % drawn at half the pace of a hot phone; {m.get('drops')} times down, {m.get('rises')} times up, step {m.get('step')} at the end, heat {m.get('heat')}; "
        f"mostly without {', '.join(map(str, m.get('without', []))) or 'nothing'}; slowest: {slow or 'none'}"
    )


async def page_link(ws, device: str, app: bool = False):
    s = session(device)
    s.pages.insert(len(s.pages) if app else len(s.pages) - s.apps, ws)  # whoever opens this screen elsewhere does not take it from the phone
    s.apps += app
    log.info("page of %s opened, %d now", device, len(s.pages))
    try:
        async for raw in ws:
            msg = json.loads(raw)
            kind = msg.get("type")
            if kind == "hello" and msg.get("w") and msg.get("h"):  # a page that is not laid out yet has no size
                await s.table.arrive(ws)  # first of all whether anything may sound
                await s.arrive(ws, msg)
                if s.neighbourhood or s.sky_task:
                    s.refresh_sky()
            elif kind == "archive" and (s.on_air or not token_of(ws.request)):
                await s._pass_on(ws, {"type": "archive", "locked": True})
            elif kind in ("support", "card", "records", "archive"):
                s.spawn(s.table.touched(ws, msg))
            elif kind == "open":  # a page of its own (no app): the key of a predicted follow-up is its question
                s.spawn(s.ask({"look_up": True, **msg}))
            elif kind == "signal":
                if "seen" not in msg:
                    s.signal(msg.get("voice"))
                elif ws is s.pages[-1]:
                    s.hello = {**s.hello, "seen": msg["seen"]}
                    s.show_watchers(s.shape())
                    if s.neighbourhood or s.sky_task:
                        s.refresh_sky()
                    if msg["seen"]:
                        store().seen.set()
                        if s.over() and not s.resting:
                            await s.clear()
            elif kind == "show" and ws is s.pages[-1]:  # what the app has told the page: her voice, his words, where the song is
                s.show_watchers({"type": "phone", "m": msg.get("m")})
            elif kind == "onair" and ws is s.pages[-1]:  # he has pressed it on the phone
                if s.air(bool(msg.get("on"))) and s.on_air:
                    s.show_watchers({"type": "onair"})  # the slides turn to it
            elif kind == "steer" and s.lecture:
                await s.tell({"type": "steer", "id": s.lecture.req, "do": str(msg.get("do"))})
            elif kind in ("rest", "cleared"):
                await s.clear()
            elif kind == "clock":
                import performance

                performance.clock(s, msg)
            elif kind == "pace":
                log.info("pace %s: %s", device, how_it_went(msg))
    finally:
        s.pages.remove(ws)
        s.apps -= app
        if not s.pages and s.sky_task:
            s.sky_task.cancel()
        s.show_watchers(s.shape())


async def watch_link(ws, device: str):
    """A big screen that shows what the phone of that name shows, at a talk. It is never the page that counts. All it can do is touch a
    question for him: the phone's page passes it on as if his finger had been there, so it may do no more than any button of a page."""
    s, news = session(device), asyncio.Queue()

    async def pass_on():
        with contextlib.suppress(ConnectionClosed):
            while True:
                await ws.send(await news.get())

    sender = asyncio.create_task(pass_on())
    await s.watch(news, True)
    log.info("%s is watched, by %d now", device, len(s.watchers))
    try:
        async for raw in ws:
            msg = json.loads(raw)
            if isinstance(msg, dict) and msg.get("type") == "say" and 0 < len(text := str(msg.get("text") or "").strip()) <= TOUCHED_CHARS and s.on_air and s.pages:
                await s._pass_on(s.pages[-1], {"type": "touched", "text": text})
    finally:
        sender.cancel()
        await s.watch(news, False)


async def cast_link(ws, asked: dict):
    """The phone's screen and sound on their way to the slides (see cast.py). A phone that has not been named has no screen."""
    if name := (asked.get("watch") or asked.get("device") or [""])[0]:
        session(name)  # its page learns that the slides receive
        await cast.link(ws)
    else:
        await ws.close(1008, "whose?")


async def control_link(ws):
    CONTROLS.add(ws)
    try:
        async for raw in ws:
            msg = json.loads(raw)
            kind, device = msg.get("type"), msg.get("device")
            if "at" not in msg:  # where he is on the way comes every second
                log.info("control %s %s %s", kind, device or msg.get("id"), str(msg.get("ask") or "")[:80])
            if kind == "show":
                s = session(device)
                s.spawn(s.ask(msg))
            elif kind == "outside":
                session(device).outside(msg.get("location"))
            elif kind == "question":
                session(device).question(msg)
            elif kind == "support":
                session(device).table.support(msg["state"])
            elif kind == "queue":
                session(device).table.queue(msg["jobs"])
            elif kind == "navigation":
                session(device).table.navigation(msg)
            elif kind == "card":
                s = session(device)
                s.spawn(s.table.put(msg["card"], cards_model()))
            elif kind == "card_away":
                s = session(device)
                s.spawn(s.table.away(msg.get("id")))
            elif kind == "speech":
                for s in [session(device)] if device else SESSIONS.values():
                    s.spawn(s.speech(msg))
            elif kind == "facts":
                for s in SESSIONS.values():
                    s.spawn(s.more(msg))
            elif kind == "begin":
                for s in SESSIONS.values():
                    if msg["id"] in s.lectures:
                        s.spawn(s.lectures[msg["id"]].begin())
            elif kind in ("saying", "answered"):
                for s in SESSIONS.values():
                    if s.lecture and s.lecture.req == msg["id"]:
                        s.spawn(s.lecture.saying(msg) if kind == "saying" else s.lecture.answered(msg["n"], msg["said"]))
            elif kind == "perform":
                session(device).perform(msg["track"])
            elif kind == "prepare":
                import performance

                s = session(device)
                s.spawn(performance.prepare(s.hello, msg["track"], song_model()))
            elif kind == "scout":
                import point_dance

                for track in msg["tracks"]:
                    if not await asyncio.to_thread(point_dance.known, track):
                        point_dance.scout(track, learning=False)
            elif kind == "dance":
                import point_dance

                await ws.send(json.dumps({"type": "facts", "id": msg["id"], "data": {"dance": await asyncio.to_thread(point_dance.asked_for, msg["track"])}}))
            elif kind == "lyrics":
                import performance

                asyncio.get_running_loop().call_soon(performance.late_lyrics, msg["track"])  # after a song that was sent just before
            elif kind == "wish":
                import performance

                await ws.send(json.dumps({"type": "facts", "id": msg["id"], "data": {"cannot": performance.wish(session(device), msg["wish"])}}, ensure_ascii=False))
            elif kind == "clear":
                s = session(device)
                if s.making and s.making is not s.play:
                    s.making.cancel()
                import performance

                if msg.get("anew"):
                    performance.start_anew(s)
                if not msg.get("song"):
                    performance.forget_prepared(s)
                await s.clear(song=bool(msg.get("song")))
    finally:
        CONTROLS.discard(ws)
        if not CONTROLS:  # nobody is left to tell of the sub-tasks of his agent, or of the way: what stood there may be over since long
            for s in SESSIONS.values():
                s.table.queue([])
                s.table.navigation({"off": True})


async def ws_handler(ws):
    url = urlsplit(ws.request.path)
    asked = parse_qs(url.query)
    if url.path == "/control":
        await control_link(ws)
    elif url.path == "/cast":
        await cast_link(ws, asked)
    elif url.path == "/eyes":
        await eyes.link(ws, session(asked.get("device", ["browser"])[0]))
    elif "watch" in parse_qs(url.query, keep_blank_values=True):  # an empty name is still no phone's page
        await watch_link(ws, asked.get("watch", [""])[0])
    else:
        await page_link(ws, asked.get("device", ["browser"])[0], asked.get("app") == ["1"])


# ------------------------------------------------------------------ files

mimetypes.add_type("font/woff2", ".woff2")
mimetypes.add_type("text/javascript", ".js")
mimetypes.add_type("model/gltf-binary", ".glb")
mimetypes.add_type("image/webp", ".webp")
mimetypes.add_type("application/vnd.apple.mpegurl", ".m3u8")
mimetypes.add_type("video/mp2t", ".ts")
LASTING = "public, max-age=31536000, immutable"  # the name says what is in it
FRESH = "no-cache"  # may be kept, but is asked for every time
SHUT_IN = "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data: blob:; media-src data: blob:; font-src data:; base-uri 'none'; form-action 'none'; frame-ancestors 'self'"


@functools.lru_cache(4)
def policy(page: Path, changed: int) -> str:
    """What a page written by a model may do, whatever slips through: nothing foreign is loaded and nothing foreign runs."""
    own = re.search(r'<script type="importmap">(.*?)</script>', page.read_text(), re.S)
    known = f"'sha256-{base64.b64encode(hashlib.sha256(own[1].encode()).digest()).decode()}' " if own else ""
    return (
        f"default-src 'none'; script-src 'self' {known}'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; "
        "media-src 'self'; font-src 'self'; connect-src 'self' data: blob:; worker-src 'self' blob:; frame-src 'self' https://www.youtube.com; "
        "base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    )


def token_of(request) -> str:
    """The token, if the request brings the right one."""
    cookie = SimpleCookie(request.headers.get("Cookie", "")).get("velody")
    given = parse_qs(urlsplit(request.path).query).get("token", [cookie.value if cookie else ""])[0]
    try:
        right = TOKEN_FILE.read_text().strip()
    except FileNotFoundError:
        return ""
    return right if hmac.compare_digest(given.encode(), right.encode()) else ""


def named_pass() -> str:
    """What the phone he has named shows for the files of a page, once it has opened the page itself. It is worth nothing at any other
    address, and gives nothing away of the token."""
    try:
        return hmac.new(TOKEN_FILE.read_bytes().strip(), b"the phone he has named", "sha256").hexdigest()
    except FileNotFoundError:
        return ""


def has_pass(request) -> bool:
    shown = SimpleCookie(request.headers.get("Cookie", "")).get("velody-named")
    return shown is not None and bool(right := named_pass()) and hmac.compare_digest(shown.value.encode(), right.encode())


def by_address(host: str) -> bool:
    """Whether the server was called by an address. A name may be anybody's, who lets it lead here once his page is open
    (DNS rebinding): to the browser that page and this server are then one."""
    try:
        return bool(ipaddress.ip_address(urlsplit(f"//{host}").hostname or ""))
    except ValueError:
        return False


def welcome(connection, request) -> bool:
    """This machine itself needs no token, and neither does the phone he has named (``access``) when it calls the server by its
    address. A tunnel or proxy that ends here gives itself away by the name it was called by, a foreign page in a browser by
    its Origin. Of a picture it wants to show the browser does not say whose page that is, but keeps back the cookie of this one
    (SameSite). The gateway's line is for this machine alone, and for no page at all."""
    host, origin, path = request.headers.get("Host", ""), request.headers.get("Origin"), urlsplit(request.path).path
    here = connection.remote_address[0] in LOOPBACK and urlsplit(f"//{host}").hostname in (*LOOPBACK, "localhost")
    if path in ("/control", "/casting"):
        return here and origin is None
    named = access.trusted(connection.remote_address[0]) and by_address(host) and (path in ("/", "/ws", "/cast", "/eyes") or has_pass(request))
    return (origin is None or urlsplit(origin).netloc == host) and (here or named or bool(token_of(request)))


def locate(path: str) -> tuple[Path, str] | None:
    """The file behind a path and how long a phone may keep it, or None outside the served folders."""
    if path == "/":
        path = "/index.html"
    if NAS_TEXTURES and path.startswith("/media/tiles/"):
        name = path.removeprefix("/media/tiles/")
        return (TILES / name, LASTING) if re.fullmatch(r"tile-[\w-]+\.webp", name) else None
    for prefix, root, keep in (("/songs/", SONGS, FRESH), ("/media/", DATA, LASTING), ("/fonts/", DATA / "fonts", FRESH), ("/", WEB, FRESH)):
        if path.startswith(prefix):
            f = (root / path[len(prefix) :]).resolve()
            if (DATA / "tiles").resolve() in f.parents and (NAS_TEXTURES or f.parent != TILES.resolve() or not f.name.startswith("tile-") or f.suffix != ".webp"):
                return None
            return (f, LASTING if path.startswith("/fonts/files/") else keep) if root.resolve() in f.parents else None
    return None


_tile_reads = ThreadPoolExecutor(max_workers=4, thread_name_prefix="tile-read")
_tile_pending = set()
_tile_timeout = 3


async def timed_tile(path):
    _tile_pending.difference_update(job for job in tuple(_tile_pending) if job.done())
    if len(_tile_pending) >= 4:
        raise TimeoutError("surface readers busy")
    job = _tile_reads.submit(read_tile, path)
    _tile_pending.add(job)
    return await asyncio.wait_for(asyncio.wrap_future(job), _tile_timeout)


def read_tile(path):
    from tile_index import opened_tile

    with opened_tile(path) as stream:
        return os.fstat(stream.fileno()), stream.read()


@functools.lru_cache(64)
def squeezed(f: Path, changed: int) -> bytes:
    return gzip.compress(f.read_bytes(), 6)


async def being_made(f: Path, seconds: float = 200):
    """A picture, drawing or 3D thing that is still being made is worth waiting for."""
    job = painter.job(f) or vectors.job(f) or solids.job(f)
    if job:
        shared = f.parent == TILES or (not NAS_TEXTURES and f.parent == TILES.resolve())
        try:
            work = asyncio.wrap_future(job)
            # Shared tiles outlive a viewer leaving the scene. Only their own callback retires the job.
            await asyncio.wait_for(asyncio.shield(work) if shared else work, seconds)
        except Exception as exc:  # noqa: BLE001 - the page does without it
            if isinstance(exc, TimeoutError) and NAS_TEXTURES and shared:
                raise
            log.warning("%s was not made: %s", f.name, str(exc)[:200])
            if not shared and painter.painting.get(f.name) is job:
                painter.painting.pop(f.name, None)


async def cover(asked: dict[str, list[str]]) -> Path | None:
    """The album cover of a song in the playlist that has not been played yet."""
    title, artist = (asked.get(key, [""])[0].strip()[:200] for key in ("title", "artist"))
    if not title or not artist:
        return None
    try:
        return await asyncio.wrap_future(song_concept.coming_sleeve({"title": title, "artist": artist}))
    except Exception as exc:  # noqa: BLE001 - the row has a colour of its own
        log.info("no cover for %s: %s", title, repr(exc)[:160])
        return None


def beside_the_phone(request) -> str | None:
    """Where a browser goes that opens the screen of a phone which shows it already: there it may look on."""
    asked = {k: v[0] for k, v in parse_qs(urlsplit(request.path).query).items()}
    s = SESSIONS.get(asked.pop("device", ""))
    return f"/?{urlencode({**asked, 'watch': s.device})}" if s and s.apps and "app" not in asked else None


async def process_request(connection, request):
    """None lets a WebSocket open; everything else is answered here."""
    path = urlsplit(request.path).path
    episode = path.startswith(podcast_media.PREFIX)
    if episode:
        file = podcast_media.authorized_file(request.path)
        if not file or file.is_symlink() or "Upgrade" in request.headers:
            return connection.respond(403, "forbidden\n")
        found = file, "no-store"
    elif not welcome(connection, request):
        return connection.respond(403, "forbidden\n")
    if path == "/" and (there := beside_the_phone(request)):
        return Response(302, "Found", Headers([("Location", there), ("Cache-Control", "no-store"), ("Content-Length", "0")]), b"")
    if path in ("/cast", "/eyes"):  # pictures and sound are packed already, and the loop is shared with every page
        with contextlib.suppress(KeyError):
            del request.headers["Sec-WebSocket-Extensions"]
        return None
    if path in ("/ws", "/control"):
        return None
    if path == "/casting":  # deploy/roll.py asks before it restarts the stage
        return connection.respond(200, json.dumps({"casting": cast.under_way()}) + "\n")
    if path.startswith("/ofm/"):
        try:
            body, headers = await asyncio.to_thread(basemap.get, path.removeprefix("/ofm/"), "gzip" in request.headers.get("Accept-Encoding", ""))
        except LookupError:
            return connection.respond(404, "not found\n")
        except Exception as exc:  # noqa: BLE001 - the map does without this piece
            log.info("no streets: %s", repr(exc)[:160])
            return connection.respond(502, "not there\n")
        return Response(200, "OK", Headers(headers), body)
    if path == "/cover":
        found = await cover(parse_qs(urlsplit(request.path).query)), "private, max-age=3600"
        if not found[0]:
            return connection.respond(404, "not found\n")
    elif not episode:
        found = locate(path)
    if found is None:
        return connection.respond(403, "forbidden\n")
    f, keep = found
    if f is None:
        return connection.respond(404, "not found\n")
    tile = NAS_TEXTURES and path.startswith("/media/tiles/")
    if not tile and ((not NAS_TEXTURES and f.parent == TILES.resolve()) or MATERIALS.resolve() in f.parents):
        await being_made(f)
    if tile:
        try:
            stat, tile_bytes = await timed_tile(f)
        except FileNotFoundError:
            if painter.job(f) is None:
                return connection.respond(404, "not found\n")
            try:
                await being_made(f, seconds=8)
            except TimeoutError:
                return connection.respond(503, "surface storage unavailable\n")
            try:
                stat, tile_bytes = await timed_tile(f)
            except FileNotFoundError:
                return connection.respond(404, "not found\n")
            except OSError:
                return connection.respond(503, "surface storage unavailable\n")
        except OSError:
            return connection.respond(503, "surface storage unavailable\n")
    else:
        if not f.is_file():
            return connection.respond(404, "not found\n")
        stat = f.stat()
    tag = f'"{stat.st_mtime_ns:x}-{stat.st_size:x}"'
    private_paper = paper.SHOWN.resolve() in f.parents
    if private_paper and not token_of(request):
        return connection.respond(403, "forbidden\n")
    headers = Headers(
        [("Content-Type", mimetypes.guess_type(f.name)[0] or "application/octet-stream"), ("Cache-Control", "no-store" if private_paper else keep), ("ETag", tag), ("Accept-Ranges", "bytes")]
    )
    if private_paper:
        headers["Content-Security-Policy"] = SHUT_IN
        headers["Referrer-Policy"] = "no-referrer"
    elif episode:
        headers["Referrer-Policy"] = "no-referrer"
    elif f.suffix == ".html":
        headers["Content-Security-Policy"] = policy(f, stat.st_mtime_ns)
    if path == "/":  # the page's own files, pictures and sockets come without it in their address
        kept = f"velody={token}" if (token := token_of(request)) else f"velody-named={named_pass()}" if access.trusted(connection.remote_address[0]) else ""
        if kept:
            headers["Set-Cookie"] = f"{kept}; Path=/; HttpOnly; SameSite=Strict; Max-Age=31536000"
    if request.headers.get("If-None-Match") == tag and f.suffix != ".m3u8":
        return Response(304, "Not Modified", headers, b"")
    if f.suffix in (".js", ".mjs", ".css", ".html", ".json", ".svg") and "gzip" in request.headers.get("Accept-Encoding", ""):
        body = squeezed(f, stat.st_mtime_ns)
        headers["Content-Encoding"] = "gzip"
        headers["Vary"] = "Accept-Encoding"
    else:
        body = tile_bytes if tile else await asyncio.to_thread(f.read_bytes) if episode else f.read_bytes()
    if f.suffix == ".m3u8" and (token := token_of(request)):  # a player asks for the parts without the token of the list
        body = re.sub(rb"(?m)^([^#\s]+)$", rb"\1?token=" + token.encode(), body)
    m = re.fullmatch(r"bytes=(\d{1,15})-(\d{0,15})", request.headers.get("Range", ""))
    if m and (a := int(m[1])) <= (b := min(int(m[2] or len(body)), len(body) - 1)):
        headers["Content-Range"] = f"bytes {a}-{b}/{len(body)}"
        headers["Content-Length"] = str(b - a + 1)
        return Response(206, "Partial Content", headers, body[a : b + 1])
    headers["Content-Length"] = str(len(body))
    return Response(200, "OK", headers, body)


async def main():
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(levelname)s %(message)s")
    logging.getLogger("websockets").setLevel(logging.CRITICAL)  # every file served counts as a failed socket there
    access.load()
    async with serve(ws_handler, "0.0.0.0", PORT, process_request=process_request, max_size=2**22, open_timeout=240):
        log.info("stage on :%d", PORT)
        painter.warm()
        async with asyncio.TaskGroup() as tasks:
            cleanup = tasks.create_task(paper.cleanup())
            await inner_life()
            cleanup.cancel()


if __name__ == "__main__":
    asyncio.run(main())
