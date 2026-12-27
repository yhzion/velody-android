"""Songs: Velody's own are written and sung here, and every recording is heard here before it is performed."""
from __future__ import annotations

import asyncio
import contextlib
import itertools
import json
import logging
import os
import re
import time
import urllib.request
from collections.abc import AsyncIterator
from pathlib import Path

import music
import song_library
from common import SONGS, STAGE_URL, TOKEN_FILE
from models import complete
from spared import spared

log = logging.getLogger("songs")
SINGER = "http://127.0.0.1:23765/api/sessions"
RATE = 48000  # of the singer
OTHER_WORDS = 3  # so many other lyrics are held against the voice at a time
AGAIN_S = (30, 60, 120)  # when a source did not answer it is asked again, as long as the song goes on
FIRST_HEARING_S = 18  # so much of a new song is enough to begin with
AGREED = 1.15  # align.py: the order that is enough for words that two hands have written alike
EAR = Path.home() / ".local/share/velody/ear"  # the listener's own interpreter and models; align.py says how they get there


# ------------------------------------------------------------------ hearing

class Resident:
    """A process that is loaded once, when the first song comes, and then asked about one recording after the other."""

    def __init__(self, home: Path, script: str, **env: str):
        self.command, self.env = (str(home / "venv/bin/python"), str(Path(__file__).with_name(script))), env
        self.process: asyncio.subprocess.Process | None = None
        self.ids = itertools.count()
        self.asked: dict[int, asyncio.Queue] = {}
        self.starting = asyncio.Lock()

    async def wake(self) -> None:
        async with self.starting:
            if self.process and self.process.returncode is None:
                return
            self.process = await asyncio.create_subprocess_exec(
                *self.command, stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, limit=2**25, env={**os.environ, **self.env})
            self.listening = asyncio.create_task(self._listen(self.process))  # a task nobody holds may vanish while it runs

    async def _listen(self, process: asyncio.subprocess.Process) -> None:
        async for row in process.stdout:
            part = json.loads(row)
            if q := self.asked.get(part.get("id")):
                q.put_nowait(part)
        for q in self.asked.values():
            q.put_nowait({"error": "the listener is gone"})

    async def ask(self, last: str, patience: float, **question) -> AsyncIterator[dict]:
        """The parts of its answer, until the one that has `last` in it."""
        await self.wake()
        n = next(self.ids)
        q = self.asked[n] = asyncio.Queue()
        try:
            self.process.stdin.write((json.dumps({"id": n, **question}) + "\n").encode())
            async with asyncio.timeout(patience):
                while True:
                    part = await q.get()
                    if "error" in part:
                        raise RuntimeError(part["error"])
                    yield part
                    if last in part:
                        return
        finally:
            del self.asked[n]


class Ear(Resident):
    """The listener (align.py)."""

    def __init__(self):
        super().__init__(EAR, "align.py", CUDA_VISIBLE_DEVICES="0", TORCH_HOME=str(EAR / "weights"))

    def hear(self, audio: str, lines: list[dict] | None, partial: bool = False, transcribe: bool = True, agreed: bool = False,
             settle: bool = False) -> AsyncIterator[dict]:
        """`agreed`: two hands have written these lines alike. `settle`: place them all the same, whatever the ear thinks of them (align.py glide)."""
        return self.ask("lines", 90, audio=audio, lines=lines, partial=partial, transcribe=transcribe, agreed=agreed, settle=settle)


ear = Ear()


async def hear(track: dict) -> AsyncIterator[dict]:
    """{"beats"} and then {"lines"} of a track, heard anew for every play. Lyrics from outside have to be confirmed: the voice
    has to sing them, or where it cannot be asked, two hands have to have written the same. Until then the song goes on without lines;
    others are looked for, and come as {"lyrics"} with their lines. Lyrics that are not what is sung after all are taken back the same way.
    Words that the voice was heard to sing are kept (song_library.py). The next time they stand in for lyrics that are missing or wrong, before
    others are looked for, and are held against the voice like those of any single source. Only what the ear has refused is wrong: words that it
    could not judge prove nothing, but two hands may still bring the same; so may they bring what it refused only by the stricter bar of one
    hand, which is heard again by theirs (2026-12-26: 체포하겠어). What nobody confirms is shown all the same, late if need be but at once
    when nothing better is known (2026-12-26: "확인 안 되는 가사도 늦게라도 보여 줘"): of those words the one that came nearest to being sung
    is placed by the wave of the voice (align.py glide), and gives way to words that are confirmed."""
    t0 = time.monotonic()
    words, check = track.get("lyrics") or [], track.get("lyrics_check") or {}
    kept = await _kept(track) if track.get("video") and not track.get("lyrics_late") else None
    if kept and not words:
        words, check, kept = kept, kept.check, None
    last: dict = {}
    async for part in _hear(track, words, check):
        if "beats" in part and "beats" not in last:  # an ear that goes away after measuring takes nothing back
            yield {"beats": part["beats"]}
        last |= part
    if not track.get("video") or track.get("lyrics_late"):  # her own words, or none yet
        yield {k: last[k] for k in ("lines", "match") if k in last}
        return
    if _confirmed(track, words, check, last):
        _tell(track, check, last, t0)
        yield {"lyrics_check": check, "lines": last["lines"], **({} if check.get("confirmed") else {"lyrics": words})}
        await _keep(track, check, last)
        return
    yield {"lines": [], **({"lyrics": []} if check.get("confirmed") else {})}  # those with two hands were on the screen already
    tried, end = [words] if words and _refused(check, last) else [], t0 + ((track.get("duration_ms") or 0) / 1000 or 240)
    doubted = [words] if words and _doubted(check, last) else []
    unsure = [(words, check, last)] if words else []  # what nobody confirmed: shown all the same if nothing better comes
    said = [_said(check, last)] if words else []
    if kept and [l["text"] for l in kept] != [l["text"] for l in words]:
        last = await _listened(track, kept)
        if _confirmed(track, kept, kept.check, last):
            _tell(track, kept.check, last, t0)
            yield {"lyrics": kept, "lyrics_check": kept.check, "lines": last["lines"]}
            await _keep(track, kept.check, last)
            return
        if _refused(kept.check, last):
            tried.append(kept)
        if _doubted(kept.check, last):
            doubted.append(kept)
        said.append(_said(kept.check, last))
        unsure.append((kept, kept.check, last))
    looking: asyncio.Task | None = None  # the look-out for other words, set going while the likeliest ones glide
    try:
        if best := _likeliest(unsure):  # what has been seen does not move, so this is never taken back, only gone beyond
            looking = asyncio.create_task(asyncio.to_thread(music.other_lyrics, track, tried, doubted=doubted))
            glided = await _glided(track, best[0])
            if glided.get("lines"):
                log.info("lyrics %s: nobody confirms them, they glide over the voice: %s, %s, %d lines in %.1fs", track["title"], _said(best[1], best[2]),
                         best[1].get("script", "?"), len(glided["lines"]), time.monotonic() - t0)
                yield {"lyrics": best[0], "lyrics_check": {**best[1], "confirmed": False}, "lines": glided["lines"]}
        for pause in (0, *AGAIN_S):
            if time.monotonic() + pause > end:
                break
            if looking is None:
                await asyncio.sleep(pause)
                looking = asyncio.create_task(asyncio.to_thread(music.other_lyrics, track, tried, doubted=doubted))
            try:
                others, silent = await looking
            except Exception as why:  # noqa: BLE001 - the song goes on without words
                log.warning("no other lyrics for %s: %s", track["title"], str(why)[:200])
                others, silent = [], ["all of them"]
            looking = None
            for words in others[:OTHER_WORDS]:
                last = await _listened(track, words)
                if _confirmed(track, words, words.check, last):
                    _tell(track, words.check, last, t0)
                    yield {"lyrics": words, "lyrics_check": words.check, "lines": last["lines"]}
                    await _keep(track, words.check, last)
                    return
                if _refused(words.check, last):
                    tried.append(words)
                if _doubted(words.check, last):
                    doubted.append(words)
                said.append(_said(words.check, last))
            log.info("no lyrics for %s: %s%s", track["title"], "; ".join(said) or "nobody has any", f"; no answer from {', '.join(silent)}" if silent else "")
            if not silent:
                return
    finally:
        if looking is not None:
            looking.cancel()  # the song is over, or nobody listens any more


async def _listened(track: dict, words: music.Lyrics) -> dict:
    heard: dict = {}
    async for part in _hear(track, words, words.check):
        heard |= part
    return heard


async def _glided(track: dict, words: list[dict]) -> dict:
    """What the ear makes of words nobody confirms when it is to place them all the same (align.py glide)."""
    heard: dict = {}
    async for part in _hear(track, words, None, settle=True):
        heard |= part
    return heard


async def _kept(track: dict) -> music.Lyrics | None:
    """The words that are kept for this recording. Never `confirmed`: without the ear they are not shown."""
    kept = await asyncio.to_thread(song_library.offered, track) if song_library.recognised(track) else None
    return music.Lyrics([{"text": l["text"], "t_ms": round(l["t"] * 1000)} for l in kept["lines"]], {"by": [kept["source"]], "confirmed": False}) if kept else None


async def _keep(track: dict, check: dict, heard: dict) -> None:
    """Keeps the lines for the next time, if it was the voice that confirmed them, and not only two hands."""
    if heard.get("fits") and song_library.recognised(track):
        await asyncio.to_thread(song_library.remember, track, heard["lines"], verified=True, source=" + ".join(check.get("by", ["an unknown source"])))


def _confirmed(track: dict, words: list[dict], check: dict, heard: dict) -> bool:
    if heard.get("fits") is None and check.get("confirmed"):  # the ear is away, or cannot read these letters: at the times they came with
        heard["lines"] = unheard(track, _known(words))["lines"]
        return bool(heard["lines"])
    return bool(heard.get("fits") and heard["lines"])


def _said(check: dict, heard: dict) -> str:
    """What speaks for these lyrics, and what the ear says to them."""
    ear = f"ear {heard['order']:.2f}" if heard.get("order") else "ear cannot tell"
    alike = f" (agreement {check['agreement']:.2f})" if check.get("agreement") else ""
    return f"{' + '.join(check.get('by', ['an unknown source']))}{alike} + {ear}"


def _tell(track: dict, check: dict, heard: dict, since: float) -> None:
    log.info("lyrics %s: confirmed by %s, %s, %d lines in %.1fs", track["title"], _said(check, heard), check.get("script", "?"), len(heard["lines"]), time.monotonic() - since)


def _known(words: list[dict]) -> list[dict]:
    return [{"text": l["text"], **({"t": l["t_ms"] / 1000} if l.get("t_ms") is not None else {})} for l in words]


async def _hear(track: dict, words: list[dict], check: dict | None = None, settle: bool = False) -> AsyncIterator[dict]:
    known, whole = _known(words), {}
    try:
        async for part in ear.hear(track.get("path") or track["url"], known or None, transcribe=bool(known), agreed=bool((check or {}).get("confirmed")),
                                   settle=settle):
            whole |= part
            yield part
    except (RuntimeError, TimeoutError, OSError) as why:  # no room on the graphics card, for instance
        log.warning("%s could not be heard: %s", track["title"], str(why)[:200])
        yield unheard(track, known)
        return
    log.info("heard %s in %.1fs: %d lines, match %.2f", track["title"], whole["took"], len(whole["lines"]), whole["match"])


def _refused(check: dict, heard: dict) -> bool:
    """Whether the ear has heard that these are not the words, whoever wrote them. It says nothing when it is away, or cannot read their
    letters; words of one hand it may only have doubted (``_doubted``)."""
    return heard.get("fits") is not None and not heard["fits"] and not _doubted(check, heard)


def _doubted(check: dict, heard: dict) -> bool:
    """Whether the ear has refused words of one hand only by its stricter bar: by what is enough for two hands (align.py AGREED) they pass.
    So two hands may still bring the same (music.other_lyrics)."""
    return bool(heard.get("fits") is not None and not heard["fits"] and heard["order"] >= AGREED and not check.get("confirmed"))


def _likeliest(unsure: list[tuple[list[dict], dict, dict]]) -> tuple[list[dict], dict, dict] | None:
    """Of the words nobody confirms, those that came nearest to being what is sung: what the ear only doubted over what it could not judge
    over what it refused outright, then by the hands that wrote them. Of equals the first, which are the song's own words."""

    def rank(pair: tuple[list[dict], dict, dict]) -> tuple:
        heard = pair[2]
        near = (2, heard.get("order") or 0.0) if _doubted(pair[1], heard) else (1, 0.0) if heard.get("fits") is None else (0, 0.0)
        return near, bool(pair[1].get("confirmed"))

    return max(unsure, key=rank) if unsure else None


def unheard(track: dict, known: list[dict]) -> dict:
    """What is known of a recording without listening: the lines at the times they came with, and no beat. `length_known` tells whether the
    duration is that of the recording; otherwise it is made up, and nothing may be kept by it."""
    duration = (track.get("duration_ms") or 0) / 1000 or (known[-1]["t"] + 10 if known and "t" in known[-1] else 240.0)
    lines = []
    for n, l in enumerate(known if known and all("t" in l for l in known) else []):
        size = len(re.sub(r"\s", "", l["text"]))
        end = min(known[n + 1]["t"] if n + 1 < len(known) else duration, l["t"] + 0.35 * size + 1)
        if size and end > l["t"]:
            lines.append({"n": n, "t": l["t"], "end": end, "text": l["text"], "chars": [l["t"] + (end - l["t"]) * 0.85 * i / size for i in range(size)]})
    level = [0.6] * int(duration)
    beats = {"tempo": 0, "beats": [], "downbeats": [], "downbeatPhase": 0, "fps": 1, "duration": duration, "length_known": bool(track.get("duration_ms")),
             "sections": [float(t) for t in range(0, max(1, int(duration) - 10), 25)],
             **{k: level for k in ("rms", "energy", "bass", "mid", "high", "onset", "vocal")}}
    return {"beats": beats, "lines": lines}


# ------------------------------------------------------------------ singing

SONGWRITER = """You write an original Korean song for one person, to be sung by a music model and staged as motion typography.
Every line is your own; never quote or imitate an existing lyric. Short singable lines (6 to 14 syllables), concrete
images, a chorus worth repeating. 14 to 20 lines in all. Output exactly:
TITLE: <Korean title>
STYLE: <English: genre, tempo in BPM, voice, instruments, mood, mix>
LYRICS:
[Verse 1]
...
[Chorus]
..."""


def write_song(wish: str, model: str) -> dict:
    raw = complete(model, SONGWRITER, f"The person's wish: {wish}", 2500)
    m = re.search(r"TITLE:\s*(.+?)\s*\nSTYLE:\s*(.+?)\s*\nLYRICS:\s*\n(.+)", raw, re.S)
    if not m:
        raise ValueError("no song in the reply")
    return {"title": m[1], "style": m[2], "lyrics": m[3].strip()}


def written_lines(lyrics: str) -> list[dict]:
    """The lines to be sung, each with the number of the verse or chorus it stands in."""
    out, part = [], -1
    for row in filter(None, map(str.strip, lyrics.splitlines())):
        if row.startswith("["):
            part += 1
        else:
            out.append({"text": row, "part": max(part, 0)})
    return out


def new_track(song: dict) -> dict:
    """The track of a song that is about to be sung. Its audio is a growing HLS playlist, playable from its first seconds."""
    name = time.strftime("%Y%m%d-%H%M%S")
    folder = SONGS / name
    folder.mkdir(parents=True)
    lines = written_lines(song["lyrics"])
    (folder / "lyrics.json").write_text(json.dumps({"title": song["title"], "artist": "벨로디", "lines": lines}, ensure_ascii=False))
    return {"id": f"velody-{name}", "title": song["title"], "artist": "벨로디", "duration_ms": 0, "lyrics": lines,
            "url": f"{STAGE_URL}/songs/{name}/song.m3u8?token={TOKEN_FILE.read_text().strip()}", "path": str(folder / "song.m4a")}


async def record(song: dict, track: dict) -> AsyncIterator[float]:
    """Sings into the track's folder and yields how many seconds can be heard already."""
    folder = Path(track["path"]).parent
    t0 = time.monotonic()
    sid = (await _singer("", {"caption": song["style"], "lyrics": song["lyrics"], "music": True, "abc": False, "streaming": True}))["id"]
    raw = ["-f", "f32le", "-ar", str(RATE), "-ac", "2", "-i", "-"]
    tape = await asyncio.create_subprocess_exec(
        "ffmpeg", "-loglevel", "error", "-y", *raw,
        "-c:a", "aac", "-b:a", "224k", "-f", "hls", "-hls_time", "3", "-hls_playlist_type", "event", "-hls_flags", "temp_file",
        "-hls_segment_filename", str(folder / "part%03d.ts"), str(folder / "song.m3u8"),
        "-c:a", "aac", "-b:a", "224k", "-movflags", "+faststart", str(folder / "whole.m4a"),
        "-c:a", "pcm_s16le", "-flush_packets", "1", str(folder / "song.wav"), stdin=asyncio.subprocess.PIPE)
    done, seen, status = 0, 0, "running"
    try:
        while status not in ("complete", "stopped"):
            events = (await _singer(f"/{sid}/events?since={seen}&progress=1"))["events"]
            for e in events:
                seen = max(seen, e["seq"])
                if e["event"] == "status":
                    status = e["status"]
                if status in ("failed", "error"):
                    raise RuntimeError(f"the singer failed: {e}")
                if e["event"] == "audio" and e["end"] > done:
                    pcm = await _singer(f"/{sid}/pcm?start={done}&end={e['end']}&mix=preview")
                    tape.stdin.write(pcm)
                    await tape.stdin.drain()
                    done = e["end"]
                    yield done / RATE
            await asyncio.sleep(0.15)
        tape.stdin.close()
        await tape.wait()
        (folder / "whole.m4a").rename(folder / "song.m4a")
        (folder / "song.wav").unlink()
        track["duration_ms"] = round(done / RATE * 1000)
        log.info("sang %s, %.0fs long, in %.1fs", song["title"], done / RATE, time.monotonic() - t0)
    finally:
        if tape.returncode is None:
            with contextlib.suppress(ProcessLookupError):
                tape.kill()
        if status == "running":
            with spared("telling the singer to stop", often=True):
                await _singer(f"/{sid}/stop", {})


async def sing(song: dict, track: dict) -> AsyncIterator[dict]:
    """Sings a song and hears it at the same time: yields its measurements like `hear`, first of its beginning, then of ever more of
    it. The singer is about five times faster than the song, so it can be played long before it is finished."""
    seconds, grown = 0.0, asyncio.Event()

    async def tape() -> None:
        nonlocal seconds
        async for seconds in record(song, track):
            grown.set()

    known = [{"text": l["text"]} for l in track["lyrics"]]
    wav = str(Path(track["path"]).with_suffix(".wav"))
    heard = 0.0
    recording = asyncio.create_task(tape())
    try:
        while not recording.done():
            grown.clear()
            await asyncio.wait([recording, step := asyncio.create_task(grown.wait())], return_when=asyncio.FIRST_COMPLETED)
            step.cancel()
            if recording.done() or seconds < max(FIRST_HEARING_S, 2 * heard):
                continue
            heard, whole = seconds, {}
            try:
                async for part in ear.hear(wav, known, partial=True):
                    whole |= part
            except (RuntimeError, TimeoutError, OSError) as why:  # then it begins when all of it is sung
                log.warning("%s could not be heard yet: %s", song["title"], str(why)[:200])
                continue
            # the last seconds may cut a line in two
            yield {**whole, "partial": True, "lines": [l for l in whole["lines"] if l["end"] < whole["beats"]["duration"] - 1.5]}
        await recording
        whole = {}
        async for part in hear(track):
            whole |= part
        yield whole
    finally:
        recording.cancel()


async def _singer(path: str, body: dict | None = None):
    def call():
        req = urllib.request.Request(SINGER + path, data=None if body is None else json.dumps(body).encode(), headers={"Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=60) as r:
            data = r.read()
            return json.loads(data) if "json" in r.headers["Content-Type"] else data
    return await asyncio.to_thread(call)
