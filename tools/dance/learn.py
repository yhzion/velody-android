"""Learns the point choreographies of songs ahead of time (backend/stage/point_dance.py).

    python3 tools/dance/learn.py "NewJeans - Hype Boy" ...     these songs
    python3 tools/dance/learn.py --catalog --played --chart --most 300 --until 07:00

The second is what velody-dances.timer runs at midnight: what he has played, the songs of the K-pop groups (backend/stage/catalog.py) and the
chart, in turns, until the morning. It gives way: while he talks, a song plays or something is being made for him it does nothing, and
stops what it was doing; with --until it waits for him to be done. Whatever is known already is skipped, and a song that failed is not tried
again before the time that belongs to its reason (dances/unlearned.json). A song is only fetched and heard when the title of some video
names a dance of it; one that has none does not count as tried. The sound fetched for learning is deleted with the videos.
YouTube is asked as anybody, never as him, and nothing in the two hours before the morning: a night of it got this computer refused on
2026-12-25, and the song he asked for at breakfast could not be had. Once YouTube refuses, the night is over.
One line at the end tells what was asked, learned and not learned, and why.
With --until, what is left of the night after that, at least those two hours, goes to one premium recording that the operator has handed over
(backend/stage/premium_night.py). It works on files of this machine and has a line of its own."""
from __future__ import annotations

import argparse
import asyncio
import contextlib
import html
import http.client
import json
import logging
import os
import re
import shutil
import subprocess
import sys
import threading
import time
import urllib.request
from datetime import datetime, timedelta
from itertools import zip_longest
from pathlib import Path

BACKEND = Path(__file__).resolve().parents[2] / "backend"
sys.path[:0] = [str(BACKEND), str(BACKEND / "stage")]

import catalog
import music
import point_dance
import premium_night
import skeleton
import songs
import taste
from common import BROWSER

log = logging.getLogger("dances")
GATEWAY = os.environ.get("VELODY_GATEWAY_HEALTH", "http://127.0.0.1:8121/health")
STATE = Path(os.environ.get("VELODY_STATE", Path.home() / ".local/share/velody/state.json"))
ROOM = 50e9  # bytes for all dances: a catalogue of famous group songs, seven MB a song with the keypoints kept beside the turns
APPLE = "https://rss.marketingtools.apple.com/api/v2/kr/music/most-played/100/songs.json"
MELON = "https://www.melon.com/chart/index.htm"
NO_DANCE = re.compile(r"발라드|클래식|재즈|CCM|동요|ballad|classical|jazz", re.I)
PAUSE_S = 20  # between two songs of a night, so that YouTube keeps answering
BREAKS = 6  # songs in a row that broke: then it is not the songs
SONG_S = 20 * 60  # longer than that no song takes: something hangs


def _get(url: str) -> str:
    with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": BROWSER}), timeout=15) as r:
        return r.read().decode("utf-8", "ignore")


def apple() -> list[dict]:
    rows = json.loads(_get(APPLE))["feed"]["results"]
    # many rows are only called "음악", so a kind can speak against a song, never for it
    return [{"title": r["name"], "artist": r["artistName"]} for r in rows if not any(NO_DANCE.search(g["name"]) for g in r.get("genres", []))]


def melon() -> list[dict]:
    rows = re.findall(r'rank01">.*?<a [^>]*>(.*?)</a>.*?rank02">\s*<a [^>]*>(.*?)</a>', _get(MELON), re.S)
    return [{"title": html.unescape(t).strip(), "artist": html.unescape(a).strip()} for t, a in rows]


def chart() -> list[dict]:
    """The songs of the chart, by rank."""
    for ask in (apple, melon):
        try:
            if rows := ask():
                return rows
        except Exception as why:  # noqa: BLE001  there is another chart
            log.info("%s does not answer: %s", ask.__name__, str(why)[:120])
    return []


def played() -> list[dict]:
    try:
        rows = json.loads(STATE.read_text()).get("played", [])
    except (OSError, ValueError):
        return []
    return [{"id": r["id"], "title": r.get("title") or "", "artist": r.get("artist") or ""} for r in reversed(rows) if r.get("id")]


def busy() -> bool:
    """Whether he needs the machine now. A gateway that does not answer has nobody to serve."""
    try:
        with urllib.request.urlopen(GATEWAY, timeout=3) as r:
            return bool(json.loads(r.read()).get("busy"))
    except (OSError, ValueError, http.client.HTTPException):  # it must not end the thread that watches
        return False


class Quiet:
    """Asked every two seconds, so that everybody can look without waiting."""

    def __init__(self):
        self.now = not busy()
        threading.Thread(target=self._watch, daemon=True).start()

    def _watch(self) -> None:
        while True:
            time.sleep(2)
            self.now = not busy()

    def __call__(self) -> bool:
        return self.now


def deadline(until: str, now: datetime | None = None) -> float:
    """The next time at which the clock shows `until` (HH:MM)."""
    now = now or datetime.now()
    hour, minute = map(int, until.split(":"))
    end = now.replace(hour=hour, minute=minute, second=0, microsecond=0)
    return (end if end > now else end + timedelta(days=1)).timestamp()


def _cutoff(end: float) -> float:
    """From then on YouTube is left alone: what it refuses then, it refuses when he asks. The rest of the night belongs to what needs no web."""
    return end - music.REFUSED_S if end else float("inf")


def _wait(quiet: Quiet, end: float) -> bool:
    """Whether he does not need the machine, after waiting for that until `end` (0: not at all)."""
    while not quiet():
        if time.time() + 10 >= end:
            return False
        time.sleep(10)
    return True


@contextlib.contextmanager
def _audio(track_id: str):
    """The sound of a recording: what is there for him stays, what is fetched only to learn goes again. Asked for as anybody: a night of
    asking must not be as him."""
    if music.here(track_id):
        yield music.prepare(track_id, sign_in=False)
        return
    folder = point_dance.DANCES / f".song-{os.getpid()}"
    folder.mkdir(parents=True, exist_ok=True)
    broom = point_dance._broom(folder)  # also when this process is killed
    try:
        yield music.prepare(track_id, cache_dir=folder, sign_in=False)
    finally:
        shutil.rmtree(folder, ignore_errors=True)
        broom.stdin.close()
        broom.wait()


async def _hear(track: dict, audio: Path, quiet: Quiet) -> point_dance.Song:
    """Beats, words and style of a song, by an ear of this process, which is sent away before the dancer is watched."""
    track |= {"path": str(audio), "url": ""}
    try:
        return await _measured(track, quiet)
    finally:
        for helper in (songs.ear, taste.palate):
            if helper.process and helper.process.returncode is None:
                helper.process.kill()
                await helper.process.wait()
            helper.process = None


async def _measured(track: dict, quiet: Quiet) -> point_dance.Song:
    # no model reads a web page for the words: that one is in a cloud, and nothing of the night goes there
    words = await asyncio.to_thread(music.lyrics, track["title"], track["artist"], track.get("duration_ms") or 0, read=lambda *_: []) or []
    found: dict = {}

    async def beats() -> dict:
        return found["beats"]
    async for part in songs._hear(track, words, getattr(words, "check", None)):
        found |= part
        if not quiet():
            raise point_dance.Unlearned("he needs the machine", 0)
    if not found.get("beats", {}).get("beats"):
        raise point_dance.Unlearned("the song could not be heard", point_dance.BROKEN_S)
    async for told in taste.of(track, beats):
        track["taste"] = told
    if not point_dance.is_danced(track):
        raise point_dance.Unlearned("it is no dance song", 365 * 86400)
    return point_dance.Song(Path(track["path"]), found["beats"], found.get("lines") or [])


def _recording(song: dict) -> dict:
    """The recording of a song: the one he has played, or the one that would be found if he asked for it."""
    if song.get("id"):
        return {**song}
    found = music.search(f"{song['artist']} {song['title']}", limit=6)
    track = music.fitting(found, song["title"], song["artist"]) or next(iter(found), None)
    if track is None:
        raise point_dance.Unlearned("no recording was found")
    return {**track, **{k: song[k] for k in ("title", "artist", "members") if k in song}}


def _apart(song: dict) -> dict:
    """The mark under which a failure of a song without a recording is kept."""
    return {**song, "id": song.get("id") or "-".join(point_dance._name(song["title"], song["artist"]))[:60] or "unnamed"}


def _at(track: dict) -> dict | None:
    """What is to be learned; None when its dance is kept with the keypoints. One that was kept without them is learned again from the
    recording it was learned from, so that the new file takes the place of the old one."""
    file = point_dance.known(track)
    if file is None:
        return track
    if file.with_name(f"{file.stem}.keypoints.npz").exists():
        return None
    head = skeleton.head_of(file)
    return {**track, "id": head["song"]["id"]} if head else track


def run(wanted: list[dict], most: int, quiet: Quiet, end: float = 0.0) -> dict:
    """Learns them in their order, `most` at the most. `end`: the time of the morning until which he is waited for."""
    told = {"asked": len(wanted), "known": 0, "later": 0, "learned": [], "failed": {}, "stopped": ""}
    queue, seen, tries, breaks = list(wanted), set(), 0, 0
    last = _cutoff(end)
    for song in queue:
        name = f"{song['artist']} - {song['title']}"
        key = point_dance._name(song["title"], song["artist"])
        if key in seen:
            continue
        seen.add(key)
        if _at(_apart(song)) is None:
            told["known"] += 1
            continue
        if point_dance.not_yet(_apart(song)):
            told["later"] += 1
            continue
        if tries >= most:
            told["stopped"] = f"{most} songs are enough for one run"
            break
        if not _wait(quiet, end):
            told["stopped"] = "he needs the machine"
            break
        if music.refused():  # also when the song in which it was refused could be learned, or was put back
            told["stopped"] = "YouTube asks him to sign in"
            break
        if time.time() >= last:
            told["stopped"] = "YouTube is left in peace before his morning"
            break
        if sum(f.stat().st_size for f in point_dance.DANCES.glob("*") if f.is_file()) > ROOM:
            told["stopped"] = "no room for more dances"
            break
        tries += 1
        interrupted, limit = [], min(time.time() + SONG_S, last)

        def going() -> bool:
            if not quiet():
                interrupted.append(True)
            return not interrupted and time.time() < limit
        try:
            track = _at(_recording(song))
            if track is None:
                told["known"] += 1
                tries -= 1
                continue
            if not point_dance.danced(point_dance.scout(track, learning=False)[0].result(30)):
                tries -= 1
                raise point_dance.Unlearned("no title of a video names a dance of it")
            with _audio(track["id"]) as audio:
                heard = asyncio.run(_hear(track, audio, going))
                point_dance.learn(track, lambda: heard, wanted=going)
            told["learned"].append(name)
            breaks = 0
        except Exception as why:  # noqa: BLE001  the next song may do
            why = why if isinstance(why, point_dance.Unlearned) else point_dance.Unlearned(f"it broke: {why!r}"[:200], point_dance.BROKEN_S)
            if interrupted or not quiet():  # he came in between: this one is tried again when he is done
                seen.discard(key)
                queue.append(song)
                tries -= 1
                continue
            if time.time() >= limit:
                if time.time() >= last:
                    told["stopped"] = "YouTube is left in peace before his morning"
                    break
                why = point_dance.Unlearned("it took too long", point_dance.BROKEN_S)
            if music.refused():  # it is not about the song: it is tried another night
                told["stopped"] = "YouTube asks him to sign in"
                break
            told["failed"][name] = str(why)
            if why.again:
                point_dance.failed(_apart(song), why)
            breaks = breaks + 1 if why.again <= point_dance.BROKEN_S else 0  # what is not about the song
            if breaks >= BREAKS:
                told["stopped"] = f"{BREAKS} songs in a row broke"
                break
        if end:
            time.sleep(PAUSE_S)
    return told


def _premium(work, quiet: Quiet, end: float) -> dict:
    """Whatever happens to a premium recording, the dances of one do not suffer from it."""
    try:
        return work(quiet, end) or {}
    except Exception as why:  # noqa: BLE001
        log.warning("premium broke: %r", why)
        return {}


def main() -> None:
    ask = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ask.add_argument("songs", nargs="*", help='"artist - title"')
    ask.add_argument("--catalog", action="store_true", help="the songs of the K-pop groups")
    ask.add_argument("--chart", action="store_true")
    ask.add_argument("--played", action="store_true")
    ask.add_argument("--most", type=int, default=6, help="songs that are tried in one run")
    ask.add_argument("--until", metavar="HH:MM", help="until then he is waited for while he needs the machine")
    given = ask.parse_args()
    logging.basicConfig(level=logging.WARNING, format="%(message)s")
    log.setLevel(logging.INFO)
    wanted = [{"artist": a.strip(), "title": t.strip()} for a, _, t in (s.partition(" - ") for s in given.songs)]
    if bad := [s for s, w in zip(given.songs, wanted) if not w["title"]]:
        ask.error(f'"artist - title", please: {bad[0]}')
    quiet, end = Quiet(), deadline(given.until) if given.until else 0.0
    if _wait(quiet, end):
        # in turns: any one of them alone would fill the nights of weeks
        lists = [played() if given.played else [], catalog.wanted() if given.catalog else [], chart() if given.chart else []]
        wanted += [s for turn in zip_longest(*lists) for s in turn if s]
        if given.until and time.time() < _cutoff(end):  # it may ask the web, and that is over when the dances of one are done
            _premium(premium_night.discover, quiet, _cutoff(end))
        told = run(wanted, given.most, quiet, end)
    else:
        told = {"asked": len(wanted), "known": 0, "later": 0, "learned": [], "failed": {}, "stopped": "he needs the machine"}
    print(f"asked {told['asked']}, known {told['known']}, not yet again {told['later']}, learned {len(told['learned'])}"
          + (f" ({'; '.join(told['learned'])})" if told["learned"] else "") + f", failed {len(told['failed'])}"
          + (f" ({'; '.join(f'{n}: {w}' for n, w in told['failed'].items())})" if told["failed"] else "") + (f", stopped: {told['stopped']}" if told["stopped"] else ""), flush=True)
    if given.until and any((more := _premium(premium_night.night, quiet, end)).values()):
        print(f"premium {more['recording'] or 'none'}: {more['state'] or 'nothing done'}" + "".join(
            f", {what} {len(more[what])} ({'; '.join(more[what][:5])})" for what in ("did", "failed", "missing") if more[what])
            + "".join(f", refused {n}: {why}" for n, why in more["refused"].items()) + (f", stopped: {more['stopped']}" if more["stopped"] else ""), flush=True)


if __name__ == "__main__":
    main()
