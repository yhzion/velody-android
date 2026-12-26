"""From videos that somebody was allowed to hand over to a premium stage that can be rehearsed, and a list of what is missing on the way there.

prepare(folder, request, archives) works in one private folder and opens nothing outside of it. The request is plain JSON:

  manifest   the whole manifest of the edition (editions.py); it is kept as its next revision
  sources    [{id, video?, archive?, tracks?: {track: member}, mirrored?, calibration?}]
             id is a source of the manifest that shows people; video and archive are files of the folder, named from there, never links. The archive is
             what group_watch.py has read from the video. Kind, performance and offset are those of the manifest. Who a track is, a person has
             filled in, and it counts only where the roster says that this dancer was recognised in this source for certain
  sections, views   what the operator has marked for the comparison (dance_review.py)

`archives` {source id: file} goes before the archives of the request. The answer is the report, which also lies in the folder:

  state      refused     the request itself is wrong, and nothing was kept
             incomplete  something of `blockers` has to be settled before a rehearsal is worth its time
             candidate   there is a package and an independent reference. Nobody has judged it yet: review() does, and then the operator approves
             approved    the ledger says that the operator has approved this very package, and that it still holds
  blockers   [{stage, rule, what, from?, till?}] in the order in which they are to be settled
  package, reference   digests; the files are package-<digest>.json and reference-<digest>.json beside the report
  gaps, conflicts, sources   what formation.recover() tells; shots: what stage_shots.record() has kept; links: where the sources are published

Nothing here approves anything. An OSError or sqlite3.Error is about the storage of this machine: there is no report then, and it is worth another try."""
from __future__ import annotations

import hashlib
import json
import math
import os
import re
import tempfile
import zipfile
import zlib
from pathlib import Path

import numpy as np

import editions
import formation
import scorebook
import stage_shots

STAGES = ("request", "evidence", "source", "recovery", "package", "reference", "camera", "review", "approval")
WAITING = {"review", "approval"}  # what is left to do for a candidate


# ------------------------------------------------------------------ files of the private folder

def _inside(folder: Path, name: str | Path) -> Path:
    if "://" in str(name):
        raise ValueError(f"{name}: a link is no file")
    file = (folder / name).resolve()
    if not file.is_relative_to(folder):
        raise ValueError(f"{name}: outside of the private folder")
    return file


def _no_number(text: str) -> None:
    raise ValueError(f"{text} is no measurement")


def read(folder: Path, name: str | Path) -> dict:
    """A JSON object out of a file of the folder."""
    value = json.loads(_inside(Path(folder).resolve(), name).read_text(encoding="utf-8"), parse_constant=_no_number)
    if not isinstance(value, dict):
        raise ValueError(f"{name}: not an object")
    return value


def _bare(value):
    if isinstance(value, (np.ndarray, np.generic)):
        return value.tolist()
    if isinstance(value, (set, frozenset)):
        return sorted(value)
    raise TypeError(f"{type(value).__name__} cannot be kept")


def _text(value) -> str:
    """As the ledger writes it, so that the digest of a file is that of its content. Numbers that are none are a ValueError."""
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False, allow_nan=False, default=_bare)


def _home(folder: Path, recording: str, edition: str) -> Path:
    return folder / "prepared" / hashlib.sha256(f"{recording}\0{edition}".encode()).hexdigest()[:16]


def _write(file: Path, text: str) -> None:
    """Whole or not at all, and for nobody else's eyes."""
    for place in (file.parent.parent, file.parent):
        if place.is_symlink():
            raise OSError(f"{place} leads elsewhere")
        place.mkdir(mode=0o700, exist_ok=True)
        place.chmod(0o700)
    handle, part = tempfile.mkstemp(dir=file.parent, prefix=".", suffix=".part")  # 0600
    try:
        with os.fdopen(handle, "w", encoding="utf-8") as f:
            f.write(text)
            f.flush()
            os.fsync(f.fileno())
        os.replace(part, file)
    except BaseException:
        os.unlink(part)
        raise


def _keep(home: Path, kind: str, value: dict) -> str:
    plain = json.loads(_text(value))
    mark = editions.digest(plain)
    _write(home / f"{kind}-{mark}.json", _text(plain))
    return mark


def _kept(folder: Path, home: Path, kind: str, mark: str) -> dict:
    raw = _inside(folder, home / f"{kind}-{mark}.json").read_bytes()
    if hashlib.sha256(raw).hexdigest() != mark:
        raise ValueError(f"the {kind} was changed after it was made")
    return json.loads(raw)


# ------------------------------------------------------------------ the request

def _check_calibration(told, what: str) -> None:
    for one in [told] if isinstance(told, dict) else editions._rows(told, what):
        editions._fields(one, what, set(), {"t", "points", "homography"})
        if one.get("t") is not None and (type(one["t"]) not in (int, float) or not math.isfinite(one["t"])):
            raise ValueError(f"{what}: t {one['t']!r}")


def _asked(folder: Path, request: dict, archives: dict[str, Path]) -> tuple[dict, list[dict]]:
    """The manifest and the sources with their files, or a ValueError when the request makes no sense."""
    if not folder.is_dir():
        raise ValueError(f"{folder}: no folder")
    request = json.loads(editions._strict(request))
    editions._fields(request, "request", {"manifest", "sources"}, {"sections", "views", "discover"})  # the last one is for those who look for sources
    m = request["manifest"]
    editions._check(m)
    known, cast = {s["id"]: s for s in m["sources"]}, {p["id"] for p in m["roster"]["members"]}
    asked: dict[str, dict] = {}
    for s in editions._rows(request["sources"], "requested sources"):
        editions._fields(s, "requested source", {"id"}, {"video", "archive", "tracks", "mirrored", "calibration"})
        editions._one_of(s["id"], known.keys() - asked.keys(), "requested source")
        what = f"requested source {s['id']}"
        if known[s["id"]]["type"] not in editions.PICTURES:
            raise ValueError(f"{what}: {known[s['id']]['type']} shows nobody")
        tracks = s.get("tracks") or {}
        if not isinstance(tracks, dict) or not all(re.fullmatch("[1-9][0-9]*", track) for track in tracks):
            raise ValueError(f"{what}: tracks")
        for who in tracks.values():
            editions._one_of(who, cast, what)
        if type(s.get("mirrored", False)) is not bool:
            raise ValueError(f"{what}: mirrored")
        if s.get("calibration") is not None:
            _check_calibration(s["calibration"], f"{what} calibration")
        files = {}
        for key in ("video", "archive"):
            if s.get(key) is not None:
                editions._text(s[key], f"{what} {key}")
                if Path(s[key]).is_absolute():
                    raise ValueError(f"{what}: {key} is not named from the folder")
                files[key] = _inside(folder, s[key])
        asked[s["id"]] = {**s, "tracks": tracks, "video": files.get("video"), "archive": files.get("archive")}
    for name, file in archives.items():
        editions._one_of(name, asked, "archive")
        asked[name]["archive"] = _inside(folder, file)
    return request, list(asked.values())


def _loaded(file: Path) -> tuple[str, dict]:
    with file.open("rb") as f:
        mark = hashlib.file_digest(f, "sha256").hexdigest()
        f.seek(0)
        with np.load(f, allow_pickle=False) as data:
            return mark, {k: data[k] for k in formation.SHAPES}


def _sources(m: dict, asked: list[dict], block) -> tuple[list[dict], dict[str, dict]]:
    """What formation.recover() is given, and by source which files it came from."""
    known = {s["id"]: s for s in m["sources"]}
    sure = {(p["id"], look["source"]) for p in m["roster"]["members"] for look in p["seen"] if look["certainty"] == "confirmed"}
    out, files, seen = [], {}, {}
    for s in asked:
        name, own = s["id"], known[s["id"]]
        there = bool(s["video"] and s["video"].is_file())
        if s["video"] and not there:
            block("source", "missing_video", name)
        if own["status"] != "analysed":
            block("source", "not_analysed", f"{name}: {own['status']}")
        elif own.get("performance") != m["edition"]:
            block("source", "other_performance", f"{name}: {own.get('performance') or 'not known which'}")
        elif own.get("offset") is None:
            block("source", "not_laid_over", name)
        elif not s["archive"] or not s["archive"].is_file():
            block("source", "missing_archive", f"{name}: the video {'has still to be read' if there else 'is missing, too'}")
        else:
            try:
                mark, data = _loaded(s["archive"])
            except (OSError, ValueError, KeyError, TypeError, EOFError, zipfile.BadZipFile, zlib.error) as why:
                block("source", "unreadable_archive", f"{name}: {why}")
                continue
            if mark in seen:
                block("source", "same_archive", f"{name} is {seen[mark]}")
                continue
            seen[mark] = name
            files[name] = {"archive": mark, "video": s["video"].name if there else None}
            tracks, numbers = {}, set(np.unique(data["track"]).tolist())
            for track, who in s["tracks"].items():
                if int(track) not in numbers:
                    block("source", "unknown_track", f"{name}: {track}, said to be {who}")
                elif (who, name) not in sure:
                    block("source", "unconfirmed_identity", f"{name}: {track}, said to be {who}")
                else:
                    tracks[track] = who
            if not s["tracks"]:
                block("source", "no_names", f"{name}: who are {', '.join(map(str, sorted(numbers))) or 'they, for nobody was found'}")
            out.append({"id": name, "edition": m["edition"], "kind": own["type"], "offset": own["offset"], "tracks": tracks, "data": data,
                        "mirrored": s.get("mirrored", False), "calibration": s.get("calibration")})
    return out, files


# ------------------------------------------------------------------ the candidate

def _build(home: Path, m: dict, request: dict, recovered: dict, report: dict, block) -> None:
    try:
        report["package"] = _keep(home, "package", scorebook.compose(m, recovered))
    except ValueError as why:
        block("package", "not_composed", str(why))
    lost = [key for key in ("sections", "views") if not request.get(key)]
    for key in lost:
        block("reference", f"no_{key}", "the operator has to mark them")
    if not lost:
        try:
            report["reference"] = _keep(home, "reference", scorebook.reference(m, recovered, request["sections"], request["views"]))
        except (ValueError, KeyError, TypeError, IndexError, AttributeError) as why:  # sections and views were written by hand
            block("reference", "not_measured", repr(why))
    try:
        report["shots"] = json.loads(_text(stage_shots.record(m, recovered)))
    except ValueError as why:
        block("camera", "not_recorded", repr(why))


def prepare(folder: Path, request: dict, archives: dict[str, Path]) -> dict:
    """See above."""
    folder = Path(folder).resolve()
    try:
        request, asked = _asked(folder, request, archives)
    except ValueError as why:
        return {"state": "refused", "blockers": [{"stage": "request", "rule": "refused", "what": str(why)}]}
    m = request["manifest"]
    recording, edition, frames = m["recording"]["id"], m["edition"], m["recording"]["frames"]
    home, kept = _home(folder, recording, edition), editions.save(m)
    blockers: list[dict] = []

    def block(stage: str, rule: str, what: str, window: dict | None = None) -> None:
        blockers.append({"stage": stage, "rule": rule, "what": what, **({k: window[k] for k in ("from", "till")} if window else {})})

    report = {"recording": recording, "edition": edition, "revision": kept["revision"], "manifest": kept["digest"], "package": None, "reference": None,
              "gaps": [], "conflicts": [], "sources": [], "shots": None,
              "links": [{k: s[k] for k in ("id", "type", "status", "where", "origin")} for s in m["sources"]]}
    sources, files = _sources(m, asked, block)
    cast = [p["id"] for p in m["roster"]["members"]]
    if not sources:
        block("source", "no_sources", "there is nothing to measure")
    elif frames and cast:  # without them the ledger says so
        recovered = formation.recover(sources, cast, frames)
        report |= {"gaps": recovered["gaps"], "conflicts": recovered["conflicts"], "sources": [{**s, **files[s["id"]]} for s in recovered["sources"]]}
        for b in recovered["blockers"]:
            block("recovery", b["why"], f"{b['scope']} {b['id']}" if b["id"] else b["scope"], b)
        for c in recovered["conflicts"]:
            if c.get("settled") is False:
                block("recovery", f"conflict_{c['kind']}", f"{c['source']}: {', '.join(c['members'])}", c)
        _build(home, m, request, recovered, report, block)
    blockers += editions.missing(recording, edition)
    report["state"] = "candidate" if {b["stage"] for b in blockers} <= WAITING else "incomplete"
    played = editions.playable({"id": recording, "edition": edition, "duration_ms": m["recording"]["duration_ms"]})
    if played and report["state"] == "candidate":
        if editions.digest(played) == report["package"]:
            report["state"] = "approved"
        else:
            block("review", "not_reviewed", "another package of this edition is approved, not this one")
    report["blockers"] = sorted(blockers, key=lambda b: (STAGES.index(b["stage"]), b.get("from", -1)))
    _write(home / "report.json", _text(report))  # last: it alone says which files belong together
    return json.loads(_text(report))


def review(folder: Path, rendered: str | Path) -> dict:
    """Has the candidate judged by what a rehearsal of it has measured (editions.review), a JSON file of the folder. A ValueError when there is no
    candidate, or another one. A pass is no approval."""
    folder = Path(folder).resolve()
    shown = read(folder, rendered)
    recording, edition = shown.get("recording"), shown.get("edition")
    for value, what in ((recording, "recording"), (edition, "edition")):
        editions._text(value, f"{rendered}: {what}")
    home = _home(folder, recording, edition)
    try:
        report = read(folder, home / "report.json")
    except FileNotFoundError:
        raise ValueError(f"nothing was prepared for {recording} {edition}") from None
    if report["state"] not in ("candidate", "approved"):
        raise ValueError(f"no candidate yet: {len(report['blockers'])} blockers")
    if editions.digest(editions.load(recording, edition)) != report["manifest"]:
        raise ValueError("the manifest has changed since: prepare it again")
    if shown.get("package") != report["package"]:
        raise ValueError("the rehearsal was one of another package")
    return editions.review(recording, edition, _kept(folder, home, "reference", report["reference"]), shown, _kept(folder, home, "package", report["package"]))
