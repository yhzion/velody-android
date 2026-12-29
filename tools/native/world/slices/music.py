"""O9 and O10, the old side: what music.py asks of the outside, called as its callers call it.

The resident yt-dlp is played by ``HOME/helper.py`` where a case has one (else there is none to start), and the command line, the
browser of the Mac and every service by the world. What the Python's Actions do with a recording two ask for at once is asked of
``actions.Actions.sound``."""

import _thread
import asyncio
import importlib
import logging
import os
import threading
import time
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import actions
import model_choice
import music

PORTS = [80, 443, 10100]
MODULES = ["music"]
logging.disable(logging.CRITICAL)


class Unjoined:
    """A thread the worker does not wait for after a call: the reader of the helper lives as long as the helper does."""

    def __init__(self, target, args=(), daemon=True):
        self.target, self.args = target, args

    def start(self):
        _thread.start_new_thread(self.target, self.args)


def timed(video):
    """A subtitle's time as the Rust type holds it. Python keeps whatever stands there and falls over it when the words are shown;
    Rust leaves such subtitles out."""

    def heard(*args):
        return [version for version in video(*args) if all(type(line.get("t_ms", 0)) is int for line in version.lines)]

    return heard


command = ()


def reset():
    global command
    helper = music._helper and music._helper._process
    if helper:
        helper.kill()
    importlib.reload(model_choice)
    importlib.reload(music)
    music._video = timed(music._video)
    music.threading = SimpleNamespace(Thread=Unjoined, Lock=threading.Lock)
    music._SEARCH_SESSION_ID = "0" * 32  # uuid4 of each process
    script = Path.home() / "helper.py"
    command = (
        ("/usr/bin/python3", "-u", str(script))
        if script.exists()
        else ("/nonexistent-helper",)
    )
    music._helper = None  # made by the first call of a case, so that its making is seen among what a case enters


def cut(text):
    for start in ("yt-dlp could not run", "yt-dlp returned invalid JSON"):
        if text.startswith(start):
            return start
    return text


def said(error):
    if type(error).__name__ == "SignInRequired":
        return {"raises": "SignInRequired", "signed": error.signed, "text": str(error)}
    if type(error).__name__ == "MusicError":
        return {"raises": "MusicError", "text": cut(str(error))}
    if type(error) is ValueError and str(error).startswith("invalid track id"):
        return {"raises": "ValueError", "text": str(error)}
    return {"raises": "failed"}


def told(work):
    try:
        return {"got": work()}
    except Exception as error:  # noqa: BLE001 - which one is what is compared
        return said(error)


def name(path):
    return path.name


def words(found):
    """``Lyrics`` is a list with its ``check`` beside it; the Rust type holds both."""
    return None if found is None else {"lines": list(found), "check": found.check}


def listed(song):
    """The song as the Rust type holds it. Python keeps whatever stands where a word or a number belongs and falls over it later,
    when the song is looked for; Rust refuses such a list at once. Both mean: no list to be had."""
    if (
        not isinstance(song["title"], str)
        or not isinstance(song["by"], str)
        or not isinstance(song["duration_ms"], (int, float))
    ):
        raise TypeError("not a song")
    if isinstance(song["duration_ms"], bool):
        raise TypeError("not a song")
    return song


def album(singer, title, choice):
    offered = []

    def choose(names):
        offered.append(names)
        return choice

    songs = [listed(song) for song in music.album(singer, title, choose)]
    return {"songs": songs, "offered": offered[0] if offered else None}


async def together(ids):
    """All ask at once, and the first one leaves before there is an answer."""
    service: Any = SimpleNamespace(music=music, _sounds={})

    async def ask(track_id):
        try:
            return {
                "got": (
                    await asyncio.shield(actions.Actions.sound(service, track_id))
                ).name
            }
        except Exception as error:  # noqa: BLE001
            return said(error)

    askers = [asyncio.create_task(ask(track_id)) for track_id in ids]
    await asyncio.sleep(0.2)
    askers[0].cancel()
    return list(await asyncio.gather(*askers[1:]))


def beside(track_id, query):
    """A search while a recording is being fetched."""
    fetched = []
    fetch = threading.Thread(
        target=lambda: fetched.append(told(lambda: name(music.prepare(track_id))))
    )
    fetch.start()
    time.sleep(0.3)
    found = told(lambda: music.search(query, 3))
    fetch.join()
    return [found, fetched[0]]


def call(name_, args, kwargs):
    if vars(music)["_helper"] is None:
        music._helper = music.Helper(command)
    if name_ == "music.set":
        how = args[0]
        if "cap" in how:
            music.CACHE_CAP_BYTES = how["cap"]
        if "patience_s" in how:
            music.TIMEOUT_S = how["patience_s"]
            music.Helper.ask.__defaults__ = (how["patience_s"],)
        if "search_s" in how:
            music.SEARCH_S = how["search_s"]
        if "mac_s" in how:
            music.REFRESH_TIMEOUT_S = how["mac_s"]
        return None
    if name_ == "music.age":
        then = 1_700_000_000 - args[1]
        os.utime(Path.home() / args[0], (then, then))
        return True
    if name_ == "music.warm":
        music.warm()
        time.sleep(0.3)
        return None
    if name_ == "music.album":
        return album(*args)
    if name_ == "music.prepare":
        return name(music.prepare(args[0], sign_in=args[1] if len(args) > 1 else True))
    if name_ == "music.sound":
        return asyncio.run(together(args))
    if name_ == "music.beside":
        return beside(*args)
    if name_ == "lyrics.lyrics":
        return words(music.lyrics(*args))
    if name_ == "lyrics.other":
        track, wrong, doubted = args
        others, silent = music.other_lyrics(track, wrong, doubted=doubted)
        return [[words(one) for one in others], silent]
    return getattr(music, name_.partition(".")[2])(*args, **kwargs)
