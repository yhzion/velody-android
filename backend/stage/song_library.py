"""What is known for good of the recordings that are played: their words with the times at which the voice was heard to sing them, their dance and
the videos it was read from, the album they are on and its cover.

One private SQLite file beside the stage's folder, never in it, for what lies in there goes out under /media/. A recording is the upload with its
eleven letters. Whoever has come first under them stays: what calls itself otherwise or has another length is refused, not written over it.
Nothing here is taken on trust again: words are heard anew before they are shown (songs.py), a dance counts only while its files are those
that were read, a cover only while it is whole. No address of any sound or video is kept, only the page of an album in the shop.
"""
from __future__ import annotations

import functools
import hashlib
import io
import json
import logging
import math
import os
import re
import sqlite3
import stat
import time
import urllib.parse
import zipfile
import zlib
from collections.abc import Callable
from contextlib import closing
from pathlib import Path

import numpy as np
from PIL import Image

import finder
import music
import skeleton
from common import DATA

log = logging.getLogger("song_library")
DATABASE = DATA.parent / (DATA.name + "-library.sqlite3")
SUPPLIED = "supplied"  # the source of words that somebody has handed in; of what nobody has heard yet they are tried first
SAME_S = 2.0  # one upload is told to be so much longer or shorter at the most
COVER = 400  # pixels
GAP_MS = 200  # without a picture: there a span of a dance ends
RETRY_S = (1, 3)  # before the shop is asked again
SHOPS = ("us", "kr", "jp")
SCHEMA = """
CREATE TABLE IF NOT EXISTS recordings(
    id TEXT PRIMARY KEY, song TEXT NOT NULL, title TEXT NOT NULL, artist TEXT NOT NULL, upload TEXT NOT NULL, seconds REAL);
CREATE TABLE IF NOT EXISTS lyrics(
    recording TEXT NOT NULL REFERENCES recordings(id), source TEXT NOT NULL, verified INTEGER NOT NULL, lines TEXT NOT NULL, kept REAL NOT NULL,
    PRIMARY KEY(recording, source));
CREATE TABLE IF NOT EXISTS dances(
    recording TEXT PRIMARY KEY REFERENCES recordings(id), file TEXT NOT NULL, stamp TEXT NOT NULL, points INTEGER NOT NULL,
    start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS spans(
    recording TEXT NOT NULL REFERENCES recordings(id), first INTEGER NOT NULL, pictures INTEGER NOT NULL, start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL,
    video TEXT NOT NULL, begins REAL NOT NULL, mirrored INTEGER NOT NULL, who INTEGER NOT NULL, PRIMARY KEY(recording, first));
CREATE TABLE IF NOT EXISTS releases(
    song TEXT PRIMARY KEY, title TEXT NOT NULL, artist TEXT NOT NULL, album TEXT NOT NULL, released TEXT NOT NULL, seconds REAL NOT NULL,
    link TEXT NOT NULL, image BLOB NOT NULL, digest TEXT NOT NULL);
"""


def _open() -> sqlite3.Connection:
    if DATABASE.is_symlink():
        raise OSError(f"{DATABASE} leads elsewhere")
    if not DATABASE.exists():
        DATABASE.parent.mkdir(parents=True, exist_ok=True)
        try:
            os.close(os.open(DATABASE, os.O_CREAT | os.O_EXCL | os.O_RDWR, 0o600))  # only when it is new: closing a file takes SQLite's locks on it away
        except FileExistsError:  # somebody else was as quick
            pass
    if stat.S_IMODE(DATABASE.stat().st_mode) != 0o600:
        DATABASE.chmod(0o600)
    db = sqlite3.connect(DATABASE, timeout=2)
    try:
        db.row_factory = sqlite3.Row
        db.executescript(SCHEMA)
    except sqlite3.Error:
        db.close()
        raise
    return db


def _or(otherwise):
    """A song goes on without its library: what cannot be read or written is told in the log."""
    def around(work):
        @functools.wraps(work)
        def safely(*args, **more):
            try:
                return work(*args, **more)
            except (OSError, sqlite3.Error) as why:
                log.warning("%s: %s", work.__name__, repr(why)[:200])
                return otherwise() if callable(otherwise) else otherwise
        return safely
    return around


# ------------------------------------------------------------------ which recording, which song

_ID = re.compile(r"(?!velody-)[A-Za-z0-9_-]{11}")  # hers are nobody else's
_OTHER = re.compile(r"remix|리믹스|\blive\b|라이브|first take|acoustic|어쿠스틱|\binst\b|instrumental|karaoke|노래방|\bmr\b|\bcover(?:ed)?\b|커버|\bsped\b|\bslowed\b|nightcore|"
                    r"\b8d\b|mash ?up|매시업|medley|메들리|\bdemo\b|remaster|리마스터|\bver\b|version|버전|\bedit\b", re.I)
_THE_ONE = re.compile(r"\b(?:album|original|official|full)\s+(?:version\b|ver\b\.?)", re.I)
_BRACKET = re.compile(r"[(\[]([^)\]]*)[)\]]")
_PARTED = re.compile(r"(.+?)\s+(?:[-–—|]\s+(.+)|['‘\"“](.+)['’\"”])")  # "singer - song", "singer 'song'"
GATHERED = re.compile(r"best|hits?\b|collection|greatest|remix|first take|scream|live|베스트|골든|히트|모음|ベスト", re.I)  # an album that only gathers old songs


def _bare(text: str) -> str:
    return "".join(music._tokens(text))


def version(title: str) -> frozenset[str]:
    """What makes it another recording than that of the record, in the title's own words; empty for the one of the record."""
    title = _THE_ONE.sub(" ", title)
    parts = [*_BRACKET.findall(title), *re.split(r"\s+[-–—|:]\s+|[|ㅣ]", _BRACKET.sub(" ", title))]
    return frozenset(_bare(music._NOISE_RE.sub(" ", part)) for part in parts if _OTHER.search(part))


def _names(title: str, artist: str) -> set[tuple[str, str, frozenset[str]]]:
    """(song, singer, what else stands in brackets) as this title may be read. The other name of a song in its brackets does not make it that song."""
    clean = music._clean_title(_BRACKET.sub(lambda m: " " if _OTHER.search(m[1]) else m[0], title))
    pairs = [(clean, artist)]
    if m := _PARTED.fullmatch(clean):
        pairs.append((m[2] or m[3], m[1]))
    return {(_bare(_BRACKET.sub(" ", song)) or _bare(song), name, frozenset(map(_bare, _BRACKET.findall(song))) - {""})
            for song, by in pairs if _bare(song) for name in music._called(by)}


def alike(title: str, artist: str, other: str, by: str) -> bool:
    """The same song by the same singer in the same version, as both are written."""
    return version(title) == version(other) and any(
        a[:2] == b[:2] and (not a[2] or not b[2] or bool(a[2] & b[2])) for a in _names(title, artist) for b in _names(other, by))


def _song(title: str, artist: str) -> str:
    return hashlib.sha1("|".join((_bare(music._clean_title(title)), _bare(artist), *sorted(version(title)))).encode()).hexdigest()


def _said(track: dict) -> dict:
    """What a track says of itself, and nothing else of it."""
    video, length = track.get("video") or {}, track.get("duration_ms")
    return {**{k: str(track.get(k) or "").strip()[:300] for k in ("id", "title", "artist")}, "upload": str(video.get("title") or "").strip()[:300],
            "channel": str(video.get("channel") or "").strip()[:300], "seconds": length / 1000 if _number(length) and length > 0 else None}


def recognised(track: dict) -> bool:
    """Whether this is a recording that can be known again: an upload with a name, not a song of her own."""
    said = _said(track)
    return bool(_ID.fullmatch(said["id"]) and _names(said["title"], said["artist"])) and "_sung" not in track


def _same(row: sqlite3.Row, said: dict) -> bool:
    if row["seconds"] and said["seconds"] and abs(row["seconds"] - said["seconds"]) > SAME_S:
        return False
    if _bare(row["upload"]) and _bare(row["upload"]) == _bare(said["upload"]):
        return True
    return any(alike(row["title"], row["artist"], title, by) for title, by in ((said["title"], said["artist"]), (said["upload"], said["channel"])) if title and by)


def _found(db: sqlite3.Connection, track: dict) -> str | None:
    """The id of a track that is the recording kept under it."""
    if not recognised(track):
        return None
    said = _said(track)
    row = db.execute("SELECT * FROM recordings WHERE id = ?", (said["id"],)).fetchone()
    return said["id"] if row and _same(row, said) else None


def _entered(db: sqlite3.Connection, track: dict) -> str | None:
    """The same for one that is to be kept, in a transaction of its own; None when another recording has the id."""
    db.execute("BEGIN IMMEDIATE")
    said = _said(track)
    db.execute("INSERT OR IGNORE INTO recordings VALUES(:id, :song, :title, :artist, :upload, :seconds)", {**said, "song": _song(said["title"], said["artist"])})
    if not _found(db, track):
        log.warning("%s is kept as another recording than %s by %s", said["id"], said["title"], said["artist"])
        return None
    db.execute("UPDATE recordings SET upload = CASE upload WHEN '' THEN :upload ELSE upload END, seconds = coalesce(seconds, :seconds) WHERE id = :id", said)
    return said["id"]


@_or(None)
def recording(track_id: str) -> dict | None:
    """The track that is kept under an id: {"id", "title", "artist", "duration_ms"}."""
    if not DATABASE.is_file():
        return None
    with closing(_open()) as db:
        row = db.execute("SELECT * FROM recordings WHERE id = ?", (track_id,)).fetchone()
    return _track(row) if row else None


def _track(row: sqlite3.Row) -> dict:
    return {"id": row["id"], "title": row["title"], "artist": row["artist"], "duration_ms": round((row["seconds"] or 0) * 1000)}


# ------------------------------------------------------------------ the words

def _number(x) -> bool:
    return isinstance(x, (int, float)) and not isinstance(x, bool) and math.isfinite(x)


def _whole(timed: list, seconds: float | None) -> list[dict]:
    """The lines with nothing but what belongs to them, or [] when one of them is not as the ear gives them."""
    out: list[dict] = []
    for line in timed if isinstance(timed, list) and len(timed) <= 1000 else ():
        if not isinstance(line, dict):
            return []
        n, t, end, text, chars = (line.get(k) for k in ("n", "t", "end", "text", "chars"))
        if (not isinstance(text, str) or not text.strip() or len(text) > 500 or "://" in text or not isinstance(n, int) or not isinstance(chars, list) or not chars
                or not all(map(_number, (t, end, *chars))) or not 0 <= t <= end or min(chars) < 0 or any(b < a - 0.05 for a, b in zip(chars, chars[1:]))
                or seconds and t > seconds + SAME_S or out and (n <= out[-1]["n"] or t < out[-1]["t"])):
            return []
        out.append({"n": n, "t": t, "end": end, "text": text, "chars": chars})
    return out


@_or(False)
def remember(track: dict, lines: list, *, verified: bool, source: str) -> bool:
    """Keeps timed lines of a recording, {"n", "t", "end", "text", "chars"}. `verified`: the voice of this very recording was heard to sing them.
    What is not never takes the place of what is. False when nothing was kept."""
    said = _said(track)
    if not recognised(track) or not (whole := _whole(lines, said["seconds"])):
        return False
    with closing(_open()) as db, db:
        if not (name := _entered(db, track)):
            return False
        if verified:
            db.execute("DELETE FROM lyrics WHERE recording = ? AND verified = 1", (name,))
        done = db.execute("""INSERT INTO lyrics VALUES(?, ?, ?, ?, ?) ON CONFLICT(recording, source) DO UPDATE SET verified = excluded.verified, lines = excluded.lines, kept = excluded.kept
                             WHERE excluded.verified >= lyrics.verified""", (name, source[:80], int(verified), json.dumps(whole, ensure_ascii=False), time.time()))
        return done.rowcount > 0


@_or(None)
def offered(track: dict) -> dict | None:
    """The best words that are kept for a recording, {"lines", "source", "verified"}. Verified or not, the ear has to find them again before anybody sees them."""
    if not DATABASE.is_file():
        return None
    with closing(_open()) as db:
        if not (name := _found(db, track)):
            return None
        rows = db.execute("SELECT * FROM lyrics WHERE recording = ? ORDER BY verified DESC, source = ? DESC, kept DESC", (name, SUPPLIED)).fetchall()
    for row in rows:
        try:
            whole = _whole(json.loads(row["lines"]), _said(track)["seconds"])
        except ValueError:
            continue
        if whole:
            return {"lines": whole, "source": row["source"], "verified": bool(row["verified"])}
    return None


def lines(track: dict) -> list[dict]:
    """The lines that the voice of this recording was heard to sing, {"n", "t", "end", "text", "chars"} in seconds; [] when there are none."""
    kept = offered(track)
    return kept["lines"] if kept and kept["verified"] else []


# ------------------------------------------------------------------ the dances

def _stamp(file: Path) -> str:
    """Tells a dance and its points from any that are written later."""
    out = []
    for one in (file, skeleton.keypoints(file)):
        try:
            about = one.stat()
            out.append(f"{about.st_size}:{about.st_mtime_ns}")
        except FileNotFoundError:
            out.append("-")
    return " ".join(out)


def _spans(file: Path, videos: list) -> list[tuple]:
    """(first row, rows, from ms, to ms, video, its second at which the song begins, whether it was a mirror, dancer) of the points beside a dance: one for every
    stretch in which video and dancer stay the same. ValueError when the file is not as skeleton.py writes it."""
    try:
        with np.load(skeleton.keypoints(file)) as kept:
            points = {k: kept[k] for k in ("t", "xyz", "score", "box", "video", "who", "size")}  # all of them: a file that breaks off tells so only when it is read
    except (OSError, EOFError, KeyError, TypeError, zipfile.BadZipFile, zlib.error) as why:
        raise ValueError(repr(why)) from why
    t, video, who = points["t"], points["video"], points["who"]
    n = len(t) if t.ndim else 0
    shapes = {"t": (n,), "xyz": (n, 133, 3), "score": (n, 133), "box": (n, 4), "video": (n,), "who": (n,), "size": (len(points["size"]) if points["size"].ndim else 0, 2)}
    if not n or any(points[k].shape != shape or points[k].dtype.kind not in "iu" for k, shape in shapes.items()):
        raise ValueError("not the points of a dance")
    t, video, who = t.astype(np.int64), video.astype(np.int64), who.astype(np.int64)
    if (np.diff(t) <= 0).any() or video.min() < 0 or video.max() >= min(len(videos), len(points["size"])):
        raise ValueError("points out of order, or of no known video")
    ends = np.flatnonzero((np.diff(video) != 0) | (np.diff(who) != 0) | (np.diff(t) > GAP_MS)) + 1
    out = []
    for a, z in zip(np.r_[0, ends].tolist(), np.r_[ends, n].tolist()):
        source = videos[video[a]]
        if not isinstance(source, dict) or not re.fullmatch(r"[\w-]{1,64}", str(source.get("id"))) or not _number(source.get("offset")):
            raise ValueError("a video without a name or a beginning")
        out.append((a, z - a, int(t[a]), int(t[z - 1]), source["id"], float(source["offset"]), int(bool(source.get("mirrored"))), int(who[a])))
    return out


@_or("unsaved")
def index_dance(file: Path) -> str:
    """Enters a dance of skeleton.py and the points beside it: "indexed", "unchanged", "malformed points" (the dance is entered without them), "malformed", "collision"
    (its id belongs to another recording) or "unsaved"."""
    file = Path(file).absolute()
    if file.is_symlink() or not file.is_file() or skeleton.keypoints(file).is_symlink():
        return "malformed"
    stamp = _stamp(file)  # before it is read: what is written meanwhile is another one
    song = (skeleton.head_of(file) or {}).get("song")
    if not isinstance(song, dict):
        return "malformed"
    seconds = song.get("seconds")
    track = {**{k: song.get(k) for k in ("id", "title", "artist")}, "duration_ms": seconds * 1000 if _number(seconds) else None}
    if not recognised(track) or file.name != f"{track['id']}.jsonl":
        return "malformed"
    with closing(_open()) as db:
        row = _found(db, track) and db.execute("SELECT file, stamp FROM dances WHERE recording = ?", (track["id"],)).fetchone()
    if row and tuple(row) == (str(file), stamp):
        return "unchanged"
    try:
        head, body = skeleton.read(file) or ({}, {})
        t = body["t"]
        if (np.diff(t) <= 0).any() or not all(np.isfinite(v).all() for v in body.values()):
            return "malformed"
    except (ValueError, IndexError, KeyError, TypeError):  # it breaks off, or is something else
        return "malformed"
    spans, broken = [], False
    if skeleton.keypoints(file).exists():
        try:
            spans = _spans(file, head.get("videos") if isinstance(head.get("videos"), list) else [])
        except ValueError as why:
            log.warning("the points of %s: %s", file.name, str(why)[:160])
            broken = True
    with closing(_open()) as db, db:
        if not (name := _entered(db, track)):
            return "collision"
        db.execute("INSERT OR REPLACE INTO dances VALUES(?, ?, ?, ?, ?, ?)", (name, str(file), stamp, len(spans) > 0, round(float(t[0]) * 1000), round(float(t[-1]) * 1000)))
        db.execute("DELETE FROM spans WHERE recording = ?", (name,))
        db.executemany("INSERT INTO spans VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?)", ((name, *span) for span in spans))
    return "malformed points" if broken else "indexed"


@_or(None)
def dance(track: dict) -> dict | None:
    """The dance of a recording, {"file", "points": file or None, "start", "end", "spans"}, as long as its files are those that were indexed. Of a span: `first` and `pictures`, its rows
    in the points; `start` and `end` in the song; `video`, its page; `from`, the second of the video that is its start; `mirrored`; `who`."""
    if not DATABASE.is_file():
        return None
    with closing(_open()) as db:
        if not (name := _found(db, track)) or not (row := db.execute("SELECT * FROM dances WHERE recording = ?", (name,)).fetchone()):
            return None
        spans = db.execute("SELECT * FROM spans WHERE recording = ? ORDER BY first", (name,)).fetchall()
    file = Path(row["file"])
    if _stamp(file) != row["stamp"]:
        return None
    return {"file": file, "points": skeleton.keypoints(file) if row["points"] else None, "start": row["start_ms"] / 1000, "end": row["end_ms"] / 1000, "spans": [
        {"first": s["first"], "pictures": s["pictures"], "start": s["start_ms"] / 1000, "end": s["end_ms"] / 1000, "video": f"https://www.youtube.com/watch?v={s['video']}",
         "from": s["start_ms"] / 1000 + s["begins"], "mirrored": bool(s["mirrored"]), "who": s["who"]} for s in spans]}


# ------------------------------------------------------------------ the albums

def webp(picture: Image.Image) -> bytes:
    """A small copy of a cover, to be shown."""
    small, out = picture.convert("RGB"), io.BytesIO()
    small.thumbnail((COVER, COVER), Image.Resampling.LANCZOS)
    small.save(out, "WEBP", quality=86)
    return out.getvalue()


def _is_cover(image: bytes) -> bool:
    try:
        with finder.opened(image) as picture:
            picture.load()
            return picture.format == "WEBP" and 100 <= min(picture.size) and max(picture.size) <= min(COVER, 1.1 * min(picture.size))
    except (OSError, ValueError):
        return False


def entry(row: dict) -> dict:
    """A song as Apple's shop lists it, in the words of this library."""
    link = urllib.parse.urlsplit(row.get("trackViewUrl") or "")
    safe = link.scheme == "https" and link.netloc in ("music.apple.com", "itunes.apple.com")
    song = urllib.parse.parse_qs(link.query).get("i", [""])[0]
    return {"title": row.get("trackName") or "", "artist": row.get("artistName") or "", "album": music._EDITION_RE.sub("", row.get("collectionName") or "").strip(),
            "released": (row.get("releaseDate") or "")[:10], "seconds": (row.get("trackTimeMillis") or 0) / 1000,
            "link": f"https://{link.netloc}{link.path}" + (f"?i={song}" if song.isdecimal() else "") if safe else ""}


def _is_of(about: dict, said: dict) -> bool:
    """Whether an entry of the shop is this recording: by its name, its singer, its version and, where it is known, its length."""
    return bool(about["album"] and about["seconds"] > 0 and alike(said["title"], said["artist"], about["title"], about["artist"])
                and (said["seconds"] is None or abs(said["seconds"] - about["seconds"]) <= music.SAME_LENGTH_S))


@_or(False)
def keep_release(track: dict, about: dict, image: bytes) -> bool:
    """Keeps the album of a song, an entry(), and its cover, a webp(). Only of the shop, and only when it is strictly this song; another length of it that is kept already stays."""
    said = _said(track)
    if not said["title"] or not said["artist"] or not _is_of(about, said) or not _is_cover(image):
        return False
    with closing(_open()) as db, db:
        return db.execute("""INSERT INTO releases VALUES(:song, :title, :artist, :album, :released, :seconds, :link, :image, :digest) ON CONFLICT(song) DO UPDATE SET
                             title = excluded.title, artist = excluded.artist, album = excluded.album, released = excluded.released, seconds = excluded.seconds, link = excluded.link,
                             image = excluded.image, digest = excluded.digest WHERE abs(releases.seconds - excluded.seconds) <= :near""",
                          {**about, "song": _song(said["title"], said["artist"]), "image": image, "digest": hashlib.sha256(image).hexdigest(), "near": music.SAME_LENGTH_S}).rowcount > 0


@_or(None)
def release(track: dict) -> dict | None:
    """The album of a song, {"title", "artist", "album", "released", "seconds", "link", "image": WebP}; None when it is not known or its cover is damaged."""
    if not DATABASE.is_file():
        return None
    said = _said(track)
    with closing(_open()) as db:
        row = db.execute("SELECT * FROM releases WHERE song = ?", (_song(said["title"], said["artist"]),)).fetchone()
    if not row or not _is_of(dict(row), said) or hashlib.sha256(row["image"]).hexdigest() != row["digest"]:
        return None
    return {k: row[k] for k in ("title", "artist", "album", "released", "seconds", "link", "image")}


@_or(list)
def without_album() -> list[dict]:
    """The recordings whose album or cover is not known, as tracks."""
    if not DATABASE.is_file():
        return []
    with closing(_open()) as db:
        tracks = [_track(row) for row in db.execute("SELECT * FROM recordings ORDER BY id")]
    return [track for track in tracks if not release(track)]


def _patiently(fetch: Callable[[str, float, int], bytes], url: str, limit: int) -> bytes:
    pauses = iter(RETRY_S)
    while True:
        try:
            return fetch(url, 6, limit)
        except OSError as why:
            code, pause = getattr(why, "code", None), next(pauses, None)
            if pause is None or code and code < 500 and code not in (403, 429):  # the shop says 403 when it is asked too often
                raise
            time.sleep(pause)


def find_release(track: dict, fetch: Callable[[str, float, int], bytes] = finder.fetch) -> tuple[dict, bytes] | None:
    """Asks Apple's shop for the album of a recording whose length is known: the entry and the cover. This goes to the internet, and nothing of the stage calls it.
    An OSError when nobody answers."""
    said = _said(track)
    if not said["title"] or not said["artist"] or not said["seconds"]:
        return None
    clean = music._clean_title(said["title"])
    term = " ".join((m[1], m[2] or m[3])) if (m := _PARTED.fullmatch(clean)) else f"{said['artist']} {clean}"
    for country in SHOPS:
        asked = urllib.parse.urlencode({"term": term, "entity": "song", "limit": 50, "country": country})
        rows = json.loads(_patiently(fetch, f"{music.SHOP}search?{asked}", 4_000_000))["results"]
        fits = [(about, row) for row in rows if _is_of(about := entry(row), said)]
        fits.sort(key=lambda fit: (bool(GATHERED.search(fit[0]["album"])), str(fit[1].get("collectionName")).endswith("- Single"), abs(fit[0]["seconds"] - said["seconds"])))
        for about, row in fits:
            art = str(row.get("artworkUrl100") or "")
            at = urllib.parse.urlsplit(art)
            if at.scheme == "https" and (at.hostname or "").endswith(".mzstatic.com"):
                return about, webp(finder.opened(_patiently(fetch, art.replace("100x100", "600x600"), 8_000_000)))
    return None
