"""One model stream, and an answer drawn by several of them at once."""
from __future__ import annotations

import asyncio
import contextlib
import functools
import json
import logging
import threading
import time

import charts
import model_choice
import models
import prompts
from common import DATA, IN_3D
from cues import FULL, Box, CueParser, attr, box, clean, free_room, outline, spot, with_attr, within, words, yield_room
from models import AHEAD, HANDS, RICHER  # noqa: F401 - the ranks belong to a stream's interface

log = logging.getLogger("streams")
KINDS = ("video", "solid", "photo")  # what shows a thing best, first: he gets a video only if he wants to watch one
ABOUT_IT = {"now", "asked", "not_found", "pending", "materials", "goods", "encyclopedia", "encyclopedia_en"}  # what is known of a thing in itself
LOOKS = ("영상", "사진")  # what the looks of a thing are called while they are still being searched for
LIGHT_S = 5  # how long an answer waits for its light, if its words are not there before
NAMES_S = 8  # how long the great parts wait for what they are to show
WORDS_S = 4  # how long what is small waits for the words, so as not to say them again
# In a room next to other answers there is nothing to compose: the words above, below them the picture and Velody or her child
WORDS, MAIN, HER = (0.0, 0.0, 1.0, 0.38), (0.0, 0.42, 0.7, 0.58), (0.73, 0.42, 0.27, 0.58)
# Where the great picture and Velody stand below the words if the light, which would have settled it, is late: on a tall screen, on a wide one
LATE = ((0.05, 0.31, 0.9, 0.46), (0.25, 0.79, 0.5, 0.2)), ((0.42, 0.32, 0.54, 0.64), (0.05, 0.36, 0.32, 0.58))

# Where a chart and Velody stand below the words, on a tall screen and on a wide one: known at once, so that figures wait for no light
CHARTED = ((0.05, 0.31, 0.9, 0.47), (0.3, 0.8, 0.4, 0.19)), ((0.05, 0.34, 0.63, 0.63), (0.72, 0.42, 0.26, 0.5))
FIRST = (0.06, 0.05, 0.88, 0.24)  # the words, where nothing has settled their place

# With a true map behind everything, its middle, where the place is marked, stays free
ABOVE, BELOW = (0.05, 0.03, 0.9, 0.14), (0.3, 0.77, 0.4, 0.17)


@functools.cache
def system_text() -> str:
    return prompts.system_prompt(json.loads((DATA / "fonts/catalog.json").read_text()))


@functools.cache
def fonts() -> dict[str, str]:
    """The typefaces that are there, and of which kind they are."""
    return {f["family"]: f["category"] for f in json.loads((DATA / "fonts/catalog.json").read_text())}


def is_look(label: str) -> bool:
    return label.endswith(LOOKS)


class Stream:
    """One model stream: buffers its cues so late subscribers (predictions) can replay them."""

    def __init__(self, sid: str, model: str, user: str, situation: str = "", system: str | None = None, rank: int = HANDS,
                 limit: int = 6000):
        self.id, self.model, self.user, self.situation = sid, model, user, situation
        self.system = system or system_text()
        self.rank, self.limit = rank, limit
        self.eager = False  # he waits for its first word
        self.hurried = False  # and it is short: worth a place before others at the provider
        self.paint = True  # its pictures may be painted
        self.cues: list[str] = []
        self.nexts: list[dict] = []
        self.subs: list[asyncio.Queue] = []
        self.done = asyncio.Event()
        self.stop = threading.Event()
        self.spoken_by = model
        self.started = time.monotonic()
        self.queued = 0.0  # how long it stood in line at the provider: not the model's time
        self.first_word: float | None = None  # long before it, the model has been reasoning
        self.first_cue: float | None = None
        self.chars = 0
        self.error: str | None = None

    def prompt(self) -> str:
        if not self.cues:
            return self.user
        return (f"{self.user}\n\nYou were interrupted after these cues, which are on screen. Go on from there without repeating them:\n"
                + "\n".join(self.cues))

    def subscribe(self, replay: bool = True) -> asyncio.Queue:
        q: asyncio.Queue = asyncio.Queue()
        if replay:
            for c in self.cues:
                q.put_nowait(c)
            if self.done.is_set():
                q.put_nowait(None)
        self.subs.append(q)
        return q

    def _emit(self, cue: str | None):
        if cue is not None:
            self.cues.append(cue)
            if self.first_cue is None:
                self.first_cue = time.monotonic() - self.started
        for q in self.subs:
            q.put_nowait(cue)

    async def run(self):
        parser = CueParser()
        try:
            async for text in models.speak(self):
                if text is None:
                    parser = CueParser()
                    continue
                if self.first_word is None:
                    self.first_word = time.monotonic() - self.started
                self.chars += len(text)
                for raw in parser.feed(text):
                    cue = clean(raw, self.paint)
                    if cue is None:
                        continue
                    if attr(cue, "op") == "next":
                        self.nexts.append({"key": attr(cue, "key"), "ask": attr(cue, "ask")})
                    self._emit(cue)
        except Exception as exc:  # noqa: BLE001 - the rest of the screen goes on
            self.error = str(exc)[:200]
            log.warning("stream %s failed: %s", self.id, self.error)
        finally:
            self._emit(None)
            self.done.set()
        log.info("stream %s %s done: %d cues, %d chars, in line %.1fs, first word %.1fs, first cue %.1fs, total %.1fs", self.id, self.spoken_by, len(self.cues),
                 self.chars, self.queued, self.first_word or -1, self.first_cue or -1, time.monotonic() - self.started)


class Answer(Stream):
    """One answer drawn by several hands. While the facts are looked up its light is made, and with it the place of everything; a short
    opening then puts the answer itself on the screen and names the great picture and what Velody does; every part is written by its own
    stream the moment it is named, and the great ones once more, richer, when they can see the others. Subscribers see a single stream of cues, whose places are fractions of the answer's own room."""

    def __init__(self, sid: str, model: str, ask: str, data: dict | None, hello: dict, situation: str = "ask",
                 before: list[str] | None = None, *, facts=None, choices: list[dict] = (), optional: bool = False,
                 past: str = "", rank: int = HANDS):
        super().__init__(sid, model, "", situation, rank=rank)
        self.ask, self.data, self.hello, self.before = ask, data or {}, hello, before
        self.in_3d = IN_3D.search(ask) is not None  # he wants the thing itself, whatever else is known of it
        self.facts = facts  # awaited for them; None when they are all here
        self.private = False  # it shows what stands in his files: nothing is looked up from it later
        self.choices, self.optional, self.past = list(choices or ()), optional, past
        self.asked = time.monotonic()
        self.room: Box = FULL
        self.kid = False  # brought by a child of Velody, next to other answers
        self.host: Answer | None = None  # whose light it stands in
        self.scene = ""  # the light it stands in
        self.lit = asyncio.Event()
        self.worded = asyncio.Event()  # the words of the answer are written; he waits for them, so they do not wait for the light
        self.told = asyncio.Event()  # the words of the answer are up
        self.idea = ""  # what its first part shows
        self.plan: asyncio.Task | None = None  # settles light, places and names
        self.named: dict[str, str] = {}  # what the great picture and Velody are to show
        self.great = "main"  # the greatest part of it: "main", "thing", "choices", or "world" when that is a true map
        self.thing: dict | None = None  # the material that shows what he asked about
        self.up: list[dict] = []  # what of it is on the screen
        self.ground: dict | None = None  # the true map that lies behind everything
        self.opened = self.running = False
        self.now: dict[str, str] = {}  # what is on the screen, by id
        self.hands: dict[str, tuple[str, str]] = {}  # name -> (place, brief)
        self.taken: dict[str, Box] = {}
        self.children: set[Stream] = set()
        self.refining: set[asyncio.Task] = set()
        self.refined: set[str] = set()
        self.served: set[str] = set()  # the models that really wrote it
        self.enough = False
        self.changes: list[str] = []
        self.chart: charts.Chart | None = None  # what can be measured in its facts
        self.exact: set[str] = set()  # the parts that code has made of the facts; no hand touches them
        self.pop = None  # it lies above a song as a card (director.Session.ask): its words only

    # -- the course of an answer

    async def run(self):
        """Draws what there is to draw; run again, it goes on with what has been asked of it since."""
        self.running = True
        self.done.clear()
        try:
            if self.opened:
                self._lay_ground()
                self._put_up()
            async with asyncio.TaskGroup() as self.work:
                if not self.opened:
                    if self.kid:
                        self._show('<cue op="velody" id="velody" place="0.3 0.25 0.4 0.5" mood="think"></cue>')
                    if await self._know():
                        self.opened = True
                        await self._open()
            async with asyncio.TaskGroup() as self.work:  # what was prepared in its first form and is wanted now
                for name in self.hands.keys() - self.refined:
                    self._make_richer(name)
            while self.changes:
                await self._revise(self.changes.pop())
        except* Exception as group:
            self.error = str(group.exceptions[0])[:200]
            log.exception("answer %s failed", self.id)
        finally:
            if self.kid and self.now.pop("velody", None):
                self._emit(f'<cue op="remove" id="kid"{self.now and f' at="after:{next(reversed(self.now))}+2.5s"' or ""}></cue>')
            if "thing" in self.taken and "thing" not in self.now:
                self._emit('<cue op="remove" id="thing"></cue>')  # there is no picture of it
            self.running = False
            self._emit(None)
            self.done.set()
        log.info("answer %s by %s done in %.1fs, first cue %.1fs: %s", self.id, "+".join(sorted(self.served)) or "nobody",
                 time.monotonic() - self.started, self.first_cue or -1, "" if self.private else self.idea)

    async def _know(self) -> bool:
        """Waits for the facts; meanwhile it is settled in which light and with which pictures they will be shown."""
        if not self.optional and self.pop is None:
            self.plan = self.work.create_task(self._plan())
        if self.facts is None:
            return True
        found = await self.facts
        if found is None:  # it became something else, a song for instance
            if self.plan:
                self.plan.cancel()
            return False
        self.data = {**found, **self.data}
        return True

    async def _plan(self):
        """The light, the place of everything, and the names of the two great parts; without a light if it stands in another one's."""
        if self.host or self.scene:
            child = self._child("names", prompts.names_prompt(self.ask, self._space()))
        else:
            child = self._child("light", prompts.light_prompt(self.ask, self.hello, self.before, self.past))
        async for cue in self._read(child):
            op, name = attr(cue, "op"), attr(cue, "id")
            if op == "hand" and name in ("main", "velody", "world"):
                self.named[name] = words(cue)
            elif op == "velody" and name not in self.hands:
                if placed := self.now.get("velody"):  # the light took so long that she has already been sent somewhere
                    cue = with_attr(cue, "place", attr(placed, "place"))
                self._show(cue)
            elif op == "scene" and not self.scene:
                self._show(cue)

    async def _open(self):
        """The words of the answer, begun with the facts and put up in their light."""
        if not self.optional:
            self.chart = None if "goods" in self.data else charts.of(self.ask, self.data)  # what is sold is to be seen, not measured
        settled = None if self.optional or self.pop is not None else self.work.create_task(self._settle())
        if not self.optional and not self.choices and charts.words(self.ask, self.data):  # what is known needs nobody to say it
            if settled:
                await settled
            self._say_exactly()
            return
        async for cue in self._read(self._child("open", prompts.opening_prompt(
                self.ask, self.data, self._space(), light=prompts.unify(self._light_here()), choices=self.choices, optional=self.optional))):
            op, name = attr(cue, "op") or "add", attr(cue, "id") or f"part{len(self.now)}"
            if settled:
                if self.rank != AHEAD:
                    self.worded.set()
                await settled
            if name == "lead":  # some models call the words a scene
                op, cue = "add", with_attr(cue, "op", "add")
            if op == "scene" and self.optional:
                self._show(cue)
                self.plan = self.work.create_task(self._plan())
                await self._settle()
            elif op in ("add", "velody"):
                self._show(self._set(cue) if name == "lead" else cue)

    def _set(self, said: str | list[str]) -> str:
        """The words of the answer in their place, as large as it allows."""
        place = spot(self.taken.get("lead") or self._words_at())
        return charts.typeset(said, place, prompts.size_of(place, self._space()), fonts())

    def _say_exactly(self) -> bool:
        """The words of an answer that is nothing but a figure."""
        if said := charts.words(self.ask, self.data):
            self.exact.add("lead")
            self._show(self._set(said))
        return bool(said)

    def _chart_up(self) -> None:
        self.exact.add("main")
        place = spot(self.taken["main"])
        self._show(charts.cue(self.chart, "main", place, prompts.size_of(place, self._space())))

    def _charted(self) -> bool:
        """Whether the greatest part of it is a chart; its place is known without the light."""
        return self.chart is not None and self._main() == "main"

    async def _great_parts(self):
        """The hands of the great picture and of Velody begin as soon as both have a name."""
        await asyncio.wait([self.plan], timeout=NAMES_S)
        for part in ("velody",) if self.great == "world" or self.great == "main" and "main" in self.now else (self.great, "velody"):
            self._name(part, spot(self.taken[part]), self.named.get("velody" if part == "velody" else "main") or prompts.UNNAMED[part])
        if self.room == FULL and not self.ground and (world := self.named.get("world")):
            self._name("world", "full", world + (" Soft light and matter alone: no lines, waves or bands, because a chart stands in front of it." if self.chart else ""))

    def _main(self) -> str:
        """What the greatest part is: what he has to choose from, the thing itself if he asked about nothing else, or a picture."""
        self._choose()
        if self.choices:
            return "choices"
        if prompts.the_map(self.data):
            return "world"
        goods = self.data.get("goods")
        listed = prompts.entries(self.data) and len(goods or ()) < 2  # of several products their photos and names say more than rows
        about = ABOUT_IT if listed or self.chart else ABOUT_IT | {"web"}  # what the web tells of a thing does not take its true photo from the screen
        only = (self.in_3d or self.thing and self.thing["kind"] == "video" or goods is not None and not listed
                or self.data.keys() <= about)  # with a price of the market or a sky, it is only one of the parts
        return "thing" if only and (self.thing or any(self.in_3d or is_look(p) for p in self.data.get("pending") or ())) else "main"

    async def _settle(self):
        """As soon as the light is up, the place of everything is known."""
        if not self._charted():
            first = [asyncio.create_task(e.wait()) for e in ((self.host or self).lit, self.worded)]
            try:
                await asyncio.wait(first, timeout=LIGHT_S, return_when=asyncio.FIRST_COMPLETED)
            finally:
                for waiting in first:
                    waiting.cancel()
        self._compose(self._words_at())

    def _words_at(self) -> Box:
        if self.room != FULL:
            return WORDS
        if prompts.the_map(self.data):
            return ABOVE
        return FIRST if self.chart else box(attr(self.scene, "lead") if self.scene else None) or FIRST

    def _compose(self, lead: Box):
        """The place of the answer is known, and with it the room for everything else."""
        self.great = self._main()
        shared = self.room != FULL
        self.taken["lead"] = lead
        self._lay_ground()

        def place(name: str, area: Box | None):
            self.taken[name] = yield_room(area, list(self.taken.values())) if area else free_room(list(self.taken.values()))

        def planned(name: str) -> Box | None:
            return box(attr(self.scene, name)) if self.scene else None
        waiting = self.now.get("velody")
        main, her = LATE[self.hello["w"] > self.hello["h"]]
        charted = self.great == "main" and self.chart is not None
        if self.great == "world":
            self.taken["velody"] = HER if shared else BELOW
        elif charted and not shared:
            self.taken["main"], self.taken["velody"] = CHARTED[self.hello["w"] > self.hello["h"]]
        elif not shared and self.great == "main" and prompts.entries(self.data):  # a list needs all the room there is
            x, y, w, h = free_room([lead])
            self.taken["main"], self.taken["velody"] = (x, y + h * 0.02, w, h * 0.78), (x, y + h * 0.82, w, h * 0.18)
        else:
            place(self.great, MAIN if shared else planned("main") if self.scene else main)
            if not shared and (area := planned("aside")):
                place("aside", area)
            place("velody", HER if shared else waiting and box(attr(waiting, "place")) if self.scene else her)
        self._show(with_attr(waiting or '<cue op="velody" id="velody"></cue>', "place", spot(self.taken["velody"])))
        if self.great != "thing":
            self.thing = None
        elif self.thing:  # it does not wait for a hand
            self._put_up()
        else:
            self._emit(f'<cue op="hand" id="thing" place="{spot(self.taken["thing"])}"></cue>')
        if charted:  # nor does what can be measured
            self._chart_up()
        elif self.great == "main" and prompts.one_day(self.data):  # nor his day
            self._show(prompts.day_cue(self.data, spot(self.taken["main"]), self._space()))
        self.work.create_task(self._great_parts())
        self.work.create_task(self._more())

    def _light_here(self) -> str:
        return (self.host or self).scene

    def _choose(self):
        real = "web" in self.data or "goods" in self.data  # of what the web tells the true photo comes before a model of it
        self.thing = min((m for m in self.data.get("materials") or () if m["kind"] in KINDS),
                         key=lambda m: (self.in_3d and m["kind"] != "solid", real and m["kind"] == "solid", KINDS.index(m["kind"])), default=None)

    def _lay_ground(self):
        """A true map lies behind everything as soon as it is there."""
        found = prompts.the_map(self.data)
        if found and found != self.ground and "lead" in self.taken:
            self.ground = found
            for cue in prompts.map_cues(found, self.taken["lead"], self._space()):
                self._show(cue)

    def _put_up(self):
        """What he asked about stands on the screen as soon as it is there, and gives way only to what shows it better."""
        things = prompts.shown(self.data, self.thing)
        if things and "thing" in self.taken and self.up != things:
            self.up = things
            self._show(prompts.thing_cue(things, spot(self.taken["thing"]), self._space()))

    async def _more(self):
        """One more small part, and what he may say next."""
        with contextlib.suppress(TimeoutError):
            await asyncio.wait_for(self.told.wait(), WORDS_S)
        area = self.taken.get("aside")
        world = [self._light_here(), *filter(None, [self.now.get("lead")]), *(f'- "{n}" at {spot(b)}' for n, b in self.taken.items() if n != "aside")]
        namer = self._child("more", prompts.more_prompt(self.ask, self.data, self._space(), world, spot(area) if area else ""))
        namer.model, namer.system = model_choice.chosen("fast"), prompts.NAMER
        async for cue in self._read(namer):
            op = attr(cue, "op")
            if op == "hand" and attr(cue, "id") == "aside" and area and "aside" not in self.hands:
                self._name("aside", spot(area), words(cue))
            elif op == "next" and (ask := attr(cue, "ask")):
                n = len(self.nexts) + 1
                self.nexts.append({"key": f"{self.id}.{n}", "ask": ask})
                self._emit(with_attr(with_attr(cue, "key", f"{self.id}.{n}"), "id", f"n{n}"))

    def _name(self, name: str, place: str, brief: str):
        if charts.asks_for_one(brief):
            log.info("%s: no hand draws a chart: %s", self.id, brief)
            if name not in prompts.UNNAMED:
                return
            brief = prompts.UNNAMED[name]
        if name == self.great:
            self.idea = brief
        self.hands[name] = place, brief
        if name == "thing":  # it stands there already if there is a picture of it
            self._make_richer(name)
            return
        if name != "velody" or not self.kid:
            self._emit(f'<cue op="hand" id="{name}" place="{place}"></cue>')
        self.work.create_task(self._hand(name))

    async def _hand(self, name: str):
        place, brief = self.hands[name]
        world = [c for c in (self._light_here(), self.now.get("lead")) if c]
        await self._draw(name, self._child(name, prompts.hand_prompt(
            self.ask, self.data, self._space(), world, name, place, brief, prompts.neighbours(self.hands, name), self.choices, self._places(name))))
        if name not in self.now:
            self._emit(f'<cue op="remove" id="{name}"></cue>')  # nobody has to wait for it
        else:
            self._make_richer(name)

    def _make_richer(self, name: str):
        whole = name in prompts.ONCE or name == "main" and prompts.entries(self.data)  # what is drawn fully the first time
        kept = name == "thing" and "goods" in self.data  # its true photo stays as it is
        if self.enough or self.rank == AHEAD or name not in self.now or whole or kept:
            return
        self.refined.add(name)
        task = self.work.create_task(self._refine(name))
        self.refining.add(task)
        task.add_done_callback(self.refining.discard)

    async def _refine(self, name: str):
        place, brief = self.hands[name]
        if name == "thing" and self.up:
            brief = prompts.thing_brief(self.up[0], brief, place, self._space())
        mine = [c for i, c in self.now.items() if i == name or i.startswith(f"{name}-")]
        around = [c for c in (self._light_here(), self.now.get("lead")) if c]
        around += [outline(c) for i, c in self.now.items() if c not in mine and c not in around]
        around += [n for n in prompts.neighbours(self.hands, name) if n.split('"')[1] not in self.now]
        await self._draw(name, self._child(f"{name}+", prompts.richer_prompt(
            self.ask, self.data, self._space(), name, place, brief, mine, around, self.choices, self._places(name)), RICHER))

    def _space(self) -> dict:
        """The screen as a hand has to see it: when others share it, only this answer's room."""
        if self.room == FULL:
            return self.hello
        w, h = prompts.safe_size(self.hello)
        w, h = round(w * self.room[2]), round(h * self.room[3])
        return {"w": w, "h": h, "safe": {"x": 0, "y": 0, "w": w, "h": h}}

    def _places(self, but: str) -> dict[str, str]:
        return {n: spot(b) for n, b in self.taken.items() if n != but}

    async def _draw(self, name: str, hand: Stream):
        area = box(self.hands[name][0])
        async for cue in self._read(hand):
            op, cid = attr(cue, "op") or "add", attr(cue, "id") or name
            if (op == "velody") != (name == "velody") or op not in ("add", "velody"):
                continue
            if self.up and name == "thing" and self.up[0]["key"] not in cue:  # it has changed since this was begun
                continue
            if name == "velody" or name not in self.now:
                cid = name
            elif cid != name and not cid.startswith(f"{name}-"):
                cid = f"{name}-{cid}"
            cue = with_attr(cue, "id", cid)
            if area:
                own = box(attr(cue, "place"))
                cue = with_attr(cue, "place", spot(within(own, area) if own else area))
            else:
                cue = with_attr(with_attr(cue, "place", "full"), "layer", "back")
            self._show(prompts.drawn(cue, self.data, prompts.size_of(self.hands[name][0], self._space())))

    async def _revise(self, why: str, only: str = ""):
        if "main" in self.exact and "main" in self.taken:
            self.chart = charts.of(self.ask, self.data) or self.chart
            self._chart_up()
        if "lead" in self.exact and self._say_exactly() and only == "lead":
            return
        shown = [outline(c) if name in self.exact else c for name, c in self.now.items()]
        async for cue in self._read(self._child("again", prompts.revise_prompt(self.ask, self.data, self.hello, self.room, shown, why))):
            op, name = attr(cue, "op") or "add", attr(cue, "id")
            if only and name != only or name in self.exact:
                continue
            if name == "lead" and op == "add":
                cue = self._set(cue)
            if name and (op in ("add", "remove", "velody") or op == "scene" and self.room == FULL):
                self._show(prompts.drawn(cue, self.data, prompts.BOARD))
                if name in self.taken and (area := box(attr(cue, "place"))):
                    self.taken[name] = area

    # -- what others may ask of it

    def wanted(self):
        """A prepared answer has been asked for; run it again when it is done, and it gets its richer form."""
        self.rank, self.asked = HANDS, time.monotonic()
        for c in self.children:
            c.rank = HANDS
        models.promoted()

    def see(self, materials: list[dict]):
        """What he asked about can be shown now, or better than before."""
        self.data = {**self.data, "materials": materials}
        if self.running:
            self._lay_ground()
        if "thing" in self.taken:
            self._choose()
            if self.running:
                self._put_up()
                if "thing" in self.hands.keys() - self.refined:
                    self._make_richer("thing")

    def change(self, why: str):
        """Its facts or its room are not what they were. Before the opening that is simply how it begins."""
        if self.opened:
            self.changes[:] = [" ".join([why, *self.changes])]
            self.enough = True
            for t in self.refining:
                t.cancel()

    def add(self):
        """The rest of the facts came after it had begun. The parts that are still to be drawn know them; the words are corrected at once
        or never, because he is reading them."""
        if self.opened and self.running:
            self.work.create_task(self._revise("More has become known since; what is true above includes it. Only the words may change, and only if they "
                                               "do not answer him yet or are wrong now; otherwise write nothing.", only="lead"))

    # -- plumbing

    def _child(self, name: str, user: str, rank: int | None = None) -> Stream:
        s = Stream(f"{self.id}-{name}", self.model, user, self.situation, rank=self.rank if rank is None else rank)
        s.stop = self.stop
        s.eager = name in ("light", "open") and s.rank != AHEAD
        s.hurried = s.eager
        s.paint = "goods" not in self.data  # what is sold is shown by its true photos alone
        return s

    async def _read(self, child: Stream):
        """Runs a stream and yields its cues; it ends with whoever reads it."""
        self.children.add(child)
        q = child.subscribe()
        task = asyncio.create_task(child.run())
        try:
            while (cue := await q.get()) is not None:
                self.served.add(child.spoken_by)
                if charts.fake(cue):
                    log.warning("%s drew a chart of its own, which nobody sees: %s", child.id, cue[:300])
                    continue
                yield cue
            if child.error and not self.now:
                self.error = child.error  # not even the answer itself came
        finally:
            task.cancel()
            self.children.discard(child)

    def _show(self, cue: str):
        op, name = attr(cue, "op") or "add", attr(cue, "id")
        if name == "world" and self.ground and self.ground["key"] not in cue:  # nothing painted takes the place of the true map
            return
        if op == "scene":
            self.scene = cue
            self.lit.set()
        elif op == "remove":
            self.now.pop(name, None)
        else:
            if op == "velody" and self.kid:  # inside its own answer a child is simply Velody
                name, cue = "velody", with_attr(with_attr(cue, "parent", "velody"), "id", "kid")
            self.now[name] = cue
            if name == "lead":
                self.told.set()
        self._emit(cue)
