"""Brings the live server to a released version without disturbing the boss, and back again when the new one does not work.

    python3 deploy/roll.py --to TAG_OR_COMMIT [--wait HOURS] [--dry]
    python3 deploy/roll.py --back [--drop-newer] [--wait HOURS]

It looks at the new code first, in a folder of its own. Then it waits until nobody talks, listens or waits for anything, moves the checkout the services run from, and restarts
only those whose files have changed, one after another; the phone is back on its line within some seconds and conversation support goes on where it was. When one of them does
not come back, all of it returns to the version before, with the unit files it had, and is checked there, too. The gateway starts this apart from itself (``dev_loop.py``), because it is restarted here, too. While the phone's screen
is on the slides, the stage is not restarted.

Do not fast-forward the live checkout by hand. Even ``--dry`` takes the lock, fetches main and tags and may load code and build Rust in a temporary worktree.
It neither installs a build nor moves the checkout, restarts services or records a deployment. A real roll also prepares a missing build for the way back.
Both builds must still be whole before the move. Uncommitted work in their Rust inputs or loader holds up the move.

What a service runs is not what lies in the folder: somebody may have pulled there since. It is the version the folder had when the service was started, which git's record of
the folder (``git reflog``) and systemd tell together. Where they cannot tell, the service is restarted.
Before moving it checks the health and local inputs of services that will not be restarted.
Before success it checks the loaded commits and health again, even for a duplicate. Exit 2 means the lock was busy, not a successful roll.
The installed unit files of stage and gateway must be those of the release, too: one that is not, after a roll that was cut off or a pull by hand, is replaced and its
server restarted, also with ``--back``. Their drop-ins are left alone. A roll that fails puts back the units it replaced where their server was healthy, and those of the
version before elsewhere. The way back is noted in ``back.pending.json`` before the folder moves, so that a roll that is cut off can be run again. ``--to`` the commit the
folder has finishes a way back that was cut off, when a server still runs a newer release and a unit or a note tells of that way back: stage and gateway stay on the commit.

The job queue comes with the version that has its unit: it is installed and enabled with it, and switched off on the way back to one that has none. Its health and loaded commit are
checked like the others'; one that was down before and that the new version does not touch is started once more and reported as down, without giving the version up.

A roll that fails stays on the new version only when a job can run on a database that the new queue has changed and stage and gateway are healthy on it: it says so and fails. Otherwise it goes
back; a queue whose jobs the version before cannot read is then left stopped, with its jobs kept.

``--back`` returns to the version the last roll left. It asks for no commit, so it writes ``roll.json`` and no receipt by commit. Across a change of the queue's database it restores
the backup from before the change, and refuses to forget jobs without ``--drop-newer``.

A roll that somebody stops is told as not done. It proposes no repair, unless something else went wrong, too. A roll that lands takes back the proposals still waiting about what it has applied.

It never merges branches, tags or releases anything, and it leaves the checkout alone when somebody works in it: while the folder is on another branch, has commits that
origin/main does not have, or has uncommitted work (staged, untracked or ignored by git) where the new version writes, it waits for that, too. Work that is exactly what the
new version has holds nothing up. ``--wait`` is all the time there is, however often somebody comes in between."""

from __future__ import annotations

import argparse
import contextlib
import fcntl
import http.client
import json
import os
import re
import shutil
import signal
import subprocess
import sqlite3
import sys
import tempfile
import time
import tomllib
import urllib.request
from collections.abc import Callable, Iterator
from pathlib import Path, PurePosixPath
from types import FrameType
from typing import NotRequired, TypedDict

LIVE = Path.home() / "yhzion/velody-android"
UNITS = Path.home() / ".config/systemd/user"
STATE = Path.home() / ".local/state/velody"
PENDING = "back.pending.json"  # in STATE: the way back of a roll that may have moved the folder and has not noted it in back.json
RollResult = TypedDict(
    "RollResult", {"requested": str, "from": str, "to": str, "services": list[str], "ok": bool, "problem": str, "running": NotRequired[dict[str, str]], "queue": NotRequired[str]}
)
GATEWAY, STAGE, SENSES, EARS = "http://127.0.0.1:8121/health", "http://127.0.0.1:8122/", "http://127.0.0.1:8131/health", "http://127.0.0.1:8130/health"
SOLIDS = "http://127.0.0.1:8189/system_stats"
CASTING = "http://127.0.0.1:8122/casting"
EYES = "http://127.0.0.1:8132/health"
REALITY = "http://127.0.0.1:8133/health"
QUEUE = "velody-queue"
ORDER = (
    "velody-senses",
    "velody-stt",
    "velody-images",
    "velody-vectors",
    "velody-solids",
    "velody-eyes",
    "velody-reality",
    "velody-songs",
    "velody-bridge",
    QUEUE,
    "velody-stage",
    "velody-gateway",
)  # who is needed comes first
CORE = ("velody-stage", "velody-gateway")
DOORS = {"velody-gateway": GATEWAY, "velody-stage": STAGE, "velody-senses": SENSES, "velody-stt": EARS, "velody-solids": SOLIDS, "velody-eyes": EYES, "velody-reality": REALITY, "velody-bridge": "http://127.0.0.1:8120/health"}
QUIET_S = 20  # nobody has wanted anything for so long
COMES_BACK_S, STAYS_S = 90, 6
LOADS_S = 30  # a service has read its files by then
TICK_S = 1  # the record of the folder counts in seconds: a start has to lie in a later one than the move before it
LOOK = "import sys; sys.path[:0] = ['backend/stage', 'backend']; import voice_gateway, actions, director"
BUILD_S = 20 * 60
RUST = "backend/native/"
WORKSPACE = {RUST + file for file in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml")}
QUEUE_RUST = "backend/queue"
QUEUE_INPUTS = {f"{QUEUE_RUST}/{file}" for file in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml")}
QUEUE_UNIT = f"deploy/systemd/{QUEUE}.service"
SOURCE = Path(__file__).resolve().parents[1]
QUEUE_HOME = Path.home() / ".local/share/velody/queue"
RUNNABLE = ("queued", "starting", "running", "retry_wait", "cancelling", "awaiting_user")
FAILURES = (RuntimeError, OSError, subprocess.SubprocessError, ValueError, sqlite3.Error)
ROLL_SIGNALS = (signal.SIGHUP, signal.SIGINT, signal.SIGTERM)
STOPPED = {f"interrupted by {sig.name}" for sig in ROLL_SIGNALS}  # all a roll has to tell when somebody stopped it and nothing else went wrong
ASK = "서버에 새 버전이 제대로 적용됐는지 확인하지 못했어요. 원인을 찾아서 고쳐 볼까요?"  # what a roll that failed proposes
REPAIRS_S = 5.0  # how long a roll waits for the proposals while another process has them


class RollInterrupted(Exception):
    """An operator interrupted the roll, not a failure of the service being started."""


@contextlib.contextmanager
def block_interrupts() -> Iterator[None]:
    before = signal.pthread_sigmask(signal.SIG_BLOCK, ())
    try:
        signal.pthread_sigmask(signal.SIG_BLOCK, ROLL_SIGNALS)
        yield
    finally:
        signal.pthread_sigmask(signal.SIG_SETMASK, before)


@contextlib.contextmanager
def roll_signals() -> Iterator[Callable[[], None]]:
    finished = False

    def finish() -> None:
        nonlocal finished
        finished = True

    def interrupt(signum: int, _frame: FrameType | None) -> None:
        if not finished:
            finish()
            raise RollInterrupted(f"interrupted by {signal.Signals(signum).name}")

    previous = {sig: signal.getsignal(sig) for sig in ROLL_SIGNALS}
    try:
        for sig, handler in previous.items():
            if handler is not signal.SIG_IGN:
                signal.signal(sig, interrupt)
        yield finish
    finally:
        with block_interrupts():
            for sig, handler in previous.items():
                if handler is not None and handler is not signal.SIG_IGN:
                    signal.signal(sig, handler)


NATIVE = "backend/.native"
LOADER = "backend/velody_native.py"
MODULE = "velody_native.abi3.so"
LAUNCH = "tools/native/run.sh"
ID_SCRIPT = "tools/native/source-id.sh"
ID_INPUTS = (LOADER, LAUNCH, ID_SCRIPT, "tools/native/source-id/Cargo.toml", "tools/native/source-id/Cargo.lock", "tools/native/source-id/src/main.rs")


def run(*argv: str, cwd: Path | None = None, timeout: float = 120, check: bool = True) -> str:
    done = subprocess.run(argv, stdin=subprocess.DEVNULL, cwd=cwd, capture_output=True, text=True, errors="surrogateescape", timeout=timeout)
    if check and done.returncode:
        raise RuntimeError(f"{' '.join(argv[:4])}: {(done.stderr or done.stdout).strip()[-400:]}")
    return done.stdout.strip()


def runs(unit_file: str) -> str:
    """The file a unit starts, with the member name for a Rust program."""
    found = re.search(r"^ExecStart=.*?%h/yhzion/velody-android/(tools/native/run\.sh[ \t]+\S+|\S+)", unit_file, re.MULTILINE)
    return " ".join(found[1].split()) if found else ""


def path_crates(root: Path, crate: str) -> set[str]:
    seen: set[str] = set()
    pending = [crate]
    while pending:
        at = pending.pop()
        if at in seen:
            continue
        seen.add(at)
        manifest = root / at / "Cargo.toml"
        if manifest.is_file():
            data = tomllib.loads(manifest.read_text())
            for table in (data, *data.get("target", {}).values()):
                for kind in ("dependencies", "build-dependencies"):
                    pending.extend(os.path.normpath(f"{at}/{value['path']}") for value in table.get(kind, {}).values() if isinstance(value, dict) and "path" in value)
    return seen


def touched(changed: list[str], starts: dict[str, str], root: Path = SOURCE) -> list[str]:
    """Whom the changed files concern. ``starts``: service -> what it starts (``runs``)."""
    found: set[str] = set()
    rust = {s: m for s, start in starts.items() if (file := start.partition(" "))[0] == LAUNCH and (m := file[2])}
    queue_crates = path_crates(root, QUEUE_RUST) - {QUEUE_RUST}
    for service, start in starts.items():
        file = start.partition(" ")[0]
        if file in changed or any(Path(c).name == f"{service}.service" and "systemd" in c for c in changed):
            found.add(service)
        if service == QUEUE:
            if any(c in QUEUE_INPUTS or c.startswith(f"{QUEUE_RUST}/src/") or any(c.startswith(f"{p}/src/") or c == f"{p}/Cargo.toml" for p in queue_crates) for c in changed):
                found.add(service)
        elif member := rust.get(service):
            crates = path_crates(root, f"{RUST}{member}")
            if member == "velody-gateway":  # it starts velody-work from its own build folder: a new one reaches it with a restart only
                crates |= path_crates(root, f"{RUST}velody-work")
            if member in CORE:
                crates |= path_crates(root, f"{RUST}velody-eyes")
            if any(c in WORKSPACE or any(c.startswith(f"{p}/") for p in crates) for c in changed):
                found.add(service)
    # Stage and gateway read what lies under backend/ (the page, prompts, Python helpers), in whatever language they are written.
    crates = path_crates(root, f"{RUST}velody-native")
    if any(c in WORKSPACE or any(c.startswith(f"{p}/") for p in crates) for c in changed):
        found.update(CORE)
    others = {start for service, start in starts.items() if service not in ("velody-gateway", "velody-stage")}
    excluded = ("backend/tests/", RUST, f"{QUEUE_RUST}/", "backend/workers/", *(f"{p}/" for p in queue_crates))
    if own := [c for c in changed if c.startswith("backend/") and not c.startswith(excluded) and c not in others]:
        found.update({"velody-stage"} if all(c.startswith("backend/stage/") for c in own) else CORE)
    return [service for service in ORDER if service in found]


def fetch(url: str) -> bytes:
    try:
        with urllib.request.urlopen(url, timeout=5) as answer:
            return answer.read()
    except http.client.HTTPException as exc:  # it died while it spoke
        raise OSError(repr(exc)) from exc


def busy() -> bool:
    try:
        return bool(json.loads(fetch(GATEWAY)).get("busy"))
    except OSError, ValueError:
        return False  # a gateway that is down disturbs nobody


def casting() -> bool:
    """Whether the phone's screen is on the slides: a stage that starts anew would cut it off."""
    try:
        return bool(json.loads(fetch(CASTING)).get("casting"))
    except OSError, ValueError:
        return False  # an older stage does not know the question, and one that is down shows nothing


def wait_for_quiet(hours: float, busy=busy, now=time.monotonic, sleep=time.sleep, then=lambda: True) -> bool:
    """``then`` is done in a quiet moment; when it says False, somebody came in between, and the waiting goes on within the same ``hours``."""
    end, quiet_since = now() + hours * 3600, None
    while now() < end:
        if busy():
            quiet_since = None
        elif quiet_since is None:
            quiet_since = now()
        elif now() - quiet_since >= QUIET_S:
            if then():
                return True
            quiet_since = None
        sleep(2)
    return False


def active(service: str) -> bool:
    return run("systemctl", "--user", "is-active", service, check=False) == "active"


def switched_on(service: str) -> bool:
    """Also when it is between two starts, because it fell over."""
    state = run("systemctl", "--user", "is-active", service, check=False)
    if state in ("active", "activating"):
        return True
    if service == QUEUE and state in ("inactive", "failed"):
        enabled = subprocess.run(("systemctl", "--user", "is-enabled", service), stdin=subprocess.DEVNULL, capture_output=True, timeout=10, check=False)
        return enabled.returncode == 0
    if state != "inactive":
        raise RuntimeError(f"{service} is {state or 'of unknown state'}")
    return False


def started(service: str) -> int:
    """When it was started, in seconds since 1970, 0 when nobody can tell."""
    said = run("systemctl", "--user", "show", service, "-p", "ExecMainStartTimestamp", "--value", "--timestamp=unix", check=False)
    return int(said[1:]) if re.fullmatch(r"@\d+", said) else 0


def moves() -> list[tuple[int, str]]:
    """When the folder came to which commit, the newest first."""
    said = run("git", "reflog", "show", "HEAD", "--date=unix", "--format=%H %gd", cwd=LIVE, check=False)
    return [(int(found[2]), found[1]) for line in said.splitlines() if (found := re.fullmatch(r"(\w+) HEAD@\{(\d+)\}", line))]


def loaded(record: list[tuple[int, str]], start: int) -> str:
    """The commit a service has in its memory that was started then, "" when nobody can tell: the folder moved while it read its files, or the record begins later."""
    if any(start <= at <= start + LOADS_S for at, _ in record):
        return ""
    return next((commit for at, commit in record if at < start), "")


def restarts(service: str) -> str:
    return run("systemctl", "--user", "show", service, "-p", "NRestarts", "--value", check=False)


def answers(url: str) -> bool:
    try:
        body = fetch(url)
        if url.endswith("/health"):
            status = json.loads(body)
            return isinstance(status, dict) and status.get("ok") is True
        return bool(body)
    except (OSError, ValueError):
        return False


def healthy(service: str, allow_degraded: bool = False) -> bool:
    """``allow_degraded``: a queue that was degraded before may stay so."""
    if not active(service):
        return False
    if service == QUEUE:
        status = queue_health()
        return status == "ok" or allow_degraded and status == "degraded"
    return service not in DOORS or answers(DOORS[service])


def require_healthy(service: str, allow_degraded: bool = False) -> None:
    if not healthy(service, allow_degraded):
        raise RuntimeError(f"{service} is not healthy")


def queue_health() -> str:
    """Only a proven, recognized answer counts; the child never prints headers or bodies."""
    probe = "import job_queue; code, row = job_queue.health(); print('ok' if code == 200 and row.get('status') == 'ok' else 'degraded' if code == 503 and row.get('error') == 'degraded' else '')"
    try:
        status = run(sys.executable, "-c", probe, cwd=LIVE / "backend", timeout=5, check=False)
    except OSError, subprocess.SubprocessError:
        return ""
    return status if status in ("ok", "degraded") else ""


def restart(service: str, allow_degraded: bool = False) -> None:
    """Returns when the service answers and has not fallen over again."""
    time.sleep(TICK_S)
    run("systemctl", "--user", "restart", service)
    end = time.monotonic() + COMES_BACK_S
    while not healthy(service, allow_degraded):
        if time.monotonic() > end:
            raise RuntimeError(f"{service} does not come back")
        time.sleep(0.5)
    before = restarts(service)
    time.sleep(STAYS_S)
    if not active(service) or restarts(service) != before or service == QUEUE and not healthy(service, allow_degraded):
        raise RuntimeError(f"{service} falls over again")


def units(root: Path) -> dict[str, Path]:
    return {file.stem: file for folder in ("deploy/systemd", "tools/systemd") for file in (root / folder).glob("*.service")}


def write_unit(at: Path, text: bytes) -> None:
    """Replaces an installed unit whole: whoever is cut off meanwhile leaves the old one or the new one. Its drop-ins are not touched."""
    with tempfile.NamedTemporaryFile(dir=at.parent, prefix=f".{at.name}.", delete=False) as out:
        temp = Path(out.name)
        try:
            out.write(text)
            out.flush()
            os.fchmod(out.fileno(), at.stat().st_mode & 0o777)
            os.fsync(out.fileno())
            temp.replace(at)
        finally:
            temp.unlink(missing_ok=True)
    sync(at.parent)


def put_units(root: Path, changed: list[str], kept: dict[str, bytes] | None = None) -> None:
    """Installs the changed units of ``root``; those named in ``kept`` get these bytes instead."""
    texts = {Path(file).name: (root / file).read_bytes() for file in changed if "systemd/" in file and (root / file).is_file()}
    for name, text in (texts | (kept or {})).items():
        if (UNITS / name).is_file():  # one that is not installed is not wanted here
            write_unit(UNITS / name, text)
    run("systemctl", "--user", "daemon-reload")


def unit_blob(commit: str, service: str) -> tuple[str, str]:
    """The file ``commit`` has the unit of ``service`` in, and its blob; ("", "") when it has none. A link is passed over for the file it leads to."""
    for folder in ("tools/systemd", "deploy/systemd"):
        file = f"{folder}/{service}.service"
        mode, _, entry = run("git", "ls-tree", commit, "--", file, cwd=LIVE).partition(" ")
        if mode.startswith("100"):
            return file, entry.split()[1]
    return "", ""


def stale_units(commit: str) -> dict[str, str]:
    """Of stage and gateway, those whose installed unit is not the one ``commit`` has -> the file it has it in. A roll that was cut off or a pull by hand leaves such a
    unit behind the checkout, and no diff tells of it. Only reads."""
    stale = {}
    for service in CORE:
        file, blob = unit_blob(commit, service)
        installed = UNITS / f"{service}.service"
        if file and installed.is_file() and run("git", "hash-object", "--no-filters", "--", str(installed), cwd=LIVE) != blob:
            stale[service] = file
    return stale


def build_native(root: Path) -> None:
    env = {**os.environ, "PATH": os.pathsep.join(filter(None, (os.environ.get("PATH"), str(Path.home() / ".cargo/bin"))))}
    build = subprocess.Popen(
        ("nice", "./tools/native/build.sh"), cwd=root, env=env, start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace"
    )
    try:
        try:
            said, _ = build.communicate(timeout=BUILD_S)
        except (RollInterrupted, subprocess.TimeoutExpired) as exc:
            with contextlib.suppress(ProcessLookupError):
                os.killpg(build.pid, signal.SIGKILL)
            with contextlib.suppress(subprocess.TimeoutExpired):
                build.wait(timeout=1)  # a child stuck in the kernel may not die at once
            if isinstance(exc, subprocess.TimeoutExpired):
                raise RuntimeError(f"the Rust build took more than {BUILD_S} seconds") from exc
            raise
        if build.returncode:
            why = " ".join(said.split())[-400:] or f"exit {build.returncode}"
            raise RuntimeError(f"the Rust build failed: {why}")
    finally:
        if build.stdout is not None:
            build.stdout.close()


def sync(at: Path) -> None:
    fd = os.open(at, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


class NativeBuild:
    def __init__(self, root: Path, *, queue: bool = False, tool: bool = False):
        if (root / ID_SCRIPT).is_symlink():
            raise RuntimeError("the source ID script is linked")
        self.source_id = run(f"./{ID_SCRIPT}", "--tool-id", cwd=root) if tool else run(sys.executable, LOADER, *(("--queue",) if queue else ()), cwd=root)
        if not re.fullmatch(r"[0-9a-f]{64}", self.source_id):
            raise RuntimeError("the Rust loader did not give a source ID")
        self.at = LIVE / NATIVE / self.source_id[:16]
        self.queue: NativeBuild | None = None
        self.tool: NativeBuild | None = None
        self.probe = ""
        if tool:
            self.members: set[str] = set()
            self.files = {"velody-source-id": True}
        elif queue:
            self.members = path_crates(root, QUEUE_RUST)
            self.files = {QUEUE: True}
        else:
            manifest = (root / RUST / "Cargo.toml").read_text()
            self.members = rust_members(manifest)
            # Use this commit's loader even after its worktree is gone, not the one somebody may be editing.
            loader = (root / LOADER).read_text()
            self.probe = f"__file__ = {str(LIVE / LOADER)!r}; exec(compile({loader!r}, __file__, 'exec'))"
            self.files = {MODULE: False}
            release = tomllib.loads(manifest)["workspace"].get("metadata", {}).get("velody")
            if release is not None:
                for worker in release["workers"]:
                    if not re.fullmatch(r"velody-[A-Za-z0-9_-]+", worker) or RUST + worker not in self.members:
                        raise RuntimeError("invalid native worker")
                    self.files[worker] = True
            for unit in units(root).values():
                start, _, member = runs(unit.read_text()).partition(" ")
                if start == LAUNCH and member and member != QUEUE:
                    self.files[member] = True
            if (root / ID_SCRIPT).is_file():
                self.tool = NativeBuild(root, tool=True)
            if (root / QUEUE_UNIT).is_file():
                self.queue = NativeBuild(root, queue=True)
                self.members |= self.queue.members

    def prove(self, folder: Path | None = None) -> bool:
        """False when there is no build; an existing broken one is never replaced."""
        home = self.at.parent
        folder = folder or self.at
        try:
            if home.is_symlink() or home.parent.is_symlink() or folder.is_symlink():
                raise RuntimeError("a build folder is linked")
            if not os.path.lexists(folder):
                return False
            if any((file := folder / name).is_symlink() or not file.is_file() or not file.stat().st_size or executable and not os.access(file, os.X_OK) for name, executable in self.files.items()):
                raise RuntimeError("a build file is missing, empty, linked or not executable")
            if self.probe and run(sys.executable, "-c", self.probe, str(folder / MODULE), cwd=LIVE) != self.source_id:
                raise RuntimeError("the module has a different source ID")
        except (RuntimeError, OSError, subprocess.SubprocessError) as exc:
            raise RuntimeError(f"the Rust build at {folder} is broken: {' '.join(str(exc).split())}") from exc
        return True

    def require(self, folder: Path | None = None) -> None:
        if not self.prove(folder):
            raise RuntimeError(f"the Rust build at {folder or self.at} is missing; the checkout was not moved")
        if folder is None:
            for dependency in (self.queue, self.tool):
                if dependency is not None:
                    dependency.require()


def put_native(root: Path, build: NativeBuild) -> None:
    at, home = build.at, build.at.parent
    built = root / NATIVE / at.name
    files = [file for file in built.iterdir() if not file.name.startswith(".")]
    for src in files:
        build.files[src.name] = build.files.get(src.name, False) or os.access(src, os.X_OK)
    if build.prove():
        for name in build.files:
            sync(at / name)
        sync(at)
    else:
        home.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(prefix=".coming-", dir=home) as folder:
            coming = Path(folder)
            for src in files:
                shutil.copy2(src, coming)
            build.require(coming)
            for name in build.files:
                sync(coming / name)
            sync(coming)
            # The loader and launcher only look up their own source ID. An older checkout won't see a new build.
            try:
                run("mv", "-nT", "--", folder, str(at))  # never replace even an empty folder another builder put there
            except RuntimeError:
                if not os.path.lexists(at):
                    raise
            if coming.exists():
                build.require()
    sync(home)
    sync(home.parent)
    # The checkout may not ignore this folder yet (or after going back). In-the-way still protects ignored work.
    exclude = Path(run("git", "rev-parse", "--path-format=absolute", "--git-path", "info/exclude", cwd=LIVE))
    rule = f"/{NATIVE}/\n".encode()
    before = exclude.read_bytes() if exclude.is_file() else b""
    if rule.rstrip() not in before.splitlines():
        exclude.parent.mkdir(parents=True, exist_ok=True)
        with exclude.open("ab") as out:
            out.write((b"\n" if before and not before.endswith(b"\n") else b"") + rule)
            out.flush()
            os.fsync(out.fileno())
        sync(exclude.parent)


def native_tree(target: str) -> bool:
    return run("git", "cat-file", "-t", f"{target}:{RUST.rstrip('/')}", cwd=LIVE, check=False) == "tree"


def look_at(target: str, dry: bool, reuse: bool = False) -> NativeBuild | None:
    """Prove that this code can be loaded. For the way back, a whole build already there is enough."""
    with tempfile.TemporaryDirectory(prefix="velody-roll-") as folder:
        at = Path(folder) / "new"
        run("git", "worktree", "add", "--detach", str(at), target, cwd=LIVE)
        try:
            native = (at / RUST).is_dir()
            build = NativeBuild(at) if native and reuse else None
            if build is not None and all(part.prove() for part in (build, build.queue, build.tool) if part is not None):
                return build
            if native:
                build_native(at)
            run(sys.executable, "-c", LOOK, cwd=at)
            if native and not dry:
                build = build or NativeBuild(at)
                if build.tool is not None:
                    put_native(at, build.tool)
                put_native(at, build)
                if build.queue is not None:
                    put_native(at, build.queue)
                return build
        finally:
            run("git", "worktree", "remove", "--force", str(at), cwd=LIVE, check=False)
    return None


def paths(*argv: str) -> list[str]:
    """The file names a ``git ... -z`` command tells."""
    return [name for name in run(*argv, cwd=LIVE).split("\0") if name]


def has_it_already(file: str, new: str) -> bool:
    """Whether what lies in the folder at ``file`` is just what ``new`` has there."""
    entry = run("git", "ls-tree", new, "--", file, cwd=LIVE).partition("\t")[0]
    at = LIVE / file
    if not os.path.lexists(at):
        return not entry
    if at.is_symlink():
        return entry.startswith("120000 ") and os.readlink(at) == run("git", "cat-file", "blob", f"{new}:{file}", cwd=LIVE)
    if not at.is_file():
        return False
    mode = "100755" if at.stat().st_mode & 0o100 else "100644"
    return entry == f"{mode} blob {run('git', 'hash-object', '--', file, cwd=LIVE)}"


def in_the_way(new: str) -> tuple[list[str], list[str]]:
    """The uncommitted work where the move to ``new`` writes: that which is in the way, and that which is ``new`` already, in the folder and in whatever of it is staged."""

    def differ(*what: str) -> set[str]:
        return set(paths("git", "diff", "--name-only", "--no-renames", "-z", *what))

    def above(file: str) -> list[str]:
        return [str(folder) for folder in PurePosixPath(file).parents][:-1]  # the last one is the checkout itself

    if not (written := differ("HEAD", new)):
        return [], []
    folders = {folder for file in written for folder in above(file)}
    blocking = {folder for folder in folders if (LIVE / folder).is_symlink() or (LIVE / folder).is_file()}
    # what git does not follow, also what it ignores: at the files and below them, and in place of a folder of theirs
    look = blocking | {file for file in written if blocking.isdisjoint(above(file))}
    untracked = {name.rstrip("/") for name in paths("git", "--literal-pathspecs", "ls-files", "--others", "-z", "--", *look)}
    staged = differ("--cached", "HEAD")
    work = differ("HEAD") | staged | untracked
    staged_otherwise = staged & differ("--cached", new)  # would be lost when the folder's content is noted over it
    differs, same = [], []
    for name in sorted(work):
        if name in written or name in folders or not written.isdisjoint(above(name)):
            (same if name in written and name not in staged_otherwise and has_it_already(name, new) else differs).append(name)
    return differs, same


def rust_members(manifest: str) -> set[str]:
    members = tomllib.loads(manifest)["workspace"]["members"]
    return {crate for member in members if "target" not in Path(crate := os.path.normpath(RUST + member)).parts}


def rust_work(members: set[str]) -> list[str]:
    """Only the workspace inputs the loader IDs, and the loader itself. Git's ignores do not bind the loader."""
    workspace = WORKSPACE | (QUEUE_INPUTS if QUEUE_RUST in members else set())
    look = (*ID_INPUTS, *sorted(workspace), *(path for crate in sorted(members) for path in (f"{crate}/Cargo.toml", f"{crate}/src/")), ":(glob,exclude)backend/**/target/**")
    changed = {file for what in ((), ("--cached",)) for file in paths("git", "diff", "--name-only", "--no-renames", "-z", *what, "HEAD", "--", *look)}
    changed.update(file for file in paths("git", "ls-files", "--others", "-z", "--", *look) if file in ID_INPUTS or not (LIVE / file).is_symlink())
    return sorted(
        file
        for file in changed
        if file in ID_INPUTS or file in workspace or any(file == f"{crate}/Cargo.toml" or file.startswith(f"{crate}/src/") and file.endswith((".rs", "/")) for crate in members)
    )


def what_holds(new: str, members: set[str] | None = None) -> str:
    """Why the folder cannot be moved to ``new`` now, "" when it can."""
    if (branch := run("git", "branch", "--show-current", cwd=LIVE)) != "main":
        return f"the live checkout is on {branch or 'no branch'}"
    if run("git", "rev-list", "-n1", "HEAD", "^origin/main", f"^{new}", cwd=LIVE):
        return "the live checkout has commits that are not in origin/main"
    if members is None and (manifest := run("git", "show", f"{new}:{RUST}Cargo.toml", cwd=LIVE, check=False)):
        members = rust_members(manifest)
    if members is not None and (LIVE / QUEUE_UNIT).is_file():
        members |= path_crates(LIVE, QUEUE_RUST)
    if files := sorted(set(in_the_way(new)[0]) | set(rust_work(members) if members is not None else ())):
        return f"uncommitted work in the live checkout is in the way: {', '.join(files)}"
    return ""


def bring(new: str) -> None:
    """The folder comes to ``new``, also when somebody has pulled more than that: what he pulled is in origin/main (``what_holds``)."""
    further = run("git", "rev-list", "-n1", f"{new}..HEAD", cwd=LIVE)
    run("git", *(("reset", "--keep") if further else ("merge", "--ff-only", "--no-overwrite-ignore")), new, cwd=LIVE)


def go_back(back: str, new: str) -> None:
    """The folder comes back to what ran. What somebody has begun in it meanwhile, known to git or not, stays as it is, and holds nothing up: a service is down."""
    if not in_the_way(back)[0]:
        with contextlib.suppress(RuntimeError):  # he has come just now
            run("git", "reset", "--keep", back, cwd=LIVE)
            return
    theirs = in_the_way(back)[0]
    me = ("-c", "user.name=roll.py", "-c", "user.email=roll@localhost")
    if kept := run("git", *me, "stash", "create", cwd=LIVE):  # what is staged, too, can be had again from `git stash list`
        run("git", *me, "stash", "store", "-m", "roll.py: work that lay here when it went back", kept, cwd=LIVE)
    run("git", "reset", "-q", back, cwd=LIVE)
    for file in paths("git", "diff", "--name-only", "--no-renames", "-z", back, new):
        if any(f"{file}/".startswith(f"{his}/") or his.startswith(f"{file}/") for his in theirs):
            continue
        if run("git", "ls-tree", back, "--", file, cwd=LIVE):
            run("git", "checkout", "-q", back, "--", file, cwd=LIVE)
        else:
            (LIVE / file).unlink(missing_ok=True)


def has_queue(commit: str) -> bool:
    return run("git", "cat-file", "-t", f"{commit}:{QUEUE_UNIT}", cwd=LIVE, check=False) == "blob"


def schema(commit: str) -> int | None:
    if run("git", "cat-file", "-t", f"{commit}:{QUEUE_RUST}", cwd=LIVE, check=False) != "tree":
        return None
    text = run("git", "show", f"{commit}:{QUEUE_RUST}/src/db.rs", cwd=LIVE, check=False)
    if found := re.search(r"^\s*(?:pub\s+)?const SCHEMA_VERSION\s*:\s*i64\s*=\s*(\d+)\s*;", text, re.MULTILINE):
        return int(found[1])
    raise RuntimeError(f"{QUEUE}: cannot read SCHEMA_VERSION at {commit}")


def read_db(at: Path, sql: str, args: tuple[str, ...] = ()) -> list[tuple]:
    with contextlib.closing(sqlite3.connect(f"{at.as_uri()}?mode=ro", uri=True, timeout=1)) as db:
        return db.execute(sql, args).fetchall()


def db_schema(at: Path) -> int | None:
    try:
        return int(read_db(at, "PRAGMA user_version")[0][0])
    except OSError, sqlite3.Error:
        return None


def runnable(at: Path) -> bool:
    marks = ",".join("?" for _ in RUNNABLE)
    return bool(read_db(at, f"SELECT 1 FROM jobs WHERE state IN ({marks}) LIMIT 1", RUNNABLE))


def backups() -> list[Path]:
    return sorted((QUEUE_HOME / "backups").glob("pre-migration-*.db"), reverse=True)


def backup_for(copies: list[Path], version: int) -> Path:
    for copy in copies:
        if db_schema(copy) == version:
            return copy
    raise RuntimeError(f"{QUEUE}: no pre-migration backup for schema {version}")


def forgotten(db: Path, copy: Path) -> int:
    before = set(read_db(copy, "SELECT id, state FROM jobs"))
    return len(set(read_db(db, "SELECT id, state FROM jobs")) - before)


def refuse_loss(count: int, drop_newer: bool) -> None:
    if count and not drop_newer:
        raise RuntimeError(f"would forget {count} job(s); use --back --drop-newer to set them aside")


def restore(build: NativeBuild | None, copy: Path, count: int) -> str:
    if build is None or build.queue is None:
        raise RuntimeError(f"{QUEUE}: the build for restore is missing")
    build.queue.require()
    # The restore tool reports the aside on stderr. Do not log its raw output.
    done = subprocess.run([str(build.queue.at / QUEUE), "restore", f"backups/{copy.name}"], cwd=LIVE, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=120)
    if done.returncode:
        raise RuntimeError(f"{QUEUE}: restore refused (exit {done.returncode})")
    aside = re.findall(r"\baside-[0-9]+-[0-9]+-[0-9]+\b", done.stderr + done.stdout)
    return f"{count} job(s) set aside in {aside[-1] if aside else 'the queue directory'}"


def queue_unit(install: bool) -> None:
    dest = UNITS / f"{QUEUE}.service"
    if install:
        UNITS.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(LIVE / QUEUE_UNIT, dest)
        run("systemctl", "--user", "daemon-reload")
        run("systemctl", "--user", "enable", QUEUE)
    elif dest.exists():
        # Use explicit stop so a partial disable cannot leave the new binary serving.
        run("systemctl", "--user", "stop", QUEUE)
        run("systemctl", "--user", "disable", QUEUE)
        dest.unlink(missing_ok=True)
        run("systemctl", "--user", "daemon-reload")


def back_target(old: str, name: str = "back.json") -> str:
    try:
        record = json.loads((STATE / name).read_text())
    except OSError, ValueError:
        raise RuntimeError("no recorded roll to go --back from") from None
    if not isinstance(record, dict) or record.get("to") != old:
        raise RuntimeError("main is not at the recorded roll's destination")
    target = record.get("from")
    if not isinstance(target, str) or not re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", target) or target == old:
        raise RuntimeError("no valid version recorded for --back")
    return target


def contains(commit: str, earlier: str) -> bool:
    return commit == earlier or not run("git", "rev-list", "-n1", f"{commit}..{earlier}", cwd=LIVE)


def landed(to: str, commit: str) -> bool:
    """Whether ``commit`` is in ``to``; a name git cannot tell of has not landed."""
    try:
        return contains(to, commit)
    except RuntimeError:
        return False


def recorded_from(to: str, name: str) -> str:
    """The earlier commit that the file ``name`` notes as the way back from ``to``; "" without a note that can be used: a damaged or foreign one is passed over."""
    try:
        source = back_target(to, name)
        return source if contains(to, source) else ""
    except RuntimeError:
        return ""


def roll(to: str, hours: float, dry: bool, *, undo: bool = False, drop_newer: bool = False, finish: Callable[[], None] = lambda: None) -> RollResult:
    if not undo:
        run("git", "fetch", "origin", "main", "--tags", cwd=LIVE)
    old = run("git", "rev-parse", "main", cwd=LIVE)  # not HEAD: somebody may have the folder elsewhere for now
    if undo:
        requested, new = "", back_target(old)
    else:
        requested = new = run("git", "rev-parse", "--verify", "--end-of-options", f"{to}^{{commit}}", cwd=LIVE)
        if not contains("origin/main", requested):
            raise RuntimeError("the requested commit is not in origin/main")
    starts = {name: runs(file.read_text()) for name, file in units(LIVE).items()}
    installed = (UNITS / f"{QUEUE}.service").exists()
    record, since = moves(), {}
    for service in ORDER:
        if service not in starts or service == QUEUE and not installed:
            continue
        try:
            on = switched_on(service)
        except RuntimeError:
            if not undo:
                raise
            on = True  # it gave up: it is restarted when the way back touches it, or nobody can tell what it ran
        if on:
            since[service] = started(service)
        elif undo and service in CORE:
            since[service] = 0  # nobody can tell what a stopped one ran: the way back starts it, and it is checked
    has = {service: loaded(record, at) for service, at in since.items()}  # the version each of them runs
    here = stale_units(old)  # not the present checkout's: a roll, its recovery or a pull by hand left them
    # A way back that was cut off: asked for the checkout's own commit, a server still runs a newer release, and a unit or a note tells of the way back. It stays.
    newer = [commit for commit in dict.fromkeys(has.values()) if commit not in ("", old) and contains("origin/main", commit) and contains(commit, old)] if requested == old else []
    unfinished = bool(newer) and (bool(here) or any(recorded_from(commit, name) == old for commit in newer for name in ("back.json", PENDING)))
    if undo:
        back = old
    else:
        if not dry:
            for service in CORE:
                if service not in has:
                    raise RuntimeError(f"{service} is not running")
        # Start order isn't release order. Include a newer release running in just one unit.
        back = ""
        for commit in () if unfinished else dict.fromkeys(has.values()):
            if commit and contains("origin/main", commit):
                if not back or contains(commit, back):
                    back = commit
                elif not contains(back, commit):
                    raise RuntimeError("the running releases have diverged")
        if back and contains(back, requested):
            new = back
        elif back and not contains(requested, back):
            raise RuntimeError("the requested and running releases have diverged")
    further = not undo and old != new and contains(old, new)
    if further and (not back or run("git", "tag", "--list", "--merged", old, "--no-merged", new, "v*.*.*", cwd=LIVE)):
        raise RuntimeError("a newer release is checked out but not proven running; roll that release instead")
    back = back or old  # a fallback for recovery, never evidence of a newer running version
    resumed = recorded_from(new, PENDING) if old == new == back else ""  # a roll moved the folder here and did not live to note the way back
    back = resumed or back
    new_queue, back_queue = has_queue(new), has_queue(back)
    new_schema, back_schema = schema(new), schema(back)
    if old not in (new, back):
        schema(old)
    changed = {commit: paths("git", "diff", "--name-only", "--no-renames", "-z", commit, new) for commit in {old, back, *has.values()} - {""}}
    stale = stale_units(new)
    adrift = set(CORE) if unfinished else here.keys() | stale.keys()  # restarted whatever the diff says
    services = [service for service, commit in has.items() if not commit or service in adrift or service in touched(changed[commit], starts, LIVE)]
    if behind := [service for service in services if service in adrift]:
        print(f"installed units are not those of the checkout or of {new[:12]}, to be restarted: {', '.join(behind)}", file=sys.stderr, flush=True)
    install = new_queue and not installed
    remove = not new_queue and installed  # whatever the checkout has: a way back that was cut off has left it with a version without the queue
    queue_on = install or QUEUE in has
    db = QUEUE_HOME / "queue.db"
    degraded = queue_on and not install and queue_health() == "degraded"

    def crossing() -> bool:
        return queue_on and not install and new_queue and new_schema is not None and (version := db_schema(db)) is not None and version != new_schema

    # down before, and the new version does not touch it: it is started once more, and is no reason to give the version up
    ill = new_queue and queue_on and not (install or remove or crossing() or healthy(QUEUE, True)) and QUEUE not in touched(changed[has[QUEUE] or back], starts, LIVE)
    if install or remove or crossing() or ill:
        services = [service for service in ORDER if service in services or service == QUEUE]
    told: RollResult = {"requested": requested, "from": back, "to": new, "services": services, "ok": True, "problem": ""}
    if undo and queue_on and new_queue and new_schema is not None and (version := db_schema(db)) is not None and version > new_schema:
        refuse_loss(forgotten(db, backup_for(backups(), new_schema)), drop_newer)

    def worktree_changes(base: str) -> list[str]:
        return paths("git", "diff", "--name-only", "--no-renames", "-z", base, "--")

    def verified() -> None:
        """Notes in ``told`` what runs, after proving that it is ``new``, or as good as it, and healthy."""
        if dry:
            return
        if run("git", "rev-parse", "HEAD", cwd=LIVE) != new:
            raise RuntimeError("the live checkout moved during the roll")
        if behind := stale_units(new):
            raise RuntimeError(f"the installed unit of {', '.join(behind)} is not the one {new} has")
        dirty = touched(worktree_changes(new), starts, LIVE)
        record, running = moves(), {}
        for service, before in ({**has, QUEUE: ""} if install else has).items():
            if service == QUEUE and (remove or told.get("queue") == "down"):
                continue
            # An unchanged unit can keep the exact commit whose inputs were compared above.
            actual = loaded(record, started(service))
            if service in dirty or not actual or (actual != new and (service in services or actual != before)):
                raise RuntimeError(f"{service} is not proven to be running {new} (loaded {actual or 'unknown'})")
            require_healthy(service, service == QUEUE and degraded)
            running[service] = actual
        told["running"] = running

    def unmoved() -> RollResult:
        """Ends a roll that has nothing to move or restart; a way back that a cut off roll noted goes into back.json."""
        verified()
        if resumed and not dry:
            with block_interrupts():
                remember_back(back, new)
        finish()
        return told

    already = old == new and not services
    if already and not native_tree(new) and not what_holds(new):
        return unmoved()
    # for the way back from a roll that fails; --back asks nothing of the build of the version it leaves
    previous = look_at(back, False, reuse=True) if not (dry or undo) and back != new and native_tree(back) else None
    next_build = look_at(new, dry, reuse=not dry and (undo or back == new))
    if dry:
        finish()
        return told
    builds = [build for build in (previous, next_build) if build is not None]
    members = set().union(*(build.members for build in builds)) if builds else None

    held = ""  # why the folder cannot be moved now

    def hold() -> bool:
        nonlocal held
        before, held = held, what_holds(new, members)
        if held and held != before:
            print(f"waiting: {held}", file=sys.stderr, flush=True)
        return bool(held)

    def disturbs() -> bool:
        return (undo or bool(services)) and busy() or "velody-stage" in told["services"] and casting() or crossing() and runnable(db)

    stopped = moved = move_attempted = False
    loss = ""
    pre_migration: set[Path] = set()
    done: list[str] = []
    kept: dict[str, bytes] = {}  # unit name -> what the roll replaces for a server that is healthy before the move: recovery puts it back
    files = sorted({file for some in changed.values() for file in some} | set(stale.values()))

    def move() -> bool:
        """False when somebody came in between: wait again without leaving the queue stopped."""
        nonlocal stopped, degraded, moved, move_attempted, loss, pre_migration
        for build in builds:
            build.require()
        degraded = queue_on and not install and queue_health() == "degraded"
        if not undo:  # the way back is not refused for what it does not restart: verified() tells of it afterwards
            for service in has:
                if service not in services:
                    require_healthy(service, service == QUEUE and degraded)
        if hold() or disturbs():  # somebody may have come in during the build and health checks
            return False
        if run("git", "rev-parse", "HEAD", cwd=LIVE) not in (old, new):
            raise RuntimeError("the live checkout changed while waiting; retry with fresh evidence")
        if further and any(started(service) != at for service, at in since.items()):
            raise RuntimeError("a service restarted on a newer checkout while waiting; retry with fresh evidence")
        differs, same = in_the_way(new)
        if differs:
            return False
        # Compare with HEAD, not the release. Only local edits outside the matching files survive the move.
        if not undo and has and (local := worktree_changes("HEAD")):
            if same:
                local = sorted(set(local).difference(same))
            for service in touched(local, starts, LIVE):
                if service in has:
                    raise RuntimeError(f"uncommitted work for {service} is in the way: {', '.join(local)}")
        kept.clear()
        # Not kept: a unit that is already ``new``'s, or the checkout's though its server never ran that commit. A roll that was cut off before its restarts left those.
        kept.update((f"{service}.service", (UNITS / f"{service}.service").read_bytes()) for service in stale if (service in here or has.get(service) == old) and up(service))
        with block_interrupts():  # git and restore must also inherit the mask
            if crossing():
                stopped = True  # a timeout can arrive after systemd accepted the stop
                run("systemctl", "--user", "stop", QUEUE)
                if runnable(db):
                    run("systemctl", "--user", "start", QUEUE)
                    stopped = False
                    return False
                if undo and new_schema is not None and (version := db_schema(db)) is not None and version > new_schema:
                    copy = backup_for(backups(), new_schema)
                    count = forgotten(db, copy)
                    refuse_loss(count, drop_newer)
                    loss = restore(next_build, copy, count)
                if QUEUE not in services:
                    services[:] = [service for service in ORDER if service in services or service == QUEUE]
            pre_migration = set(backups()) if queue_on else set()
            if not undo and back != new:
                remember_back(back, new, PENDING)  # a roll that is cut off after a restart still knows the way back
            try:
                if same:
                    run("git", "update-index", "--add", "--remove", "--", *same, cwd=LIVE)  # noted as what it is to be: the merge then has nothing to write over
                move_attempted = True
                bring(new)
            except RuntimeError:
                if stopped or not hold():
                    raise
                move_attempted = False
                return False
            moved = True
        return True

    blocked = hold()
    if already and next_build is not None and not blocked:
        return unmoved()
    problems: list[str] = []

    def attempt(action: Callable[[], object], problem: str) -> bool:
        try:
            action()
        except FAILURES:
            problems.append(problem)
            return False
        return True

    def again(service: str) -> None:
        if service == QUEUE:
            restart(service, degraded)
        else:
            restart(service)

    def up(service: str) -> bool:
        try:
            return healthy(service)
        except FAILURES:
            return False

    def came_back(service: str) -> bool:
        """It was started since the roll looked at it: it may be on the new files though its turn had not come."""
        try:
            return started(service) != since[service]
        except FAILURES:
            return True  # nobody can tell: it is started once more

    def begun() -> None:
        """Adds to ``done`` every service that was started since the roll looked at it, also one that the roll does not restart."""
        done.extend([service for service in ORDER if service in since and service not in done and not (service == QUEUE and remove) and came_back(service)])

    def newer_once_stopped() -> bool:
        """Whether the database is past what the version before can read. The queue is stopped first: one just started may not have changed it yet, and no job comes after the look."""
        nonlocal stopped
        stopped = True
        run("systemctl", "--user", "stop", QUEUE)
        return back_schema is not None and (version := db_schema(db)) is not None and version > back_schema

    def jobs_hold_the_new_database() -> bool:
        try:
            return (stopped or QUEUE in done) and newer_once_stopped() and runnable(db)
        except FAILURES:
            return False  # nobody can tell: no reason to stay

    def stays() -> bool:
        """Brings all of it up on the new version. False when stage or gateway will not run it: she would be gone, so it goes back after all."""
        for service in services:
            if service == QUEUE or service not in done or not up(service):
                attempt(lambda: again(service), f"{service} does not come back")
        done.extend([service for service in services if service not in done])
        return all(map(up, CORE))

    def recover() -> None:
        nonlocal moved, loss
        try:
            head = run("git", "rev-parse", "HEAD", cwd=LIVE)
        except FAILURES:
            head = new  # nobody can tell: the move is taken as done, and as ours
        if move_attempted and not moved:
            moved = head != old
        if moved and not undo and head != new:
            problems.append("the live checkout is left where somebody moved it")  # never reset somebody else's newer checkout
            if stopped:
                attempt(lambda: again(QUEUE), f"{QUEUE}: could not be restarted")
        elif moved and not undo:
            begun()
            if jobs_hold_the_new_database() and stays():
                problems.append(f"{QUEUE}: a job can run on the new database, so the new version stays")
                if back != new:
                    attempt(lambda: remember_back(back, new), "the way back could not be noted")
                return
            failed = len(problems)
            attempt(lambda: go_back(back, new), "the checkout could not go back")
            attempt(lambda: put_units(LIVE, [*files, *stale_units(back).values()], kept), "the old units could not be loaded")
            begun()  # systemd may have started one again before the old units were in place: it runs the new program
            for service in done:
                if service != QUEUE:
                    attempt(lambda: again(service), f"{service} does not come back")
            if not back_queue:  # also one that an earlier roll, cut off, has installed
                attempt(lambda: queue_unit(False), f"{QUEUE}: could not remove the new unit")
            elif queue_on and (stopped or QUEUE in done):

                def recover_queue() -> None:
                    nonlocal loss
                    if newer_once_stopped() and back_schema is not None:
                        if runnable(db):
                            problems.append(f"{QUEUE}: left stopped, its jobs kept: the version before cannot read the new database")
                            return
                        copy = backup_for([path for path in backups() if path not in pre_migration], back_schema)
                        loss = restore(previous, copy, forgotten(db, copy))
                    again(QUEUE)

                attempt(recover_queue, f"{QUEUE}: could not restore or restart the old queue")
            elif remove:

                def reinstall_queue() -> None:
                    queue_unit(True)
                    if queue_on:
                        again(QUEUE)

                attempt(reinstall_queue, f"{QUEUE}: could not reinstate the old unit")
            if len(problems) == failed:  # all of the way back is made: nothing is left to tell of it
                attempt(lambda: (STATE / PENDING).unlink(missing_ok=True), f"could not remove {PENDING}")
        elif stopped and not moved:
            attempt(lambda: again(QUEUE), f"{QUEUE}: could not restart the queue after refusing the move")
        elif undo and moved:
            attempt(lambda: put_units(LIVE, files), "the units could not be loaded")
            for service in services:
                if service == QUEUE and remove:
                    attempt(lambda: queue_unit(False), f"{QUEUE}: could not remove the unit")
                else:
                    attempt(lambda: again(service), f"{service} does not come back")
            attempt(lambda: (STATE / "back.json").unlink(missing_ok=True), "could not remove back.json")

    try:
        if undo or blocked or services or not move():
            if not wait_for_quiet(hours, lambda: hold() or disturbs(), then=move):
                raise RuntimeError(held or "it was never quiet long enough")
        put_units(LIVE, files)
        if install:
            queue_unit(True)
        if remove:
            queue_unit(False)
        for service in sorted(services, key=lambda service: service != "velody-stage"):  # it is the first: nobody can begin to cast between the wait and its restart
            if service == QUEUE and remove:
                continue
            if service == QUEUE and ill and not stopped:
                try:
                    again(service)
                except FAILURES:
                    told["queue"] = "down"
                    services.remove(QUEUE)  # the receipt's services are those proven to run the new version
                continue
            done.append(service)
            if undo:
                attempt(lambda: again(service), f"{service} does not come back")
            else:
                again(service)
        if not undo:
            verified()
        elif not problems:  # the way back is made: what does not hold is told, and nothing moves forward again
            try:
                verified()
            except FAILURES as exc:
                problems.append(str(exc))
        with block_interrupts():
            if undo:
                (STATE / "back.json").unlink()
            elif back != new:
                remember_back(back, new)
            finish()
    except (RollInterrupted, *FAILURES) as exc:
        finish()  # from here on a signal must not keep the recovery from running
        with block_interrupts():
            if not (stopped or moved or move_attempted or loss):
                raise
            problems.append(str(exc))
            try:
                recover()
            finally:
                finish()
    ok = not problems
    if loss:
        problems.append(loss)
    if queue_on and not remove and queue_health() == "degraded":
        told["queue"] = "degraded"
    told["ok"] = ok
    told["problem"] = "; ".join(dict.fromkeys(problems))  # one that was tried again is told of once
    return told


def remember_back(old: str, new: str, name: str = "back.json") -> None:
    STATE.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=STATE, mode="w", delete=False) as out:
        temp = Path(out.name)
        try:
            json.dump({"from": old, "to": new}, out)
            out.flush()
            os.fsync(out.fileno())
            temp.replace(STATE / name)
        finally:
            temp.unlink(missing_ok=True)
    sync(STATE)
    if name != PENDING:
        (STATE / PENDING).unlink(missing_ok=True)  # back.json tells it now


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    what = parser.add_mutually_exclusive_group(required=True)
    what.add_argument("--to", help="approved release tag or commit")
    what.add_argument("--back", action="store_true", help="return to the version before the last roll")
    parser.add_argument("--wait", type=float, default=12.0, help="hours to wait for a quiet moment")
    parser.add_argument("--dry", action="store_true", help="fetch refs and preflight (including a Rust build when present), without deploying")
    parser.add_argument("--drop-newer", action="store_true", help="with --back, allow restoring a backup that forgets newer jobs")
    asked = parser.parse_args()
    if asked.drop_newer and not asked.back:
        parser.error("--drop-newer requires --back")
    if asked.back and asked.dry:
        parser.error("--back cannot be combined with --dry")

    with roll_signals() as finish:
        return report(asked, finish)


def report(asked: argparse.Namespace, finish: Callable[[], None]) -> int:
    try:
        STATE.mkdir(parents=True, exist_ok=True)
        with (STATE / "roll.lock").open("w") as lock:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                print("another one is under way", file=sys.stderr)
                return 2
            return report_locked(asked, finish)
    except (RollInterrupted, OSError) as exc:
        finish()
        print(json.dumps({"ok": False, "problem": str(exc), "requested": "", "to": asked.to or "", "from": "", "services": []}))
        return 1


def report_locked(asked: argparse.Namespace, finish: Callable[[], None]) -> int:
    repairs = None
    if not asked.dry and not asked.back:
        # Taken before the roll moves any checkout, and from the tree of this roll.py: what LIVE holds afterwards may be another release.
        sys.path.insert(0, str(SOURCE / "backend"))
        try:
            import growth

            repairs = growth.Repairs(patience=REPAIRS_S)
        except ImportError:
            print("could not bring the proposed repairs up to date", file=sys.stderr)
    try:
        told = roll(asked.to or "", asked.wait, asked.dry, undo=asked.back, drop_newer=asked.drop_newer, finish=finish)
    except (RollInterrupted, *FAILURES) as exc:
        finish()
        requested = ""
        if not asked.back:
            with contextlib.suppress(*FAILURES):
                requested = run("git", "rev-parse", "--verify", "--quiet", "--end-of-options", f"{asked.to}^{{commit}}", cwd=LIVE, check=False)
        told = {"ok": False, "problem": str(exc), "requested": requested, "to": requested or asked.to or "", "from": "", "services": []}
    code = 0 if told["ok"] else 1
    if not asked.dry:
        told = {**told, "at": time.time(), "exit": code}
        try:
            write_receipts(told)
        except OSError:
            print("could not write the roll's receipt", file=sys.stderr)
    print(json.dumps(told))
    if repairs and told["problem"] not in STOPPED:
        try:
            if told["ok"]:
                repairs.withdraw(ASK, lambda commit: landed(told["to"], commit))
            else:
                # its own receipt, where it has one: the next roll writes over roll.json
                receipt = STATE / "rolls" / f"{told['requested']}.json" if told["requested"] else STATE / "roll.json"
                repairs.propose(
                    f"roll {told.get('to')}",
                    ASK,
                    f"벨로디 서버를 새 버전으로 바꾸는 deploy/roll.py가 실패했어. 원인을 찾아서 고쳐 줘. 결과는 이 컴퓨터의 {receipt}에 있어.",
                    about=told.get("to") or "",
                )
        except FAILURES:
            print("could not bring the proposed repairs up to date", file=sys.stderr)
    return code


def write_receipts(told: dict) -> None:
    """The last roll, and the roll of the commit that was asked for. One writer under roll.lock; readers never see half a receipt."""
    receipt = json.dumps(told)
    destinations = [STATE / "roll.json"]
    if told["requested"]:
        (STATE / "rolls").mkdir(exist_ok=True)
        destinations.append(STATE / "rolls" / f"{told['requested']}.json")
    for path in destinations:
        pending = path.with_suffix(".tmp")
        pending.write_text(receipt)
        pending.replace(path)


if __name__ == "__main__":
    sys.exit(main())
