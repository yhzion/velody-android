"""The boss's agent at work. Every order is a run of omp of its own in a box of its own (``agent_box.py``), so a short question never waits behind a
long job, and nothing a run does reaches anything of his.

A run is a service of the user's systemd: it goes on when the gateway restarts, and what comes of it waits in its folder until he has been told.
The folder is out of reach of the run:

    job.json              the order and how it ended
    spec.json system.md   what the box is made from      out.txt err.txt exit   what the run has left
    doing                 what it is at, in one sentence of its own
    acts/<n>/             what it wants done outside, frozen (``agent_acts``): act.json and files; spent, once it is being done; done.json, what came of it

A job that reads his mail or calendar (``private``) has no work folder and no conversation on a disk; its prompt and its answer are kept in memory
(``RUN``) and go when he has been told, when it is stopped, and after an hour in any case."""

from __future__ import annotations

import contextlib
import hashlib
import json
import logging
import os
import re
import secrets
import shutil
import subprocess
import sys
import threading
import time
from dataclasses import asdict, dataclass, field
from pathlib import Path

import company
import means
import model_choice

log = logging.getLogger("velody.agent")

OMP = shutil.which("omp") or str(Path.home() / ".local/bin/omp")
STATE = Path(os.environ.get("VELODY_AGENT_STATE", Path.home() / ".local/state/velody"))
RUN = Path(os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")) / "velody-jobs"  # memory, not a disk
THINKING = os.environ.get("VELODY_AGENT_THINKING", "high")
HERE = Path(__file__).resolve().parent

AT_ONCE = 6
LONGEST_S = 4 * 3600  # a run that takes longer hangs
KEPT_S = 48 * 3600  # so long he can come back to a job
NO_PRESS = "보스가 버튼을 누르지 않았다. 하지 않았다"
DECLINED = "보스가 거절했다. 하지 않았다"
RECENT_S = 6 * 3600  # so long the mind has it in view
FIRST_TURN_S = 300  # so long what reads his mail or calendar, waiting for its turn, keeps other work from beginning; a longer wait holds nobody back
ALIVE_EVERY_S = 5.0


@dataclass
class Job:
    id: str
    order: str
    device: str = ""
    tabs: bool = False  # he has ordered something for a tab
    agreed: bool = False  # and has pressed the button for this very order
    at: float = 0.0
    state: str = "working"  # working, done, failed, stopped
    ended: float = 0.0
    told: bool = False
    chore: bool = False  # part of an answer, and no job of its own
    private: bool = False  # it reads his mail or calendar
    launched: bool = False  # it runs; before that it waits until nothing runs that it must not run beside
    result: str = ""
    work: str = ""  # the folder of its files and its conversation, which a later job may go on with
    came: dict = field(default_factory=dict)  # the number of an act -> what came of it: kept with the job, for the folder of a private one goes when it ends
    files: list = field(default_factory=list)  # where the documents it has placed for him are; none of those of a job that reads his mail or calendar
    places: dict[str, str] = field(default_factory=dict)
    acts: list = field(default_factory=list, repr=False)  # the numbers of what waits to be done
    waits: str = field(default="", repr=False)  # the question that waits for his button
    looked: float = field(default=0.0, repr=False)
    gone: bool = field(default=False, repr=False)  # it is known that nothing of it runs any more

    @property
    def folder(self) -> Path:
        return STATE / "jobs" / self.id

    @property
    def read(self) -> list[str]:
        """What of his it has read, or a job it goes on with."""
        with contextlib.suppress(OSError):
            return (Path(self.work) / "read").read_text().splitlines() if self.work else []
        return []

    @property
    def memory(self) -> Path:
        return RUN / self.id

    @property
    def unit(self) -> str:
        return f"velody-job-{self.id}"

    @property
    def acts_dir(self) -> Path:
        """Where its proposals lie: those of a job that reads his mail or calendar hold what stands there, and are kept in memory."""
        return (self.memory if self.private else self.folder) / "acts"

    @property
    def waiting(self) -> bool:
        """Whether it is to run and has not begun: it waits for its turn."""
        return self.state == "working" and not self.launched


_jobs: dict[str, Job] = {}
_strays: dict[str, Job] | None = None  # boxes that run and that nobody knows any more; None: it has not been possible to look for them
_lock = threading.RLock()


def _write(path: Path, text: str) -> None:
    part = path.with_name(path.name + ".part")
    part.write_text(text)
    part.chmod(0o600)
    part.replace(path)


def _save(job: Job) -> None:
    kept = {key: value for key, value in asdict(job).items() if key not in ("acts", "waits", "looked", "gone")}
    _write(job.folder / "job.json", json.dumps({**kept, "result": "" if job.private else job.result}, ensure_ascii=False))


def _systemctl(*args: str) -> str | None:
    """What it says; None when it gives no answer. Others wait meanwhile, so it is not given long."""
    try:
        done = subprocess.run(["systemctl", "--user", *args], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=5)
    except (OSError, subprocess.SubprocessError):
        return None
    return done.stdout.strip() if done.returncode == 0 or done.stdout.strip() else None


def _over(job: Job) -> bool:
    """Whether it is known that its box has ended. No answer is no yes."""
    return (job.folder / "exit").exists() or _systemctl("is-active", job.unit) in ("inactive", "failed", "unknown")


def _runs(job: Job) -> bool:
    """Whether its box may still be there, also when the job is over for him."""
    if job.launched and not job.gone and job.state != "working":
        job.gone = _over(job)
    return job.launched and not job.gone


def _find_strays() -> None:
    """Boxes of before a restart whose job cannot be read, or is not to be kept, are ended; until that is known no other starts."""
    global _strays
    if (units := _systemctl("list-units", "--all", "--plain", "--no-legend", "velody-job-*")) is None:
        return
    _strays = {}
    for number in re.findall(r"velody-job-([\w-]+)\.service", units):
        if number not in _jobs and (STATE / "jobs" / number).is_dir():  # those of another gateway have their folder elsewhere
            _strays[number] = Job(number, "", state="failed", launched=True)
            log.warning("job %s runs and nobody knows it: it is stopped", number)
            _systemctl("stop", "--no-block", _strays[number].unit)


def _launch_when_free(job: Job) -> None:
    """Two boxes that run at the same time are not wholly apart (``agent_box``): what reads his mail or calendar runs beside nothing else, and no box
    starts while one nobody knows any more may still run. Nor does it wait behind what comes later: for its first ``FIRST_TURN_S`` of waiting nothing
    else begins, and a later one of its kind yields to it, so what he has just said is done once what runs is over. Kept waiting longer than that by
    a long run, it no longer holds other work back."""
    with _lock:
        if job.launched:
            return
        if _strays is None:
            _find_strays()
        if _strays is None:
            return
        known = [other for other in _jobs.values() if other is not job]
        if any(_runs(other) for other in _strays.values()) or any(_runs(other) for other in known if job.private or other.private) or any(other.at < job.at and time.time() - other.at < FIRST_TURN_S for other in known if other.waiting and other.private):
            return
        job.launched = True
        _save(job)
        try:
            _launch(job)
        except (OSError, subprocess.SubprocessError) as exc:
            log.warning("job %s did not start: %s", job.id, exc)
            _systemctl("stop", "--no-block", job.unit)  # it may have, and only the answer was late
            _end(job, "failed")


def _launch(job: Job) -> None:
    """Start the run. Tests put something else here."""
    given = {key: value for key, value in os.environ.items() if key in ("PATH", "SSH_AUTH_SOCK", "VELODY_MAC", "VELODY_MODEL_PORT", "VELODY_CLAUDE", "VELODY_COMPANY_STATE", "VELODY_GOOGLE_STATE", "VELODY_GMAIL_STATE", "VELODY_MICROSOFT", "VELODY_MEANS_FILE")}
    subprocess.run(["systemd-run", "--user", "--collect", "--quiet", "--unit", job.unit, "--working-directory", str(HERE), "-p", f"RuntimeMaxSec={LONGEST_S}", "-p", "UMask=0077", "-p", "MemoryMax=12G",
                    "-p", "MemorySwapMax=0", "-p", "TasksMax=1024", "-p", "LimitFSIZE=8G", "-p", "CPUWeight=30", *(f"--setenv={key}={value}" for key, value in given.items()), sys.executable, str(HERE / "agent_box.py"), str(job.folder)], stdin=subprocess.DEVNULL,
                   check=True, capture_output=True, text=True, timeout=20)


def load() -> list[Job]:
    """The jobs of before a restart; returns those he has not been told about. What nobody comes back to any more is removed."""
    with _lock:
        chores = []
        for path in sorted((STATE / "jobs").glob("*/job.json")):
            try:
                job = Job(**json.loads(path.read_text()))
            except (OSError, ValueError, TypeError) as exc:
                log.warning("job %s cannot be read: %s", path.parent.name, exc)
                continue
            if job.chore:  # the answer that waited for it is gone
                chores.append(job)
                continue
            if job.state != "working" and time.time() - job.ended > KEPT_S:
                _remove(job)
                continue
            if job.private and not job.told and job.state == "done":
                with contextlib.suppress(OSError):
                    job.result = (job.memory / "out.txt").read_text(errors="replace").strip()
                job.state = "done" if job.result else "failed"
            _jobs.setdefault(job.id, job)
        _find_strays()
        for job in chores if _strays is not None else ():  # else they are still to be recognised by their folders
            _remove(job)
        return [job for job in _jobs.values() if not job.told and not job.chore]


def _remove(job: Job) -> None:
    shutil.rmtree(job.folder, ignore_errors=True)
    shutil.rmtree(job.memory, ignore_errors=True)
    if job.work and not any(other.work == job.work and other.id != job.id for other in _jobs.values()):
        shutil.rmtree(job.work, ignore_errors=True)


def full() -> bool:
    return sum(job.state == "working" and not job.chore for job in list(_jobs.values())) >= AT_ONCE


def recent() -> list[Job]:
    """What he may still ask about, the latest last."""
    return [job for job in list(_jobs.values()) if not job.chore and (job.state == "working" or time.time() - job.ended < RECENT_S)]


def start(order: str, prompt: str, *, device: str = "", tabs: bool = False, agreed: bool = False, private: bool = False, read: bool = False, chore: bool = False, after: Job | None = None) -> Job:
    """``read``: what an earlier job has read in his files stands in ``prompt``. ``after``: the job whose files and conversation this one goes on with, when they are still there."""
    job = Job(f"{time.strftime('%m%d-%H%M%S')}-{secrets.token_hex(2)}", order, device, tabs, agreed, time.time(), chore=chore, private=private)
    goes_on = after is not None and after.state != "working" and not private and after.work and Path(after.work).is_dir()
    job.work = "" if private else after.work if goes_on else str(STATE / "work" / job.id)
    job.folder.mkdir(parents=True, mode=0o700)
    job.memory.mkdir(parents=True, mode=0o700)
    if read and not job.read:
        Path(job.work).mkdir(parents=True, exist_ok=True, mode=0o700)
        _write(Path(job.work) / "read", "앞서 한 일의 결과\n")
    allowed = [m.name for m in means.MEANS if m.allows and means.allowed(m)] + company.consents() if private else []
    system = (HERE / ("agent_private_prompt.md" if private else "agent_system_prompt.md")).read_text().replace("{means}", means.for_agent())
    _write(job.folder / "system.md", system)
    _write(job.folder / "spec.json", json.dumps({"order": order, "private": private, "chore": chore, "means": allowed, "models": model_choice.pool("agent"), "thinking": THINKING, "omp": os.path.realpath(OMP),
                                                 "work": job.work, "memory": str(job.memory)}, ensure_ascii=False))
    _write(job.memory / "prompt.txt", prompt)
    _save(job)
    with _lock:
        _jobs[job.id] = job
    _launch_when_free(job)
    log.info("job %s %s%s", job.id, "started" if job.launched else "waits for its turn", " (goes on)" if goes_on else "")
    return job


def placement_problem(job) -> str:
    outcomes = job.places.values()
    if "unsure" in outcomes:
        return "문서가 모두 저장됐는지 확인하지 못했어요." if job.files else "문서가 저장됐는지 확인하지 못했어요."
    if "not done" in outcomes or "partly" in outcomes:
        return "일부 문서를 저장하지 못했어요." if job.files or "partly" in outcomes else "문서를 저장하지 못했어요."
    return ""


def _end(job: Job, state: str, result: str = "") -> None:
    if state in ("done", "failed") and (problem := placement_problem(job)):
        state, result = "failed", problem
    job.state, job.result, job.ended, job.acts, job.waits = state, result, time.time(), [], ""
    _save(job)
    if not job.private or state != "done":
        shutil.rmtree(job.memory, ignore_errors=True)
    log.info("job %s %s after %.0fs%s", job.id, state, job.ended - job.at, " (private)" if job.private else "")


def _end_of(path: Path, most: int) -> str:
    """The end of a file that the box can write to, however long it has made it."""
    with open(path, "rb") as file:
        file.seek(max(0, os.fstat(file.fileno()).st_size - 4 * most))
        return file.read(4 * most).decode("utf-8", "replace")[-most:]


def look(job: Job) -> Job:
    """Bring ``job`` up to date: whether it has ended, and what it wants to have done."""
    with _lock:
        if job.state != "working":
            return job
        if not job.launched:
            _launch_when_free(job)
            return job
        alive = True
        if time.monotonic() - job.looked > ALIVE_EVERY_S:  # before ``exit`` is read: it may end in between
            job.looked = time.monotonic()
            alive = _systemctl("is-active", job.unit) not in ("inactive", "failed", "unknown")  # no answer is no end
        with contextlib.suppress(OSError):
            code = (job.folder / "exit").read_text().strip()
            with contextlib.suppress(OSError):
                result = ""
                result = ((job.memory if job.private else job.folder) / "out.txt").read_text(errors="replace").strip()
            if code != "0" or not result:
                with contextlib.suppress(OSError):
                    log.warning("job %s ended with %s: %s", job.id, code, "" if job.private or job.read else _end_of(job.folder / "err.txt", 300))
            _end(job, "done" if code == "0" and result else "failed", result)
            return job
        if not alive:
            _end(job, "failed")
            return job
        job.acts = sorted(int(path.parent.name) for path in job.acts_dir.glob("*/act.json") if not (path.parent / "done.json").exists())
        return job


def doing(job: Job) -> str:
    with contextlib.suppress(OSError):
        return (job.folder / "doing").read_text().strip()
    return ""


def act(job: Job, number: int) -> tuple[dict, Path]:
    folder = job.acts_dir / str(number)
    return json.loads((folder / "act.json").read_text()), folder


def wanted(job: Job) -> list[str]:
    """The kinds of what the job wanted done outside, while it is at it and after it is over: what goes on with a change to his mail or calendar
    has to be a job that reads them."""
    found = []
    for path in sorted(job.acts_dir.glob("*/act.json"), key=lambda path: int(path.parent.name)):
        with contextlib.suppress(OSError, ValueError):
            found.append(json.loads(path.read_text())["kind"])
    return found


def spend(job: Job, number: int) -> bool:
    """Whether an act may be done now. It is said once, for good: what broke off in the middle is not done a second time."""
    try:
        (job.acts_dir / str(number) / "spent").touch(exist_ok=False)
    except (FileExistsError, FileNotFoundError):  # spent already, or gone with the job that had it in memory
        return False
    with contextlib.suppress(FileNotFoundError):
        _came(job, number, "unsure")  # until it is settled nobody knows
    return True


def taken_up(job: Job, number: int) -> None:
    """An act that waits, for his button or to be begun, is not done: what is said of the job counts it."""
    with _lock:
        if str(number) not in job.came:
            _came(job, number, "not done")


def _came(job: Job, number: int, outcome: str, declined: bool = False) -> None:
    """Keeps what came of an act with the job. A leave to search or to use a phone and a choice of his change nothing outside and are not kept."""
    with _lock:
        key = str(number)
        try:
            asked = act(job, number)[0]
        except FileNotFoundError:
            if key not in job.came:
                raise
            asked = {}
        if asked.get("kind") in ("web", "phone_use", "choose"):
            return
        if asked.get("kind") == "place" or job.private and key in job.places:
            status = "declined" if declined else outcome
            if job.private:
                job.places[key] = status
            else:
                for file in asked["files"]:
                    path = file["to"]
                    receipt = file.get("sha") or path
                    job.places[receipt] = status
                    if outcome == "done" and path not in job.files:
                        job.files.append(path)
        job.came[str(number)] = outcome
        _save(job)


def once(job: Job, what: str) -> bool:
    """Whether this is the first time that ``what`` is done for this job; it is remembered through a restart."""
    try:
        (job.folder / f"once-{hashlib.sha256(what.encode()).hexdigest()[:32]}").touch(exist_ok=False)
        return True
    except FileExistsError:
        return False


def settle(job: Job, number: int, good: bool, text: str, note: str = "") -> None:
    """What came of an act, for the run that waits for it. ``note``: "partly", "not done" or "unsure", where ``good`` does not tell it."""
    with contextlib.suppress(FileNotFoundError):  # the folder of a private job that has ended
        _came(job, number, note or ("done" if good else "not done"), declined=not good and text in (DECLINED, NO_PRESS))
    with contextlib.suppress(FileNotFoundError):  # the job was removed meanwhile
        _write(job.acts_dir / str(number) / "done.json", json.dumps({"ok": good, "text": text}, ensure_ascii=False))


def outcomes(job: Job) -> list[str]:
    """What came of each thing the job wanted done outside and that was begun or refused: "done", "partly", "not done" or "unsure"."""
    return list(job.came.values())


def stop(job: Job) -> bool:
    with _lock:
        if look(job).state != "working":
            return False
        _systemctl("stop", job.unit)
        _end(job, "stopped")
        job.told = True
        _save(job)
        return True


def told(job: Job) -> None:
    """He has heard about it. The answer of a private one is not kept any longer."""
    with _lock:  # an act that ends meanwhile saves the job too
        job.told = True
        shutil.rmtree(job.memory, ignore_errors=True)
        _save(job)


def ask(prompt: str, limit: float) -> dict:
    """A short piece of work an answer waits for."""
    job = start("", prompt, chore=True)
    until = time.monotonic() + limit
    while look(job).state == "working" and time.monotonic() < until:
        time.sleep(0.4)
    stop(job)
    with _lock:
        _jobs.pop(job.id, None)
        _remove(job)
    return {"ok": job.state == "done", "answer": job.result}
