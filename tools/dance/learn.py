"""Learns the point choreographies of songs ahead of time (backend/stage/point_dance.py).

    python3 tools/dance/learn.py "NewJeans - Hype Boy" ...     these songs
    python3 tools/dance/learn.py --chart --played [--most 6]   what velody-dances.timer runs once a day: what he has played and the K-pop chart, in turns

It gives way: while he talks, a song plays or something is being made for him it does nothing, and stops what it was doing. Whatever is
known already is skipped, and a song that failed is not tried again before the time that belongs to its reason (dances/unlearned.json).
A song is only fetched and heard when the title of some video names a dance of it; one that has none does not count as tried.
One line at the end tells what was asked, learned and not learned, and why."""
from __future__ import annotations

import argparse
import asyncio
import html
import json
import logging
import os
import re
import subprocess
import sys
import threading
import time
import urllib.request
from itertools import zip_longest
from pathlib import Path

BACKEND = Path(__file__).resolve().parents[2] / "backend"
sys.path[:0] = [str(BACKEND), str(BACKEND / "stage")]

import music
import point_dance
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
    except (OSError, ValueError):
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


async def _hear(track: dict, quiet: Quiet) -> point_dance.Song:
    """Beats, words and style of a song, by an ear of this process, which is sent away before the dancer is watched."""
    audio = await asyncio.to_thread(music.prepare, track["id"])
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
    words = await asyncio.to_thread(music.lyrics, track["title"], track["artist"], track.get("duration_ms") or 0) or []
    found: dict = {}

    async def beats() -> dict:
        return found["beats"]
    async for part in songs._hear(track, words):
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
    return {**track, "title": song["title"], "artist": song["artist"]}


def _apart(song: dict) -> dict:
    """The mark under which a failure of a song without a recording is kept."""
    return {**song, "id": song.get("id") or "-".join(point_dance._name(song["title"], song["artist"]))[:60] or "unnamed"}


def run(wanted: list[dict], most: int, quiet: Quiet) -> dict:
    told = {"asked": len(wanted), "known": 0, "later": 0, "learned": [], "failed": {}, "stopped": ""}
    seen, tries = set(), 0
    for song in wanted:
        name = f"{song['artist']} - {song['title']}"
        key = point_dance._name(song["title"], song["artist"])
        if key in seen:
            continue
        seen.add(key)
        if point_dance.known(_apart(song)):
            told["known"] += 1
            continue
        if point_dance.not_yet(_apart(song)):
            told["later"] += 1
            continue
        if tries >= most:
            told["stopped"] = f"{most} songs are enough for one run"
            break
        if not quiet():
            told["stopped"] = "he needs the machine"
            break
        if sum(f.stat().st_size for f in point_dance.DANCES.glob("*.jsonl")) > ROOM:
            told["stopped"] = "no room for more dances"
            break
        tries += 1
        try:
            track = _recording(song)
            if point_dance.known(track):
                told["known"] += 1
                tries -= 1
                continue
            if not point_dance.danced(point_dance.scout(track, learning=False)[0].result(30)):
                tries -= 1
                raise point_dance.Unlearned("no title of a video names a dance of it")
            heard = asyncio.run(_hear(track, quiet))
            point_dance.learn(track, lambda: heard, wanted=quiet)
            told["learned"].append(name)
        except Exception as why:  # noqa: BLE001  the next song may do
            why = why if isinstance(why, point_dance.Unlearned) else point_dance.Unlearned(f"it broke: {why!r}"[:200], point_dance.BROKEN_S)
            if not quiet():
                told["stopped"] = "he needs the machine"
                break
            told["failed"][name] = str(why)
            if why.again:
                point_dance.failed(_apart(song), why)
    return told


def main() -> None:
    ask = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ask.add_argument("songs", nargs="*", help='"artist - title"')
    ask.add_argument("--chart", action="store_true")
    ask.add_argument("--played", action="store_true")
    ask.add_argument("--most", type=int, default=6, help="songs that are tried in one run")
    given = ask.parse_args()
    logging.basicConfig(level=logging.WARNING, format="%(message)s")
    log.setLevel(logging.INFO)
    wanted = [{"artist": a.strip(), "title": t.strip()} for a, _, t in (s.partition(" - ") for s in given.songs)]
    if bad := [s for s, w in zip(given.songs, wanted) if not w["title"]]:
        ask.error(f'"artist - title", please: {bad[0]}')
    quiet = Quiet()
    if quiet():
        # in turns: the chart alone would fill the nights of two weeks
        wanted += [s for two in zip_longest(played() if given.played else [], chart() if given.chart else []) for s in two if s]
        told = run(wanted, given.most, quiet)
    else:
        told = {"asked": len(wanted), "known": 0, "later": 0, "learned": [], "failed": {}, "stopped": "he needs the machine"}
    print(f"asked {told['asked']}, known {told['known']}, not yet again {told['later']}, learned {len(told['learned'])}"
          + (f" ({'; '.join(told['learned'])})" if told["learned"] else "") + f", failed {len(told['failed'])}"
          + (f" ({'; '.join(f'{n}: {w}' for n, w in told['failed'].items())})" if told["failed"] else "") + (f", stopped: {told['stopped']}" if told["stopped"] else ""), flush=True)


if __name__ == "__main__":
    main()
