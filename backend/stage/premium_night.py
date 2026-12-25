"""One premium recording a night: its videos are measured, its stage is recovered, and what is still missing is written down.

tools/dance/learn.py calls night() when the dances of one are done, and discover() before they begin. The operator hands a recording over as a
folder of its own in ROOT, with everything in it that may be used:

  request.json     {"manifest": of editions.py, "sources": [{"id" of the manifest, "video"?, "archive"?, "tracks"?, "mirrored"?, "calibration"?}],
                    "sections"?, "views"?, "discover"?: true}
                   video is a silent file and archive an .npz of group_watch.py, both by their place in this folder; nothing outside of it is opened,
                   and a recording is refused when a link leads out of it or stands for what is written here
  state.json       written here: what was done from which content, how often it was tried, and why something is missing. Its state is "incomplete" while
                   anything is, "candidate" when premium_build.py has a stage to be judged, "refused" when it takes the request for wrong. Never approved
  measured/        written here: one .npz for every video. No picture of it is kept
  suggested.json   written here: what the model of this house would look for next. Nothing reads it but the operator
  discovered.json  written here, only with "discover": true: public metadata, neither checked nor approved

The recordings take turns by the night they were last chosen, so that none can hold up the others. Whatever was done is not done again until what
it was made from changes, and a step that failed is tried on TRIES nights. He comes first: a step is stopped within seconds when he needs the machine,
which is no failure, and begins anew when he is done. What takes long runs in processes that end with their time."""
from __future__ import annotations

import contextlib
import fcntl
import hashlib
import json
import os
import signal
import subprocess
import sys
import threading
import time
from collections.abc import Callable, Iterator
from dataclasses import dataclass, field
from datetime import date
from pathlib import Path

import editions
import group_watch
import point_dance
from common import DATA

ROOT = DATA.parent / (DATA.name + "-premium")
STAGE = Path(__file__).resolve().parent
MEASURE = 1  # one more when group_watch.py reads so differently that every video has to be measured again
TRIES = 3  # nights
LIMIT_S = {"measure": 45 * 60, "prepare": 30 * 60, "propose": 5 * 60, "discover": 60}
LOOK_S, WAIT_S = 1.0, 5.0  # between two looks whether he needs the machine: while something runs, and while nothing does
VIDEOS = {".mp4", ".m4v", ".mov", ".mkv", ".webm"}  # a playlist would lead elsewhere
LISTED = 100  # blockers of every stage that are kept, and conflicts; all of them are in the report of premium_build.py
LONG = 1 << 20  # characters of an answer


class _Interrupted(Exception):
    """He needs the machine, or the morning has come."""


class _Failed(Exception):
    """`counts`: it is about this recording, and not about the machine."""

    def __init__(self, why: str, counts: bool = True):
        super().__init__(why[:300])
        self.counts = counts


@dataclass
class _Step:
    kind: str
    key: str  # of all that its result is made from
    given: dict
    out: Path | None = None  # the file that has to be there once it is done
    of: str = ""

    @property
    def name(self) -> str:
        return f"{self.kind} {self.of}" if self.of else self.kind  # an id is kept as it is: "one" and "one " are two sources


@dataclass
class _Recording:
    folder: Path
    request: dict
    state: dict = field(default_factory=dict)

    def __post_init__(self):
        self.state = {"last": "", "steps": {}} | _read(self.folder / "state.json")

    def keep(self) -> None:
        _write(self.folder / "state.json", self.state)

    def row(self, step: _Step) -> dict:
        """What is known of exactly this step."""
        row = self.state["steps"].get(step.name, {})
        return row if row.get("key") == step.key else {}

    def done(self, step: _Step) -> bool:
        return "result" in self.row(step) and (step.out is None or step.out.is_file() and not step.out.is_symlink())

    def over(self, step: _Step, night: str) -> bool:
        row = self.row(step)
        return self.done(step) or "why" in row and (row["night"] == night or row["tries"] >= TRIES)


# ------------------------------------------------------------------ files

def _text(file: Path) -> str:
    """What is in this file; an OSError when it is a link."""
    with open(file, opener=lambda path, flags: os.open(path, flags | os.O_NOFOLLOW | os.O_NONBLOCK)) as f:
        return f.read()


def _read(file: Path) -> dict:
    try:
        told = json.loads(_text(file))
    except (OSError, ValueError):
        return {}
    return told if isinstance(told, dict) else {}


def _write(file: Path, value: dict) -> None:
    with group_watch.handed_over(file) as f:
        f.write(json.dumps(value, ensure_ascii=False, indent=1).encode())


def _digest(value) -> str:
    return hashlib.sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()


def _code(*names: str) -> list[str]:
    """What was refused by other code is worth another try."""
    return [hashlib.sha256(f.read_bytes()).hexdigest() if (f := STAGE / f"{n}.py").is_file() else "" for n in names]


def _stamp(file: Path) -> list:
    about = file.stat()
    return [file.name, about.st_size, about.st_mtime_ns]


def _at(folder: Path, name: str, kinds: set[str]) -> Path | None:
    """A file of this folder, None while it is not there; a ValueError when it is one of another place or kind."""
    if not isinstance(name, str) or Path(name).is_absolute() or Path(name).suffix.lower() not in kinds:
        raise ValueError(f"{name!r} is no relative {' or '.join(sorted(kinds))}")
    file = (folder / name).resolve()
    if not file.is_relative_to(folder.resolve()) or file.suffix.lower() not in kinds:
        raise ValueError(f"{name!r} leads out of the folder, or to another kind of file")
    return file if file.is_file() else None


def _request(folder: Path) -> dict:
    """What the operator has handed over; a ValueError tells what is wrong with it."""
    try:
        for name in ("state.json", "measured", "prepared"):  # what is written here stays here
            if (folder / name).is_symlink():
                raise ValueError(f"{name} is a link")
        request = json.loads(_text(folder / "request.json"))
        manifest, sources = request["manifest"], request["sources"]
        editions._check(manifest)
        usable = {s["id"] for s in manifest["sources"] if s["type"] in editions.PICTURES and s["status"] != "rejected"}
        names = [s["id"] for s in sources]
        if len(set(names)) != len(names) or not usable.issuperset(names):
            raise ValueError("a source is there twice, or the manifest has no such pictures")
        for s in sources:
            for key, kinds in (("video", VIDEOS), ("archive", {".npz"})):
                if s.get(key) is not None:
                    _at(folder, s[key], kinds)
    except (OSError, KeyError, TypeError, AttributeError) as why:
        raise ValueError(f"request.json cannot be read: {why!r}") from why
    return request


@contextlib.contextmanager
def _alone() -> Iterator[bool]:
    """Whether nobody else is at it."""
    lock = os.open(ROOT / ".lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    try:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            yield False
        else:
            yield True
    finally:
        os.close(lock)


def _queue(refused: dict[str, str]) -> list[_Recording]:
    """Whoever has waited longest comes first."""
    out = []
    for file in ROOT.glob("*/request.json"):
        if file.parent.is_symlink() or file.parent.name.startswith("."):
            continue
        try:
            out.append(_Recording(file.parent, _request(file.parent)))
        except ValueError as why:
            refused[file.parent.name] = str(why)[:300]
    return sorted(out, key=lambda r: (r.state["last"], r.folder.name))


# ------------------------------------------------------------------ what there is to do

def _measure(folder: Path, source: dict) -> _Step | None:
    if source.get("archive") is not None or source.get("video") is None or (video := _at(folder, source["video"], VIDEOS)) is None:
        return None
    # who is who and where the marks are is told later, and does not change what was measured
    return _Step("measure", _digest([MEASURE, source["video"], _stamp(video)]), {"video": str(video)}, folder / "measured" / f"{_digest(source['id'])[:24]}.npz", source["id"])


def _known(r: _Recording) -> tuple[dict[str, Path], dict[str, str]]:
    """The measurements that are there by their source, and why others are not."""
    archives, missing = {}, {}
    for source in r.request["sources"]:
        name = source["id"]
        if source.get("archive") is not None:
            if file := _at(r.folder, source["archive"], {".npz"}):
                archives[name] = file
            else:
                missing[name] = "its measurement is not there"
        elif (step := _measure(r.folder, source)) is None:
            missing[name] = "its video is not there" if source.get("video") else "neither a video nor a measurement"
        elif r.done(step):
            archives[name] = step.out
        else:
            missing[name] = r.row(step).get("why", "not measured yet")
    return archives, missing


def _prepare(r: _Recording) -> _Step:
    archives = _known(r)[0]
    code = _code("premium_build", "formation", "scorebook", "editions", "stage_shots", "dance_review", "motion", "skeleton")
    return _Step("prepare", _digest([r.request, {n: _stamp(f) for n, f in archives.items()}, code]), {"request": r.request, "archives": {n: str(f) for n, f in archives.items()}})


def _prepared(r: _Recording) -> dict:
    """What premium_build.py has made of it. It is incomplete, whatever else is there, while a source has no measurement."""
    row = r.row(_prepare(r))
    told = row.get("result") or {"state": "incomplete", "conflicts": [], "blockers": [{"stage": "request", "rule": "not_prepared", "what": row.get("why", "not yet")}]}
    return told | {"state": "incomplete"} if told["state"] == "candidate" and _known(r)[1] else told


def _gaps(r: _Recording, told: dict) -> dict:
    """What is missing as formation.recover() tells it, which is how premium_scout.propose() reads it. What the manifest lacks it reckons itself."""
    blockers = [{"scope": "source", "id": name, "why": why} for name, why in _known(r)[1].items()]
    for b in told["blockers"]:
        scope, _, name = b["what"].partition(" ")
        if b["stage"] == "recovery" and scope in ("source", "camera", "member"):
            blockers.append({"scope": scope, "id": name, "from": b["from"], "till": b["till"], "why": b["rule"]})
    return {"blockers": blockers, "conflicts": told["conflicts"]}


def _steps(r: _Recording) -> Iterator[_Step]:
    """In their order. The later ones are made from what the earlier ones have left, so they are only reckoned once those are over."""
    for source in r.request["sources"]:
        if step := _measure(r.folder, source):
            yield step
    yield _prepare(r)
    told = _prepared(r)
    if told["state"] != "candidate":  # that one waits for a judgement, not for evidence
        given = {"manifest": r.request["manifest"], "summary": _gaps(r, told)}
        yield _Step("propose", _digest([given, _code("premium_scout")]), given, r.folder / "suggested.json")


def _next(r: _Recording, night: str) -> _Step | None:
    return next((s for s in _steps(r) if not r.over(s, night)), None)


# ------------------------------------------------------------------ doing it

@contextlib.contextmanager
def _guarded(process: subprocess.Popen, kill: Callable[[], None], quiet: Callable[[], bool], limit: float) -> Iterator[threading.Event]:
    """Ends the process when he needs the machine or its time is up, and then the event is set; and in any case when this is left."""
    over, stopped = threading.Event(), threading.Event()

    def look() -> None:
        while not over.wait(max(0.0, min(LOOK_S, limit - time.time()))):  # not a moment after its time
            if not quiet() or time.time() >= limit:
                stopped.set()
                kill()
                return
    threading.Thread(target=look, daemon=True).start()
    try:
        yield stopped
    finally:
        over.set()
        if process.poll() is None:
            kill()
        process.wait()


def _blame(why: object, stopped: threading.Event, quiet: Callable[[], bool], limit: float, end: float) -> Exception:
    late = time.time() >= limit
    if time.time() >= end or not quiet() or stopped.is_set() and not late:
        return _Interrupted()
    return _Failed("it took too long" if stopped.is_set() else str(why))


def _watch(step: _Step, quiet: Callable[[], bool], limit: float, end: float) -> dict:
    """Everybody in a video, by the watcher of the dances."""
    try:
        watcher = point_dance.Watcher()
    except (point_dance.Unlearned, OSError) as why:  # not installed, or no room on the card
        raise _Failed(str(why), counts=False) from why
    part = step.out.with_name(step.out.name + ".part")
    try:
        with _guarded(watcher.process, watcher.process.kill, quiet, limit) as stopped:
            try:
                step.out.parent.mkdir(mode=0o700, exist_ok=True)
                told = watcher._ask({"group": {"video": step.given["video"], "out": str(step.out)}}, "group")
            except (point_dance.Unlearned, OSError, ValueError) as why:
                raise _blame(why, stopped, quiet, limit, end) from why
            if not told.get("file"):
                raise _blame(told.get("error"), stopped, quiet, limit, end)
    finally:
        part.unlink(missing_ok=True)
    if step.out.is_symlink() or not step.out.is_file():
        raise _Failed("the watcher has left no measurement")
    return {k: told.get(k) for k in ("frames", "shots", "tracks", "rows", "camera", "crowded")}


def _ask(step: _Step, folder: Path, quiet: Callable[[], bool], limit: float, end: float):
    """The answer of work() from a process of its own, which can be stopped wherever it is."""
    process = subprocess.Popen(["nice", "-n", "19", sys.executable, str(Path(__file__).resolve()), step.kind], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                               text=True, start_new_session=True, env={**os.environ, "PYTHONPATH": f"{STAGE.parent}{os.pathsep}{STAGE}"})

    def kill() -> None:
        with contextlib.suppress(ProcessLookupError):
            os.killpg(process.pid, signal.SIGKILL)  # with whatever it has begun
    with _guarded(process, kill, quiet, limit) as stopped:
        try:
            told = json.loads(process.communicate(json.dumps({"folder": str(folder), **step.given}))[0])
        except (OSError, ValueError) as why:
            raise _blame("it ended without an answer", stopped, quiet, limit, end) from why
    if "error" in told:
        raise _blame(told["error"], stopped, quiet, limit, end)
    if len(json.dumps(told)) > LONG:
        raise _Failed("its answer is too long")
    return told["result"]


def _take(r: _Recording, step: _Step, night: str, quiet: Callable[[], bool], end: float) -> bool:
    """Does one step and keeps what came of it. Raises _Interrupted, and then nothing has changed."""
    row = {"key": step.key, "night": night, "tries": r.row(step).get("tries", 0)}
    limit = min(time.time() + LIMIT_S[step.kind], end)
    try:
        result = _watch(step, quiet, limit, end) if step.kind == "measure" else _ask(step, r.folder, quiet, limit, end)
        if step.kind in ("propose", "discover"):
            _write(step.out, {"what": "suggestions only: nothing here is checked, approved or used", "night": night, step.kind: result})
            if result and step.kind == "propose" and result.get("findings") and result.get("model") is None:
                raise _Failed("the model did not answer")  # what was reckoned without it is kept
            result = True
        row["result"] = result
    except _Failed as why:
        row |= {"tries": row["tries"] + why.counts, "why": str(why)}
    r.state["steps"][step.name] = row
    r.keep()
    return "result" in row


def _free(quiet: Callable[[], bool], end: float) -> bool:
    """Whether the machine is not needed, after waiting for that until `end`."""
    while time.time() < end:
        if quiet():
            return True
        time.sleep(WAIT_S)
    return False


def _chosen(night: str, refused: dict[str, str]) -> _Recording | None:
    """The recording of this night: the one that was begun, or the next one with something to do."""
    mark, queue = _read(ROOT / "night.json"), _queue(refused)
    if mark.get("night") == night:
        return None if mark.get("over") else next((r for r in queue if r.folder.name == mark.get("recording")), None)
    r = next((r for r in queue if _next(r, night)), None)
    if r:
        _write(ROOT / "night.json", {"night": night, "recording": r.folder.name, "over": False})
        r.state["last"] = night
        r.keep()
    return r


def night(quiet: Callable[[], bool], end: float) -> dict:
    """Works on the one recording of the night that ends at `end`, and goes on with it when it was broken off:
    {"recording": its folder, "did", "failed", "state", "missing", "refused": {folder: why}, "stopped"}."""
    told = {"recording": "", "did": [], "failed": [], "state": "", "missing": [], "refused": {}, "stopped": ""}
    if ROOT.is_symlink():
        return told | {"stopped": "the folder of the recordings is a link"}
    if not ROOT.is_dir():
        return told
    with _alone() as alone:
        if not alone:
            return told | {"stopped": "somebody else is at it"}
        if not _free(quiet, end):
            return told | {"stopped": "he needs the machine, or it is morning"}
        tonight = date.fromtimestamp(end).isoformat()  # a night has the date of its morning, also before midnight
        if (r := _chosen(tonight, told["refused"])) is None:
            return told
        told["recording"] = r.folder.name
        while step := _next(r, tonight):
            if not _free(quiet, end):
                told["stopped"] = "he needs the machine, or it is morning"
                break
            with contextlib.suppress(_Interrupted):
                told["did" if _take(r, step, tonight, quiet, end) else "failed"].append(step.name)
        else:
            _write(ROOT / "night.json", {"night": tonight, "recording": r.folder.name, "over": True})
        prepared, missing = _prepared(r), [f"{name}: {why}" for name, why in _known(r)[1].items()]
        r.state |= {"state": prepared["state"], "missing": missing}
        r.keep()
        return told | {"state": prepared["state"], "missing": missing + [f"{b['rule']}: {b['what']}" for b in prepared["blockers"]]}


def discover(quiet: Callable[[], bool], end: float) -> None:
    """Looks once for public metadata of one recording whose operator has asked for that. The only thing here that leaves the house, and nothing
    of it goes on after `end`."""
    if ROOT.is_symlink() or not ROOT.is_dir():
        return
    with _alone() as alone:
        if not alone:
            return
        tonight = date.fromtimestamp(end).isoformat()
        for r in _queue({}):
            if r.request.get("discover") is not True:
                continue
            manifest = r.request["manifest"]
            step = _Step("discover", _digest([manifest["recording"], manifest["edition"]]), {"manifest": manifest}, r.folder / "discovered.json")
            if not r.over(step, tonight):
                if quiet() and time.time() < end:
                    with contextlib.suppress(_Interrupted):
                        _take(r, step, tonight, quiet, end)
                return


# ------------------------------------------------------------------ in a process of its own

def work(kind: str, given: dict):
    if kind == "prepare":
        import premium_build
        told = premium_build.prepare(Path(given["folder"]), given["request"], {n: Path(f) for n, f in given["archives"].items()})
        kept: dict[str, list] = {}
        for b in told["blockers"]:
            kept.setdefault(b["stage"], []).append(b)
        # whether it is approved only the ledger tells, at the moment when it is asked
        state = "candidate" if told["state"] == "approved" else told["state"]
        return {"state": state, "blockers": [b for rows in kept.values() for b in rows[:LISTED]], "count": len(told["blockers"]), "conflicts": told.get("conflicts", [])[:LISTED]}
    import premium_scout
    if kind == "discover":
        return list(premium_scout.discover(given["manifest"]))
    return dict(premium_scout.propose(given["manifest"], given["summary"]))


def answer(kind: str, text: str) -> str:
    try:
        with contextlib.redirect_stdout(sys.stderr):  # only the answer goes there
            told = {"result": work(kind, json.loads(text))}
        return json.dumps(told, default=lambda v: v.item() if getattr(v, "ndim", None) == 0 else str(v))
    except Exception as why:  # noqa: BLE001  whoever has asked keeps it as the reason
        return json.dumps({"error": repr(why)[:300]})


if __name__ == "__main__":
    print(answer(sys.argv[1], sys.stdin.read()), flush=True)
