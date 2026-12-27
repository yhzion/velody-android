"""A song performed with the whole screen, as one take through one space.

First the song is heard. From its measurements, its words and the sheet of its world comes a description of the space (song_space.py): at once by
rule, and then, while the song is prepared or already playing, by a model. The page lays the camera's way through it (web/take.js), builds it and
finds a place for every line; so there is nothing to be sent in time: all lines go to the page as soon as they are known. What is described later
begins ahead of the camera. The clock is the page's.

The scenery and the words are reconsidered at each play. Saved words are checked against the recording. Only an approved edition of that recording
adds a group; the individual choreography is still prepared in case the stage has no room for it."""
from __future__ import annotations

import asyncio
import contextlib
import functools
import hashlib
import html
import json
import logging
import time
from collections import deque
from pathlib import Path

import choreo
import editions
import music
import point_dance
import sing_along
import song_concept
import song_space
import songs
import taste
import type_direction
import wishes
from cues import attr, with_attr

log = logging.getLogger("performance")
PAST: deque[str] = deque(maxlen=6)  # the journeys of the last songs in a few words, so that the next one is another
AHEAD_S = 14.0  # what the camera reaches sooner stays as it is: the page has it built already
HEARD_S = 12.0  # so long the learning of a dance waits for the words and the style of a song
CURTAIN_S = 6.0  # a new song that can be played waits so long at most for its first lines
TITLE_S = 4.0  # so much time before the first line is enough to read the title
TITLE = -1  # its number among the lines
PIECE = 1 << 18  # characters of a message with a part of a group's package: each has its own time to get through a slow line


def _troupe(track: dict) -> tuple[str, list[dict]]:
    """The group that was approved for this very recording: its mark, and the messages that bring its package. Nothing for any other song: she dances it alone.
    What is sent comes from the ledger alone, whatever else the track says."""
    package = editions.playable(track)
    if package is None:
        return "", []
    text = json.dumps(package, ensure_ascii=False, separators=(",", ":"))
    mark = hashlib.sha1(text.encode()).hexdigest()[:16]
    pieces = [text[i:i + PIECE] for i in range(0, len(text), PIECE)]
    return mark, [{"type": "data", "key": f"troupe {n}", "value": {"mark": mark, "n": n, "of": len(pieces), "text": piece}} for n, piece in enumerate(pieces)]


class Performance:
    troupe = ""  # the mark of the group that dances this play; decided when it goes on stage, and the same until its end

    def __init__(self, track: dict, hello: dict, model: str):
        self.track, self.hello, self.model = track, hello, model
        self.song = {k: track[k] for k in ("title", "artist") if track.get(k)}
        self.session = None
        self.wishes = wishes.of(hello.get("device", ""))
        self.moment = 0  # the number of its screen: what is still on its way when that is over reaches nobody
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
        self.scenes: list[dict] = []  # of the take, as the page has them or will get them
        self.told: dict[str, str] = {}  # name -> the line as the page has it
        self.telling = asyncio.Lock()
        self.listening: asyncio.Task | None = None
        self.describing: asyncio.Task | None = None
        self.inviting: asyncio.Task | None = None
        self.measured = asyncio.Event()  # beats and sections are there
        self.heard = asyncio.Event()
        self.ready = asyncio.Event()  # the beginning can be performed
        self.at, self.since = 0.0, None  # the page's clock: position, and when it was there; None while it stands still
        self.dance = choreo.by_rule(track)  # what she dances until somebody has thought about it
        self.point: dict | None = None  # the real point choreography, once it is known
        self.pointed: dict | bool = False  # what the page was last told of all that
        self.along: dict | None = None  # the moment in which she wants him to sing
        self.invited: dict | None = None  # ... as the gateway knows it
        self.tasted = asyncio.Event()
        self.look = song_concept.Look(track, model, self.wishes["looks"])  # the hand of this play, and with it
        self.concept = self.look.concept  # the world that the song has for those who know it, found meanwhile
        self.task = asyncio.create_task(self._run())

    # ------------------------------------------------------------------ the course of it

    async def _run(self) -> None:
        try:
            async with asyncio.TaskGroup() as self.group:
                self.listening = self.group.create_task(self._listen())
                beside = [self.group.create_task(work) for work in (self._taste(), self._choreograph(), self._learn_dance(), self._color(), self._sleeve())]
                while not (self.session and self.whole and self.heard.is_set() and self.now() > self.beats["duration"] - 0.5):
                    await asyncio.sleep(0.5)
                for task in filter(None, (*beside, self.describing, self.inviting, self.translating)):
                    task.cancel()
        except* Exception as group:
            log.exception("performance of %s failed", self.track["title"], exc_info=group)
        finally:
            for wait in (self.heard, self.ready):
                wait.set()

    async def _listen(self) -> None:
        if self.sung:
            self._divide()
        known = [{"text": l["text"], "t": l["t_ms"] / 1000} for l in self.track.get("lyrics") or [] if l.get("t_ms") is not None]
        if known and not self.sung and len(known) == len(self.text):  # near enough to begin with the first lines at once
            self.lines, self.rough = songs.unheard(self.track, known)["lines"], True
            self.place = {l["n"]: i for i, l in enumerate(self.lines)}
            await self._changed()
        async for part in self.sung or songs.hear(self.track):
            self.learn(part)
            await self._changed()

    async def _taste(self) -> None:
        """What kind of music it is (taste.py), as soon as it can be heard. Nothing of the song waits for this."""
        if self.sung:
            await self.measured.wait()
        async for told in taste.of(self.track, self._measured, self.listening if self.sung else None):
            self.track["taste"] = told
            if self.session:
                await self._send({"type": "data", "key": "taste", "value": {"id": self.track["id"], **told}})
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
            self.heard.set()

    async def _changed(self) -> None:
        """Whatever has become known goes to the page, and the space is described for it."""
        self._divide()
        self._lay()
        if self.heard.is_set() and self.whole and not self.describing:
            self.describing = self.group.create_task(self._describe())
        if self.heard.is_set() and self.whole and self.lines and not self.inviting:
            self.inviting = self.group.create_task(self._invite())
        self._translate()
        await self._tell_all()
        if self.heard.is_set():
            self.ready.set()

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
        self.lines, self.place, self.korean, self.along = [], {}, {}, None
        for task in filter(None, (self.describing, self.inviting, self.translating)):
            task.cancel()
        self.describing = self.inviting = self.translating = None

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

    # ------------------------------------------------------------------ the space

    def _parts(self) -> list[dict]:
        """The scenes of the take as the song divides itself; before anything is measured, one for every half minute."""
        sections = self.sections
        if not any(s["start"] is not None for s in sections):
            b = songs.unheard(self.track, [])["beats"]
            sections = [{"start": a, "end": z, "energy": None, "lines": [l["n"] for l in self.lines if a - 0.6 <= l["t"] < z - 0.6]} for a, z in zip(b["sections"], [*b["sections"][1:], b["duration"]])]
        return song_space.scenes_of(sections, self.text, self.lines)

    def _colours(self) -> tuple[str, list[str]]:
        return song_space.colours(self.concept.sheet, hashlib.sha1(f"{self.track.get('title')}{self.track.get('artist')}".encode()).digest())

    def _lay(self, journey: dict | None = None, made: dict[int, dict] | None = None) -> None:
        """The scenes from now on: those that somebody has described, and by rule what nobody has. What has been seen or is built already stays."""
        if not made and self.describing and any(s["told"] for s in self.scenes):
            return  # what a model has written holds until one writes anew
        parts = self._parts()
        rule, plans = song_space.by_rule(self.track, parts, self.concept.sheet, self.look.genre(), self.text)
        kept = [s for s in self.scenes if s["t"] < self.now() + AHEAD_S] if self.session else []
        coming = [k for k, s in enumerate(parts) if not kept or s["t"] > kept[-1]["t"] + 1]
        self.scenes = song_space.chain(kept, [(parts[k], (journey or rule)["scenes"][k], (made or {}).get(k, plans[k])) for k in coming])

    def _next(self, parts: list[dict]) -> int:
        """The first scene that can still be another."""
        return next((k for k, s in enumerate(parts) if s["t"] >= self.now() + AHEAD_S), len(parts)) if self.session else 0

    async def _describe(self) -> None:
        """A model describes the whole journey and then its scenes. On the stage it enters in two steps: as soon as the next two scenes are there, and with all of them."""
        t0 = time.monotonic()
        await self.concept.known.wait()
        parts = self._parts()
        try:
            seen = None if self.sung else await asyncio.to_thread(song_concept.course, self.track, parts, self._colours()[1], self.model, self.concept.found)
        except Exception as why:  # noqa: BLE001  the journey goes without the course of the video
            log.warning("%s: its video was not seen: %s", self.track["title"], str(why)[:160])
            seen = None
        first = self._next(parts)
        about = f'The song: {json.dumps(self.song, ensure_ascii=False)}, {round(self.beats["tempo"])} BPM, {self.beats["duration"]:.0f} s'
        ink, palette = self._colours()
        journey, made, entered = None, {}, False
        async for journey, made in song_space.described(about, parts, self.text, self.look.sheet(), ink, palette, seen=seen, past=list(PAST), wishes=wishes.asked(self.wishes["looks"]), model=self.model, first=first):
            k = self._next(parts)
            if self.session and not entered and {k, k + 1} & set(range(len(parts))) <= made.keys():
                entered = True
                self._lay(journey, made)
                await self._tell_all()
        if not made:
            log.warning("%s: nobody has described it, it is staged by rule", self.track["title"])
            return
        self._lay(journey, made)
        log.info("%s: described in %.1fs, %d of %d scenes from %d on: %s", self.track["title"], time.monotonic() - t0, len(made), len(parts), first, journey.get("rule", "")[:200])
        PAST.append(f"{journey.get('rule', '')} {journey.get('world', '')}"[:400])
        await self._tell_all()

    async def _color(self) -> None:
        """The colours and the hand of the song, as soon as they are known: what is not built yet stands in them, also without a sheet."""
        await self.concept.seen.wait()
        if self.scenes:
            self._lay()
            await self._tell_all()

    # ------------------------------------------------------------------ what he wishes meanwhile

    def wish(self, wanted: dict) -> None:
        """What he wants otherwise: words change where they stand, the space from where the camera will be in a moment."""
        old, self.wishes = self.wishes, wanted
        if self.listening is None:  # it has not begun
            return
        if wanted["translation"] != old["translation"]:
            if self.translating:
                self.translating.cancel()
                self.translating = None
            self.korean = {}
            self._translate()
        self.look.restyle(wanted["looks"])
        if self.away():
            self.along = None  # nobody is there to ask him to sing, or nothing to sing from
        if wanted["looks"] != old["looks"] and self.describing:
            self.describing.cancel()
            self.describing = self.group.create_task(self._describe())
        self.group.create_task(self._tell_all())

    def _translate(self) -> None:
        if self.wishes["translation"] and self.text and not self.translating:
            self.translating = self.group.create_task(self._write_korean())

    async def _write_korean(self) -> None:
        now = self.now() if self.session else 0
        start = next((l["n"] for l in self.lines if l["end"] > now + 1), 0)
        try:
            async for n, korean in wishes.translate(self.track, self.song, self.text, start):
                self.korean[n] = korean
                await self._tell_all()
        except Exception:  # noqa: BLE001 - the song goes on without
            log.exception("%s: no Korean lines", self.track["title"])

    # ------------------------------------------------------------------ time

    def now(self) -> float:
        return self.at + (time.monotonic() - self.since if self.since else 0)

    def clock(self, t: float, playing: bool) -> None:
        """What the page says."""
        self.at, self.since = t, time.monotonic() if playing else None

    # ------------------------------------------------------------------ the page

    def _cues(self) -> dict[str, str]:
        """Every line that is sung, with its Korean, and the title where there is time for it: name -> cue."""
        sheet, color = self.look.sheet(), self.wishes["color"]
        acts = {int(n): l["act"] for s in self.scenes for n, l in s["lines"].items() if "act" in l}
        if self.along:  # what he is to read stands still
            acts = {n: act for n, act in acts.items() if n not in self.place or not self.along["from"] - 1 < self.lines[self.place[n]]["t"] < self.along["till"]}
        turns = {t["n"]: t for t in self.along["turns"]} if self.along else {}
        loud = {n: s["energy"] for s in self.sections for n in s["lines"]}
        out = {}
        for n in self.place:
            cue = type_direction.verse(n, self.text[n], sheet, loud.get(n), act=acts.get(n), song=self.text)
            if n in turns:
                cue = sing_along.asked(cue, self.text[n], turns[n])
            out[f"l{n}"] = with_attr(cue, "color", color) if color else cue
            out[f"l{n}-ko"] = type_direction.below(self.korean[n]) if n in self.korean else ""
        if self.lines and self.lines[0]["t"] > TITLE_S:
            out["title"] = type_direction.title(self.song, sheet)
        return out | (sing_along.cues(self.along, sheet) if self.along else {})

    async def _tell_all(self) -> None:
        """The song, its space and its lines, as far as the page does not have them yet."""
        if not self.session or not self.moment:  # without a screen of its own yet; it is told everything when it gets one
            return
        async with self.telling:
            await self._tell_music()
            await self._tell_gateway()
            ink, palette = self._colours()
            await self._tell("space", {"type": "data", "key": "space", "value": {"id": self.track["id"], "ink": ink, "palette": palette, "large": self.wishes["size"], "away": self.away(), "scenes": self.scenes}})
            cues = self._cues()
            for name in [*cues, *(self.told.keys() - cues.keys() - {"space", "music"})]:
                cue = cues.get(name, "")
                if self.told.get(name, "") == cue:
                    continue
                self.told[name] = cue
                if not cue:
                    await self._send({"type": "cue", "stream": "song", "seq": 0, "xml": f'<cue op="remove" id="{name}"></cue>'})
                    continue
                line = str(TITLE) if name == "title" else attr(cue, "line") or name[1:].removesuffix("-ko")
                cue, shapes = await asyncio.to_thread(type_direction.ready, with_attr(with_attr(cue, "id", name), "line", line))
                if shapes:  # they go first
                    await self._send(shapes)
                await self._send({"type": "cue", "stream": "song", "seq": 0, "xml": cue})

    async def _tell_gateway(self) -> None:
        """When he is wanted to sing, and what: then his words are no request."""
        if self.invited and not self.along:
            self.invited = None
            await self.session.tell({"type": "sing", "device": self.session.device, "track_id": ""})
        if self.along and self.invited != self.along:
            self.invited = self.along
            await self.session.tell({"type": "sing", "device": self.session.device, "track_id": self.track["id"], **sing_along.told(self.along, self.text)})

    async def _tell(self, name: str, msg: dict) -> None:
        """A message that the page does not have yet."""
        said = json.dumps(msg, ensure_ascii=False)
        if self.session and self.told.get(name) != said:
            self.told[name] = said
            await self._send(msg)

    async def _send(self, msg: dict) -> None:
        await self.session.send(msg, self.moment)

    def away(self) -> list[str]:
        """What he wants off the screen as long as this song plays: her, the words."""
        return sorted(self.session.away.get(self.track["id"], ())) if self.session else []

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
        if self.moment and plan != self.pointed:  # a whole dance is some 300 KB; what is sent before it has a screen reaches nobody
            point = plan["point"]
            if not self.pointed or point != self.pointed["point"]:
                full = f", all of it from count {point['full']['from']} on" if point and point.get("full") else ""
                log.info("%s: point choreography: %s", self.track["title"], f"{point['kind']}, {point['name']}{full}" if point else "none")
            self.pointed = plan
            await self._send({"type": "dance", "id": self.track["id"], "plan": plan})

    async def _invite(self) -> None:
        """Whether she wants him to sing along at the climax, and where (sing_along.py). It comes into the song only while the camera is far from it."""
        await self.concept.known.wait()
        chosen = await sing_along.choose(self.track, self.lines, self.beats, self.concept.sheet)
        moment = sing_along.fit(chosen, self.lines, self.beats)
        if moment is None or self.troupe or self.away() or self.session and moment["from"] < self.now() + 2 * AHEAD_S:
            return
        self.along = moment
        log.info("%s: he is to sing \"%s\" from %.1f s on, %d times", self.track["title"], moment["words"], moment["turns"][0]["t"], len(moment["turns"]))
        await self._tell_all()

    async def _sleeve(self) -> None:
        await self.concept.covered.wait()
        if self.concept.sleeve and self.session and self.moment:
            async with self.telling:
                await self._tell_music()

    async def _tell_music(self) -> None:
        beats = self.beats or songs.unheard(self.track, [])["beats"]  # its measurements follow in a moment
        await self._tell("music", {"type": "data", "key": "music", "value": {
            "id": self.track["id"], **self.song, **self.concept.sleeve, "radio": bool(self.track.get("radio")), "tempo": beats["tempo"], "duration": beats["duration"],
            "url": self.track["url"], "beats": beats, "lyrics": self.lines, "along": self.along, **({"taste": self.track["taste"]} if "taste" in self.track else {}),
            **({"troupe": self.troupe} if self.troupe else {})}})

    async def go_on_stage(self, session) -> None:
        """From here on the page's clock runs."""
        self.hello = session.hello or self.hello
        session.screen.clear()
        self.session = session  # the music stands still until the page says that it plays
        if (wanted := wishes.of(session.device)) != self.wishes:
            self.wish(wanted)
        if self.whole:
            self.troupe, pieces = await asyncio.to_thread(_troupe, self.track)  # a prepared edition may have been withdrawn
        else:
            pieces = []
        if self.troupe or self.away():
            self.along = None
        self.moment = await session.send({"type": "moment"})
        async with self.telling:  # all of the group is there before the song that names it, and never again
            for piece in pieces:
                await self._send(piece)
        await self._tell_dance()
        await self._send({"type": "stream", "id": "song", "state": "start", "model": self.model})
        if not self.scenes:
            self._lay()
        await self._tell_all()
        await self._send({"type": "play"})
        await self.task
        await self._send({"type": "stream", "id": "song", "state": "end"})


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
        _forget(_known[name])
    return p


def late_lyrics(track: dict) -> None:
    """The words of a song that was sent without them. Whatever is not performed any more does not need them."""
    if p := _known.get(track["id"]):
        p.take(track)


def wish(session, wish: dict) -> list[str]:
    """What he asks of the songs; it holds until he takes it back, and what is ``away`` (or ``back``) as long as this song does. Returns what cannot be done, for her to say."""
    wanted, cannot = wishes.add(session.device, wish)
    log.info("he wishes: %s -> %s%s", json.dumps(wish, ensure_ascii=False), json.dumps(wanted, ensure_ascii=False), f", but {cannot}" if cannot else "")
    on = next((p for p in _known.values() if p.session is session and not p.task.done()), None)
    if wish.get("usual"):
        session.away = {}
    if on is None:
        cannot.append("지금 화면에 노래 무대가 없어서 보이는 것은 그대로다")
    elif wish.get("away") or wish.get("back"):
        session.away = {on.track["id"]: session.away.get(on.track["id"], set()) - set(wish.get("back", ())) | set(wish.get("away", ()))}
    _tell(session, wanted)
    return cannot


def start_anew(session) -> None:
    """He has the screen cleared: nothing of what he has wished for the looks is left either."""
    session.away = {}
    _tell(session, wishes.forget_looks(session.device))


def _tell(session, wanted: dict) -> None:
    for p in _known.values():
        if not p.task.done() and (p.session is session or p.session is None and p.hello.get("device", session.device) == session.device):
            p.wish(wanted)


def _forget(p: Performance) -> None:
    p.task.cancel()
    p.concept.task.cancel()  # nobody else will use it
    p.ready.set()  # its own end does this too, but not if it is dropped before it has begun
    if _known.get(p.track["id"]) is p:
        del _known[p.track["id"]]


def forget_prepared(session, but: Performance | None = None) -> None:
    """What was made for a play that did not come is not kept for a later one."""
    for p in [*_known.values()]:
        if p is not but and p.session is None and p.hello.get("device", session.device) == session.device:
            _forget(p)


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
    p = _performance(track, session.hello, model)
    forget_prepared(session, but=p)
    await _stage(session, p)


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
