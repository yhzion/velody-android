"""A song performed with the whole screen.

First the song is heard, then one hand directs it: a world, four type voices, and a shot for every line and section. From
then on many hands write at once, each one line or one world, always in the order in which they will be needed and ahead of the
music. What is not ready in time never appears; its words then stand in the plain voice that the director chose for them.
The clock is the page's: every cue carries the exact time at which it belongs on the screen."""
from __future__ import annotations

import asyncio
import contextlib
import dataclasses
import functools
import html
import json
import logging
import math
import re
import time
from collections.abc import AsyncIterator
from pathlib import Path

import choreo
import models
import music
import painter
import point_dance
import song_concept
import song_media
import song_prompts
import songs
import taste
import type_direction
import wishes
from common import DATA
from cues import attr, box, clean, outline, spot, with_attr, words
from models import AHEAD, HANDS, RICHER
from streams import Stream

log = logging.getLogger("performance")
PAST = DATA / "performances.json"  # the worlds of the last songs, so that the next one is another
LINES_AHEAD = 14
WORLDS_AHEAD = 2
HANDS_AT_ONCE = 10
UNDERSTUDY = "datamaker/bunker-flash"  # a second try at a line, when the chosen model takes too long or hangs
UNDERSTUDY_S = 7.0
SPRINTER = "datamaker/bunker-flash"  # plainer still, but it begins within 0.4 s
SPRINTER_S = 4.5
MEDIA_MOST = 2  # pictures that a plan brings; with the opening a song has three
MEDIA_LEAD = 6.0  # what is planned for a line sooner than that is not painted in time
WORLD_LEAD = 12.0  # a world is begun so much earlier than a line, because it takes a hand longer
HEARD_S = 12.0  # so long the learning of a dance waits for the words and the style of a song
CURTAIN_S = 6.0  # a new song that can be played waits so long at most for its first lines
MORPH = 0.45  # how long the stage takes to turn one line into the next
KOREAN = 0.055, 0.09  # how high the Korean line is on a tall screen, and on a wide one
ROOM = 1.2  # a line after which something is sung so soon goes at once and in silence; only the others may fly to pieces
TIGHT = 0.12  # a line is on the screen at least this long before it is sung
VOICES = ("1", "2", "3", "4")
SILENT_S = 7.0  # so long the picture may stay as it is while nobody sings
STANCES = ("0.08 0.2 0.84 0.6", "0.56 0.52 0.36 0.3", "0.2 0.06 0.6 0.44", "0.06 0.56 0.4 0.32")  # near, far, above, aside
PAGE_WAIT = 300.0  # a ready media asset waits this long for a page to be watching


@functools.cache
def system_text() -> str:
    return song_prompts.system_prompt(json.loads((DATA / "fonts/catalog.json").read_text()))


class Unwritten(Exception):
    """No model wrote it, or one declined to; it is not asked again."""


class Piece:
    """One line or one world: what somebody has to write, and by when."""

    def __init__(self, kind: str, index: int):
        self.kind, self.index = kind, index
        self.shot: dict = {}
        self.cues: list[str] = []  # as the page gets them
        self.work: asyncio.Task | None = None
        self.understudy: asyncio.Task | None = None
        self.tries = 0
        self.at = ""
        self.before: Piece | None = None  # the same as it was before he wished it otherwise: it stays if this one is not ready in time
        self.sent = self.written = self.plain = False


class Performance:
    opening = ""  # the background until the first world is there

    def __init__(self, track: dict, hello: dict, model: str):
        self.track, self.hello, self.model = track, hello, model
        self.song = {k: track[k] for k in ("title", "artist") if track.get(k)}
        self.session = None
        self.wishes = wishes.of(hello.get("device", ""))
        self.korean: dict[int, str] = {}  # number -> what stands small under that line
        self.translating: asyncio.Task | None = None
        self.beats: dict | None = None
        words = track.get("lyrics") or []
        self.unsure = bool(words and track.get("video") and not (track.get("lyrics_check") or {}).get("confirmed"))  # not to be used yet
        self.text = {} if self.unsure else {n: l["text"] for n, l in enumerate(words)}  # every line by its number
        self.parts = [l.get("part") for l in track.get("lyrics") or []]  # the verse or chorus it belongs to, in a song of our own
        self.rough = False  # their times are only roughly known
        self.lines: list[dict] = []  # those that are really sung, in order: {n, t, end, text, chars}
        self.place: dict[int, int] = {}  # number -> position in lines
        self.sections: list[dict] = []
        self.sung = track.get("_sung")  # measurements of a song that is being sung right now
        self.whole = not self.sung  # the recording is complete
        self.scene = self.lead = self.world = ""
        self.titled = False  # the title is on the screen, or on its way
        self.shots: dict[str, dict] = {}
        self.directed = asyncio.Event()  # the scene and the idea are there; the storyboard goes on arriving
        self.boarded = False  # the storyboard is complete
        self.boarding: asyncio.Task | None = None  # whoever writes it
        self.listening: asyncio.Task | None = None
        self.planning: asyncio.Task | None = None  # the media
        self.pieces: dict[tuple[str, int], Piece] = {}
        self.writing: set[Stream] = set()
        self.changed = asyncio.Event()
        self.measured = asyncio.Event()  # beats and sections are there
        self.heard = asyncio.Event()
        self.seen = asyncio.Event()  # somebody is watching
        self.shown = asyncio.Event()  # and his page is ready for what comes
        self.ready = asyncio.Event()  # the beginning can be performed
        self.media_tasks: set[asyncio.Task] = set()
        self.media_seen = 0
        self.pace = 16.0  # seconds from asking a hand to its first cue, measured
        self.at, self.since = 0.0, None  # the page's clock: position, and when it was there; None while it stands still
        self.dance = choreo.by_rule(track)  # what she dances until somebody has thought about it
        self.point: dict | None = None  # the real point choreography, once it is known
        self.pointed: tuple[str, str] | None | bool = False  # what the page was last told of it
        self.tasted = asyncio.Event()
        self.look = song_concept.Look(track, model, self.wishes["looks"])  # the hand of this play, and with it
        self.concept = self.look.concept  # the world that the song has for those who know it, found meanwhile
        self.media: dict[str, song_media.Beat] = {}  # what is planned, by the name of its cue
        self.task = asyncio.create_task(self._run())

    # ------------------------------------------------------------------ the course of it

    async def _run(self) -> None:
        try:
            async with asyncio.TaskGroup() as self.group:
                self.listening = self.group.create_task(self._listen())
                tasting = self.group.create_task(self._taste())
                self.group.create_task(self._direct())
                dancing = self.group.create_task(self._choreograph())
                learning = self.group.create_task(self._learn_dance())
                self.group.create_task(self._light_up())
                self.planning = self.group.create_task(self._media())
                self.group.create_task(self._fill_silence())
                await self._keep_ahead()
                tasting.cancel()
                dancing.cancel()
                learning.cancel()
        except* Exception as group:
            log.exception("performance of %s failed", self.track["title"], exc_info=group)
        finally:
            for task in list(self.media_tasks):
                task.cancel()
            if self.media_tasks:
                with contextlib.suppress(asyncio.CancelledError):
                    await asyncio.gather(*list(self.media_tasks), return_exceptions=True)
            for wait in (self.directed, self.heard, self.ready, self.changed):
                wait.set()

    async def _listen(self) -> None:
        if self.sung:
            self._divide()
        known = [{"text": l["text"], "t": l["t_ms"] / 1000} for l in self.track.get("lyrics") or [] if l.get("t_ms") is not None]
        if known and not self.sung and len(known) == len(self.text):  # near enough to begin with the first lines at once
            self.lines, self.rough = songs.unheard(self.track, known)["lines"], True
            self.place = {l["n"]: i for i, l in enumerate(self.lines)}
            self._divide()
            self._direct_words()
            self.changed.set()
            await self._tell_music()
        async for part in self.sung or songs.hear(self.track):
            self.learn(part)
            await self._tell_music()

    async def _taste(self) -> None:
        """What kind of music it is (taste.py), as soon as it can be heard. Nothing of the song waits for this."""
        if self.sung:
            await self.measured.wait()
        async for told in taste.of(self.track, self._measured, self.listening if self.sung else None):
            self.track["taste"] = told
            if self.session:
                await self.session.send({"type": "data", "key": "taste", "value": {"id": self.track["id"], **told}})
            if not self.tasted.is_set():
                self.tasted.set()
                await self._tell_dance()
        self.tasted.set()

    async def _measured(self) -> dict:
        await self.measured.wait()
        return self.beats

    def learn(self, part: dict) -> None:
        """New measurements; those of a song that is still being sung cover its beginning only."""
        if "beats" in part:
            self.beats = part["beats"]
            self.measured.set()
        if "lyrics" in part:
            self._reword(part["lyrics"])
        if "lyrics_check" in part:
            self.track["lyrics_check"] = part["lyrics_check"]
        if "lines" in part:
            self.rough = False
            passed = [l for l in self.lines if l["t"] < self.now() + 2] if self.session else []  # what has been seen does not move
            self.lines = passed + [l for l in part["lines"] if not passed or l["n"] > passed[-1]["n"]]
            self.place = {l["n"]: i for i, l in enumerate(self.lines)}
            self.text |= {l["n"]: l["text"] for l in self.lines}
            self.whole = not part.get("partial")
            for (kind, n), p in self.pieces.items():
                if kind == "l" and n in self.place and self.lines[self.place[n]] not in passed:
                    p.sent = False  # its end or its number may be another now
        self._divide()
        if "lines" in part:
            self.heard.set()
            self._direct_words()
        self.changed.set()

    def take(self, track: dict) -> None:
        """The words, which come only now: it may be prepared without them, or be on the stage already."""
        if not self.track.pop("lyrics_late", None) or self.task.done():
            return
        self.track |= {k: track.get(k) for k in ("lyrics", "lyrics_check")}
        if track.get("lyrics") and (track.get("lyrics_check") or {}).get("confirmed"):
            self._reword(track["lyrics"])
        if self.listening:  # else it has not begun
            self.listening.cancel()
            self.listening = self.group.create_task(self._listen())

    def _reword(self, lyrics: list[dict]) -> None:
        """The first words, or others than before: they are numbered anew, and nothing that was made for the old ones is used."""
        self.text, self.parts = {n: l["text"] for n, l in enumerate(lyrics)}, []
        self.lines, self.place = [], {}
        for key in [key for key in self.pieces if key[0] == "l"]:
            p = self.pieces.pop(key)
            for hand in filter(None, (p.work, p.understudy)):
                hand.cancel()
        self.shots = {name: shot for name, shot in self.shots.items() if name[0] == "s"}
        for task in filter(None, (self.boarding, self.planning, self.translating, *self.media_tasks)):
            task.cancel()
        self.planning = self.translating = None
        self.korean = {}
        self.boarded = False

    def _direct_words(self) -> None:
        """The storyboard and the media again, when they were made for other words than these; and their Korean, if he wants it."""
        self._translate()
        if self.planning is None:
            self.planning = self.group.create_task(self._media())
            if self.boarding:  # else the director comes to it
                self.boarding = self.group.create_task(self._board())

    def _divide(self) -> None:
        """The sections, each with the numbers of its lines. In a song of our own they are its verses and choruses, known before
        a note is sung; "start" is None until the voice has come to them."""
        b = self.beats
        if self.parts and self.parts[0] is not None:
            groups = [[n for n, part in enumerate(self.parts) if part == k] for k in dict.fromkeys(self.parts)]
            starts: list[float | None] = [0.0]
            for before, group in zip(groups, groups[1:]):
                first = next((self.lines[self.place[n]]["t"] for n in group if n in self.place), None)
                if first is not None:  # with the last bar that begins between the two voices
                    last = max((self.lines[self.place[n]]["chars"][-1] for n in before if n in self.place), default=0.0)
                    first = max((x for i in b["downbeats"] if last < (x := b["beats"][i]) <= first + 0.2), default=first - 0.2)
                starts.append(first)
        elif b:
            starts = b["sections"]
            ends = [*starts[1:], b["duration"]]
            # a line that begins a breath before the bar belongs to what follows
            groups = [[l["n"] for l in self.lines if a - 0.6 <= l["t"] < z - 0.6] for a, z in zip(starts, ends)]
        else:
            return
        self.sections = []
        for k, (start, group) in enumerate(zip(starts, groups)):
            section = {"start": start, "end": None, "energy": None, "lines": group}
            if b and start is not None:
                section["end"] = end = next((x for x in starts[k + 1:] if x is not None), b["duration"])
                level = b["energy"][int(start * b["fps"]): int(end * b["fps"])]
                section["energy"] = sum(level) / len(level) if level else None
            self.sections.append(section)

    # ------------------------------------------------------------------ what he wishes meanwhile

    def wish(self, wanted: dict, text: str | None = None) -> None:
        """From the next line on it is as he wants it; what is ready stays in its place until the new one is."""
        old, self.wishes = self.wishes, wanted
        if self.listening is None:  # it has not begun
            return
        if wanted["translation"] != old["translation"]:
            if wanted["translation"]:
                self._translate()
            else:
                if self.translating:
                    self.translating.cancel()
                    self.translating = None
                gone = [p for p in self._coming() if p.kind == "l" and p.sent and p.index in self.korean]
                self.group.create_task(self._tell_all([self._korean_cue(p, "") for p in gone]))
                self.korean = {}
        if (wanted["size"], wanted["color"]) != (old["size"], old["color"]):
            for p in self._coming():
                if p.kind == "l" and p.shot:
                    p.shot["place"], p.sent = self._shot(p)["place"], False
        if self.look.restyle(wanted["looks"]):
            self._paint_anew()
        if wanted["looks"] != old["looks"] and not (text and wishes.at_once(text)):
            for p in self._coming():
                self._make_anew(p)
        self.changed.set()

    def _paint_anew(self) -> None:
        """Another hand paints from here on: nothing of the old one is to appear beside it."""
        self.opening = ""
        self.group.create_task(self._light_up())
        coming = {name: beat for name, beat in self.media.items() if beat.kind in ("picture", "cutout")
                  and (beat.line not in self.place or self._appears(beat.line) > self.now() + 1)}
        for task in self.media_tasks:
            if task.get_name() in coming:
                task.cancel()
        for name, beat in coming.items():
            self._order_media(beat, name)

    def _again_to_page(self, p: Piece) -> None:
        """What waits for its time on the page is sent once more and takes its own place there."""
        for q in filter(None, (p, p.before)):
            q.sent = False
        self.changed.set()

    def _coming(self) -> list[Piece]:
        """Whatever is on the screen or still to come."""
        return [p for p in self.pieces.values() if self._over((p.kind, p.index)) > self.now()]

    def _make_anew(self, p: Piece) -> None:
        for hand in filter(None, (p.work, p.understudy)):
            hand.cancel()
        if not p.written:
            p.work = p.understudy = None
        else:
            new = self.pieces[p.kind, p.index] = Piece(p.kind, p.index)
            new.before, new.at, new.shot = p, p.at, p.shot  # under the same name and time it takes the other's place

    def _translate(self) -> None:
        if self.wishes["translation"] and self.text and not self.translating:
            self.translating = self.group.create_task(self._write_korean())

    async def _write_korean(self) -> None:
        now = self.now() if self.session else 0
        start = next((l["n"] for l in self.lines if self._leaves(l["n"]) > now + 1), 0)
        try:
            async for n, korean in wishes.translate(self.track, self.song, self.text, start):
                self.korean[n] = korean
                p = self.pieces.get(("l", n))
                if not p or not p.sent or n not in self.place or self._leaves(n) < self.now():
                    continue
                if self._appears(n) > self.now() + 0.3:
                    self._again_to_page(p)
                else:  # it is being sung
                    await self._tell_all([self._step_aside(p), self._shade(p), self._korean_cue(p, korean)])
        except Exception:  # noqa: BLE001 - the song goes on without
            log.exception("%s: no Korean lines", self.track["title"])

    def _korean_cue(self, p: Piece, korean: str) -> str:
        n = p.index
        body = f'<p style="margin:0;color:{self.wishes["color"] or "var(--ink)"};opacity:.88;font-weight:500;line-height:1.25">{html.escape(korean)}</p>' if korean else ""
        return (f'<cue id="l{n}-ko" layer="text" place="{spot(self._below(p))}" at="{p.at or f"t:{self._appears(n):.2f}"}" until="t:{self._leaves(n):.2f}" '
                f'out="0.25s">{body}</cue>')

    def _below(self, p: Piece) -> tuple[float, float, float, float]:
        """Where the Korean stands: under the line, or above it where there is no room."""
        x, y, w, h = box(p.shot["place"])
        wide = self.hello.get("w", 475) > self.hello.get("h", 751)
        width, height = max(w, 0.6 if wide else 0.88), KOREAN[wide]
        top = y + h + 0.012 if y + h + 0.012 + height <= 0.985 else max(0.0, y - 0.012 - height)
        return min(max(0.0, x + (w - width) / 2), 1 - width), top, width, height

    def _room(self, p: Piece) -> tuple[float, float, float, float]:
        """What a line takes of the screen, with the Korean if it has some."""
        x, y, w, h = box(p.shot["place"])
        if p.index not in self.korean:
            return x, y, w, h
        kx, ky, kw, kh = self._below(p)
        left, top = min(x, kx), min(y, ky)
        return left, top, max(x + w, kx + kw) - left, max(y + h, ky + kh) - top

    async def _tell_all(self, cues: list[str]) -> None:
        for cue in cues:
            await self._tell(cue)

    # ------------------------------------------------------------------ the director

    async def _direct(self) -> None:
        """The curtain first: light, type, title and one idea, from which the hands can begin. Then the storyboard."""
        if not self.text and not self.unsure:
            await self.heard.wait()
        past = self._past()
        t0 = time.monotonic()
        raising = asyncio.create_task(self._raise(self.model, past))
        watched = asyncio.create_task(self.seen.wait())
        try:
            await asyncio.wait([raising, watched], return_when=asyncio.FIRST_COMPLETED)
            if not self.scene and not self.sung:  # the song is on and the screen still dark: whoever is first
                racing = {raising, *(asyncio.create_task(self._raise(m, past)) for m in {UNDERSTUDY, SPRINTER})}
                try:
                    while racing and not self.scene:
                        _, racing = await asyncio.wait(racing, return_when=asyncio.FIRST_COMPLETED)
                finally:
                    for task in racing:
                        task.cancel()
            else:
                await raising
        finally:
            raising.cancel()
            watched.cancel()
        log.info("%s: curtain up after %.1fs", self.track["title"], time.monotonic() - t0)
        await self.concept.seen.wait()  # a moment at most; what is written next is written in that light
        if self.scene and (scene := _relit(self.scene, self.concept.sheet)) != self.scene:
            self.scene = scene
            await self._tell(scene)
        self.directed.set()
        self.changed.set()
        if not self.sung:
            await self.heard.wait()
        self.boarding = self.group.create_task(self._board())

    async def _raise(self, model: str, past: list[str]) -> None:
        """The curtain, in the light that the song has already for those who know it if nobody is watching yet and it can wait for that."""
        waits = [asyncio.create_task(event.wait()) for event in (self.concept.seen, self.seen)]
        try:
            await asyncio.wait(waits, return_when=asyncio.FIRST_COMPLETED)
        finally:
            for wait in waits:
                wait.cancel()
        await self._raise_curtain(model, song_prompts.curtain_prompt(self._brief(), self.text, self.hello, past))

    async def _light_up(self) -> None:
        """The colours of the release and a first background, as soon as they are known and somebody is watching: no hand has to write them."""
        await self.shown.wait()
        await self.concept.seen.wait()
        sheet = self.concept.sheet
        if not sheet or any(p.sent or p.written for (kind, _), p in self.pieces.items() if kind == "s"):
            return
        if not self.scene:
            await self._tell(_relit('<cue id="scene" op="scene"></cue>', sheet))
        if opening := self.look.opening(self.hello.get("w", 475) > self.hello.get("h", 751)):
            self.opening = clean(opening)  # the first of its pictures
            await self._tell(self.opening)

    @staticmethod
    def _past() -> list[str]:
        return json.loads(PAST.read_text()) if PAST.is_file() else []

    async def _board(self) -> None:
        t0 = time.monotonic()
        start = next((l["n"] for l in self.lines if self._appears(l["n"]) > self.now() + 2 * self.pace), None) if self.session else None
        async for cue in self._directions("shots", song_prompts.storyboard_prompt(
                self._brief(), self.sections, self.text, self.hello, self.scene, self.world, start), self.model):
            op, name = attr(cue, "op"), attr(cue, "id") or ""
            if op == "world":
                self.world = words(cue)
            elif op == "shot" and re.fullmatch(r"[ls]\d+", name):
                self.shots[name] = {"brief": words(cue), "place": attr(cue, "place"), "voice": attr(cue, "voice"), "from": attr(cue, "from")}
                self.changed.set()
        self.boarded = True
        self.changed.set()
        if self.world:
            PAST.write_text(json.dumps([*self._past(), self.world][-6:], ensure_ascii=False))
        log.info("%s: directed in %.1fs, %d shots: %s", self.track["title"], time.monotonic() - t0, len(self.shots), self.world[:200])

    async def _raise_curtain(self, model: str, prompt: str) -> None:
        mine = False
        async for cue in self._directions("curtain", prompt, model):
            if attr(cue, "op") == "scene" and not self.scene:
                mine, self.world = True, attr(cue, "idea") or ""
                self.look.prefer(attr(cue, "hand") or "")
                self.scene = with_attr(cue, "id", "scene").replace("<style>", f"<style>{_struck(cue)}", 1)
                await self._tell(self.scene)
            elif attr(cue, "op") is None and mine:
                self.lead = with_attr(with_attr(cue, "id", "lead"), "layer", "text")
                await self._tell_title()
            elif not mine:
                return

    async def _directions(self, name: str, prompt: str, model: str) -> AsyncIterator[str]:
        """However far the director comes, the performance goes on with it."""
        try:
            async for cue in self._read(name, prompt, HANDS, model):
                yield cue
        except Unwritten as why:
            log.warning("%s is not fully directed: %s", self.track["title"], why)

    async def _media(self) -> None:
        """Plans media beats while the song plays; a beat that misses its line is simply left out."""
        try:
            if not self.text:
                if self.whole:
                    return
                with contextlib.suppress(TimeoutError):
                    async with asyncio.timeout(120.0):
                        await self.heard.wait()
                if not self.text:
                    return
            await self.concept.known.wait()  # what it plans is needed at its lines only, and a picture from another world is worse than none
            start = next((l["n"] for l in self.lines if self._appears(l["n"]) > self.now() + MEDIA_LEAD), None) if self.session else None
            prompt = song_prompts.media_prompt(self._brief(), self.text, self.sections, self.hello, start)
            before = self.media_seen
            async for cue in self._directions("media", prompt, self.model):
                beat = song_media.parse_beat(cue, self.text)
                if beat is None or not beat.why or self.media_seen - before >= MEDIA_MOST:
                    continue  # a picture without a reason is wallpaper
                log.info("%s: a %s at line %d, because: %s", self.track["title"], beat.kind, beat.line, beat.why)
                self.media_seen += 1
                self._order_media(beat, f"m{self.media_seen}")
        except Exception:
            log.exception("%s: media planning failed", self.track["title"])

    def _order_media(self, beat, name: str) -> None:
        self.media[name] = beat
        if beat.kind in ("picture", "cutout"):
            words, world, artwork = self.look.order(beat.prompt, beat.kind == "cutout")
            beat = dataclasses.replace(beat, prompt=words, world=world, artwork=artwork)
        task = asyncio.create_task(self._show_media(beat, name), name=name)
        self.media_tasks.add(task)
        task.add_done_callback(self._media_done)

    def _media_done(self, task: asyncio.Task) -> None:
        self.media_tasks.discard(task)
        if not task.cancelled() and (error := task.exception()) is not None:
            log.error("%s: media cue failed", self.track["title"], exc_info=error)

    def _media_window(self, line: int) -> tuple[float, float] | None:
        """When a line is on the screen, or None while its timing is unknown."""
        if line not in self.place:
            return None
        return self._appears(line), self._leaves(line)

    async def _await_line(self, line: int) -> bool:
        """Waits a bounded time for a line's timing; False when the line cannot come."""
        deadline = time.monotonic() + 120.0
        while line not in self.place:
            if time.monotonic() >= deadline:
                return False
            if (self.beats and self.now() > self.beats["duration"] + 1) or (not self.beats and self.now() > 120):
                return False
            if self.session and self.beats and self.now() >= self.beats["duration"]:
                return False
            if self.whole and self.heard.is_set():
                return False
            await asyncio.sleep(0.2)
        return True

    async def _await_page(self) -> bool:
        """Waits a bounded time until a page is watching the song; False when none comes."""
        deadline = time.monotonic() + PAGE_WAIT
        while self.session is None or not self.seen.is_set():
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                return False
            if not self.seen.is_set():
                try:
                    await asyncio.wait_for(self.seen.wait(), remaining)
                except TimeoutError:
                    return False
                continue
            await asyncio.sleep(min(0.05, remaining))
        return True

    async def _show_media(self, beat, cue_id: str) -> None:
        """Collects one beat in a thread and sends its cue only while its line is still on the screen."""
        collect = asyncio.create_task(asyncio.to_thread(song_media.collect, beat, 60.0))
        try:
            if not await self._await_line(beat.line):
                return
            if self._media_window(beat.line) is None:
                return
            asset = await collect
            if asset is None:
                return
            if not await self._await_page():
                log.info("%s: media %s left out, no page came", self.track["title"], cue_id)
                return
            now = self.now()
            window = self._media_window(beat.line)
            if window is None:
                return
            start, end = window
            start, end = round(start, 2), round(end, 2)
            if now >= end - 0.5:
                log.info("%s: media %s skipped, its line has passed", self.track["title"], cue_id)
                return
            if start < now:
                start = round(now + 0.05, 2)
            if end - start < 0.4:
                return
            line_place = self._shot(Piece("l", beat.line))["place"]
            if getattr(beat, "on", "") == "velody":
                k = next((k for k, s in enumerate(self.sections) if beat.line in s.get("lines", ())), 0)
                anchor = self._shot(Piece("s", k))["place"] if self.sections else ""
                place = song_media.choose_place(beat, line_place, self.hello, anchor=anchor)
                layer = "front"
            else:
                place = song_media.choose_place(beat, line_place, self.hello)
                layer = "info"
            cue = song_media.build_cue(beat, asset, start=start, until=end, place=place, cue_id=cue_id, layer=layer)
            await self._tell(cue)
            log.info("%s: media %s (%s) on screen at %.1f-%.1fs", self.track["title"], cue_id, beat.kind, start, end)
        except asyncio.CancelledError:
            raise
        except Exception:
            log.exception("%s: media %s failed", self.track["title"], cue_id)
        finally:
            if not collect.done():
                collect.cancel()
            with contextlib.suppress(asyncio.CancelledError, Exception):
                await collect

    def _brief(self) -> dict:
        b = self.beats or {}
        return {**self.song, **({"concept": sheet} if (sheet := self.look.sheet()) else {}), **({"style": self.track["style"]} if self.track.get("style") else {}),
                **({"tempo": round(b["tempo"]), "seconds": round(b["duration"])} if b and self.whole else {})}

    def _silences(self) -> list[float]:
        """The moments, on the first beat of a bar, at which something has to happen because nobody sings and no section begins."""
        b = self.beats
        if not b or not self.heard.is_set():
            return []
        bars = [b["beats"][i] for i in b["downbeats"]] or [float(t) for t in range(0, int(b["duration"]), 2)]
        busy = sorted([(0.0, 0.0), *((self._appears(l["n"]), self._leaves(l["n"])) for l in self.lines), *((s["start"], s["start"]) for s in self.sections if s["start"] is not None),
                       (b["duration"] - 1, b["duration"])])
        out, last = [], 0.0
        for start, end in busy:
            while start - last > 1.5 * SILENT_S and (bar := next((t for t in bars if last + SILENT_S - 1.5 <= t < start - 3), None)):
                out.append(bar)
                last = bar
            last = max(last, end)
        return out

    async def _fill_silence(self) -> None:
        """While nobody sings she takes the stage: another stance, near or far, every few bars."""
        await self.heard.wait()
        await self.shown.wait()
        done = -1.0
        while self.beats and self.now() < self.beats["duration"]:
            for k, t in enumerate(self._silences()):
                if done < t and 0 < t - self.now() < 3:
                    done = t
                    await self._tell(f'<cue op="velody" id="velody" place="{STANCES[k % len(STANCES)]}" at="t:{t:.2f}"></cue>')
            await asyncio.sleep(0.5)

    # ------------------------------------------------------------------ time

    def now(self) -> float:
        return self.at + (time.monotonic() - self.since if self.since else 0)

    def clock(self, t: float, playing: bool) -> None:
        """What the page says. A jump back needs everything again that belongs there; a jump ahead just goes on."""
        back = t < self.now() - 1.5
        self.at, self.since = t, time.monotonic() if playing else None
        if back:
            for p in self.pieces.values():
                p.sent = False
                if p.plain:  # there is time now to write it properly
                    p.written, p.plain, p.work = False, False, None
        self.changed.set()

    def _due(self, key: tuple[str, int]) -> float:
        """When it has to be on the screen; never, as far as is known, when the voice has not come to it yet."""
        kind, n = key
        if kind == "s":
            start = self.sections[n]["start"]
            return math.inf if start is None else start
        return self._appears(n) if n in self.place else math.inf

    def _over(self, key: tuple[str, int]) -> float:
        kind, n = key
        if self._due(key) == math.inf:
            return math.inf
        return self.sections[n]["end"] or math.inf if kind == "s" else self._leaves(n)

    def _appears(self, n: int) -> float:
        """A line comes on before it is sung, but not while the last word of the one before it still has to be read."""
        i = self.place[n]
        t = self.lines[i]["t"]
        free = self.lines[i - 1]["chars"][-1] + 0.3 if i else 0.0
        return max(0.0, min(max(t - MORPH - 0.1, free), t - TIGHT))

    def _leaves(self, n: int) -> float:
        """It makes way for the next one; where that one stands elsewhere, not before its last word has been read."""
        i = self.place[n]
        end = self.lines[i]["end"] + 1.2
        if i + 1 == len(self.lines):
            return end
        after = self.lines[i + 1]["n"]
        way = self._appears(after)
        here, there = self._shot(Piece("l", n)), self._shot(Piece("l", after))
        if not there["grows"] and _apart(box(here["place"]), box(there["place"])):
            way = max(way, self.lines[i]["chars"][-1] + 0.45)
        return min(end, way)

    def _line(self, n: int) -> dict:
        return self.lines[self.place[n]] if n in self.place else {"n": n, "text": self.text[n]}

    # ------------------------------------------------------------------ keeping ahead

    def _keys(self) -> list[tuple[str, int]]:
        """Everything that will still be needed, in the order in which it has to be begun."""
        now = self.now()
        order = []
        for k, s in enumerate(self.sections):
            order += [("s", k), *(("l", n) for n in s["lines"])]
        if not order:
            order = [("l", l["n"]) for l in self.lines]
        needed = [key for key in order if self._over(key) > now and (self._due(key) < math.inf or not self.whole)]
        return sorted(needed, key=lambda key: self._due(key) - (WORLD_LEAD if key[0] == "s" else 0))

    async def _keep_ahead(self) -> None:
        while True:
            self.changed.clear()
            now = self.now()
            if self.session and self.whole and self.heard.is_set() and now > self.beats["duration"] - 0.5:
                return
            wait, ahead = 1.0, {"s": 0, "l": 0}
            busy = sum(1 for p in self.pieces.values() if p.work and not p.work.done())
            keys, words = self._keys(), self.text
            for key in keys:
                kind, n = key
                p = self.pieces.setdefault(key, Piece(*key))
                left = self._due(key) - now
                if self.session and not p.sent and self._settled(key):
                    if p.written:
                        await self._send(p)
                    elif p.before and left < 0.9 and (kind == "l" or not p.before.sent):  # what was there before he wished it otherwise
                        if kind == "l":  # a line has its moment; a world may still change later
                            if p.work:
                                p.work.cancel()
                            p = self.pieces[key] = p.before
                        if not (old := p.before or p).sent:
                            await self._send(old)
                    elif kind == "l" and left < 0.9:
                        if left > 0.45:
                            wait = left - 0.4
                        else:
                            await self._speak_plainly(p)
                    if words is not self.text:
                        break  # others have come meanwhile
                if kind == "l" and self.session and p.work and not p.written and not p.understudy and UNDERSTUDY_S < left < UNDERSTUDY_S + 4:
                    p.understudy = self.group.create_task(self._write_line(p, left, UNDERSTUDY))
                far = ahead[kind] >= (LINES_AHEAD if kind == "l" else WORLDS_AHEAD) and left > 2.5 * self.pace
                ahead[kind] += 1
                if far or p.work or p.written or busy >= HANDS_AT_ONCE or not self._can_begin(p, left):
                    continue
                if kind == "s" and self.session and self._over(key) - now < 8:
                    continue  # the next one is what counts
                if kind == "l" and self.session and left < SPRINTER_S:
                    continue  # it would come too late
                hand = (self.model if not self.session or left > 1.2 * self.pace else UNDERSTUDY if left > UNDERSTUDY_S + 1 else SPRINTER)
                p.work = self.group.create_task(self._write_line(p, left, hand) if kind == "l"
                                                else self._write_world(p, left - WORLD_LEAD, UNDERSTUDY if self.session and left < 2 * self.pace else self.model))
                busy += 1
            if words is self.text and self.heard.is_set() and self.directed.is_set() and all(self.pieces[k].written for k in keys[:5]):
                self.ready.set()
            with contextlib.suppress(TimeoutError):
                async with asyncio.timeout(wait):
                    await self.changed.wait()

    def _settled(self, key: tuple[str, int]) -> bool:
        """Whether its time is known. In a song that is still being sung, a line ends where the next one begins."""
        kind, n = key
        if kind == "l" and self.rough:  # not before it must be
            return self._due(key) - self.now() < 1.5
        if not self.heard.is_set() and not self.sung:
            return False
        return self._due(key) < math.inf and (kind == "s" or self.whole or self.place[n] + 1 < len(self.lines))

    def _can_begin(self, p: Piece, left: float) -> bool:
        """With its shot. Without one, from the idea alone, when the storyboard has none for it or would come to it too late."""
        if p.kind == "l" and self.session and left < 2 * UNDERSTUDY_S:
            return True  # the first lines of a song that nobody has prepared do not wait even for the curtain
        if p.kind == "s" and not self.sung and not self.heard.is_set():
            return False
        return self.directed.is_set() and (f"{p.kind}{p.index}" in self.shots or self.boarded or left < 2 * self.pace)

    # ------------------------------------------------------------------ the hands

    async def _read(self, name: str, prompt: str, rank: int, model: str) -> AsyncIterator[str]:
        if not self.session and not self.sung:
            rank = AHEAD  # nobody waits for it yet
        prompt = "\n\n".join(filter(None, (prompt, wishes.asked(self.wishes["looks"]), song_prompts.AT_ONCE)))
        system = song_prompts.MEDIA if name == "media" else system_text()  # with the rules of the stage it would begin to draw
        stream = Stream(f"{self.track['id'][-12:]}-{name}", model, prompt, "music", system=system, rank=rank)
        stream.dress = self.look.bare
        self.writing.add(stream)
        q = stream.subscribe()
        work = asyncio.create_task(stream.run())
        try:
            while (cue := await q.get()) is not None:
                yield cue
            if stream.error:
                raise Unwritten(stream.error)
        finally:
            self.writing.discard(stream)
            stream.stop.set()
            work.cancel()

    def _shot(self, p: Piece) -> dict:
        """The director's shot in numbers that can be relied on."""
        shot = self.shots.get(f"{p.kind}{p.index}", {})
        w, h = self.hello.get("w", 475), self.hello.get("h", 751)
        wide = w > h
        if p.kind == "s":
            b = box(shot.get("place")) or (0.3, 0.62, 0.4, 0.3)
            return {"brief": shot.get("brief", ""), "place": spot(b)}
        b = box(shot.get("place")) or (0.06, (0.08, 0.4, 0.22)[p.index % 3], 0.88, 0.34)
        bw, bh = max(b[2], 0.42 if wide else 0.78), max(b[3], 0.28 if wide else 0.17)
        if wide:  # there is always a room beside, above or below the words in which her body can be
            bw = min(bw, 0.74) if bh > 0.66 else bw
        else:
            bh = min(bh, 0.72)
        if (size := self.wishes["size"]) != 1:
            b = b[0] - bw * (size - 1) / 2, b[1] - bh * (size - 1) / 2
            bw, bh = min(bw * size, 0.74 if wide else 0.96), min(bh * size, 0.8 if wide else 0.6)
        foot = KOREAN[wide] + 0.027 if self.wishes["translation"] else 0.0
        b = min(max(0.0, b[0]), 1 - bw), min(max(0.0, b[1]), 1 - bh - foot), bw, bh
        voice = shot.get("voice") if shot.get("voice") in VOICES else VOICES[p.index % 4]
        i = self.place.get(p.index, p.index)
        before = self.pieces.get(("l", self.lines[i - 1]["n"] if self.lines and i else i - 1))
        grows = bool(shot.get("from")) and before is not None and bool(before.shot)
        return {"brief": shot.get("brief", ""), "place": spot(b), "voice": voice, "grows": grows,
                "id": before.shot["id"] if grows else f"l{p.index}", "px": f"{b[2] * w:.0f}x{b[3] * h:.0f} px"}

    def _told(self, kind: str, k: int) -> str:
        """What a neighbour does."""
        if k not in self.text if kind == "l" else not 0 <= k < len(self.sections):
            return "nothing"
        brief = self.shots.get(f"{kind}{k}", {}).get("brief", "not known yet")
        return f"{json.dumps(self.text[k], ensure_ascii=False)}, {brief}" if kind == "l" else brief

    async def _write_line(self, p: Piece, left: float, model: str) -> None:
        """One hand at one line; when an understudy writes it too, the line belongs to whoever is first."""
        t0, n, mine = time.monotonic(), p.index, False
        p.shot = p.shot or self._shot(p)
        section = next((f"in section {k}{song_prompts.measured(s)}" for k, s in enumerate(self.sections) if n in s["lines"]), "at the beginning")
        prompt = song_prompts.line_prompt(self._brief(), self.hello, self.scene, self.world, self._line(n), p.shot,
                                          self._told("l", n - 1), self._told("l", n + 1), section)
        async for cue in self._written(f"l{n}", prompt, left, model):
            if mine:  # what stands beside the words
                p.cues.append(cue)
                if p.sent:
                    await self._tell(self._dress(p, cue, 1))
                break
            if p.written:
                break
            if not _says(cue, self.text[n]):
                log.warning("line %d came back with other words: %s", n, words(cue)[:80])
                break
            mine, p.cues, p.written = True, [cue], True
            log.info("line %d is by %s", n, model)
            if model == self.model:
                self.pace += (time.monotonic() - t0 - self.pace) * 0.3
            self.changed.set()
        self._again(p)

    async def _write_world(self, p: Piece, left: float, model: str) -> None:
        p.shot, k, s = self._shot(p), p.index, self.sections[p.index]
        prompt = song_prompts.world_prompt(self._brief(), self.hello, self.scene, self.world, k, s, p.shot, self._told("s", k - 1),
                                           self._told("s", k + 1), " / ".join(self.text[n] for n in s["lines"]))
        made, worlds, worded = [], 0, False
        async for cue in self._written(f"s{k}", prompt, left, model):
            op = attr(cue, "op")
            if op == "scene" and any(attr(cue, light) for light in ("palette", "ink", "bg", "camera")) and attr(cue, "id") != "world":
                if words(cue):
                    cue = re.match(r"\s*<cue\b[^>]*>", cue)[0] + "</cue>"  # only its light: what stands in it would be drawn, too
            elif op != "velody":  # whatever else it sends, and under whatever name, is the world, and there is one
                if len(re.findall(r"[^\W\d_]", words(cue))) > 1:  # it would stand under every line of the section
                    log.warning("s%d: a world with words is left out: %s", k, words(cue)[:80])
                    worded = True
                    continue
                if worlds or op not in (None, "add", "scene"):
                    continue
                worlds = 1
                for key, value in (("id", "world"), ("op", "add"), ("layer", "back"), ("place", "full")):
                    cue = with_attr(cue, key, value)
            made.append(cue)
        p.cues, p.written = made, bool(made) and not (worded and not worlds and p.tries < 1)
        if made and p.before:  # the light is another than the coming lines were dressed for
            for q in self._coming():
                if q.kind == "l" and self._appears(q.index) > self.now() + 0.3:
                    self._again_to_page(q)
        self._again(p)

    async def _written(self, name: str, prompt: str, left: float, model: str) -> AsyncIterator[str]:
        t0, n = time.monotonic(), 0
        try:
            async for cue in self._read(name, prompt, RICHER if self.session and left > 25 else HANDS, model):
                n += 1
                yield cue
        except Unwritten as why:
            log.warning("%s was not written: %s", name, why)
        log.info("%s: %d cues in %.1fs, begun %.0fs ahead, %s", name, n, time.monotonic() - t0, left, model)

    def _again(self, p: Piece) -> None:
        """What did not come is tried once more while there is time."""
        if not p.written and p.tries < 1:
            p.work, p.tries = None, p.tries + 1
        self.changed.set()

    # ------------------------------------------------------------------ the page

    def _dress(self, p: Piece, cue: str, n: int = 0) -> str:
        """The cue with the things the model does not decide: when, for which line, under which name."""
        cue = re.sub(rf"#{re.escape(attr(cue, 'id') or '-')}(?![\w-])", ":scope", cue)  # its own name in its style
        if p.kind == "s":
            start = self.sections[p.index]["start"]
            if attr(cue, "op") == "velody":
                there = next((l["n"] for l in self.lines if self._appears(l["n"]) < start < self._leaves(l["n"])), None)
                if there is not None and (home := box(attr(cue, "place"))):  # a line stands across the change
                    cue = with_attr(cue, "place", spot(self._beside(home, box(self._shot(Piece("l", there))["place"]))))
            return with_attr(cue, "at", "now" if start <= self.now() else f"t:{start:.2f}")
        i = p.index
        p.at = p.at or f"t:{self._appears(i):.2f}"  # the page knows a cue that comes again by its name and this
        cue = with_attr(with_attr(cue, "at", p.at), "until", f"t:{self._leaves(i):.2f}")
        if n:
            return with_attr(cue, "id", f"l{i}-x")
        if type_direction.is_typed(cue):  # words that are bodies: they grow out of each other by themselves, so every line has a name of its own
            for name, value in (("id", f"l{i}"), ("line", str(self.place[i])), ("place", p.shot["place"]), *([("color", self.wishes["color"])] if self.wishes["color"] else [])):
                cue = with_attr(cue, name, value)
            after = self.lines[self.place[i] + 1]["t"] if self.place[i] + 1 < len(self.lines) else math.inf
            return with_attr(cue, "out", "still clear:1") if after - self._leaves(i) < ROOM else cue  # two lines are never seen at once
        for name, value in (("id", p.shot["id"]), ("line", str(self.place[i])), ("layer", "text"), ("place", p.shot["place"]), ("out", "0.25s")):
            cue = with_attr(cue, name, value)
        if i in self.korean:  # close above it
            side = next((word for word in (attr(cue, "align") or "").split() if word in ("left", "right")), "")
            cue = with_attr(cue, "align", f"{side} {'bottom' if self._below(p)[1] > box(p.shot['place'])[1] else 'top'}".strip())
        cue = _readable(cue, *self._light_at(i)[1:])
        if color := self.wishes["color"]:
            cue = cue.replace("<style>", f"<style>.u{{color:{color}!important;-webkit-text-fill-color:{color}!important}}", 1)
        return cue if attr(cue, "split") in ("words", "chars") else with_attr(cue, "split", "words")

    def _light_at(self, n: int) -> tuple[int, str, list[str]]:
        """The section in which a line is sung, and the ink and the palette that are up there."""
        k = next((k for k, s in enumerate(self.sections) if n in s["lines"]), 0)
        scenes = [self.scene, *(c for (kind, i), q in sorted(self.pieces.items()) if kind == "s" and i <= k for c in q.cues if attr(c, "op") == "scene")]
        ink = next((v for c in reversed(scenes) if _light(v := attr(c, "ink")) is not None), "#ffffff")
        colors = next((v for c in reversed(scenes) if (v := [x for x in (attr(c, "palette") or "").split() if _light(x) is not None])), [])
        return k, ink, colors

    def _shade(self, p: Piece) -> str:
        """The world gives way behind the words: a soft shade of the scene's own colour that is furthest from its ink."""
        n = p.index
        k, ink, colors = self._light_at(n)
        dark = _light(ink) > 0.4
        color = min(colors, key=lambda c: _light(c) if dark else -_light(c), default="#000000")
        world = self.pieces.get(("s", k))
        deep = 0.62 if any("data-material" in c for c in (world.cues if world and world.sent else [self.opening])) else 0.3  # a drawn world is calm by itself, a painting is not
        _, y, _, h = self._room(p)
        top, foot = max(0.0, y - 0.16), min(1.0, y + h + 0.16)  # from side to side: whatever ends beside the words is a stain
        stops = "".join(f'<stop offset="{at}" stop-opacity="{deep * k:.2f}"/>' for at, k in ((0, 0), (0.12, 0.2), (0.3, 0.82), (0.5, 1), (0.7, 0.82), (0.88, 0.2), (1, 0)))
        return (f'<cue id="shade" layer="art" place="{spot((0.0, top, 1.0, foot - top))}" at="{p.at or f"t:{self._appears(n):.2f}"}" until="t:{self._leaves(n):.2f}" out="0.4s">'
                f'<style>stop{{stop-color:color-mix(in oklab,{color} 70%,{"#000" if dark else "#fff"})}}</style>'
                f'<svg viewBox="0 0 100 100" preserveAspectRatio="none"><defs><linearGradient id="g" x2="0" y2="1">{stops}</linearGradient></defs>'
                '<rect width="100" height="100" fill="url(#g)"/></svg></cue>')

    def _step_aside(self, p: Piece) -> str:
        """Velody never stands behind the words: for every line she moves to where it leaves her room, as near to her own place
        in this section as she can stay."""
        k = next((k for k, s in enumerate(self.sections) if p.index in s["lines"]), 0)
        home = self._beside(box(self._shot(Piece("s", k))["place"]), self._room(p))
        at = self._appears(p.index)
        start = self.sections[k]["start"] if self.sections else None
        if start is not None and abs(at - start) < 0.3:
            at = start + 0.01  # after the section has placed her
        return f'<cue op="velody" id="velody" place="{spot(home)}" at="t:{at:.2f}"></cue>'

    def _beside(self, home, line):
        """Her place, or the one nearest to it that keeps a little distance from the words."""
        x0, y0, x1, y1 = max(0.0, line[0] - 0.03), max(0.0, line[1] - 0.03), min(1.0, line[0] + line[2] + 0.03), min(1.0, line[1] + line[3] + 0.03)
        if _apart(home, (x0, y0, x1 - x0, y1 - y0)):
            return home
        bx, by, bw, bh = home
        wide, high = self.hello.get("w", 475), self.hello.get("h", 751)
        best = None
        for rx, ry, rw, rh in ((0.0, 0.0, 1.0, y0), (0.0, y1, 1.0, 1 - y1), (0.0, 0.0, x0, 1.0), (x1, 0.0, 1 - x1, 1.0)):
            if rw <= 0 or rh <= 0:
                continue
            size = min(1.0, rw / bw, rh / bh)
            nw, nh = bw * size, bh * size
            nx = min(max(bx + (bw - nw) / 2, rx), rx + rw - nw)
            ny = min(max(by + (bh - nh) / 2, ry), ry + rh - nh)
            way = math.hypot((nx + nw / 2 - bx - bw / 2) * wide, (ny + nh / 2 - by - bh / 2) * high) / max(wide, high)
            if best is None or size - way * 0.5 > best[0]:
                best = size - way * 0.5, (nx, ny, nw, nh)
        return best[1]

    async def _send(self, p: Piece) -> None:
        p.sent, out = True, []
        if p.kind == "l":
            if self.titled:  # it may have come before the words were timed: no line is ever sung under it
                self.titled = False
                out.append(f'<cue op="remove" id="lead" at="t:{self._appears(self.lines[0]["n"]):.2f}"></cue>')
            out += [self._step_aside(p), self._shade(p)]
        out += [self._dress(p, cue, n) for n, cue in enumerate(p.cues)]
        if p.kind == "l" and p.index in self.korean:
            out.append(self._korean_cue(p, self.korean[p.index]))
        await self._tell_all(out)  # all of it is ready before the first is told: other words may come at any moment

    async def _speak_plainly(self, p: Piece) -> None:
        """Its own form is not ready: the words come back as they were sung before, or stand in the voice that the director gave them."""
        for hand in (p.work, p.understudy):  # too late now; its place at the provider is needed
            if hand:
                hand.cancel()
        p.shot = p.shot or self._shot(p)
        text = self.text[p.index]
        sung = [q for (kind, n), q in self.pieces.items() if kind == "l" and q.written and not q.plain and self.text[n] == text]
        p.cues = [sung[-1].cues[0]] if sung else [self._by_rule(p.index)]
        p.written = p.plain = True
        await self._send(p)

    def _by_rule(self, n: int) -> str:
        """A line as the letters of this song behave, when nobody has staged it."""
        k = next((k for k, s in enumerate(self.sections) if n in s["lines"]), 0)
        return type_direction.plain(n, self.text[n], self.look.sheet(), self.sections[k]["energy"] if self.sections else None,
                                    before=self.text.get(n - 1, ""), song=self.text, section=k)

    async def _tell(self, cue: str) -> None:
        if self.session:
            if type_direction.is_typed(cue):
                cue, shapes = await asyncio.to_thread(type_direction.ready, cue)
                if shapes:  # they go first
                    await self.session.send(shapes)
            if attr(cue, "op") != "remove":
                self.session.screen[attr(cue, "id") or "part"] = outline(cue)
            await self.session.send({"type": "cue", "stream": "song", "seq": 0, "xml": cue})

    async def _tell_title(self) -> None:
        """The title bows out as the singing begins, or when it has been seen."""
        if self.lead and self.now() < 6:
            first = self._appears(self.lines[0]["n"]) if self.lines else 12.0
            if first > self.now() + 1.5:
                await self._tell(with_attr(self.lead, "until", f"t:{min(first, 14.0):.2f}"))
                self.titled = True

    async def _choreograph(self) -> None:
        """Which dances suit the song, and its signature move. The page makes the choreography from it, and has one without it."""
        await self.heard.wait()
        await self.concept.known.wait()
        if self.sections:
            self.dance = await choreo.plan(self.track, self.sections, self.text, self.concept.sheet, self.beats)
            await self._tell_dance()

    async def _learn_dance(self) -> None:
        """The point choreography that people know this song for, from a video of it (point_dance.py). Nothing of the song waits for this."""
        if self.sung or not self.track.get("video"):
            return  # nobody has danced it yet

        async def heard() -> point_dance.Song:
            await self.measured.wait()
            with contextlib.suppress(TimeoutError):
                await asyncio.wait_for(asyncio.gather(self.heard.wait(), self.tasted.wait()), HEARD_S)
            if not point_dance.is_danced(self.track, self.concept.sheet):
                raise point_dance.Unlearned("it is no dance song", 0)
            path = self.track.get("path") or await asyncio.to_thread(music.prepare, self.track["id"])
            return point_dance.Song(Path(path), self.beats, self.lines)
        try:
            async for point in point_dance.of(self.track, heard, lambda: self.session is not None):
                self.point = point
                await self._tell_dance()
        except point_dance.Unlearned as why:
            log.info("%s: no point choreography: %s", self.track["title"], why)

    async def _tell_dance(self) -> None:
        """What she dances. Every dance song has a point: the real one, or until it is known (or if nobody shows it) one made for this song."""
        plan = self.dance
        if point_dance.is_danced(self.track, self.concept.sheet):
            plan = {**plan, "point": self.point or plan.get("point") or choreo.made(self.track, plan)}
        else:
            plan = {**plan, "point": None}
        if self.session:
            told = plan["point"] and (plan["point"]["kind"], plan["point"]["name"])
            if told != self.pointed:
                self.pointed = told
                log.info("%s: point choreography: %s", self.track["title"], f"{told[0]}, {told[1]}" if told else "none")
            await self.session.send({"type": "dance", "id": self.track["id"], "plan": plan})

    async def _tell_music(self) -> None:
        if self.session:
            beats = self.beats or songs.unheard(self.track, [])["beats"]  # its measurements follow in a moment
            await self.session.send({"type": "data", "key": "music", "value": {
                "id": self.track["id"], **self.song, "tempo": beats["tempo"], "duration": beats["duration"],
                "url": self.track["url"], "beats": beats, "lyrics": self.lines, **({"taste": self.track["taste"]} if "taste" in self.track else {})}})

    async def go_on_stage(self, session) -> None:
        """From here on the page's clock runs, and everything that is ready is on its way to it."""
        self.hello = session.hello or self.hello
        session.screen.clear()
        for stream in self.writing:
            stream.rank = HANDS
        models.promoted()
        self.seen.set()
        self.session = session  # the music stands still until the page says that it plays
        if (wanted := wishes.of(session.device)) != self.wishes:
            self.wish(wanted)
        await session.send({"type": "moment"})
        await self._tell_dance()
        await self._tell_music()
        await session.send({"type": "stream", "id": "song", "state": "start", "model": self.model})
        if self.scene:
            await self._tell(self.scene)
        else:
            await self._tell('<cue op="velody" id="velody" place="0.2 0.24 0.6 0.5" mood="dance" shape="0.7"></cue>')
        await self._tell_title()
        await session.send({"type": "play"})
        self.shown.set()
        self.changed.set()
        await self.task
        await session.send({"type": "stream", "id": "song", "state": "end"})


def _light(color: str | None) -> float | None:
    """Relative luminance of a hex colour; None for anything else."""
    if not color or not re.fullmatch(r"#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{6})", color):
        return None
    h = color[1:] if len(color) == 7 else "".join(c * 2 for c in color[1:])
    return sum(k * (int(h[i: i + 2], 16) / 255) ** 2.2 for k, i in ((0.2126, 0), (0.7152, 2), (0.0722, 4)))


def _relit(scene: str, sheet: dict[str, str]) -> str:
    """A scene that was made before the colours of its song were known, in those colours. No words stand in it yet, so its ink may change too."""
    colors = sheet.get("PALETTE", "").split()
    if not colors or len(set(colors) & set((attr(scene, "palette") or "").split())) > 2:
        return scene
    ink, ground = sheet["INK"], colors[0]
    if abs(_light(ink) - _light(ground)) < 0.35:
        ground = max(colors, key=lambda c: abs(_light(c) - _light(ink)))
        ink = ink if abs(_light(ink) - _light(ground)) > 0.35 else "#ffffff" if _light(ground) < 0.4 else "#0b0b0d"
    bg = f"linear-gradient(170deg,{ground},color-mix(in oklab,{ground} 88%,{colors[1]}))"
    for name, value in (("palette", " ".join(colors)), ("ink", ink), ("bg", bg)):
        scene = with_attr(scene, name, value)
    return _lettered(scene, ink, colors)


def _lettered(css: str, ink: str, colors: list[str]) -> str:
    """Letters in a colour that would drown in the ground get the ink instead."""
    def letters(m: re.Match) -> str:
        named = re.match(r"var\(--c([1-5])", m[2])
        value = _light(colors[int(named[1]) - 1] if named and int(named[1]) <= len(colors) else m[2].strip())
        drowned = value is not None and (value < 0.16 if _light(ink) > 0.4 else value > 0.4)
        return f"{m[1]}var(--ink)" if drowned else m[0]
    return re.sub(r"((?<![-\w])color\s*:\s*)([^;}!]+)", letters, css)


def _readable(cue: str, ink: str, colors: list[str]) -> str:
    """What a line may look like has one limit, that it can be read: its smallest words are at least a third of its largest, its
    letters differ from the ground in lightness, and a word that is being sung is there. The stage makes the units; where a model wrote them itself, its own would never light up."""
    style, body = re.split(r"(?i)(?<=</style>)", cue, maxsplit=1) if re.search(r"(?i)</style>", cue) else ("", cue)
    body = re.sub(r'class="([^"]*)"', lambda m: f'class="{" ".join(c for c in m[1].split() if c not in ("u", "on"))}"', body)
    style = re.sub(r"(font-size\s*:\s*)(\d*\.?\d+)em", lambda m: f"{m[1]}{min(max(float(m[2]), 0.8), 2.4):g}em", style)
    style = re.sub(r"([^{}]+)\{([^{}]*background-clip\s*:\s*text[^{}]*)\}", _solid, style)
    style = re.sub(r"margin-(left|right)\s*:\s*-[^;}]+", r"margin-\1:0", style)  # evens out letter-spacing, but hides from the stage how wide it is
    if not re.search(r"background(-color|-image)?\s*:", style):  # else the words bring a ground of their own
        style = _lettered(style, ink, colors)
    head = re.match(r"<[^>]*>", style or body)[0]
    rest = (style or body)[len(head):] + (body if style else "")
    return f"{head}<style>.is-in .u.on{{opacity:1!important}}{_struck(style)}</style>{rest}"


def _solid(rule: re.Match) -> str:
    """A gradient in the letters shows only on the units themselves; anywhere above them it would leave the words transparent."""
    if re.search(r"\.u(?![\w-])[^\s]*\s*$", rule[1]):
        return rule[0]
    kept = [d for d in rule[2].split(";") if not re.match(r"\s*(background|-webkit-background|-webkit-text-fill|color\s*:\s*transparent)", d)]
    return f"{rule[1]}{{{';'.join(kept)}}}"


def _struck(css: str) -> str:
    """For every pose in which words wait, the plain one they strike into; whatever the model wrote for that itself comes later and wins."""
    out = []
    for selectors, body in re.findall(r"([^{}]+)\{([^{}]*)\}", re.sub(r"(?s)/\*.*?\*/|</?style[^>]*>", "", css)):
        poses = set(re.findall(r"(?:^|[;\s])(transform|scale|rotate|translate|clip-path|filter)\s*:", body))
        waiting = [s.strip() for s in selectors.split(",") if re.search(r"\.u(:[\w-]+(\([^)]*\))?)*\s*$", s) and ".on" not in s]
        if poses and waiting:
            struck = ",".join(re.sub(r"[.]u(?=[^.]*$)", ".u.on", s) for s in waiting)
            out.append(f"{struck}{{{';'.join(f'{p}:none' for p in sorted(poses))}}}")
    return "".join(out)


def _apart(a, b) -> bool:
    return min(a[0] + a[2], b[0] + b[2]) - max(a[0], b[0]) < 0.02 or min(a[1] + a[3], b[1] + b[3]) - max(a[1], b[1]) < 0.02


def _says(cue: str, text: str) -> bool:
    """Whether a cue contains exactly the words of the line, however it cuts them."""
    tight = functools.partial(re.sub, r"[\s\W]", "")
    return tight(html.unescape(words(cue))) == tight(text)


# ------------------------------------------------------------------ what others call

_known: dict[str, Performance] = {}  # by track: prepared, or on a stage


def _performance(track: dict, hello: dict, model: str) -> Performance:
    p = _known.get(track["id"])
    if p and p.session is None and p.model != model:  # another model has been chosen since it was prepared
        _forget(p)
        p = None
    if p is None or p.task.done() or p.session:
        p = _known[track["id"]] = Performance(track, hello, model)
    elif not track.get("lyrics_late"):
        late_lyrics(track)
    waiting = [n for n, q in _known.items() if q.session is None and q is not p]
    for name in waiting[:-1]:
        _known.pop(name).task.cancel()
    return p


def late_lyrics(track: dict) -> None:
    """The words of a song that was sent without them. Whatever is not performed any more does not need them."""
    if p := _known.get(track["id"]):
        p.take(track)


def wish(session, translation: bool | None, text: str | None) -> None:
    """What he asks of the songs, by itself or in his own words; it holds until he takes it back."""
    wanted = wishes.add(session.device, translation, text)
    log.info("he wishes: %s", json.dumps(wanted, ensure_ascii=False))
    for p in _known.values():
        if not p.task.done() and (p.session is session or p.session is None and p.hello.get("device", session.device) == session.device):
            p.wish(wanted, text)


def _forget(p: Performance) -> None:
    p.task.cancel()
    if _known.get(p.track["id"]) is p:
        del _known[p.track["id"]]


async def prepare(hello: dict, track: dict, model: str) -> None:
    """Gets a song ready to be performed at once: heard, directed, its beginning written."""
    p = _performance(track, hello, model)
    try:
        await p.ready.wait()
    except asyncio.CancelledError:
        if p.session is None:
            _forget(p)
        raise


async def perform(session, track: dict, model: str) -> None:
    """Performs a track on a session's screen until it ends or this is cancelled."""
    await _stage(session, _performance(track, session.hello, model))


async def _stage(session, p: Performance) -> None:
    try:
        await p.go_on_stage(session)
    finally:
        _forget(p)


def performs(session, track_id: str) -> bool:
    p = _known.get(track_id)
    return p is not None and p.session is session


def clock(session, msg: dict) -> None:
    """Where the page is in the song: {"id", "t", "playing"}."""
    if performs(session, msg.get("id")):
        _known[msg["id"]].clock(float(msg["t"]), bool(msg["playing"]))


def _hush(session) -> None:
    """Ends every answer that is still being drawn: whatever came of it now would stand over the song."""
    for answer in session.answers:
        answer.stop.set()
        answer.task.cancel()
    session.answers = []


async def sing(session, wish: str, model: str) -> None:
    """Writes, sings and performs a new song. It is directed while it is being sung, and begins long before its end is. He may ask
    for other things meanwhile: they are on the screen until the song is ready and they are drawn."""
    asked = list(session.answers)
    with contextlib.suppress(OSError):
        await songs.ear.wake()  # it takes as long to get ready as the song to be written
    song = await asyncio.to_thread(songs.write_song, wish, model)
    track = songs.new_track(song)
    p = _performance({**track, "style": song["style"], "_sung": songs.sing(song, track)}, session.hello, model)
    try:
        if session.answers == asked:
            _hush(session)
            await session.answer("overture", wish, {
                "your_new_song": {"title": song["title"], "style": song["style"], "first_lines": [l["text"] for l in track["lyrics"][:4]]},
                "moment": "You have just written this song and are about to sing it. It begins in a few seconds."}, model, "music")
        await p.heard.wait()
        if not p.beats:
            raise RuntimeError(f"{song['title']} was not sung")
        with contextlib.suppress(TimeoutError):
            await asyncio.wait_for(p.ready.wait(), CURTAIN_S)
        while drawn := [a.task for a in session.answers if a.id != "overture" and not a.task.done()]:
            await asyncio.wait(drawn)
        session.leave()
        session.play = asyncio.current_task()  # from here on another question ends it
        await session.tell({"type": "song", "device": session.device, "track": {
            **track, "lyrics": [{"t_ms": round(l["t"] * 1000), "text": l["text"]} for l in p.lines]}})
    except BaseException:
        _forget(p)
        raise
    await _stage(session, p)
