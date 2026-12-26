"""Moments worth looking at in how a performance was filmed, kept in the private library of songs. Two things that never mix:

  "camera"           what a real camera did: the rail and the cuts that formation.recover() has measured on the stage. record() keeps it, camera() tells it
  "subject-framing"  how large and where the dancer is in the picture of a video of the dance. framing() keeps it, subject() tells it. The dancer may have
                     walked and the camera stood still, or the other way round: it is a box that was followed, and says nothing about a camera

Each has a table of its own, and every window that is told names its basis. Nothing here opens a video or goes to the internet."""
from __future__ import annotations

import json
import math
import sqlite3
from collections import Counter
from contextlib import closing
from itertools import pairwise
from pathlib import Path

import numpy as np

import formation
import skeleton
import song_library

FPS = formation.FPS
RULES = 1  # one more whenever framing() reckons otherwise: what was sampled before is sampled again
CAMERA, SUBJECT = "camera", "subject-framing"
SURE = 0.6  # a window of less confidence is not active
INFERRED = 0.6  # confidence of a cut that only the leap of everybody has shown
# how far something has to go, one way, to be a movement: degrees, logarithm of the range, standing heights
RAIL = {"azimuth": 6.0, "elevation": 4.0, "roll": 3.0, "range": math.log(1.15), "aim_x": 0.2, "aim_y": 0.15, "aim_z": 0.2}
# logarithm of the size, share of the picture's width, steps of SHOWN
FRAME = {"size": math.log(1.25), "across": 0.15, "crop": 1.0}
SHOWN = ("bust", "hips", "knees", "full")  # how far down the dancer is seen
COUNT_S = 0.5  # of a phrase, whose tempo is not kept beside the dance
AROUND_S = 1.0  # that are looked at before and after a phrase
GAP_S = 0.1  # between two pictures: more is a gap
SUDDEN_S = 0.1
STEADY = 15  # pictures whose middle value counts: a limb that is read wrongly for a moment is no change
SCHEMA = f"""
CREATE TABLE IF NOT EXISTS shot_camera(
    recording TEXT NOT NULL, edition TEXT NOT NULL, first INTEGER NOT NULL, till INTEGER NOT NULL, kind TEXT NOT NULL, source TEXT NOT NULL, type TEXT NOT NULL,
    begins REAL, before TEXT NOT NULL, after TEXT NOT NULL, confidence REAL NOT NULL, active INTEGER NOT NULL, why TEXT, PRIMARY KEY(recording, edition, first, kind));
CREATE TABLE IF NOT EXISTS shot_sampled(recording TEXT PRIMARY KEY, stamp TEXT NOT NULL, refused TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS shot_framing(
    recording TEXT NOT NULL, basis TEXT NOT NULL CHECK(basis = '{SUBJECT}'), start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL, kind TEXT NOT NULL, video TEXT NOT NULL,
    begins REAL NOT NULL, mirrored INTEGER NOT NULL, before TEXT NOT NULL, after TEXT NOT NULL, confidence REAL NOT NULL, PRIMARY KEY(recording, start_ms, kind));
"""


def _open() -> sqlite3.Connection:
    db = song_library._open()
    try:
        db.executescript(SCHEMA)
    except sqlite3.Error:
        db.close()
        raise
    return db


def _swings(v: np.ndarray, least: float) -> list[tuple[int, int]]:
    """(first, last) of every way up or down by `least` or more, without the rest before and after it. A smaller way back does not end it."""
    ways, low, high, way = [], 0, 0, 0
    for i in range(1, len(v)):
        if way >= 0 and v[i] > v[high]:
            high = i
        if way <= 0 and v[i] < v[low]:
            low = i
        if way == 0 and v[high] - v[low] >= least:
            way = 1 if high > low else -1
        elif way > 0 and v[high] - v[i] >= least:
            ways.append((low, high))
            low, way = i, -1
        elif way < 0 and v[i] - v[low] >= least:
            ways.append((high, low))
            high, way = i, 1
    if way:
        ways.append((low, high) if way > 0 else (high, low))
    out = []
    for a, z in ways:
        done = (v[a: z + 1] - v[a]) / (v[z] - v[a])
        first = int(np.flatnonzero(done <= 0.05)[-1])
        out.append((a + first, a + first + int((done[first:] >= 0.95).argmax())))
    return out


# ------------------------------------------------------------------ what the camera did

def record(manifest: dict, recovered: dict) -> list[dict]:
    """Keeps the movements and the cuts of the camera of an edition, instead of those kept before, and tells them as camera(..., every=True) does.

    `manifest` is that of editions.py, `recovered` the answer of formation.recover() for the same frames. Every direction of the rail is looked at by
    itself, and only within a stretch that was reckoned as one: from one stretch to the next the rail may leap though no camera moved.
    A ValueError when the two are not of the same performance, clock or sources."""
    song, edition, n = manifest["recording"], manifest["edition"], recovered["frames"]
    if recovered["fps"] != FPS or song["frames"] != n or recovered["edition"] not in (None, edition):
        raise ValueError("not the clock or the performance of the manifest")
    rail, blocked = recovered["camera"], [b for b in recovered["blockers"] if b["scope"] == "camera"]
    name = rail["source"] if rail else next((b["id"] for b in blocked), None)
    source, read, begins, proven = {"type": ""}, {"geometry": []}, None, False
    if name is not None:
        source = next((s for s in manifest["sources"] if s["id"] == name), None)
        read = next((s for s in recovered["sources"] if s["id"] == name), None)
        if source is None or read is None:
            raise ValueError(f"the camera is that of {name!r}, which is no source of the manifest")
        begins = source.get("offset")
        proven = source["type"] == read["kind"] and source["status"] == "analysed" and source.get("performance") == edition and begins is not None
    ways = np.full((n, len(RAIL)), np.nan)
    if rail:
        ways = np.column_stack([rail["rail"][:, :3], np.log(rail["rail"][:, 3]), rail["aim"]])
    known = np.isfinite(ways).all(1)
    disputed, inferred = np.zeros(n, bool), set()
    for c in recovered["conflicts"]:
        if c["kind"] in ("position", "identity") and not c["settled"] and name in (c["source"], c["against"]):
            disputed[c["from"]: c["till"]] = True
        elif c["kind"] == "unmarked_cut" and c["source"] == name:
            inferred |= {c["from"] - 1, c["from"], c["from"] + 1}

    def view(i: int) -> str:
        if not known[i]:
            return "null"
        yaw, up, roll, far = (round(float(x), 4) for x in rail["rail"][i])
        return json.dumps({"azimuth": yaw, "elevation": up, "roll": roll, "range": far, "aim": [round(float(x), 4) for x in rail["aim"][i]]})

    rows = []

    def keep(kind: str, a: int, z: int, sure: float, why: str | None) -> None:
        why = why or (None if proven else "source") or (None if sure >= SURE else "unsure")
        rows.append((song["id"], edition, a, z, kind, name or "", source["type"], begins, view(max(0, a - 1) if kind == "cut" else a), view(z - 1), round(sure, 3), why is None, why))

    for b in blocked:
        keep("unknown", b["from"], b["till"], 0.0, b["why"])
    for g in read["geometry"]:
        if g["how"] is None:
            continue
        fits = max(0.0, 1 - g["rms"] / (2 * formation.MISFIT)) * min(1.0, g["contacts"] / formation.CONTACTS)
        for s, e in formation._runs(known[g["from"]: g["till"]]):
            s, e = s + g["from"], e + g["from"]
            v = ways[s:e].copy()
            v[:, [0, 2]] = np.unwrap(v[:, [0, 2]], axis=0, period=360)
            for k, (kind, least) in enumerate(RAIL.items()):
                for a, z in _swings(v[:, k], least):
                    a, z = s + a, s + z + 1
                    keep(kind, a, z, float(rail["observed"][a:z].mean()) * fits, "conflict" if disputed[a:z].any() else None)
    for one, two in pairwise(read["geometry"]):
        if one["shot"] != two["shot"] and one["till"] == two["from"]:  # with a hole between them nobody has seen the cut
            keep("cut", two["from"], two["from"] + 1, INFERRED if two["from"] in inferred else 1.0, None)
    with closing(_open()) as db, db:
        db.execute("DELETE FROM shot_camera WHERE recording = ? AND edition = ?", (song["id"], edition))
        db.executemany("INSERT INTO shot_camera VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", rows)
    return camera(song["id"], edition, every=True)


def camera(recording: str, edition: str, every: bool = False) -> list[dict]:
    """What the camera of an edition did, in the order of time; with `every` also what is not active, and in "why" the reason.

    {"basis": "camera", "kind": "cut" | a key of RAIL | "unknown", "from", "till": frames of the recording, half open, "source", "type": "broadcast" or "wide", as in the
    manifest, "video_from", "video_till": seconds of the source, "before", "after": the rail there or None, "confidence": 0 to 1, "active", "why"}. A cut is at "from"."""
    if not song_library.DATABASE.is_file():
        return []
    with closing(_open()) as db:
        rows = db.execute("SELECT * FROM shot_camera WHERE recording = ? AND edition = ? AND active >= ? ORDER BY first, kind", (recording, edition, int(not every))).fetchall()
    return [{"basis": CAMERA, "kind": r["kind"], "from": r["first"], "till": r["till"], "source": r["source"], "type": r["type"],
             **{f"video_{k}": None if r["begins"] is None else round(r[at] / FPS + r["begins"], 3) for k, at in (("from", "first"), ("till", "till"))},
             "before": json.loads(r["before"]), "after": json.loads(r["after"]), "confidence": r["confidence"], "active": bool(r["active"]), "why": r["why"]} for r in rows]


# ------------------------------------------------------------------ how the dancer is framed

def _steady(v: np.ndarray) -> np.ndarray:
    return np.median(np.lib.stride_tricks.sliding_window_view(np.pad(v, STEADY // 2, mode="edge"), STEADY), axis=1)


def _framed(xy: np.ndarray, score: np.ndarray, box: np.ndarray, size: np.ndarray) -> np.ndarray:
    """(n, 3) of every picture: logarithm of the standing height in heights of the picture, place from its middle in widths, number in SHOWN."""
    high, wide = size
    seen = (score > formation.SEEN) & (xy >= 0).all(2) & (xy < [wide, high]).all(2)
    tall = formation._tall(xy / high, score, box / high)
    trunk = score[:, [5, 6, 11, 12]] > formation.SEEN
    across = (xy[:, [5, 6, 11, 12], 0] * trunk).sum(1) / np.maximum(trunk.sum(1), 1) / wide - 0.5
    i, there = np.arange(len(xy)), np.flatnonzero(trunk.any(1))
    across = np.interp(i, there, across[there])
    down = [seen[:, [skeleton.P[f"{joint}L"], skeleton.P[f"{joint}R"]]].any(1) for joint in ("ankle", "knee", "hip")]
    return np.column_stack([_steady(np.log(tall)), _steady(across), _steady(np.select(down, [3, 2, 1], 0))])


def _phrases(head: dict) -> list[tuple[float, float]]:
    """The places at which the point of a dance was seen, in seconds of the song. Where it is only sung again nobody has looked."""
    return [(p["at"], p["at"] + part["counts"] * COUNT_S) for part in head.get("parts") or [] for p in part["places"] if p["why"] == "seen"]


def _changes(points: dict, phrases: list[tuple[float, float]], videos: list[dict]) -> tuple[list[tuple], Counter]:
    """Rows of shot_framing without the recording, and why phrases were refused: "conflict", another dancer or video comes in; "gap"; "unsure"."""
    t, video, who = points["t"], points["video"].astype(int), points["who"].astype(int)
    other = (np.diff(video) != 0) | (np.diff(who) != 0)
    piece = np.r_[0, np.cumsum(other | (np.diff(t) > GAP_S))]
    sure = points["score"][:, [5, 6]].mean(1)  # the shoulders are in every picture that shows a dancer
    good: dict[int, list[list[float]]] = {}
    refused: Counter = Counter()
    for a, z in sorted(set(phrases)):
        inside = np.flatnonzero((t >= a) & (t <= z))
        if len(inside) and other[inside[0]: inside[-1]].any():
            refused["conflict"] += 1
        elif not len(inside) or piece[inside[0]] != piece[inside[-1]] or t[inside[0]] - a > GAP_S or z - t[inside[-1]] > GAP_S:
            refused["gap"] += 1
        elif np.median(sure[inside]) < SURE or (sure[inside] <= formation.SEEN).mean() > 0.1:
            refused["unsure"] += 1
        else:
            spans = good.setdefault(int(piece[inside[0]]), [])
            if spans and a - AROUND_S <= spans[-1][1]:  # two phrases next to each other show the same change once
                spans[-1][1] = max(spans[-1][1], z + AROUND_S)
            else:
                spans.append([a - AROUND_S, z + AROUND_S])
    rows = []
    for k, spans in good.items():
        for a, z in spans:
            there = np.flatnonzero((piece == k) & (t >= a) & (t <= z))
            first, source = there[0], videos[video[there[0]]]
            v = _framed(points["xyz"][there, :formation.BODY, :2], points["score"][there, :formation.BODY], points["box"][there].astype(float), points["size"][video[first]].astype(float))
            told = [json.dumps({"size": round(math.exp(s), 3), "across": round(float(x), 3), "crop": SHOWN[int(c)]}) for s, x, c in v]
            for c, (kind, least) in enumerate(FRAME.items()):
                for b, e in _swings(v[:, c], least):
                    trust = float(np.median(sure[there[max(0, b - STEADY // 2): e + STEADY // 2 + 1]]))
                    if trust >= SURE:
                        rows.append((SUBJECT, round(float(t[first + b]) * 1000), round(float(t[first + e]) * 1000), kind, source["id"], float(source["offset"]), bool(source.get("mirrored")),
                                     told[b], told[e], round(trust, 3)))
    return rows, refused


def _subject(db: sqlite3.Connection, recording: str) -> list[dict]:
    return [{"basis": r["basis"], "kind": r["kind"], "start": r["start_ms"] / 1000, "end": r["end_ms"] / 1000, "sudden": r["end_ms"] - r["start_ms"] <= SUDDEN_S * 1000,
             "video": r["video"], "video_from": round(r["start_ms"] / 1000 + r["begins"], 3), "video_till": round(r["end_ms"] / 1000 + r["begins"], 3), "mirrored": bool(r["mirrored"]),
             "before": json.loads(r["before"]), "after": json.loads(r["after"]), "confidence": r["confidence"]}
            for r in db.execute("SELECT * FROM shot_framing WHERE recording = ? ORDER BY start_ms, kind", (recording,))]


def _track(file: Path) -> dict:
    song = skeleton.head_of(file)["song"]
    return {**{k: song.get(k) for k in ("id", "title", "artist")}, "duration_ms": (song.get("seconds") or 0) * 1000}


def _mark(file: Path) -> str:
    """Tells the files and the rules by which they were sampled from any later ones."""
    return f"{RULES} {song_library._stamp(file)}"


@song_library._or(lambda: {"state": "unsaved", "windows": [], "refused": {}})
def framing(file: Path) -> dict:
    """Samples the points beside a dance of skeleton.py around the phrases that were seen, and keeps where the framing of the DANCER changes. No camera is told by it.

    {"state": "sampled", "unchanged", "no points" or what song_library.index_dance() says of a dance that it does not enter, "windows": as subject() tells them,
    "refused": {"conflict" | "gap" | "unsure": phrases that were not looked at}}"""
    file = Path(file).absolute()
    entered = song_library.index_dance(file)
    if entered not in ("indexed", "unchanged", "malformed points"):
        return {"state": entered, "windows": [], "refused": {}}
    mark, track = _mark(file), _track(file)
    with closing(_open()) as db:
        before = db.execute("SELECT refused FROM shot_sampled WHERE recording = ? AND stamp = ?", (track["id"], mark)).fetchone()
        if before:
            return {"state": "unchanged", "windows": _subject(db, track["id"]), "refused": json.loads(before["refused"])}
    kept = song_library.dance(track)
    points = skeleton.points(file) if kept and kept["points"] else None
    head = skeleton.head_of(file)
    rows, refused = _changes(points, _phrases(head), head["videos"]) if points else ([], Counter())
    with closing(_open()) as db, db:
        db.execute("DELETE FROM shot_framing WHERE recording = ?", (track["id"],))
        db.executemany("INSERT INTO shot_framing VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)", ((track["id"], *row) for row in rows))
        if points:
            db.execute("INSERT OR REPLACE INTO shot_sampled VALUES(?, ?, ?)", (track["id"], mark, json.dumps(refused)))
        else:
            db.execute("DELETE FROM shot_sampled WHERE recording = ?", (track["id"],))
        return {"state": "sampled" if points else "no points", "windows": _subject(db, track["id"]), "refused": dict(refused)}


@song_library._or(list)
def subject(track: dict) -> list[dict]:
    """How the framing of the dancer changes around the phrases of a recording's dance, as long as the dance is the one that was sampled:

    {"basis": "subject-framing", "kind": "size" | "across" | "crop", "start", "end": seconds of the song, "sudden", "video": id, "video_from", "video_till": seconds of the video,
    "mirrored": the video shows a mirror and was turned back for these numbers, "before", "after": {"size": standing height in heights of the picture, "across": place from the
    middle in widths, "crop": one of SHOWN}, "confidence"}"""
    kept = song_library.dance(track)
    if kept is None:
        return []
    with closing(_open()) as db:
        current = db.execute("SELECT 1 FROM shot_sampled WHERE recording = ? AND stamp = ?", (track["id"], _mark(kept["file"]))).fetchone()
        return _subject(db, track["id"]) if current else []
