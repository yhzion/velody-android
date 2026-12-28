"""Brings the live server to a released version without disturbing the boss, and back again when the new one does not work.

    python3 deploy/roll.py --to TAG_OR_COMMIT [--wait HOURS] [--dry]

It looks at the new code first, in a folder of its own. Then it waits until nobody talks, listens or waits for anything, moves the checkout the services run from, and restarts
only those whose files have changed, one after another; the phone is back on its line within some seconds and conversation support goes on where it was. When one of them does
not come back, all of it returns to the version before. The gateway starts this apart from itself (``dev_loop.py``), because it is restarted here, too. While the phone's screen
is on the slides, the stage is not restarted.

Do not fast-forward the live checkout by hand. Even ``--dry`` takes the lock, fetches main and tags and may load code and build Rust in a temporary worktree.
It neither installs a build nor moves the checkout, restarts services or records a deployment. A real roll also prepares a missing build for the way back.
Both builds must still be whole before the move. Uncommitted work in their Rust inputs or loader holds up the move.

What a service runs is not what lies in the folder: somebody may have pulled there since. It is the version the folder had when the service was started, which git's record of
the folder (``git reflog``) and systemd tell together. Where they cannot tell, the service is restarted.
Before moving it checks the health and local inputs of services that will not be restarted.
Before success it checks the loaded commits and health again, even for a duplicate. Exit 2 means the lock was busy, not a successful roll.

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
import sys
import tempfile
import time
import tomllib
import urllib.request
from pathlib import Path, PurePosixPath

LIVE = Path.home() / "yhzion/velody-android"
UNITS = Path.home() / ".config/systemd/user"
STATE = Path.home() / ".local/state/velody"
GATEWAY, STAGE, SENSES, EARS = "http://127.0.0.1:8121/health", "http://127.0.0.1:8122/", "http://127.0.0.1:8131/health", "http://127.0.0.1:8130/health"
SOLIDS = "http://127.0.0.1:8189/system_stats"
CASTING = "http://127.0.0.1:8122/casting"
EYES = "http://127.0.0.1:8132/health"
ORDER = ("velody-senses", "velody-stt", "velody-images", "velody-vectors", "velody-solids", "velody-eyes", "velody-songs", "velody-bridge", "velody-stage", "velody-gateway")  # who is needed comes first
CORE = ("velody-stage", "velody-gateway")
DOORS = {"velody-gateway": GATEWAY, "velody-stage": STAGE, "velody-senses": SENSES, "velody-stt": EARS, "velody-solids": SOLIDS, "velody-eyes": EYES, "velody-bridge": "http://127.0.0.1:8120/health"}
QUIET_S = 20  # nobody has wanted anything for so long
COMES_BACK_S, STAYS_S = 90, 6
LOADS_S = 30  # a service has read its files by then
TICK_S = 1  # the record of the folder counts in seconds: a start has to lie in a later one than the move before it
LOOK = "import sys; sys.path[:0] = ['backend/stage', 'backend']; import voice_gateway, actions, director"
BUILD_S = 20 * 60
RUST = "backend/native/"
WORKSPACE = {RUST + file for file in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml")}
NATIVE = "backend/.native"
LOADER = "backend/velody_native.py"
MODULE = "velody_native.abi3.so"
LAUNCH = "tools/native/run.sh"


def run(*argv: str, cwd: Path | None = None, timeout: float = 120, check: bool = True) -> str:
    done = subprocess.run(argv, stdin=subprocess.DEVNULL, cwd=cwd, capture_output=True, text=True, errors="surrogateescape", timeout=timeout)
    if check and done.returncode:
        raise RuntimeError(f"{' '.join(argv[:4])}: {(done.stderr or done.stdout).strip()[-400:]}")
    return done.stdout.strip()


def runs(unit_file: str) -> str:
    """The file a unit starts, with the member name for a Rust program."""
    found = re.search(r"^ExecStart=.*?%h/yhzion/velody-android/(tools/native/run\.sh[ \t]+\S+|\S+)", unit_file, re.MULTILINE)
    return " ".join(found[1].split()) if found else ""


def touched(changed: list[str], starts: dict[str, str]) -> list[str]:
    """Whom the changed files concern. ``starts``: service -> what it starts (``runs``)."""
    members = set()
    found = set()
    for service, start in starts.items():
        file, _, member = start.partition(" ")
        if file in changed or any(Path(c).name == f"{service}.service" and "systemd" in c for c in changed):
            found.add(service)
        if file == LAUNCH and member:
            folder = f"{RUST}{member}/"
            members.add(folder)
            if any(c in WORKSPACE or c.startswith(folder) for c in changed):
                found.add(service)
    others = {file for service, file in starts.items() if service not in ("velody-gateway", "velody-stage")}
    if own := [c for c in changed if c.startswith("backend/") and not c.startswith(("backend/tests/", *members)) and c not in others]:
        found |= {"velody-stage"} if all(c.startswith("backend/stage/") for c in own) else {"velody-stage", "velody-gateway"}  # the stage reads some of the gateway's modules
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
    except (OSError, ValueError):
        return False  # a gateway that is down disturbs nobody


def casting() -> bool:
    """Whether the phone's screen is on the slides: a stage that starts anew would cut it off."""
    try:
        return bool(json.loads(fetch(CASTING)).get("casting"))
    except (OSError, ValueError):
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
    if state not in ("active", "activating", "inactive"):
        raise RuntimeError(f"{service} is {state or 'of unknown state'}")
    return state != "inactive"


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


def healthy(service: str) -> bool:
    return active(service) and (service not in DOORS or answers(DOORS[service]))


def require_healthy(service: str) -> None:
    if not healthy(service):
        raise RuntimeError(f"{service} is not healthy")


def restart(service: str) -> None:
    """Returns when the service answers and has not fallen over again."""
    time.sleep(TICK_S)
    run("systemctl", "--user", "restart", service)
    end = time.monotonic() + COMES_BACK_S
    while not healthy(service):
        if time.monotonic() > end:
            raise RuntimeError(f"{service} does not come back")
        time.sleep(0.5)
    before = restarts(service)
    time.sleep(STAYS_S)
    if not active(service) or restarts(service) != before:
        raise RuntimeError(f"{service} falls over again")


def units(root: Path) -> dict[str, Path]:
    return {file.stem: file for folder in ("deploy/systemd", "tools/systemd") for file in (root / folder).glob("*.service")}


def put_units(root: Path, changed: list[str]) -> None:
    for file in changed:
        if "systemd/" in file and (root / file).is_file() and (UNITS / Path(file).name).is_file():  # one that is not installed is not wanted here
            (UNITS / Path(file).name).write_bytes((root / file).read_bytes())
    run("systemctl", "--user", "daemon-reload")


def build_native(root: Path) -> None:
    env = {**os.environ, "PATH": os.pathsep.join(filter(None, (os.environ.get("PATH"), str(Path.home() / ".cargo/bin"))))}
    build = subprocess.Popen(("nice", "./tools/native/build.sh"), cwd=root, env=env, start_new_session=True,
                             stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace")
    try:
        try:
            said, _ = build.communicate(timeout=BUILD_S)
        except subprocess.TimeoutExpired as exc:
            try:
                os.killpg(build.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass  # it ended at the limit
            try:
                build.wait(timeout=1)  # a child stuck in the kernel may not die at once
            except subprocess.TimeoutExpired:
                pass
            raise RuntimeError(f"the Rust build took more than {BUILD_S} seconds") from exc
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
    def __init__(self, root: Path):
        self.source_id = run(sys.executable, LOADER, cwd=root)
        if not re.fullmatch(r"[0-9a-f]{64}", self.source_id):
            raise RuntimeError("the Rust loader did not give a source ID")
        self.at = LIVE / NATIVE / self.source_id[:16]
        self.members = rust_members((root / RUST / "Cargo.toml").read_text())
        # Use this commit's loader even after its worktree is gone, not the one somebody may be editing.
        loader = (root / LOADER).read_text()
        self.probe = f"__file__ = {str(LIVE / LOADER)!r}; exec(compile({loader!r}, __file__, 'exec'))"
        self.files = {MODULE: False}
        for unit in units(root).values():
            start, _, member = runs(unit.read_text()).partition(" ")
            if start == LAUNCH and member:
                self.files[member] = True

    def prove(self, folder: Path | None = None) -> bool:
        """False when there is no build; an existing broken one is never replaced."""
        home = self.at.parent
        folder = folder or self.at
        try:
            if home.is_symlink() or home.parent.is_symlink() or folder.is_symlink():
                raise RuntimeError("a build folder is linked")
            if not os.path.lexists(folder):
                return False
            if any((file := folder / name).is_symlink() or not file.is_file() or not file.stat().st_size
                   or executable and not os.access(file, os.X_OK) for name, executable in self.files.items()):
                raise RuntimeError("a build file is missing, empty, linked or not executable")
            if run(sys.executable, "-c", self.probe, str(folder / MODULE), cwd=LIVE) != self.source_id:
                raise RuntimeError("the module has a different source ID")
        except (RuntimeError, OSError, subprocess.SubprocessError) as exc:
            raise RuntimeError(f"the Rust build at {folder} is broken: {' '.join(str(exc).split())}") from exc
        return True

    def require(self, folder: Path | None = None) -> None:
        if not self.prove(folder):
            raise RuntimeError(f"the Rust build at {folder or self.at} is missing; the checkout was not moved")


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
            if build is not None and build.prove():
                return build
            if native:
                build_native(at)
            run(sys.executable, "-c", LOOK, cwd=at)
            if native and not dry:
                build = build or NativeBuild(at)
                put_native(at, build)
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
    look = (LOADER, *sorted(WORKSPACE), *(path for crate in sorted(members) for path in (f"{crate}/Cargo.toml", f"{crate}/src/")),
            f":(glob,exclude){RUST}**/target/**")
    changed = {file for what in ((), ("--cached",))
               for file in paths("git", "diff", "--name-only", "--no-renames", "-z", *what, "HEAD", "--", *look)}
    changed.update(file for file in paths("git", "ls-files", "--others", "-z", "--", *look) if file == LOADER or not (LIVE / file).is_symlink())
    return sorted(file for file in changed if file == LOADER or file in WORKSPACE or any(
        file == f"{crate}/Cargo.toml" or file.startswith(f"{crate}/src/") and file.endswith((".rs", "/")) for crate in members))


def what_holds(new: str, members: set[str] | None = None) -> str:
    """Why the folder cannot be moved to ``new`` now, "" when it can."""
    if (branch := run("git", "branch", "--show-current", cwd=LIVE)) != "main":
        return f"the live checkout is on {branch or 'no branch'}"
    if run("git", "rev-list", "-n1", "HEAD", "^origin/main", f"^{new}", cwd=LIVE):
        return "the live checkout has commits that are not in origin/main"
    if members is None and (manifest := run("git", "show", f"{new}:{RUST}Cargo.toml", cwd=LIVE, check=False)):
        members = rust_members(manifest)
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


def contains(commit: str, earlier: str) -> bool:
    return commit == earlier or not run("git", "rev-list", "-n1", f"{commit}..{earlier}", cwd=LIVE)


def roll(to: str, hours: float, dry: bool) -> dict:
    run("git", "fetch", "origin", "main", "--tags", cwd=LIVE)
    old = run("git", "rev-parse", "main", cwd=LIVE)  # not HEAD: somebody may have the folder elsewhere for now
    requested = run("git", "rev-parse", "--verify", "--end-of-options", f"{to}^{{commit}}", cwd=LIVE)
    if not contains("origin/main", requested):
        raise RuntimeError("the requested commit is not in origin/main")
    starts = {name: runs(file.read_text()) for name, file in units(LIVE).items()}
    record, since = moves(), {service: started(service) for service in ORDER if service in starts and switched_on(service)}
    has = {service: loaded(record, at) for service, at in since.items()}  # the version each of them runs
    if not dry:
        for service in CORE:
            if service not in has:
                raise RuntimeError(f"{service} is not running")
    # Start order isn't release order. Include a newer release running in just one unit.
    back = ""
    for commit in dict.fromkeys(has.values()):
        if commit and contains("origin/main", commit):
            if not back or contains(commit, back):
                back = commit
            elif not contains(back, commit):
                raise RuntimeError("the running releases have diverged")
    new = requested
    if back and contains(back, requested):
        new = back
    elif back and not contains(requested, back):
        raise RuntimeError("the requested and running releases have diverged")
    further = old != new and contains(old, new)
    if further and (not back or run("git", "tag", "--list", "--merged", old, "--no-merged", new, "v*.*.*", cwd=LIVE)):
        raise RuntimeError("a newer release is checked out but not proven running; roll that release instead")
    back = back or old  # a fallback for recovery, never evidence of a newer running version
    changed = {commit: paths("git", "diff", "--name-only", "--no-renames", "-z", commit, new) for commit in {old, back, *has.values()} - {""}}
    services = [service for service, commit in has.items() if not commit or service in touched(changed[commit], starts)]
    told = {"requested": requested, "from": back, "to": new, "services": services, "ok": True, "problem": ""}

    def worktree_changes(base: str) -> list[str]:
        return paths("git", "diff", "--name-only", "--no-renames", "-z", base, "--")

    def verified() -> dict:
        if dry:
            return told
        if run("git", "rev-parse", "HEAD", cwd=LIVE) != new:
            raise RuntimeError("the live checkout moved during the roll")
        dirty = touched(worktree_changes(new), starts)
        record, running = moves(), {}
        for service, before in has.items():
            # An unchanged unit can keep the exact commit whose inputs were compared above.
            actual = loaded(record, started(service))
            if service in dirty or not actual or (actual != new and (service in services or actual != before)):
                raise RuntimeError(f"{service} is not proven to be running {new} (loaded {actual or 'unknown'})")
            require_healthy(service)
            running[service] = actual
        return {**told, "running": running}

    already = old == new and not services
    if already and not native_tree(new) and not what_holds(new):
        return verified()
    previous = look_at(back, False, reuse=True) if not dry and back != new and native_tree(back) else None
    next_build = look_at(new, dry, reuse=not dry and back == new)
    if dry:
        return told
    builds = [build for build in (previous, next_build) if build is not None]
    members = set().union(*(build.members for build in builds)) if builds else None

    unchanged = [service for service in has if service not in services]
    held = ""  # why the folder cannot be moved now

    def hold() -> bool:
        nonlocal held
        before, held = held, what_holds(new, members)
        if held and held != before:
            print(f"waiting: {held}", file=sys.stderr, flush=True)
        return bool(held)

    def disturbs() -> bool:
        return bool(told["services"]) and busy() or "velody-stage" in told["services"] and casting()

    def move() -> bool:
        """False when somebody came in between: that is waited for like any other."""
        for build in builds:
            build.require()
        for service in unchanged:
            require_healthy(service)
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
        if unchanged and (local := worktree_changes("HEAD")):
            if same:
                local = sorted(set(local).difference(same))
            for service in touched(local, starts):
                if service in unchanged:
                    raise RuntimeError(f"uncommitted work for {service} is in the way: {', '.join(local)}")
        try:
            if same:
                run("git", "update-index", "--add", "--remove", "--", *same, cwd=LIVE)  # noted as what it is to be: the merge then has nothing to write over
            bring(new)
        except RuntimeError:
            if not hold():
                raise
            return False
        return True

    blocked = hold()
    if already and next_build is not None and not blocked:
        return verified()
    if blocked or services or not move():
        if not wait_for_quiet(hours, lambda: hold() or disturbs(), then=move):
            raise RuntimeError(held or "it was never quiet long enough")
    done, files = [], sorted({file for some in changed.values() for file in some})
    try:
        put_units(LIVE, files)
        for service in sorted(services, key=lambda service: service != "velody-stage"):  # it is the first: nobody can begin to cast between the wait and its restart
            done.append(service)
            restart(service)
        return verified()
    except (RuntimeError, subprocess.SubprocessError, OSError) as exc:
        if run("git", "rev-parse", "HEAD", cwd=LIVE) != new:
            raise  # never reset somebody else's newer checkout
        go_back(back, new)
        put_units(LIVE, files)
        time.sleep(TICK_S)
        for service in done:
            run("systemctl", "--user", "restart", service, check=False)
        return {**told, "ok": False, "problem": str(exc)}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--to", required=True, help="approved release tag or commit")
    parser.add_argument("--wait", type=float, default=12.0, help="hours to wait for a quiet moment")
    parser.add_argument("--dry", action="store_true", help="fetch refs and preflight (including a Rust build when present), without deploying")
    asked = parser.parse_args()
    STATE.mkdir(parents=True, exist_ok=True)
    with (STATE / "roll.lock").open("w") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            print("another one is under way", file=sys.stderr)
            return 2
        try:
            told = roll(asked.to, asked.wait, asked.dry)
        except (RuntimeError, subprocess.SubprocessError, OSError) as exc:
            requested = run("git", "rev-parse", "--verify", "--quiet", "--end-of-options", f"{asked.to}^{{commit}}", cwd=LIVE, check=False)
            told = {"ok": False, "problem": str(exc), "requested": requested, "to": requested or asked.to, "from": "", "services": []}
        code = 0 if told["ok"] else 1
        if not asked.dry:
            told = {**told, "at": time.time(), "exit": code}
            receipt = json.dumps(told)
            destinations = [STATE / "roll.json"]
            if told["requested"]:
                (STATE / "rolls").mkdir(exist_ok=True)
                destinations.append(STATE / "rolls" / f"{told['requested']}.json")
            for path in destinations:
                pending = path.with_suffix(".tmp")  # one writer under roll.lock; readers never see half a receipt
                pending.write_text(receipt)
                pending.replace(path)
        print(json.dumps(told))
        if not asked.dry and not told["ok"]:
            sys.path.insert(0, str(LIVE / "backend"))
            import growth

            growth.Repairs().propose(
                f"roll {told.get('to')}",
                "서버에 새 버전이 제대로 적용됐는지 확인하지 못했어요. 원인을 찾아서 고쳐 볼까요?",
                f"벨로디 서버를 새 버전으로 바꾸는 deploy/roll.py가 실패했어. 원인을 찾아서 고쳐 줘. 결과는 이 컴퓨터의 {STATE / 'roll.json'}에 있어.",
            )
    return code


if __name__ == "__main__":
    sys.exit(main())
