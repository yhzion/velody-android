#!/usr/bin/env python3
"""Black-box judge of pruning, publication and recovery. Run with the built
QUEUE_BIN and STORE_DRIVE and optionally a list of K IDs. Only K05 and K13
use the user manager, through the running judge's checked unit registrations.
"""

import calendar
import concurrent.futures
import contextlib
import ctypes
import fnmatch
import hashlib
import json
import os
import re
import secrets
import select
import shlex
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import traceback
from pathlib import Path
from urllib.parse import quote

# -I excludes the script directory. Add only the trusted peers, never the cwd.
SUITE = Path(__file__).resolve()
sys.path.insert(0, str(SUITE.parent))
import interface as A
from helpers.manager import Manager

Fail, ok, SERVICE = A.Fail, A.ok, A.SERVICE
REAL_ROWS = {"K05", "K13"}
MOUNT_ROWS = {"K04", "K06", "K10", "K15"}
REAL_BENCH = None
INTERRUPTED = 0
ROW_LIMIT = 240
SYSCALLS = "openat,mkdir,mkdirat,rename,renameat,renameat2,link,linkat,fsync,fdatasync,unlink,unlinkat,pwrite64,write,copy_file_range"
MARKER = "restore-in-progress"


def tool(name):
    """Resolve judge tools on the runner's allowlist, not the queue's PATH."""
    exe = shutil.which(name, path=os.environ.get("PATH", ""))
    if not exe or not os.path.isabs(exe):
        raise Fail(f"missing {name} on the runner's PATH")
    return exe


def manager_args(prog, args, prefix, registered):
    """Service calls are observations or operations on registered names only.
    No caller-supplied launch command, property or manager address is forwarded.
    The only launches are the judge's own running.Bench.start_unit calls.
    """
    if prog != "systemctl" or args[:1] != ["--user"] or not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)+", prefix):
        raise ValueError("expected a scoped user systemctl request")
    full = re.compile(re.escape(prefix) + r"-q-[0-9a-f]{32}-a[1-9][0-9]*(?:\.service)?")
    patterns = {prefix + "-*", prefix + "-*.service"}
    if args[1:3] == ["--no-block", "stop"]:
        args = ["--user", "stop", "--no-block", *args[3:]]
    verb, *tail = args[1:]
    if verb not in ("list-units", "show", "stop", "kill"):
        raise ValueError("unapproved verb")
    if verb in ("stop", "kill"):
        *opts, target = tail
        allowed = ([], ["--no-block"]) if verb == "stop" else (["-s", "KILL", "--kill-who=all"], ["-s", "KILL", "--kill-whom=all"], ["--signal=SIGKILL", "--kill-whom=all"])
        if opts not in allowed or not full.fullmatch(target) or target.removesuffix(".service") not in registered:
            raise ValueError(f"unapproved {verb} or unregistered unit")
        return ["--user", verb, *opts, target], [target]
    opts, targets = [], []
    while tail:
        arg = tail.pop(0)
        if full.fullmatch(arg) or arg in patterns:
            targets.append(arg)
        elif arg in ("--all", "--no-legend", "--no-pager") or verb == "list-units" and arg in ("--plain", "--output=json", "--type=service"):
            opts.append(arg)
        elif verb == "show" and arg in ("-p", "--property") and tail and re.fullmatch(r"[A-Za-z][A-Za-z0-9]*(?:,[A-Za-z][A-Za-z0-9]*)*", tail[0]):
            opts.extend((arg, tail.pop(0)))
        elif verb == "show" and re.fullmatch(r"--property=[A-Za-z][A-Za-z0-9]*(?:,[A-Za-z][A-Za-z0-9]*)*", arg):
            opts.append(arg)
        else:
            raise ValueError(f"foreign target or unapproved argument: {arg}")
    if not targets:
        if verb != "list-units":
            raise ValueError("no target")
        targets = [prefix + "-*"]
    return ["--user", verb, *opts, *targets], targets


def manager(prog, args, row_dir, prefix, registered, forward):
    def note(**info):
        with open(os.path.join(row_dir, "restore-manager.jsonl"), "a") as log:
            log.write(json.dumps(dict(prog=prog, args=args, **info)) + "\n")

    try:
        safe, targets = manager_args(prog, args, prefix, registered)
    except ValueError as e:
        note(refused=str(e))
        return 2
    note(forward=safe)
    if forward:
        os.execv(forward, [forward, *safe])
    try:
        units = json.loads(Path(row_dir, "units.json").read_text())
        if not isinstance(units, list):
            return 1
        units = [u for u in units if any(fnmatch.fnmatchcase(u["unit"], t if "*" in t or t.endswith(".service") else t + ".service") for t in targets)]
        if safe[1] == "list-units":
            print(json.dumps(units))
        elif safe[1] == "show":
            for u in units:
                print(
                    f"Id={u['unit']}\nLoadState=loaded\nActiveState={u.get('active', '')}\nSubState={u.get('sub', '')}\nControlGroup={u.get('control_group', '')}\nWorkingDirectory={u.get('directory', '')}\nInvocationID={'a' * 32}\n"
                )
        else:
            return 1
        return 0
    except OSError, ValueError, KeyError, TypeError:
        return 1


def wrappers(directory, prefix, registered=(), forward=None):
    # Bind the destination at installation, not from the environment, the
    # caller's arguments, a manager log or a mutable fixture response.
    for prog in ("systemctl", "systemd-run"):
        target = forward if prog == "systemctl" else None
        code = (
            f"#!{sys.executable} -IB\nimport runpy, sys\n"
            f"manage = runpy.run_path({str(SUITE)!r})['manager']\n"
            f"sys.exit(manage({prog!r}, sys.argv[1:], {directory!r}, {prefix!r}, {tuple(registered)!r}, {target!r}))\n"
        )
        write_file(os.path.join(directory, "bin", prog), code, 0o700)


def manager_events(d):
    path = Path(d, "restore-manager.jsonl")
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def write_file(path, data, mode=0o600):
    os.makedirs(os.path.dirname(path), 0o700, exist_ok=True)
    if isinstance(data, str):
        data = data.encode()
    with open(path, "wb") as f:
        f.write(data)
    os.chmod(path, mode)


def stamp(t=None):
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(t or time.time()))


def text_time(s):
    try:
        return calendar.timegm(time.strptime(s, "%Y-%m-%dT%H:%M:%SZ"))
    except TypeError, ValueError:
        return None


def mode(path):
    return oct(os.stat(path).st_mode & 0o777)[2:]


def wait_until(cond, timeout, what, step=0.05):
    end = time.monotonic() + timeout
    while True:
        v = cond()
        if v:
            return v
        if time.monotonic() > end:
            raise Fail(f"waited {timeout:.0f} s for {what}")
        time.sleep(step)


def du_kb(path):
    return sum(os.path.getsize(os.path.join(d, f)) for d, _, fs in os.walk(path) for f in fs) // 1024 + 1


def kill_children(parent):
    """Only for our single-threaded subreaper or a still-unreaped strace.
    Pin each direct child and check the relationship *after* opening its pidfd.
    Orphans, including detached grandchildren, come to the subreaper in turn.
    """
    try:
        children = Path(f"/proc/{parent}/task/{parent}/children").read_text().split()
    except FileNotFoundError:
        return
    for child in children:
        try:
            fd = os.pidfd_open(int(child))
            try:
                fields = Path(f"/proc/{child}/stat").read_bytes().rsplit(b")", 1)[1].split()
                if int(fields[1]) == parent and fields[0] != b"Z":
                    signal.pidfd_send_signal(fd, signal.SIGKILL)
            finally:
                os.close(fd)
        except FileNotFoundError, ProcessLookupError:
            pass


def mount_namespace():
    """Privatize mounts in the forked, single-threaded row only. Map our
    uid and gid to themselves, not to root. The judge keeps mount capability
    here, without passing ambient capabilities through exec to the service.
    """
    uid, gid = os.getuid(), os.getgid()
    os.unshare(os.CLONE_NEWUSER | os.CLONE_NEWNS)
    Path("/proc/self/uid_map").write_text(f"{uid} {uid} 1\n")
    Path("/proc/self/setgroups").write_text("deny\n")
    Path("/proc/self/gid_map").write_text(f"{gid} {gid} 1\n")
    private_recursive = (1 << 18) | (1 << 14)  # MS_PRIVATE | MS_REC
    if ctypes.CDLL(None, use_errno=True).mount(None, b"/", None, ctypes.c_ulong(private_recursive), None):
        raise OSError(ctypes.get_errno(), "cannot make mount propagation private")


def tmpfs(b, path, extra_kb, remount=False):
    ok(b.row in MOUNT_ROWS and path in (b.home, b.xdg) and remount == (path in b.mounts), "unexpected tmpfs target")
    kb = du_kb(path) + extra_kb
    opts = f"size={kb}k" if remount else f"size={kb}k,mode=0700"
    flags = 32 if remount else 0  # MS_REMOUNT
    if ctypes.CDLL(None, use_errno=True).mount(b"none", os.fsencode(path), b"tmpfs", ctypes.c_ulong(flags), opts.encode()):
        raise OSError(ctypes.get_errno(), f"cannot set a tmpfs of {kb} KiB", path)
    if not remount:
        b.mounts.append(path)
    return kb


def mount(b, extra_kb, *, runtime=False):
    return tmpfs(b, b.xdg if runtime else b.home, extra_kb)


def resize(b, extra_kb):
    return tmpfs(b, b.home, extra_kb, remount=True)


class Bench(A.Bench):
    """Use the HTTP judge's per-row launch gate, child handles and token.
    The running judge owns the real unit directories until the supervisor
    has reaped all launching processes and drained the registrations.
    """

    def __init__(self, row, sweep=0.5, check=0.5):
        super().__init__(row)
        self._door = None
        self.readers = []
        self.mounts = []
        self.registered = set()
        self.units = os.path.join(self.dir, "units.json")
        self.listing([])
        if row in REAL_ROWS:
            peer = REAL_BENCH
            self.home, self.hm, self.xdg = peer.home, peer.fakehome, peer.xdg
            self.runtime, self.prefix, self.config = peer.runtime, peer.prefix, peer.config
            self.workers, self.ran = peer.workers, peer.ran
            self.times(sweep_every=sweep, backup_check=check)
        else:
            # The token is addressed explicitly, outside the empty HOME.
            self.hm, self.workers = (os.path.join(self.dir, n) for n in ("empty", "workers"))
            os.mkdir(self.hm, 0o700)
            os.mkdir(self.workers, 0o700)
            if row == "K12":
                os.rename(self.home, self.home + "#fixture")
                self.home += "#fixture"
            self.prefix = "vqt-k" + row[1:3] + "-" + secrets.token_hex(6)
            self.runtime = os.path.join(self.xdg, "velody-queue-test-" + self.prefix)
            self.config = os.path.join(self.dir, "test.json")
            times = dict(settle_every=0.25, launch_limit=4.0, stop_escalate=2.0, runtime_max=60, timeout_stop=1, stray_every=1.0, disk_recheck=1.0, sweep_every=sweep, backup_check=check)
            write_file(self.config, json.dumps(dict(python=sys.executable, memory_max="200M", times=times, helper_faults={})))
        ok(len(os.fsencode(os.path.join(self.runtime, "disk-full.sock"))) < 108, "runtime socket path too long")
        self.install_wrappers()

    def install_wrappers(self):
        forward = os.path.join(REAL_BENCH.bin, "systemctl") if self.row in REAL_ROWS else None
        wrappers(self.dir, self.prefix, self.registered, forward)

    def times(self, **kw):
        """Other intervals of the test configuration before a start."""
        cfg = json.load(open(self.config))
        cfg["times"].update(kw)
        write_file(self.config, json.dumps(cfg))

    def listing(self, units):
        """What the private manager fixture answers to list-units and show."""
        write_file(self.units, json.dumps(units))

    def env(self, *, service=False):
        env = {
            "VELODY_QUEUE_HOME": self.home,
            "VELODY_QUEUE_PORT": str(self.port),
            "VELODY_GATEWAY_TOKEN_FILE": self.tokf,
            "VELODY_QUEUE_UNIT_PREFIX": self.prefix,
            "HOME": self.hm,
            "XDG_RUNTIME_DIR": self.xdg,
            "PATH": self.bin,
            "TMPDIR": self.dir,
            "LC_ALL": "C.UTF-8",
            "VELODY_QUEUE_TEST_CONFIG": self.config,
        }
        if self.row in REAL_ROWS:
            env["VELODY_QUEUE_WORKER_DIR"] = self.workers
        return env

    def door(self):
        """The storage's door while the service is down (one at a time)."""
        if self._door is None or self._door.proc.poll() is not None:
            self._door = A.Door(self)
        return self._door

    def close_door(self):
        if self._door is not None:
            self._door.close()
            ok(self._door.proc.returncode == 0, f"store-drive exited {self._door.proc.returncode}")
            self._door = None

    def reader(self):
        # Reader builds a file: URI. K12 deliberately has a fragment delimiter.
        r = A.Reader(quote(self.home))
        self.readers.append(r)
        return r

    def service(self):
        return Service(self)

    def home_entries(self):
        return sorted(os.listdir(self.home))

    def spawn(self, args, **kwargs):
        # All fixtures live under a private 0700 root. Don't let the judge's
        # restrictive umask hide a queue that creates public files or asides.
        return super().spawn(args, umask=0o022, **kwargs)

    def cleanup(self):
        """The supervisor is the backstop if the judge cannot leave this context."""
        self.close_door()
        for reader in self.readers:
            reader.close()
        for proc in self.children:
            self.reap(proc)
        refusals = [e for e in manager_events(self.dir) if "refused" in e]
        for path in reversed(self.mounts):
            if ctypes.CDLL(None, use_errno=True).umount(os.fsencode(path)):
                raise OSError(ctypes.get_errno(), "could not unmount the row's tmpfs", path)
        if refusals:
            raise Fail(f"manager boundary refused: {refusals[0]}")


class Service(A.Service):
    def sigterm(self, bound=10):
        rc, elapsed = super().sigterm(bound)
        ok(rc == 0 and elapsed <= bound, f"service shutdown exited {rc} after {elapsed:.2f} s")
        return rc, elapsed


@contextlib.contextmanager
def bench(row, **kw):
    b = Bench(row, **kw)
    try:
        yield b
    except BaseException as e:
        try:
            b.cleanup()
        except Fail as left:
            raise Fail(f"{e}; and {left}") from left
        raise
    b.cleanup()


# ---- restore, start, strace ----


def run(argv, b, timeout=60):
    """A command of the service binary in the row's environment: (rc, stdout, stderr)."""
    p = b.spawn(argv, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    try:
        out, err = p.communicate(timeout=timeout)
        return p.returncode, out, err
    finally:
        b.reap(p)


def restore(b, name="queue-20261220-090000.db", arg=None):
    return run(SERVICE + ["restore", arg or f"backups/{name}"], b)


def start_refuses(b, what, bound=10):
    """The start on this folder must end by itself with a code other than 0 within `bound`, and touch
    nothing: the listing and the bytes of the database are the same after it."""
    before = inventory(b.home, exclude={"queue.lock"})
    proc = b.spawn(SERVICE, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        out, _ = proc.communicate(timeout=bound)
    except subprocess.TimeoutExpired:
        b.reap(proc)
        raise Fail(f"{what}: the service did not end within {bound} s on this folder; it should refuse the start") from None
    ok(proc.returncode == 2, f"{what}: marker startup should exit 2, got {proc.returncode}")
    after = inventory(b.home, exclude={"queue.lock"})
    ok(before == after, f"{what}: the refusing start changed the folder: {out[-300:]}")
    return proc.returncode


def start_ok(b, what):
    """The service starts and answers health; it is stopped again (SIGKILL, as the judge owns it)."""
    s = b.service()
    ok(s.alive(), f"{what}: the service ended at start with code {s.proc.returncode}; log: {b.log()[-300:]}")
    return s


def inventory(root, exclude=()):
    out = {}
    for d, dirs, files in os.walk(root):
        for name in dirs + files:
            p = Path(d, name)
            rel = str(p.relative_to(root))
            if rel not in exclude:
                out[rel] = (p.lstat().st_mode, os.readlink(p) if p.is_symlink() else sha(p) if p.is_file() else None)
    return out


def file_uri(path, immutable=False):
    return Path(path).absolute().as_uri() + "?mode=ro" + ("&immutable=1" if immutable else "")


def backups(b):
    """(daily, pre, parts): names under backups/, sorted."""
    names = sorted(os.listdir(os.path.join(b.home, "backups"))) if os.path.isdir(os.path.join(b.home, "backups")) else []
    return (
        [n for n in names if re.match(r"^queue-\d{8}-\d{6}(-\d+)?\.db$", n)],
        [n for n in names if re.match(r"^pre-migration-\d{8}-\d{6}(-\d+)?\.db$", n)],
        [n for n in names if n.endswith(".part")] + [n for n in names if not re.match(r"^(queue|pre-migration)-", n)],
    )


def opens_ok(path):
    try:
        con = sqlite3.connect(file_uri(path, immutable=True), uri=True, timeout=5)
        try:
            return con.execute("PRAGMA quick_check").fetchone()[0] == "ok"
        finally:
            con.close()
    except sqlite3.Error:
        return False


def copy_backup(b, source_db, name):
    """A backup of `source_db` under a name of the judge's choosing, made by SQLite's own backup API."""
    dst = sqlite3.connect(os.path.join(b.home, "backups", name))
    src = sqlite3.connect(source_db)
    src.backup(dst)
    dst.execute("PRAGMA journal_mode=DELETE")
    dst.close()
    src.close()
    os.chmod(os.path.join(b.home, "backups", name), 0o600)


def found_text(b, markers):
    """Every file under the home whose bytes hold a marker: (path, marker)."""
    hits = []
    for d, _, files in os.walk(b.home):
        for f in files:
            path = os.path.join(d, f)
            try:
                data = open(path, "rb").read()
            except OSError:
                continue
            for m in markers:
                if m.encode() in data:
                    hits.append((os.path.relpath(path, b.home), m))
    return hits


CALL = re.compile(r"^(\d+)\s+(\w+)\((.*?)(?:\)\s+=\s+(-?\d+|\?)|\s+<unfinished \.\.\.>)", re.M)
RESUME = re.compile(r"^(\d+)\s+<\.\.\. (\w+) resumed>.*\)\s+=\s+(-?\d+|\?)", re.M)
SYNC = {"fsync", "fdatasync"}
MOVE = {"rename", "renameat", "renameat2", "link", "linkat"}
UNLINK = {"unlink", "unlinkat"}
WRITE = {"write", "pwrite64", "copy_file_range"}


def strace(argv, b, inject=None, timeout=120):
    """Runs the command under strace with the syscalls of publication traced; (rc, the trace). With
    `inject` (call, n, signal) the n-th call of that name gets the signal: a sudden end at that step."""
    log = os.path.join(b.dir, f"trace-{secrets.token_hex(3)}.log")
    cmd = [tool("strace"), "-f", "-q", "-y", "-s", "256", "-e", f"trace={SYSCALLS}", "-o", log]
    if inject and len(inject) == 4:
        cmd += ["-P", inject[3]]
    if inject:
        cmd += ["-e", f"inject={inject[0]}:error=EINTR:signal=SIGKILL:when={inject[1]}"]
    cmd += ["--", *argv]
    rc, _, err = run(cmd, b, timeout=timeout)
    try:
        trace = open(log, errors="replace").read()
    except OSError:
        trace = ""
    return rc, trace, err


def calls(trace, with_pid=False):
    """Count syscall starts (including errors) for each Linux TID, not process-wide."""
    out, pending = [], {}
    for line in trace.splitlines():
        if m := CALL.match(line):
            pid, name, args, rc = m.groups()
            if rc is None:
                pending[(pid, name)] = len(out)
            out.append((int(pid), name, args, rc))
        elif m := RESUME.match(line):
            pid, name, rc = m.groups()
            if (pid, name) in pending:
                i = pending.pop((pid, name))
                out[i] = (*out[i][:3], rc)
    return out if with_pid else [e[1:] for e in out]


def ordinals(cs):
    """The ordinal of every call among the calls of its name in its process."""
    out, seen = [], {}
    for pid, name, _, _ in cs:
        seen[(pid, name)] = seen.get((pid, name), 0) + 1
        out.append(seen[(pid, name)])
    return out


def hit(trace, point):
    call, n, target, *_ = point
    for (pid, name, args, rc), nth in zip((cs := calls(trace, True)), ordinals(cs)):
        if name == call and nth == n and target in args and rc == "?" and re.search(rf"^{pid}\s+\+\+\+ killed by SIGKILL", trace, re.M):
            return True
    return False


def copy_world(src, b):
    """The template world becomes this row's home (the home is replaced; a mount point stays)."""
    if os.path.ismount(b.home):
        for n in os.listdir(b.home):
            shutil.rmtree(os.path.join(b.home, n)) if os.path.isdir(os.path.join(b.home, n)) and not os.path.islink(os.path.join(b.home, n)) else os.unlink(os.path.join(b.home, n))
        shutil.copytree(src, b.home, dirs_exist_ok=True)
    else:
        shutil.rmtree(b.home, ignore_errors=True)
        shutil.copytree(src, b.home)
    os.chmod(b.home, 0o700)


def write_db(b):
    """A read-write connection of the judge while the service is stopped: old times and states are written here."""
    con = sqlite3.connect(os.path.join(b.home, "queue.db"), isolation_level=None)
    con.row_factory = sqlite3.Row
    con.execute("PRAGMA foreign_keys = ON")
    return con


ROWS = {}


def row(name):
    def deco(fn):
        if name in ROWS or fn.__name__ != name:
            raise ValueError(f"duplicate or inconsistent row {name}")
        ROWS[name] = fn
        return fn

    return deco


def ago(secs, t=None):
    return stamp((t or time.time()) - secs)


def news_head(c, after, timeout=5):
    """The status line of a stream request (the head alone is read)."""
    return c.raw("GET", f"/v1/news?after={after}", head_only=True, timeout=timeout)[0]


# ---- pruning, sweep, backups ----


@row("K01")
def K01():
    """News goes after 24 h: a row 25 h old goes at the next sweep, one 23 h 59 min 59 s old stays; the
    reader learns it from gap_seq: 410 below the gap with latest_seq and jobs, 200 at and above it."""
    with bench("K01", sweep=2) as b:
        d = b.door()
        for i in range(3):
            A.build(d, "succeeded", f"k1-{i}")
        b.close_door()
        con = write_db(b)
        seqs = [r[0] for r in con.execute("SELECT seq FROM news ORDER BY seq")]
        ok(len(seqs) == 9, f"expected 9 news rows from three jobs that ran, got {seqs}")
        con.execute("UPDATE news SET at=? WHERE seq BETWEEN 2 AND 6", (ago(25 * 3600),))
        con.execute("UPDATE news SET at=? WHERE seq=7", (ago(24 * 3600 - 8),))
        con.close()
        s = start_ok(b, "K01")
        st0, obj0, _ = A.snapshot(b, s.client)
        ok(st0 == 200 and obj0.get("latest_seq") == 9, f"the snapshot handshake should answer 200 with latest_seq 9, got {st0} {str(obj0)[:200]}")
        with contextlib.closing(b.reader()) as before:
            ok(before.value("SELECT count(*) FROM news") == 9, "snapshot pruned expired news before sweep")
        r = b.reader()
        wait_until(lambda: r.value("SELECT count(*) FROM news") <= 4, 7, "the news older than a day to go")
        left = [x["seq"] for x in r.rows("SELECT seq FROM news ORDER BY seq")]
        ok(left == [1, 7, 8, 9], f"expected the news 1 and 7 to 9 to stay, got {left}")
        ok(r.meta("gap_seq") == "6", f"expected gap_seq 6, got {r.meta('gap_seq')}")
        st, obj, proof = s.client.call("GET", "/v1/news?after=5")
        ok(
            st == 410 and proof and obj.get("error") == "gone" and obj.get("latest_seq") == 9 and isinstance(obj.get("jobs"), list) and len(obj["jobs"]) == 3,
            f"a reader at 5 should get 410 gone with latest_seq 9 and the three jobs, got {st} {str(obj)[:200]}",
        )
        ok(news_head(s.client, 10) == 410, "cursor above latest_seq must get 410")
        ok(news_head(s.client, 4) == 410, f"a reader at 4 should get 410, got {news_head(s.client, 4)}")
        for after in (6, 9):
            ok(news_head(s.client, after) == 200, f"a reader at {after} should get the stream, got {news_head(s.client, after)}")
        wait_until(lambda: r.value("SELECT count(*) FROM news") <= 3, 12, "the row that came due to go at a later sweep")
        ok([x["seq"] for x in r.rows("SELECT seq FROM news ORDER BY seq")] == [1, 8, 9] and r.meta("gap_seq") == "7", f"after the edge came due: wrong rows or gap_seq {r.meta('gap_seq')}")
        ok(news_head(s.client, 6) == 410 and news_head(s.client, 7) == 200, "the gap did not follow the row that went later")
        s.sigterm()
        return "news 2–6 expired first, 7 at its deadline; 1, 8, 9 stayed; gap 6 then 7; 410 outside the cursor window"


@row("K02")
def K02():
    """A job goes 7 days after it ended, only if told and no other job's retry_of names it: children
    first (news, effects, attempts, order keys); the key of a pruned job makes a new job."""
    with bench("K02") as b:
        d = b.door()
        a = A.build(d, "succeeded", "k2a")
        A.apply(d, a, "told", {"state": "succeeded"})
        bb = A.build(d, "succeeded", "k2b")
        A.apply(d, bb, "told", {"state": "succeeded"})
        cc = A.build(d, "succeeded", "k2c")
        dd = d.cmd(cmd="admit", key="k2-key-d", order=A.order("k2d"))
        ok(dd.get("ok"), f"admission of d refused: {dd}")
        dd = dd["id"]
        A.apply(d, dd, "start", {"resource": "gpu0"})
        A.apply(d, dd, "exit_fatal", {"attempt": 1, "exit": {"result": "exit-code", "code": "exited", "status": "7"}})
        A.apply(d, dd, "told", {"state": "failed"})
        ee = A.build(d, "failed", "k2e")
        ff = d.cmd(cmd="admit", key="k2-key-f", order=A.order("k2f"))
        ff = ff["id"]
        A.apply(d, ff, "start", {"resource": "gpu0"})
        A.apply(d, ff, "exit_fatal", {"attempt": 1, "exit": {"result": "exit-code", "code": "exited", "status": "7"}})
        A.apply(d, ff, "told", {"state": "failed"})
        b.close_door()
        con = write_db(b)
        W, D = 7 * 86400, 86400
        con.execute("UPDATE jobs SET ended_at=?, told_at=? WHERE id=?", (ago(W + 1), ago(W), a))  # goes
        con.execute("UPDATE jobs SET ended_at=?, told_at=? WHERE id=?", (ago(W - 7), ago(W - 7), bb))
        con.execute("UPDATE jobs SET ended_at=? WHERE id=?", (ago(30 * D), cc))  # untold: stays
        con.execute("UPDATE jobs SET ended_at=?, told_at=? WHERE id=?", (ago(8 * D), ago(8 * D), dd))  # named by a retry: stays
        con.execute("UPDATE jobs SET retry_of=?, ended_at=? WHERE id=?", (dd, ago(8 * D), ee))
        con.execute("UPDATE jobs SET ended_at=?, told_at=? WHERE id=?", (ago(8 * D + 60), ago(8 * D), ff))  # goes, with its keys
        con.execute("UPDATE news SET at=? WHERE job IN (?,?)", (ago(8 * D), a, ff))
        top = con.execute("SELECT max(seq) FROM news WHERE job IN (?,?)", (a, ff)).fetchone()[0]
        con.close()
        s = start_ok(b, "K02")
        r = b.reader()
        gone = lambda jid: r.value("SELECT state FROM jobs WHERE id=?", (jid,)) is None
        wait_until(lambda: gone(a), 6, "the job told and ended over a week ago to go")
        wait_until(lambda: gone(ff), 6, "the second job told and ended over a week ago to go")
        ok(not gone(bb), "the younger job was pruned before it was due")
        for jid, why in ((cc, "untold"), (dd, "named by a retry_of"), (ee, "ended now")):
            ok(not gone(jid), f"the job {why} was pruned")
        wait_until(lambda: gone(bb), 11, "the job to go once its seven days are over")
        for table in ("news", "effects", "attempts", "slots", "order_keys"):
            ok(r.rows(f"SELECT * FROM {table} WHERE job=?", (ff,)) == [] and r.rows(f"SELECT * FROM {table} WHERE job=?", (a,)) == [], f"children of a pruned job left in {table}")
        ok(int(r.meta("gap_seq")) >= top, f"gap_seq {r.meta('gap_seq')} should be at least the highest sequence that went, {top}")
        ok(r.rows("SELECT * FROM order_keys WHERE job=?", (dd,)), "the keys of a kept job went")
        s.sigterm()
        d = b.door()
        again = d.cmd(cmd="admit", key="k2-key-d", order=A.order("k2d"))
        ok(again.get("ok") and again.get("id") == dd, f"the key of a kept job should answer its stored job, got {again}")
        new = d.cmd(cmd="admit", key="k2-key-f", order=A.order("k2f"))
        ok(new.get("ok") and new.get("id") and new["id"] != ff and new.get("merged") is False and not new.get("again"), f"the key of a pruned job should make a new job, got {new}")
        return "three jobs went with their children (one as soon as its seven days were over), three stayed (untold, named by a retry, new); the key made a new job"


@row("K03")
def K03():
    """Prune and gap_seq are one transaction: a second connection never sees the rows gone and the gap
    behind, nor the gap ahead and the rows there."""
    with bench("K03") as b:
        d = b.door()
        for i in range(40):
            A.build(d, "succeeded", f"k3-{i}")
        b.close_door()
        con = write_db(b)
        top = con.execute("SELECT max(seq) FROM news").fetchone()[0]
        ok(top == 120, f"expected 120 news rows, got {top}")
        con.execute("UPDATE news SET at=? WHERE seq BETWEEN 2 AND ?", (ago(25 * 3600), top - 9))
        con.close()
        samples, errors, stop = [], [], threading.Event()

        def poll():
            try:
                with contextlib.closing(sqlite3.connect(file_uri(os.path.join(b.home, "queue.db")), uri=True, timeout=1)) as c:
                    while not stop.is_set():
                        samples.append(c.execute("SELECT (SELECT count(*) FROM news), (SELECT CAST(value AS INT) FROM meta WHERE key='gap_seq')").fetchone())
                        stop.wait(0.01)
            except sqlite3.Error as e:
                errors.append(str(e))

        t = threading.Thread(target=poll, daemon=True)
        t.start()
        try:
            s = start_ok(b, "K03")
            r = b.reader()
            wait_until(lambda: r.value("SELECT count(*) FROM news") == 10, 6, "the news older than a day to go")
            time.sleep(1.3)
        finally:
            stop.set()
            t.join(3)
        ok(not t.is_alive() and not errors, f"prune sampler did not finish cleanly: {errors}")
        before = [x for x in samples if x[0] == top]
        seen = [x for x in samples if x[0] < top]
        ok(before and all(g == 0 for _, g in before), f"no sample saw the file before the pruning, or the gap moved first: {before[:3]}")
        ok(seen, "no sample saw the file after the pruning")
        bad = [x for x in seen if x != (10, top - 9)]
        ok(not bad, f"a second connection saw news rows gone with wrong gap_seq: {bad[:3]} (count, gap_seq)")
        ok(r.meta("gap_seq") == str(top - 9) and r.value("SELECT count(*) FROM news") == 10, "incorrect final gap_seq or count")
        s.sigterm()
        return f"{len(samples)} samples, {len(seen)} after prune, all with gap_seq {top - 9}"


@row("K04")
def K04():
    """The sweep: the folder of an ended job goes at the first sweep after the end, its attempt evidence
    stays in the file; the folder of a job not ended, or with an attempt without an outcome, stays;
    after a merge the folders and scripts of the lower revision go, the job's own stay."""
    with bench("K04") as b:
        mount(b, 8192)
        mount(b, 128, runtime=True)
        d = b.door()
        s1 = A.build(d, "succeeded", "k4s")
        q1 = A.admit(d, "k4q")
        r1 = A.admit(d, "k4r")
        A.apply(d, r1, "start", {"resource": "gpu0"})
        A.apply(d, r1, "exit_retryable", {"attempt": 1, "exit": {"result": "exit-code", "code": "exited", "status": "75"}})
        m1 = A.admit(d, "k4m", match="k4m")
        merged = d.cmd(cmd="admit", key="k4m-2", order=A.order("k4m", match="k4m", about="other"))
        ok(merged.get("merged") is True and merged.get("id") == m1, f"the second order of the match key should merge, got {merged}")
        dec = A.build(d, "declined", "k4-declined")
        stale = A.build(d, "succeeded", "k4-stale")
        fresh = A.build(d, "succeeded", "k4-fresh")
        told = A.build(d, "told", "k4-told")
        b.close_door()
        r = b.reader()
        ok(r.job(m1)["revision"] == 2, f"the merged job should be at revision 2: {r.job(m1)['revision']}")
        con = write_db(b)  # the attempt of revision 1: settled, its folder goes with its revision
        con.execute(
            "INSERT INTO attempts (job, n, kind, effect_n, unit, boot_id, revision, dispatched_at, outcome) VALUES (?, 1, 'work', NULL, ?, ?, 1, ?, 'success')",
            (m1, f"{b.prefix}-{m1}-a1", open("/proc/sys/kernel/random/boot_id").read().strip(), stamp()),
        )
        con.execute("INSERT INTO attempts (job,n,kind,unit,boot_id,revision,dispatched_at) VALUES (?,3,'work',?, ?,1,?)", (m1, f"{b.prefix}-{m1}-a3", "made-up-prior-boot", stamp()))
        con.executemany("UPDATE jobs SET strict=1, result=NULL, result_state='strict', ended_at=? WHERE id=?", [(ago(hours * 3600), jid) for jid, hours in ((stale, 13), (fresh, 11), (told, 1))])
        con.close()
        w = lambda *p: os.path.join(b.home, "work", *p)
        for p in (
            (s1, "a1", "order.json"),
            (s1, "a1", "exit.json"),
            (s1, "a1", "result.json"),
            (q1, "a1", "order.json"),
            (r1, "a1", "exit.json"),
            (m1, "script-1.json"),
            (m1, "script-2.json"),
            (m1, "a1", "order.json"),
            (m1, "a2", "order.json"),
        ):
            write_file(w(*p), "{}")
        ok(mode(w(s1, "a1")) == "700", f"the folder made by hand should be 0700: {mode(w(s1, 'a1'))}")
        decoy = os.path.join(b.dir, "decoy")
        write_file(os.path.join(decoy, "keep"), "not queue data")
        write_file(w(m1, "a3", "order.json"), "unsettled old revision")
        shutil.rmtree(w(s1))
        os.symlink(decoy, w(s1))
        old_aside = os.path.join(b.home, "aside-" + time.strftime("%Y%m%d-%H%M%S", time.gmtime(time.time() - 8 * 86400)) + "-0")
        new_aside = os.path.join(b.home, "aside-" + time.strftime("%Y%m%d-%H%M%S", time.gmtime(time.time() - 6 * 86400)) + "-0")
        for aside in (old_aside, new_aside):
            write_file(os.path.join(aside, "private"), b.priv)
        for jid in (stale, fresh, told):
            A.write_result(b, jid, "made-up strict result")
        payload = A.write_payload(b, dec)
        s = start_ok(b, "K04")
        wait_until(lambda: not os.path.lexists(w(s1)), 6, "the folder of the ended job to go")
        ok(os.path.isfile(os.path.join(decoy, "keep")), "sweep followed a symlink outside work")
        ok(os.path.isdir(w(m1, "a3")), "sweep deleted an unsettled old revision")
        wait_until(lambda: not os.path.exists(old_aside), 6, "the expired aside to go whole")
        ok(os.path.isfile(os.path.join(new_aside, "private")), "the younger aside was swept")
        wait_until(
            lambda: not os.path.exists(payload) and all(not os.path.exists(os.path.join(b.runtime, jid, "result")) for jid in (stale, told)), 6, "declined payload and due strict result to be swept"
        )
        ok(
            r.job(stale)["result_state"] == "lost" and os.path.isfile(os.path.join(b.runtime, fresh, "result", "result.txt")),
            "strict retention lost the younger result or failed to record the expired result as lost",
        )
        for jid, why in ((q1, "queued"), (r1, "waiting for a retry")):
            ok(os.path.isdir(w(jid, "a1")), f"the folder of a job {why} was swept")
        ok(os.path.exists(w(m1, "script-2.json")) and os.path.isdir(w(m1, "a2")), f"the job's own revision was swept: {os.listdir(w(m1)) if os.path.isdir(w(m1)) else 'no folder'}")
        ok(not os.path.exists(w(m1, "script-1.json")) and not os.path.exists(w(m1, "a1")), "the script or the settled attempt folder of the lower revision stayed")
        att = r.rows("SELECT * FROM attempts WHERE job=?", (s1,))
        ok(len(att) == 1 and att[0]["outcome"] == "success" and r.job(s1)["state"] == "succeeded", f"the evidence of the ended job should stay in the file: {att}")
        ok(not os.path.exists(w(s1)), "the folder of the ended job came back")
        s.sigterm()
        return "the ended job's folder went at the first sweep; queued, retry_wait and the merged job's own revision stayed; the lower revision's script and settled attempt folder went"


def start_unit(b, jid, order):
    """Register a single, known worker through the running judge, not the
    service's CLI. The peer's gate records the unit *before* forwarding.
    """
    import running

    peer = REAL_BENCH
    ok(A.ID.fullmatch(jid) and (order["job"], order["attempt"], order["kind"]) == (jid, 1, "podcast"), "invalid worker order")
    folder = peer.folder(jid, 1)
    ok(os.path.realpath(folder) == os.path.join(b.home, "work", jid, "a1"), "unsafe attempt directory")
    unit = peer.unit(jid, 1)
    ok(unit == f"{b.prefix}-{jid}-a1" and unit not in b.registered, "foreign or repeated unit")
    registration = json.loads(Path(peer.dir, "manager.json").read_text())
    ok(registration["test"] is True and registration["helper"] == running.helper_argv()[0], "wrong registered queue helper")
    tools = Path(peer.tools)
    ok(
        tools.resolve() == Path(peer.dir, "unit-bin") and [p.name for p in tools.iterdir()] == ["python3"] and (tools / "python3").resolve(strict=True) == Path(peer.PYTHON).resolve(strict=True),
        "unsafe worker PATH",
    )
    ok(os.path.realpath(peer.fakehome) == peer.fakehome and not os.listdir(peer.fakehome), "helper HOME is not isolated and empty")
    worker = Path(b.workers, peer.kind("podcast") + ".py")
    ok(worker.resolve(strict=True) == Path(b.workers, "qworker.py") and worker.read_bytes() == running.WORKER.encode(), "wrong test worker")
    ok(not os.path.lexists(os.path.join(folder, "order.json")), "unexpected pre-existing worker order")
    b.registered.add(unit)
    b.install_wrappers()
    ok(peer.start_unit(jid, 1, "podcast", timeout=8, order=order) == unit, "wrong unit launched")
    wait_until(lambda: peer.starts(jid, 1), 15, f"worker {unit} to start")
    check_unit(b, jid)


def check_unit(b, jid):
    """Verify the actual, live managed attempt, including both helper commands."""
    import running

    peer = REAL_BENCH
    folder, unit = peer.folder(jid, 1), peer.unit(jid, 1)
    starts = peer.starts(jid, 1)
    ok(len(starts) == 1 and running.worker_alive(starts[0]), f"expected exactly one live worker for {unit}")
    event = starts[0]
    ok(event["home"] == b.hm and event["path"] == peer.tools, f"{unit}: worker HOME or PATH escaped the fixture")
    ok(event["argv"] == [folder] and event["cwd"] == folder, f"{unit}: wrong worker arguments or directory")
    shown = peer.show(unit).get(unit, {})
    for key, expected in (
        ("PrivateNetwork", "yes"),
        ("MemoryMax", str(200 << 20)),
        ("MemorySwapMax", "0"),
        ("WorkingDirectory", folder),
        ("KillMode", "control-group"),
        ("UMask", "0077"),
        ("TimeoutStopUSec", "8s"),
        ("MainPID", str(event["pid"])),
    ):
        ok(shown.get(key) == expected, f"{unit}: expected {key}={expected}, got {shown.get(key)!r}")
    ok(event["inv"] and event["claim_at_start"] == event["inv"] == shown.get("InvocationID"), f"{unit}: claim did not precede worker")
    helper = running.helper_argv()[0]
    for key, verb in (("ExecStartPre", "claim"), ("ExecStopPost", "exit-record")):
        commands = re.findall(r"argv\[\]=(.*?) ;", shown.get(key, ""))
        ok(commands == [f"{helper} {verb} {folder}"], f"{unit}: wrong {key}: {commands}")
    result = peer.inspect_units((unit,), "ExecStart")
    commands = re.findall(r"argv\[\]=(.*?) ;", result.stdout)
    worker = os.path.join(b.workers, "podcast.py")
    ok(
        result.returncode == 0 and len(commands) == 1 and shlex.split(commands[0]) == [peer.PYTHON, "-I", worker, folder],
        f"{unit}: wrong worker command: {commands}",
    )


@row("K05")
def K05():
    """Nothing alive is swept: while units of the prefix run (a job `running`, one `cancelling`), and
    while a job waits for its retry, their folders stay through three sweeps; the ended job's goes.
    Needs the real manager: the units are started by hand with the shape the service gives."""
    with bench("K05", sweep=1.0) as b:
        b.times(stop_escalate=30, timeout_stop=8)
        d = b.door()
        j3 = A.build(d, "succeeded", "k5c")  # gpu0, freed by its settle
        j4 = A.admit(d, "k5d")
        A.apply(d, j4, "start", {"resource": "gpu0"})  # gpu0 again, freed by its settle
        A.apply(d, j4, "exit_retryable", {"attempt": 1, "exit": {"result": "exit-code", "code": "exited", "status": "75"}})
        j1 = A.build(d, "running", "k5a")  # gpu0: holds it
        j2 = A.build(d, "cancelling", "k5b")  # gpu1: holds it
        b.close_door()
        for jid in (j4,):
            write_file(os.path.join(b.home, "work", jid, "a1", "exit.json"), '{"result": "exit-code", "code": "exited", "status": "75"}')
        for f in ("exit.json", "result.json"):
            write_file(os.path.join(b.home, "work", j3, "a1", f), "{}")
        for jid in (j1, j2):
            order = {"job": jid, "attempt": 1, "kind": "podcast", "request": {"w": {"ran": b.ran, "sleep": 20, "ignore_term": True}}, "title": "Made up", "revision": 1, "gpu": 0, "strict": False}
            start_unit(b, jid, order)
        wait_until(lambda: all(len(REAL_BENCH.starts(j, 1)) == 1 for j in (j1, j2)), 15, "the two units to run")
        s = start_ok(b, "K05")
        time.sleep(3.5)  # three sweeps while the units run
        w = lambda jid: os.path.join(b.home, "work", jid)
        ok(os.path.isdir(w(j1)) and os.path.isdir(w(j2)), "the folder of a job whose unit runs was swept")
        ok(os.path.isdir(w(j4)), "the folder of a job waiting for its retry was swept")
        ok(not os.path.exists(w(j3)), "the folder of the ended job stayed")
        for jid in (j1, j2):
            ok(not any(x["ev"] in ("term", "end") for x in REAL_BENCH.runs(jid, 1)) and os.path.isfile(os.path.join(w(jid), "a1", "claim")), "unit claim or live worker was lost during sweep")
            check_unit(b, jid)
        s.sigterm()
        return "folders of running, cancelling and retry-waiting jobs stayed through three sweeps with their units alive; the ended job's went"


@row("K06")
def K06():
    """The daily backup: made when there is none and when the newest is over 24 h old, not when the
    newest is 23 h 59 min old; published as a .part that is fsynced, renamed, then the folder fsynced;
    0600 in a 0700 folder; the copy opens with every row of the file."""
    with bench("K06", check=3600) as b:
        mount(b, 8192)
        d = b.door()
        jids = [A.admit(d, f"k6-{i}") for i in range(3)]
        strict = A.build(d, "succeeded", "k6-strict")
        jids.append(strict)
        b.close_door()
        strict_text = "STRICT-SECRET-TEXT"
        with contextlib.closing(write_db(b)) as db:
            db.execute("UPDATE jobs SET strict=1,result=NULL,result_state='strict' WHERE id=?", (strict,))
        mount(b, 64, runtime=True)
        write_file(os.path.join(b.runtime, strict, "result", "result.txt"), strict_text)
        s = start_ok(b, "K06")
        first = wait_until(lambda: (x := backups(b)[0]) and x, 6, "a daily backup when there is none")
        path = os.path.join(b.home, "backups", first[0])
        con = sqlite3.connect(file_uri(path, immutable=True), uri=True)
        ok({r[0] for r in con.execute("SELECT id FROM jobs")} == set(jids), "the copy does not hold the jobs of the file")
        ok(con.execute("PRAGMA user_version").fetchone()[0] == 2, "the copy's schema is not 2")
        con.close()
        ok(strict_text.encode() not in Path(path).read_bytes(), "strict result text leaked into daily backup")
        wait_until(lambda: not backups(b)[2], 5, "publication scratch link to disappear")
        ok(
            opens_ok(path) and mode(path) == "600" and mode(os.path.join(b.home, "backups")) == "700" and backups(b)[2] == [],
            f"the copy: quick_check, modes, no .part left: {mode(path)} {backups(b)[2]}",
        )
        s.sigterm()
        b.times(backup_check=0.4)
        edge = f"queue-{time.strftime('%Y%m%d-%H%M%S', time.gmtime(time.time() - 86400 + 7))}.db"
        future = f"queue-{time.strftime('%Y%m%d-%H%M%S', time.gmtime(time.time() + 7200))}.db"
        folder = os.path.dirname(path)
        os.rename(path, os.path.join(folder, edge))
        shutil.copy2(os.path.join(folder, edge), os.path.join(folder, future))
        s = start_ok(b, "K06 clock back")
        time.sleep(2)
        ok(backups(b)[0] == sorted([edge, future]), f"clock back produced a duplicate daily copy: {backups(b)[0]}")
        wait_until(lambda: len(backups(b)[0]) == 3, 12, "the daily backup once the newest nonfuture stamp is due")
        s.sigterm()
        # the order of fsync and rename, from a trace of a start on a folder without a daily copy
        template = os.path.join(b.dir, "template")
        shutil.copytree(b.home, template)
        for n in backups(b)[0] + backups(b)[1] + backups(b)[2]:
            os.unlink(os.path.join(template, "backups", n))
        copy_world(template, b)
        trace, _ = service_trace(b, 3.0)
        order_ok(trace, b)
        # Check the actual source open and exercise a write while a copy is pinned.
        cs = calls(trace)
        pub = publication(cs, ".db.part", ".db")
        reads = [(i, a) for i, (n, a, rc) in enumerate(cs[:pub]) if n == "openat" and 'queue.db"' in a and "O_RDONLY" in a and rc and rc.isdecimal()]
        ok(bool(reads), "daily copy did not open a read-only source connection")
        copy_world(template, b)
        backup_overlap(b)
        return "checked on first pass with a one-hour interval; after clock rollback the newest nonfuture stamp governs; strict text absent; data and directory synced"


def backup_overlap(b):
    folder = os.path.join(b.home, "backups")
    t = time.time()
    names = [f"queue-{time.strftime('%Y%m%d-%H%M%S', time.gmtime(t + dt))}.db.part" for dt in range(-1, 9)]
    cmd = [
        tool("strace"),
        "-f",
        "-q",
        "-y",
        "-e",
        "trace=pwrite64,write,copy_file_range",
        "-e",
        "inject=pwrite64,write,copy_file_range:delay_enter=6s:when=1",
        "-o",
        os.path.join(b.dir, "slow-copy.log"),
    ]
    for name in names:
        cmd += ["-P", os.path.join(folder, name)]
    p = b.spawn([*cmd, "--", *SERVICE], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    c = A.Client(b.port, b.token)
    try:
        wait_until(lambda: c.call("GET", "/v1/health", timeout=1)[0] == 200, 8, "HTTP ready while tracing backup")
        wait_until(lambda: any(n.endswith(".db.part") for n in os.listdir(folder)), 8, "copy scratch while source is open")
        st, _, _ = A.snapshot(b, c)
        ok(st == 200 and not backups(b)[0], "snapshot could not commit while the daily copy was held open")
        st, _, _ = A.admitted(c, "k6-during-copy")
        ok(st == 201 and not backups(b)[0], "admission could not commit while the daily copy was held open")
    finally:
        finish_trace(b, p)


def finish_trace(b, p):
    # Poll first and never use a tracer PID once it has been reaped.
    if p.poll() is not None:
        return True
    kill_children(p.pid)
    try:
        b.wait(p, 10)
    finally:
        b.reap(p)
    return False


def service_trace(b, seconds, inject=None):
    """Run to the injected crash or until the judge ends a dry trace."""
    log = os.path.join(b.dir, f"trace-{secrets.token_hex(3)}.log")
    cmd = [tool("strace"), "-f", "-q", "-y", "-s", "256", "-e", f"trace={SYSCALLS}", "-o", log]
    if inject and len(inject) == 4:
        for path in inject[3]:
            cmd += ["-P", path]
    if inject:
        cmd += ["-e", f"inject={inject[0]}:error=EINTR:signal=SIGKILL:when={inject[1]}"]
    cmd += ["--", *SERVICE]
    p = b.spawn(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    deadline = time.monotonic() + seconds
    while p.poll() is None and time.monotonic() < deadline:
        time.sleep(0.1)
    ended = finish_trace(b, p)
    ok(inject or not ended, f"service ended early during dry trace: {p.returncode}")
    try:
        trace = open(log, errors="replace").read()
    except OSError:
        trace = ""
    return trace, ended and p.returncode in (137, -9)


def publication(cs, part, final):
    return next((i for i, (n, a, rc) in enumerate(cs) if n in MOVE and rc == "0" and part + '"' in a and final + '"' in a and "/aside-" not in a), None)


def synced(cs, path):
    return any(n in SYNC and f"<{path}>" in a and rc == "0" for n, a, rc in cs)


def order_ok(trace, b):
    cs = calls(trace)
    i = publication(cs, ".db.part", ".db")
    ok(i is not None, "no publication of a .part to its daily name")
    part = re.search(r'"([^"]+\.db\.part)"', cs[i][1])[1]
    folder = os.path.join(b.home, "backups")
    if held := re.fullmatch(r"/proc/self/fd/(\d+)/([^/]+)", part):
        # The service names the folder by its open descriptor; strace shows which folder that is.
        ok(any(re.search(rf"\b{held[1]}<{re.escape(folder)}>", a) for _, a, _ in cs), "the daily part is not in the held backup folder")
        part = os.path.join(folder, held[2])
    elif not os.path.isabs(part):
        part = os.path.join(b.home, part)
    writes = [j for j, (n, a, rc) in enumerate(cs[:i]) if n in WRITE and f"<{part}>" in a and rc and rc.isdecimal()]
    ok(writes and synced(cs[max(writes) + 1 : i], part), "daily part was published without a data fsync after its last write")
    ok(synced(cs[i + 1 :], folder), "backup folder was not fsynced after publication")


@row("K07")
def K07():
    """Seven daily and three pre-migration copies stay, counted apart: with nine daily and five
    pre-migration ones and a check due, the new copy makes ten and seven, the oldest three daily and
    the oldest two pre-migration go; a leftover .part is discarded; a file of schema 1 gets a
    pre-migration copy before it is migrated."""
    with bench("K07") as b:
        d = b.door()
        for i in range(2):
            A.admit(d, f"k7-{i}")
        b.close_door()
        for n in os.listdir(os.path.join(b.home, "backups")):
            os.unlink(os.path.join(b.home, "backups", n))
        daily = [f"queue-{time.strftime('%Y%m%d-%H%M%S', time.gmtime(time.time() - i * 86400 - 600))}.db" for i in range(1, 10)]
        pre = [f"pre-migration-{time.strftime('%Y%m%d-%H%M%S', time.gmtime(time.time() - (i + 10) * 86400))}.db" for i in range(1, 6)]
        for n in daily + pre:
            copy_backup(b, os.path.join(b.home, "queue.db"), n)
            # mtime deliberately runs in the opposite order to stamps.
            t = 1_700_000_000 + (daily + pre).index(n)
            os.utime(os.path.join(b.home, "backups", n), (t, t))
        write_file(os.path.join(b.home, "backups", "queue-20000101-000000.db.part"), b"half a copy")
        ok(len(set(daily)) == 9 and len(set(pre)) == 5, "the names of the judge collide")
        s = start_ok(b, "K07")
        wait_until(lambda: len(backups(b)[0]) == 7, 6, "the daily copies to be seven")
        time.sleep(1.0)
        got_daily, got_pre, parts = backups(b)
        ok(len([n for n in got_daily if n not in daily]) == 1 and all(n in daily[:6] for n in got_daily if n in daily), f"the daily copies kept are not the newest seven: {got_daily}")
        ok(sorted(got_pre) == sorted(pre[:3]), f"expected the three newest pre-migration copies {pre[:3]}, got {got_pre}")
        ok(parts == [], f"a .part stayed or was counted: {parts}")
        for n in got_daily + got_pre:
            ok(opens_ok(os.path.join(b.home, "backups", n)), f"the kept copy {n} does not open")
        s.sigterm()
        b2 = Bench("K07B")
        try:
            con = sqlite3.connect(os.path.join(b2.home, "queue.db"))
            con.execute("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            con.execute("INSERT INTO meta VALUES ('order_no', '7')")
            con.execute("PRAGMA user_version = 1")
            con.commit()
            con.close()
            os.chmod(os.path.join(b2.home, "queue.db"), 0o600)
            s2 = start_ok(b2, "K07 schema 1")
            wait_until(lambda: backups(b2)[1], 6, "the pre-migration copy of a file of schema 1")
            time.sleep(1.0)
            pre2 = backups(b2)[1]
            ok(len(pre2) == 1, f"expected one pre-migration copy, got {pre2}")
            ok(mode(os.path.join(b2.home, "backups", pre2[0])) == "600", "pre-migration backup is not private (0600)")
            c2 = sqlite3.connect(f"file:{os.path.join(b2.home, 'backups', pre2[0])}?mode=ro", uri=True)
            ok(
                c2.execute("PRAGMA user_version").fetchone()[0] == 1 and {r[0] for r in c2.execute("SELECT name FROM sqlite_master WHERE type='table'")} == {"meta"},
                "the pre-migration copy should be the file as it was, schema 1 with meta alone",
            )
            c2.close()
            ok(b2.reader().value("PRAGMA user_version") == 2, "the file was not migrated to 2")
            ok(backups(b2)[2] == [], f"a .part stayed: {backups(b2)[2]}")
            s2.sigterm()
        finally:
            b2.cleanup()
        return "ten daily made seven, five pre-migration made three, the .part went; a schema-1 file got its copy before the migration"


@row("K08")
def K08():
    """A sudden end while the daily copy is written, at every fsync and rename and in the first,
    second, middle and last write of the copy: no copy appears under a name, the earlier copies still
    open, and the next start makes the copy and discards the .part."""
    with bench("K08", check=0.4) as b:
        d = b.door()
        for i in range(2):
            A.admit(d, f"k8-{i}")
        b.close_door()
        for n in os.listdir(os.path.join(b.home, "backups")):
            os.unlink(os.path.join(b.home, "backups", n))
        earlier = [f"queue-{time.strftime('%Y%m%d-%H%M%S', time.gmtime(time.time() - 25 * 3600 - i * 86400))}.db" for i in range(2)]
        for n in earlier:
            copy_backup(b, os.path.join(b.home, "queue.db"), n)
        template = os.path.join(b.dir, "template")
        shutil.copytree(b.home, template)
        copy_world(template, b)
        trace, _ = service_trace(b, 4.0)
        points = kill_points(trace, b)
        hashes = {n: sha(os.path.join(template, "backups", n)) for n in earlier}
        for point, published in points:
            copy_world(template, b)
            if len(point) == 4:
                # Filename UTC seconds may change between repetitions. Limit injection to
                # the destination under this run's backup directory, not to SHM writes.
                now = time.time()
                paths = [os.path.join(b.home, "backups", f"queue-{time.strftime('%Y%m%d-%H%M%S', time.gmtime(now + dt))}.db.part") for dt in range(-1, 6)]
                point = (*point[:3], paths)
            trace, killed = service_trace(b, 6.0, inject=point)
            ok(killed and hit(trace, point), f"daily copy crash point not hit: {point[:3]}")
            daily = set(backups(b)[0])
            ok(set(earlier) <= daily and len(daily - set(earlier)) == int(published), "daily publication visible on wrong side of the crash point")
            for name in daily:
                path = os.path.join(b.home, "backups", name)
                ok(opens_ok(path) and (name not in hashes or sha(path) == hashes[name]), f"daily copy changed or invalid after kill: {name}")
            ok(len(jobs_of(b)) == 2, "the file itself was changed by the sudden end")
            s = start_ok(b, "K08")
            wait_until(lambda: len(backups(b)[0]) == 3 and not backups(b)[2], 6, "restart to retain or make a complete copy and remove scratch")
            new = [x for x in backups(b)[0] if x not in earlier]
            ok(len(new) == 1 and opens_ok(os.path.join(b.home, "backups", new[0])), "the new copy does not open")
            s.sigterm()
        return f"{len(points)} of {len(points)} daily-copy crash points hit; old copies byte-identical and new copy valid on restart"


def jobs_of(b):
    r = b.reader()
    try:
        return [x["id"] for x in r.rows("SELECT id FROM jobs")]
    finally:
        r.close()


def pick_writes(indices):
    return set(indices[:2] + indices[len(indices) // 2 : len(indices) // 2 + 1] + indices[-1:])


def kill_points(trace, b):
    full = calls(trace, True)
    cs = [x[1:] for x in full]
    ordinal = ordinals(full)
    pub = publication(cs, ".db.part", ".db")
    ok(pub is not None, "no publication of the copy in dry trace")
    ixs = {pub}
    writes = []
    for i, (name, args, rc) in enumerate(cs):
        if rc is None or not rc.isdecimal():
            continue
        # SQLite's own journal of the copy goes between the last fsync and the rename: no point of its own.
        if (".db.part" in args or "/backups>" in args) and ".db.part-journal" not in args and name in SYNC | UNLINK:
            ixs.add(i)
        if i < pub and name in WRITE and ".db.part>" in args:
            writes.append(i)
    ok(writes and any(cs[i][0] in SYNC for i in ixs), "daily dry trace lacks copy writes or fsync")
    points = [(cs[i][0], ordinal[i], ".db.part" if ".db.part" in cs[i][1] else "/backups>") for i in sorted(ixs)]
    return list(zip(points, (i > pub for i in sorted(ixs)))) + [(write_point(trace, i), False) for i in sorted(pick_writes(writes))]


@row("K09")
def K09():
    """Private text that has expired is gone from the disk as far as the design promises (plan.md):
    after the prune and its checkpoint it is in no byte of queue.db, queue.db-wal or queue.db-shm, nor
    in a copy made after the prune; a copy made before the prune keeps it until it goes by K07."""

    def world(b, d):
        markers = []
        for i in range(6):
            title, about = f"{b.priv}-t{i}", f"{b.priv}-a{i}"
            markers += [title, about]
            jid = A.admit(d, f"k9-{i}", title=title, about=about)
            A.apply(d, jid, "start", {"resource": "gpu0"})
            A.apply(d, jid, "exit_ok", {"attempt": 1, "result": A.RESULT})
            A.apply(d, jid, "told", {"state": "succeeded"})
        b.close_door()
        con = write_db(b)
        con.execute("UPDATE jobs SET ended_at=?, told_at=?", (ago(8 * 86400), ago(8 * 86400)))
        con.execute("DELETE FROM news")
        con.commit()
        con.close()
        for n in os.listdir(os.path.join(b.home, "backups")):
            os.unlink(os.path.join(b.home, "backups", n))
        return markers

    with bench("K09") as b:
        markers = world(b, b.door())
        ok(found_text(b, markers), "the judge's own grep finds nothing before the prune: the markers are not in the file")
        pin = sqlite3.connect(os.path.join(b.home, "queue.db"), isolation_level=None)
        try:
            pin.execute("BEGIN")
            ok(pin.execute("SELECT count(*) FROM jobs").fetchone()[0] == 6, "reader did not pin pre-prune pages")
            s = start_ok(b, "K09")
            with contextlib.closing(b.reader()) as r:
                wait_until(lambda: r.value("SELECT count(*) FROM jobs") == 0, 6, "prune while the reader pins WAL")
            st, obj, _ = s.client.call("GET", "/v1/health")
            ok(st == 200 and obj["status"] == "ok", "busy checkpoint degraded the service")
            wal = os.path.join(b.home, "queue.db-wal")
            ok(os.path.getsize(wal) > 0, "reader did not block truncation")
            pin.execute("COMMIT")
            wait_until(lambda: not os.path.exists(wal) or os.path.getsize(wal) == 0, 6, "truncating checkpoint retry after reader released")
            hits = [h for h in found_text(b, markers) if not h[0].startswith("backups/")]
            ok(not hits, f"private text of pruned jobs is still on the disk: {hits[:4]}")
            s.sigterm()
        finally:
            pin.close()
    b2 = Bench("K09B")
    try:
        with_alt = b2
        markers = world(with_alt, with_alt.door())
        old = f"queue-{time.strftime('%Y%m%d-%H%M%S', time.gmtime(time.time() - 7200))}.db"
        copy_backup(with_alt, os.path.join(with_alt.home, "queue.db"), old)
        s2 = start_ok(with_alt, "K09 edge")
        r2 = with_alt.reader()
        wait_until(lambda: r2.value("SELECT count(*) FROM jobs") == 0, 6, "the jobs to go")
        time.sleep(0.8)
        s2.sigterm()
        r2.close()
        hits = found_text(with_alt, markers)
        ok(hits and {h[0] for h in hits} == {os.path.join("backups", old)}, f"the promise's edge: the text should be in the copy made before the prune alone, found in {sorted({h[0] for h in hits})}")
        ok(len(listdir := os.listdir(os.path.join(with_alt.home, "backups"))) == 1, f"another copy was made: {listdir}")
    finally:
        b2.cleanup()
    return f"{len(markers)} markers: in none of the file's bytes after the prune, in the copy made before it alone"


@row("K10")
def K10():
    """A full disk while the daily copy is written (a tmpfs with no room for it at the home): no copy
    under a name, the earlier copies open, the service answers and is not degraded, and the next check
    makes the copy and discards the .part once there is room."""
    with bench("K10", check=0.4) as b:
        mount(b, 1024)
        d = b.door()
        for i in range(2):
            A.admit(d, f"k10-{i}")
        b.close_door()
        for n in os.listdir(os.path.join(b.home, "backups")):
            os.unlink(os.path.join(b.home, "backups", n))
        earlier = [f"queue-{time.strftime('%Y%m%d-%H%M%S', time.gmtime(time.time() - 25 * 3600 - i * 86400))}.db" for i in range(2)]
        for n in earlier:
            copy_backup(b, os.path.join(b.home, "queue.db"), n)
        kb = resize(b, 40)  # room for 40 KiB of the copy, not for the copy
        s = start_ok(b, "K10")
        time.sleep(3.0)
        daily, _, parts = backups(b)
        ok(sorted(daily) == sorted(earlier), f"with no room a copy appeared under a name: {daily}")
        for n in earlier:
            ok(opens_ok(os.path.join(b.home, "backups", n)), f"an earlier copy does not open after the full disk: {n}")
        st, obj, proof = s.client.call("GET", "/v1/health")
        ok(st == 200 and obj.get("status") == "ok" and proof, f"the service should stay up and answer after a copy that could not be written, got {st} {obj}")
        st2, obj2, _ = A.snapshot(b, s.client)
        ok(st2 == 200, f"the snapshot should answer 200 after a copy that could not be written, got {st2} {obj2}")
        resize(b, 600)
        wait_until(lambda: len(backups(b)[0]) == 3, 8, "the copy once there is room")
        time.sleep(0.6)
        ok(backups(b)[2] == [], f"a .part stayed after the copy: {backups(b)[2]}")
        new = [x for x in backups(b)[0] if x not in earlier]
        ok(len(new) == 1 and opens_ok(os.path.join(b.home, "backups", new[0])), "the new copy does not open")
        s.sigterm()
        return f"a tmpfs of {kb} KiB: the copy failed, the service stayed up, the two earlier copies open; with room the copy was made"


# ---- restore ----

EXIT7 = {"result": "exit-code", "code": "exited", "status": "7"}
EXIT75 = {"result": "exit-code", "code": "exited", "status": "75"}
BACKUP = "queue-20261220-090000.db"


def restore_world(b):
    """Every state of jobs, through the storage's own events, then a copy of it under BACKUP; then the
    file moves on (later admissions, a folder newer than the copy). Returns the ids."""
    d = b.door()
    w = {}
    w["t1"] = A.build(d, "succeeded", "w-t1")
    A.apply(d, w["t1"], "told", {"state": "succeeded"})
    w["t2"] = A.build(d, "uncertain", "w-t2")
    A.apply(d, w["t2"], "resolve_not_applied", {"effect": 1})  # failed not_applied, an effect kind with its effect row
    A.apply(d, w["t2"], "told", {"state": "failed"})
    w["q1"], w["q2"] = A.admit(d, "w-q1", match="w-q1"), A.admit(d, "w-q2", match="w-q2")
    w["r1"] = A.admit(d, "w-r1")
    A.apply(d, w["r1"], "start", {"resource": "gpu0"})
    A.apply(d, w["r1"], "exit_retryable", {"attempt": 1, "exit": EXIT75})
    w["x1"] = A.admit(d, "w-x1")
    A.apply(d, w["x1"], "start", {"resource": "gpu0"})
    A.apply(d, w["x1"], "exit_retryable", {"attempt": 1, "exit": EXIT75})
    A.apply(d, w["x1"], "retry_due", {})
    A.apply(d, w["x1"], "start", {"resource": "gpu0"})
    A.apply(d, w["x1"], "exit_retryable", {"attempt": 2, "exit": EXIT75})
    w["a1"] = A.build(d, "awaiting", "w-a1")
    w["u1"] = A.build(d, "uncertain", "w-u1")
    w["e1"] = A.build(d, "uncertain", "w-e1")
    A.apply(d, w["e1"], "resolve_applied", {"effect": 1})
    w["er"] = A.build(d, "awaiting", "w-er")
    A.apply(d, w["er"], "approve", {"effect": 1, "payload_hash": A.HASH, "payload": True})
    A.apply(d, w["er"], "start", {"resource": "cpu1"})  # the effect attempt runs (no outcome)
    w["untold"] = A.build(d, "succeeded", "w-untold")
    w["bare_effect"] = A.build(d, "failed", "w-bare")
    w["n1"] = A.admit(d, "w-n1")
    A.apply(d, w["x1"], "retry_due", {})
    A.apply(d, w["x1"], "start", {"resource": "gpu0"})  # the third attempt runs (no outcome)
    w["c1"] = A.build(d, "cancelling", "w-c1")
    w["merged"] = A.admit(d, "w-merged")
    b.close_door()
    con = write_db(b)
    con.execute("UPDATE jobs SET match_key='w-same' WHERE id IN (?,?)", (w["q1"], w["q2"]))
    con.execute("UPDATE jobs SET uncertain_deadline=? WHERE id=?", (later(86400), w["u1"]))
    con.execute("UPDATE jobs SET current_attempt=2 WHERE id=?", (w["n1"],))
    con.execute("UPDATE jobs SET current_attempt=3, revision=2 WHERE id=?", (w["merged"],))
    con.execute("UPDATE jobs SET kind=(SELECT kind FROM jobs WHERE id=?), strict=1 WHERE id=?", (w["a1"], w["bare_effect"]))
    con.executemany("INSERT OR REPLACE INTO meta VALUES (?,?)", [("episode_id", A.RESULT["id"]), ("episode_since", stamp()), ("episode_order_no", "9")])
    con.commit()
    con.close()
    copy_backup(b, os.path.join(b.home, "queue.db"), BACKUP)
    d = b.door()
    w["late"] = [A.admit(d, f"w-late-{i}", match=f"w-late-{i}") for i in range(5)]
    A.apply(d, w["q2"], "cancel", {})
    A.apply(d, w["untold"], "told", {"state": "succeeded"})
    A.apply(d, w["u1"], "resolve_not_applied", {"effect": 1})
    b.close_door()
    r = b.reader()
    w["order_no"], w["news_top"] = int(r.meta("order_no")), r.value("SELECT seq FROM sqlite_sequence WHERE name='news'")
    r.close()
    write_file(os.path.join(b.home, "work", w["n1"], "a5", "order.json"), "{}")
    write_file(os.path.join(b.home, "work", w["q2"], "a1", "order.json"), "{}")
    # Stale sidecars must move even if there is no need to open the displaced database.
    write_file(os.path.join(b.home, "queue.db-shm"), b"made-up stale shm")
    return w


def later(secs, t=None):
    return stamp((t or time.time()) + secs)


def att(r, jid):
    return r.rows("SELECT * FROM attempts WHERE job=? ORDER BY n", (jid,))


def eff(r, jid):
    return r.rows("SELECT * FROM effects WHERE job=? ORDER BY n", (jid,))


def check_restored(b, w, t0, t1):
    """What every job became, the counters, the floors; t0..t1 the moment of the restore."""
    r = b.reader()
    j = lambda k: r.job(w[k])
    ok(j("t1")["state"] == "succeeded" and j("t1")["restored"] == 0 and j("t1")["told_at"], f"told succeeded podcast changed: {j('t1')}")
    ok(
        j("t2")["state"] == "failed" and j("t2")["restored"] == 1 and j("t2")["told_at"] and eff(r, w["t2"])[0]["state"] == "not_applied",
        f"told failed effect kind should stay failed with restored=1: {j('t2')} {eff(r, w['t2'])}",
    )
    ok(j("e1")["state"] == "succeeded" and j("e1")["restored"] == 1 and eff(r, w["e1"])[0]["state"] == "applied", f"the succeeded effect kind changed: {j('e1')} {eff(r, w['e1'])}")
    ok(j("q1")["state"] == "replaced" and j("q1")["replaced_by"] == w["q2"] and j("q1")["ended_at"], f"a waiting job behind a later one of its match key should be replaced: {j('q1')}")
    for k in ("q2", "n1", "merged"):
        age = text_time(j(k)["age_deadline"])
        ok(
            j(k)["state"] == "queued" and j(k)["retry_at"] is None and age is not None and t0 + 3599 <= age <= t1 + 3601 and j(k)["restored"] == 0,
            f"{k} should be queued with a fresh age of an hour: state {j(k)['state']} retry_at {j(k)['retry_at']} age {j(k)['age_deadline']}",
        )
    ok(j("r1")["state"] == "queued" and j("r1")["age_deadline"] is None and j("r1")["retry_at"] is None, "a counted attempt must never get a restored age deadline")
    ok(j("merged")["current_attempt"] == 3 and not att(r, w["merged"]), "merged job lost its stored attempt high-water")
    ok(j("untold")["told_at"] is None, "restore imported a newer told acknowledgement")
    ok(j("bare_effect")["restored"] == 1 and not eff(r, w["bare_effect"]), "effect kind without effects rows was not marked restored")
    ok([a["outcome"] for a in att(r, w["r1"])] == ["retryable"] and j("r1")["current_attempt"] == 1, f"the retry's attempt kept: {att(r, w['r1'])}")
    ok(
        [a["outcome"] for a in att(r, w["x1"])] == ["retryable", "retryable", "lost"] and j("x1")["state"] == "failed" and j("x1")["last_code"] == "lost" and j("x1")["ended_at"],
        f"exhausted phases should end failed lost: {j('x1')['state']} {j('x1')['last_code']} {[a['outcome'] for a in att(r, w['x1'])]}",
    )
    ok(j("c1")["state"] == "cancelled" and j("c1")["ended_at"] and att(r, w["c1"])[0]["outcome"] == "lost", f"a committed cancel should end cancelled: {j('c1')['state']}")
    for k in ("a1", "u1", "er"):
        ok(
            j(k)["state"] == "uncertain" and j(k)["restore_question"] == 1 and j(k)["restored"] == 1 and all(e["state"] in ("unknown", "applied", "not_applied") for e in eff(r, w[k])),
            f"{k}: an unfinished effect kind should be uncertain with the whole-job question and open effects unknown: {j(k)['state']} {j(k)['restore_question']} {eff(r, w[k])}",
        )
    ok(
        j("a1")["uncertain_deadline"] in (later(7 * 86400, t0), later(7 * 86400, t0 + 1), later(7 * 86400, t1)),
        f"the question should get seven days from the restore: {j('a1')['uncertain_deadline']} restore at {stamp(t0)}",
    )
    ok(
        all(a["outcome"] for a in att(r, w["er"])) and eff(r, w["er"])[0]["state"] == "unknown" and not r.rows("SELECT * FROM slots WHERE job=?", (w["er"],)),
        f"an effect attempt that ran is lost, its effect unknown, no slot: {att(r, w['er'])} {eff(r, w['er'])}",
    )
    ok(j("u1")["uncertain_deadline"] and text_time(j("u1")["uncertain_deadline"]) < t0 + 86400 + 5, f"an earlier deadline should be kept: {j('u1')['uncertain_deadline']}")
    ok(j("n1")["current_attempt"] == 5, f"the attempt high-water should take the moved folder a5: {j('n1')['current_attempt']}")
    ok(r.rows("SELECT * FROM slots") == [] and r.rows("SELECT * FROM news") == [], f"slots or news left: {r.rows('SELECT * FROM slots')} {len(r.rows('SELECT * FROM news'))}")
    ok(r.rows("SELECT * FROM attempts WHERE outcome IS NULL") == [], "an attempt without an outcome")
    ok(int(r.meta("order_no")) >= w["order_no"], f"order_no fell: {r.meta('order_no')} under {w['order_no']}")
    ok(
        int(r.meta("gap_seq")) >= w["news_top"] and r.value("SELECT seq FROM sqlite_sequence WHERE name='news'") >= w["news_top"],
        f"gap_seq {r.meta('gap_seq')} and the news sequence should be at least the discarded {w['news_top']}",
    )
    ok(r.meta("restore_pending") == "1", "snapshot reconciliation should be pending")
    ok(r.rows("SELECT * FROM meta WHERE key LIKE 'episode%'") == [], "episode protection was not cleared")
    ok(all(x["id"] not in w["late"] for x in r.rows("SELECT id FROM jobs")), "the admissions after the backup were replayed")
    r.close()


@row("K11")
def K11():
    """One restore end to end: every state of jobs becomes what section 10 says (told outcomes unchanged,
    restored effect kinds marked; unfinished work queued with a new age, cancelled on a committed
    cancel, failed lost when exhausted, replaced behind a waiting match; unfinished effect kinds
    uncertain with the whole-job question); attempts without an outcome lost; slots and news gone;
    the discarded counters floor order_no, gap_seq and the news sequence; the moved a5 folder floors
    the attempt number; the copy is marked without a -wal beside; the earlier files stay in aside."""
    with bench("K11") as b:
        w = restore_world(b)
        orig = inventory(os.path.join(b.home, "backups"))
        t0 = time.time()
        rc, validation_trace, err = strace(SERVICE + ["restore", f"backups/{BACKUP}"], b)
        t1 = time.time()
        ok(rc == 0, f"restore should end 0, got {rc}: {err[-300:]}")
        source = os.path.join(b.home, "backups", BACKUP)
        opened = [(n, a, rc) for n, a, rc in calls(validation_trace) if n == "openat" and f'"{source}"' in a]
        ok(opened and all("O_RDONLY" in a and not (rc or "").startswith("-") for _, a, rc in opened), "validation opened the backup read-write")
        ok(not any(n == "openat" and f'"{source}-' in a for n, a, _ in calls(validation_trace)), "validation looked for sidecars beside backup")
        ok(inventory(os.path.join(b.home, "backups")) == orig, "validation wrote beside or changed the backup")
        ok(
            not any(n == "openat" and re.search(r'queue\.db\.part-(wal|shm)"', a) and "O_CREAT" in a and rc and rc.isdecimal() for n, a, rc in calls(validation_trace)),
            "restore marked its part in WAL mode",
        )
        ok(any(p.name.startswith("aside-") for p in Path(b.home).iterdir()), "earlier files should be kept in one aside under queue home")
        entries = b.home_entries()
        ok(
            not os.path.exists(os.path.join(b.home, MARKER))
            and not os.path.exists(os.path.join(b.home, "queue.db.part"))
            and not os.path.exists(os.path.join(b.home, "queue.db-wal"))
            and not os.path.exists(os.path.join(b.home, "queue.db-shm")),
            f"marker, .part or sidecars left beside the restored file: {entries}",
        )
        asides = [n for n in entries if n.startswith("aside-")]
        ok(
            len(asides) == 1 and os.path.isfile(os.path.join(b.home, asides[0], "queue.db")) and os.path.isdir(os.path.join(b.home, asides[0], "work", w["n1"], "a5")),
            f"the earlier files should be kept in one aside folder: {entries}",
        )
        ok(mode(os.path.join(b.home, asides[0])) == "700", "aside folder is not private (0700)")
        check_restored(b, w, t0, t1)
        ok(mode(os.path.join(b.home, "queue.db")) == "600" and mode(os.path.join(b.home)) == "700", f"modes: {mode(os.path.join(b.home, 'queue.db'))} {mode(b.home)}")
        con = sqlite3.connect(file_uri(os.path.join(b.home, "queue.db"), immutable=True), uri=True)
        ok(con.execute("PRAGMA journal_mode").fetchone()[0] == "delete", "the restored file should be in rollback mode, marked without a -wal")
        con.close()
        s = start_ok(b, "K11 after restore")
        s.sigterm()
        # On the second restore the first aside still owns a5. A damaged current file
        # contributes no counters, but its directories still contribute attempt numbers.
        for name in ("queue.db-wal", "queue.db-shm"):
            Path(b.home, name).unlink(missing_ok=True)
        write_file(os.path.join(b.home, "queue.db"), b"corrupt fixture")
        write_file(os.path.join(b.home, "work", w["n1"], "a8", "order.json"), "{}")
        rc, _, err = restore(b, BACKUP)
        ok(rc == 0, f"second restore from damaged current DB refused: {err}")
        with contextlib.closing(b.reader()) as r:
            ok(r.job(w["n1"])["current_attempt"] == 8, "corrupt aside's folders did not raise attempt floor")
            ok(int(r.meta("order_no")) >= w["order_no"], "older readable aside did not floor order_no")
        ok(os.path.isdir(os.path.join(b.home, asides[0])), "restore deleted an earlier aside")
        return "every state became what section 10 says; counters floored from the aside; a5 floored the attempt number; marked without sidecars; earlier files in aside"


def sha(path):
    return hashlib.sha256(open(path, "rb").read()).hexdigest() if os.path.isfile(path) else None


def nothing_moved(b, before, what):
    ok(inventory(b.home, exclude={"queue.lock"}) == before, f"{what}: the folder changed although restore refused")


@row("K12")
def K12():
    """Restore refuses and moves nothing: while the service runs (the lock, exit 5) or the lock is held
    by hand; for a file that is no backup (truncated, text, a newer schema, a .part, a path out of
    backups/); while the manager lists a unit of the prefix alive; when the listing does not answer.
    A unit of the prefix that is inactive does not stop it."""
    import fcntl

    with bench("K12", sweep=300, check=3600) as b:
        restore_world(b)
        s = start_ok(b, "K12")
        time.sleep(1.0)  # what the start does by itself is done; restore must add nothing
        before = inventory(b.home, exclude={"queue.lock"})
        rc, out, err = restore(b, BACKUP)
        ok(rc == 5, f"restore under the running service should end 5 (the lock), got {rc}: {err[-200:]}")
        nothing_moved(b, before, "restore under the service")
        s.kill()
        before = inventory(b.home, exclude={"queue.lock"})
        with open(os.path.join(b.home, "queue.lock"), "a") as f:
            fcntl.flock(f, fcntl.LOCK_EX)
            rc, out, err = restore(b, BACKUP)
            ok(rc == 5, f"restore with the lock held should end 5, got {rc}: {err[-200:]}")
            nothing_moved(b, before, "restore with the lock held")
        folder = os.path.join(b.home, "backups")
        data = open(os.path.join(folder, BACKUP), "rb").read()
        bad = {"queue-20261219-000000.db": data[: len(data) // 2], "queue-20261218-000000.db": b"not a database at all\n" * 10}
        for name, blob in bad.items():
            write_file(os.path.join(folder, name), blob)
        write_file(os.path.join(folder, "queue-20261217-000000.db"), data)
        con = sqlite3.connect(os.path.join(folder, "queue-20261217-000000.db"))
        con.execute("PRAGMA user_version = 3")
        con.commit()
        con.close()
        before = inventory(b.home, exclude={"queue.lock"})
        for name in list(bad) + ["queue-20261217-000000.db"]:
            rc, out, err = restore(b, name)
            want = 3 if name not in bad else 1
            ok(rc == want, f"restore of {name} must exit {want}, got {rc}")
            nothing_moved(b, before, f"restore of {name}")
        for arg in ("backups/../queue.db", f"backups/{BACKUP}.part", f"/home/nobody/{BACKUP}", BACKUP):
            rc, out, err = restore(b, arg=arg)
            ok(rc == 2, f"restore of {arg} should refuse with 2, got {rc}")
            nothing_moved(b, before, f"restore of {arg}")
        name = f"{b.prefix}-q-{'0' * 32}-a1.service"
        directory = os.path.join(b.home, "work", "q-" + "0" * 32, "a1")
        alive = [dict(unit=name, active="active", sub="running", control_group="", directory=directory)]
        b.listing(alive)
        rc, out, err = restore(b, BACKUP)
        ok(rc == 1, f"restore with a unit of the prefix alive should refuse, got {rc}")
        nothing_moved(b, before, "restore with a unit alive")
        b.listing([dict(unit=name, active="activating", sub="start-pre", control_group="", directory=directory)])
        rc, out, err = restore(b, BACKUP)
        ok(rc == 1, f"restore with a unit of the prefix activating should refuse, got {rc}")
        nothing_moved(b, before, "restore with a unit activating")
        own_cgroup = next(l.split(":", 2)[2] for l in Path("/proc/self/cgroup").read_text().splitlines() if l.startswith("0::"))
        for state, cgroup in (("deactivating", ""), ("inactive", own_cgroup)):
            b.listing([dict(unit=name, active=state, control_group=cgroup, directory=directory)])
            rc, _, _ = restore(b, BACKUP)
            ok(rc == 1, f"restore must refuse unit {state} with cgroup={cgroup!r}")
            nothing_moved(b, before, f"restore with unit {state}")
        os.unlink(b.units)  # Both list and show now fail, not an empty answer.
        rc, out, err = restore(b, BACKUP)
        ok(rc == 1, f"restore with a listing that does not answer should refuse, got {rc}")
        nothing_moved(b, before, "restore without an answer from the manager")
        b.listing(
            [
                {"unit": f"{b.prefix}-q-{'0' * 32}-a1.service", "active": "inactive", "sub": "dead", "control_group": ""},
                {"unit": f"{b.prefix}-q-{'1' * 32}-a3.service", "active": "failed", "sub": "failed", "control_group": ""},
            ]
        )
        os.chmod(os.path.join(folder, BACKUP), 0o400)
        copies = inventory(folder)
        rc, out, err = restore(b, BACKUP)
        ok(rc == 0, f"restore with only inactive units of the prefix listed should go through, got {rc}: {err[-200:]}")
        ok(inventory(folder) == copies, "validation wrote beside or changed the backup")
        ok(not os.path.exists(os.path.join(b.home, MARKER)) and os.path.exists(os.path.join(b.home, "queue.db")), "the restore that went through left a marker or no file")
        legacy = "pre-migration-20261220-090000.db"
        with contextlib.closing(sqlite3.connect(os.path.join(folder, legacy), isolation_level=None)) as src:
            src.executescript("CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL); INSERT INTO meta VALUES('order_no','7'); PRAGMA user_version=1;")
        os.chmod(os.path.join(folder, legacy), 0o400)
        copies = inventory(folder)
        rc, _, err = restore(b, legacy)
        ok(rc == 0, f"restoring older schema refused: {err}")
        ok(inventory(folder) == copies, "validation wrote beside or changed the legacy backup")
        with contextlib.closing(b.reader()) as r:
            ok(
                r.value("PRAGMA user_version") == 2 and r.meta("restore_pending") == "1" and r.value("SELECT seq FROM sqlite_sequence WHERE name='news'") > 0,
                "older backup was not migrated and marked or missing sequence row was not inserted",
            )
        return "lock 5, invalid files 1, newer schema 3, invalid paths 2; active/deactivating/children/no answer refused; 0400 copies untouched; older schema migrated in part"


@row("K13")
def K13():
    """Restore refuses while a unit of the queue lives: a unit of the prefix started by hand with the
    shape the service gives, its worker asleep; nothing moves; once the unit has ended, restore goes
    through. Units of another prefix are never asked for. Needs the real manager."""
    with bench("K13", sweep=300, check=3600) as b:
        restore_world(b)
        d = b.door()
        jid = A.admit(d, "k13")
        b.close_door()
        order = {"job": jid, "attempt": 1, "kind": "podcast", "request": {"w": {"ran": b.ran, "sleep": 8}}, "title": "Made up", "revision": 1, "gpu": 0, "strict": False}
        start_unit(b, jid, order)
        ok(len(REAL_BENCH.starts(jid, 1)) == 1, "the worker did not start exactly once")
        before = inventory(b.home, exclude={"queue.lock"})
        for attempt in (1, 2):
            calls_before = len(REAL_BENCH.calls())
            rc, _, err = restore(b, BACKUP)
            ok(rc == 1, f"restore {attempt} while a unit of the queue lives should refuse, got {rc}: {err[-200:]}")
            nothing_moved(b, before, f"restore {attempt} with a unit alive")
            queries = REAL_BENCH.calls()[calls_before:]
            ok(any(c["prog"] == "systemctl" and c["args"][0] in ("list-units", "show") for c in queries), f"restore {attempt} did not ask the manager")
        check_unit(b, jid)
        wait_until(lambda: [x for x in REAL_BENCH.runs(jid, 1) if x["ev"] == "end"], 20, "the unit to end by itself")
        time.sleep(1.0)
        rc, out, err = restore(b, BACKUP)
        ok(rc == 0, f"restore after the unit ended should go through, got {rc}: {err[-200:]}")
        ok(not os.path.exists(os.path.join(b.home, MARKER)), "the marker stayed after a restore that went through")
        return "refused twice while the unit lived, nothing moved; went through after it ended"


def point_at(trace, i, target):
    cs = calls(trace, True)
    return cs[i][1], ordinals(cs)[i], target


def write_point(trace, i):
    cs = calls(trace, True)
    tid, call, args, _ = cs[i]
    path = next(p for p in re.findall(r"\d+<([^<>]+)>", args) if ".db.part" in p and "/backups/" in p or "/queue.db.part" in p)
    before = sum(t == tid and n == call and f"<{path}>" in a for t, n, a, _ in cs[:i])
    return call, before + 1, ".db.part" if "/backups/" in path else os.path.basename(path), path


def restore_order(trace, b):
    cs = calls(trace)
    home = b.home
    marker = os.path.join(home, MARKER)
    part = os.path.join(home, "queue.db.part")
    pub = publication(cs, "queue.db.part", "queue.db")
    ok(pub is not None, "restore never published the marked part")
    delmark = next((i for i, (n, a, rc) in enumerate(cs) if n in UNLINK and MARKER + '"' in a and rc == "0"), None)
    ok(delmark is not None, "restore never removed its marker")
    ok(pub < delmark and synced(cs[pub + 1 : delmark], home), "marker removed before durable database publication")
    ok(synced(cs[delmark + 1 :], home), "marker unlink was not followed by home fsync")
    moves = [i for i, (n, a, rc) in enumerate(cs) if n in MOVE and "/aside-" in a and rc == "0"]
    ok(moves and synced(cs[: min(moves)], marker), "marker not fsynced before aside moves")
    marker_sync = max(i for i in range(min(moves)) if synced(cs[i : i + 1], marker))
    ok(synced(cs[marker_sync + 1 : min(moves)], home), "marker not followed by home fsync before moves")
    aside = re.search(r'"([^\"]*/aside-[^/\"]+)', cs[moves[0]][1])
    ok(aside is not None, "no aside directory found in move trace")
    aside = aside[1] if os.path.isabs(aside[1]) else os.path.join(home, aside[1])
    created = [i for i, (n, a, rc) in enumerate(cs[:pub]) if n == "openat" and 'queue.db.part"' in a and "O_EXCL" in a and "O_CREAT" in a and rc and rc.isdecimal()]
    ok(created and max(moves) < created[0], "restore reused old part instead of moving it and creating with O_EXCL")
    ok(synced(cs[max(moves) + 1 : created[0]], home) and synced(cs[max(moves) + 1 : created[0]], aside), "aside moves were not followed by both directory fsyncs")
    writes = [i for i, (n, a, rc) in enumerate(cs[:pub]) if n in WRITE and f"<{part}>" in a and rc and rc.isdecimal()]
    ok(writes and synced(cs[max(writes) + 1 : pub], part), "marked part was not fsynced after its last write")
    # The directory entry of the part need not be durable before rename: the home
    # sync after publication is the one that must complete before marker removal.
    return pub, delmark


def restore_points(trace, b):
    cs = calls(trace)
    out, writes = [], []
    for i, (name, args, rc) in enumerate(cs):
        if rc is None or not rc.isdecimal():
            continue
        target = next((s for s in (MARKER, "queue.db.part", "/aside-", f"<{b.home}>") if s in args), None)
        if target and name in MOVE | SYNC | UNLINK | {"mkdir", "mkdirat"}:
            out.append(point_at(trace, i, target))
        elif target == "queue.db.part" and name in WRITE and not args.startswith(("1<", "2<")):
            writes.append(i)
    ok(writes, "dry restore traced no copy writes")
    return out + [write_point(trace, i) for i in sorted(pick_writes(writes))]


def restored_data(b):
    con = sqlite3.connect(file_uri(os.path.join(b.home, "queue.db"), immutable=True), uri=True)
    out = {"user_version": con.execute("PRAGMA user_version").fetchone()[0]}
    with contextlib.closing(con):
        for (table,) in con.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name"):
            cur = con.execute(f'SELECT * FROM "{table}" ORDER BY 1,2')
            names = [c[0] for c in cur.description]
            rows = cur.fetchall()
            if table in ("jobs", "attempts"):
                # Only times newly set by restore may differ. All backup times, and all
                # state transitions, are already checked by K11.
                if table == "jobs":
                    keys = {"age_deadline", "uncertain_deadline", "ended_at", "told_at"}
                else:
                    keys = {"recorded_at"}
                rows = [tuple("restore time" if k in keys and isinstance(v, str) else v for k, v in zip(names, r)) for r in rows]
            out[table] = rows
    return out


def preserve_originals(b, template):
    asides = [p for p in Path(b.home).glob("aside-*") if p.is_dir()]
    ok(asides and all(mode(p) == "700" for p in asides), "aside directory missing or not private")
    old = inventory(template)
    for rel, evidence in old.items():
        if rel == "work" or rel.startswith("work/") or rel in ("queue.db", "queue.db-wal", "queue.db-journal", "queue.db.part", "queue.db.part-journal", "queue.db.part-wal", "queue.db.part-shm"):
            # SQLite can update/rebuild -shm while reading displaced WAL; it is not evidence.
            ok(any(inventory(p).get(rel) == evidence for p in asides), f"original {rel} not preserved in aside")
    ok(inventory(os.path.join(b.home, "backups")) == inventory(os.path.join(template, "backups")), "validation wrote beside or changed the backup")
    ok(not any(n.startswith("queue.db") and n != "queue.db" for n in b.home_entries()), "scratch or sidecar left beside restored database")


@row("K14")
def K14():
    """A sudden end of restore at every rename, fsync and unlink and in the first, second, middle and
    last write of the copy: with the marker standing the service refuses the start and touches
    nothing; restore again ends 0; the end is the same as without the sudden end (the whole file and
    the folder); where the marker was already gone the service starts and the file is the same."""
    with bench("K14", sweep=300, check=3600) as b:
        restore_world(b)
        junk = {"queue.db.part": b"older, longer unfinished copy" * 8192, "queue.db.part-journal": b"old journal", "queue.db.part-shm": b"old shm", "queue.db.part-wal": b"old wal"}
        for name, content in junk.items():
            write_file(os.path.join(b.home, name), content)
        template = os.path.join(b.dir, "template")
        shutil.copytree(b.home, template)
        copy_world(template, b)
        rc, trace, err = strace(SERVICE + ["restore", f"backups/{BACKUP}"], b)
        ok(rc == 0, f"restore under strace should end 0, got {rc}: {err[-300:]}")
        pub, _ = restore_order(trace, b)
        reference = restored_data(b)
        ok(("restore_pending", "1") in reference["meta"], "dry restore did not mark the copy")
        preserve_originals(b, template)
        points = restore_points(trace, b)
        for point in points:
            copy_world(template, b)
            rc, trace, _ = strace(SERVICE + ["restore", f"backups/{BACKUP}"], b, inject=point)
            ok(rc in (137, -9) and hit(trace, point), f"restore crash point not hit: {point}")
            if os.path.exists(os.path.join(b.home, MARKER)):
                ok(mode(os.path.join(b.home, MARKER)) == "600", "restore marker is not private (0600)")
                start_refuses(b, f"after {point}")
                rc, _, err = restore(b, BACKUP)
                ok(rc == 0, f"restore did not resume after {point}: {err}")
                ok(restored_data(b) == reference, f"restored database differs after {point}")
                preserve_originals(b, template)
            else:
                current = os.path.join(b.home, "queue.db")
                ok(os.path.isfile(current), f"no database and no marker after {point}")
                if sha(current) != sha(os.path.join(template, "queue.db")):
                    ok(restored_data(b) == reference, f"unmarked database differs from dry restore after {point}")
                    preserve_originals(b, template)
                start_ok(b, f"unmarked after {point}").kill()
        return f"{len(points)} of {len(points)} restore crash points hit; marker blocks partial state; originals retained and marked database agrees"


@row("K15")
def K15():
    """A disk that is full while restore copies (a tmpfs with room for 40 KiB of the copy): restore
    ends with a code other than 0, the marker stands, the service refuses the start, the earlier file
    is whole in the aside folder; with room, restore again ends 0 and the end is the same."""
    with bench("K15", sweep=300, check=3600) as b:
        mount(b, 8192)
        restore_world(b)
        template = os.path.join(b.dir, "template")
        shutil.copytree(b.home, template)
        earlier = sha(os.path.join(b.home, "queue.db"))
        kb = resize(b, 40)
        rc, out, err = restore(b, BACKUP)
        ok(rc != 0, f"restore with no room for the copy should end with a code other than 0, got {rc}")
        ok(os.path.exists(os.path.join(b.home, MARKER)), "the marker does not stand after a restore that could not finish")
        asides = [n for n in b.home_entries() if n.startswith("aside-")]
        ok(len(asides) == 1 and sha(os.path.join(b.home, asides[0], "queue.db")) == earlier, f"the earlier file should be whole in the aside folder: {b.home_entries()}")
        start_refuses(b, "after a restore that could not finish")
        resize(b, 600)
        rc, out, err = restore(b, BACKUP)
        ok(rc == 0, f"restore again, with room, should end 0, got {rc}: {err[-300:]}")
        end = restored_data(b)
        preserve_originals(b, template)
        copy_world(template, b)
        rc, out, err = restore(b, BACKUP)
        ok(rc == 0, f"the restore without the full disk should end 0, got {rc}: {err[-300:]}")
        ok(restored_data(b) == end, "the end after the full disk differs from the end without it")
        return f"a tmpfs of {kb} KiB: restore could not copy, the earlier file stayed whole in aside, the start refused; with room the same end as without"


@row("K16")
def K16():
    """The start refuses a marker and touches nothing: on a folder that holds a marker alone (no
    database is made over it, no folder is made beside it) and on a half restored folder (the files
    moved aside, a .part, the marker); restore finishes it and the service starts."""
    with bench("K16", sweep=300, check=3600) as b:
        write_file(os.path.join(b.home, MARKER), b"restore in progress\n")
        before = b.home_entries()
        rc = start_refuses(b, "a start on a folder with the marker alone")
        ok(rc == 2, f"the start on a marker should end 2 (plan.md), got {rc}")
        ok([n for n in b.home_entries() if n != "queue.lock"] == before, "marker-only startup made more than the lock file")
        os.unlink(os.path.join(b.home, MARKER))
        restore_world(b)
        template = os.path.join(b.dir, "template")
        shutil.copytree(b.home, template)
        copy_world(template, b)
        rc, trace, err = strace(SERVICE + ["restore", f"backups/{BACKUP}"], b)
        ok(rc == 0, f"dry restore refused: {err}")
        pub, _ = restore_order(trace, b)
        reference = restored_data(b)
        point = point_at(trace, pub, "queue.db.part")
        copy_world(template, b)
        rc, trace, _ = strace(SERVICE + ["restore", f"backups/{BACKUP}"], b, inject=point)
        ok(rc in (137, -9) and hit(trace, point), "restore publication crash point not hit")
        ok(os.path.exists(os.path.join(b.home, MARKER)) and not os.path.exists(os.path.join(b.home, "queue.db")), "crash before publication did not leave a blocking marker")
        start_refuses(b, "a start on the half restored folder")
        rc, out, err = restore(b, BACKUP)
        ok(rc == 0, f"restore again should end 0, got {rc}: {err[-300:]}")
        ok(restored_data(b) == reference, "restored database differs from dry run")
        start_ok(b, "after the restore").kill()
        return "the start refused a marker alone (exit 2) and a half restored folder, touching nothing; restore finished and the service started"


@row("K17")
def K17():
    """After a restore nothing advances before the first snapshot (a POST and the stream get 503
    snapshot_required; the rows are the same); the snapshot raises gap_seq to latest_seq and clears
    the pending flag; a reader with an old cursor gets 410, one at gap_seq the stream; the next news
    has a sequence above the gap; a restored effect kind is refused a retry (409 retry_conflict), a
    restored podcast is retried (201)."""
    with bench("K17", sweep=300, check=3600) as b:
        w = restore_world(b)
        t0 = time.time()
        rc, out, err = restore(b, BACKUP)
        ok(rc == 0, f"restore should end 0, got {rc}")
        check_restored(b, w, t0, time.time())
        with contextlib.closing(write_db(b)) as db:
            db.execute("UPDATE jobs SET age_deadline=? WHERE id=?", (ago(60), w["merged"]))
        with contextlib.closing(b.reader()) as before:
            waiting_before = before.job(w["merged"])
        s = start_ok(b, "K17")
        c, r = s.client, b.reader()
        tables = lambda: {t: r.rows(f"SELECT * FROM {t} ORDER BY 1, 2") for t in ("jobs", "attempts", "effects", "slots", "news")}
        at_start = tables()
        time.sleep(1.0)
        ok(tables() == at_start, "a row changed after the restore before the first snapshot")
        ok(r.job(w["merged"]) == waiting_before, "a due job advanced while restore reconciliation was pending")
        gap, latest = int(r.meta("gap_seq")), r.value("SELECT seq FROM sqlite_sequence WHERE name='news'")
        st, obj, _ = A.admitted(c, "k17-new")
        ok(st == 503 and obj.get("error") == "snapshot_required", f"a POST before the snapshot should get 503 snapshot_required, got {st} {obj}")
        ok(news_head(c, gap) == 503, f"the stream before the snapshot should get 503, got {news_head(c, gap)}")
        cursor = max(200, latest + 20)
        st, obj, _ = A.snapshot(b, c, order_no=99, after=cursor)
        gap = cursor + 1
        ok(
            st == 200
            and obj.get("latest_seq") == gap
            and r.meta("restore_pending") in ("0", None)
            and int(r.meta("gap_seq")) == gap
            and r.value("SELECT seq FROM sqlite_sequence WHERE name='news'") >= gap
            and int(r.meta("order_no")) >= 100,
            "snapshot ignored the higher gateway cursor or order counter, or failed to clear pending",
        )
        ok(news_head(c, gap) == 200 and news_head(c, gap - 1) == 410 and news_head(c, gap + 100) == 410, "cursor window not enforced after restore reconciliation")
        ok(w["untold"] in {j["id"] for j in obj.get("jobs", [])}, "post-backup told acknowledgement hid the restored outcome")
        wait_until(lambda: r.job(w["merged"])["state"] == "expired", 6, "the due age deadline after the snapshot")
        st, obj, _ = c.call("POST", f"/v1/jobs/{w['q2']}/cancel", b"")
        ok(st == 200 and obj.get("state") == "cancelled", f"a restored queued job should be cancellable, got {st} {obj}")
        news = r.rows("SELECT seq FROM news")
        ok(news and all(x["seq"] > gap for x in news), "new news did not advance above restored gap")
        st, obj, _ = c.call("POST", f"/v1/jobs/{w['t2']}/retry", b"")
        ok(st == 409 and obj.get("error") == "retry_conflict", f"a retry of a restored effect kind should get 409 retry_conflict, got {st} {obj}")
        st, obj, _ = c.call("POST", f"/v1/jobs/{w['bare_effect']}/retry", b"")
        ok(st == 409 and obj.get("error") == "retry_conflict", f"retry accepted a restored effect kind without effects rows: {st} {obj}")
        st, obj, _ = c.call("POST", f"/v1/jobs/{w['x1']}/retry", b"")
        ok(st == 201 and obj.get("retry_of") == w["x1"] and obj.get("id"), f"a retry of a restored podcast should make a job, got {st} {obj}")
        st, obj, _ = c.call("GET", f"/v1/jobs/{w['a1']}")
        ok(st == 200 and obj.get("state") == "uncertain", f"inspect of a restored uncertain job should answer, got {st} {str(obj)[:120]}")
        r.close()
        s.sigterm()
        return f"nothing moved before snapshot; gateway raised order and gap ({gap}); 410 outside cursor window; effects cannot retry even without effects rows"


# ---- running ----


def detail(exc):
    if isinstance(exc, Fail):
        return str(exc)
    frame = traceback.extract_tb(exc.__traceback__)[-1]
    return f"{type(exc).__name__}: {exc} at {Path(frame.filename).name}:{frame.lineno}"


def run_row(name, room):
    run = A.CURRENT.run = A._RowRun(name)
    A.CURRENT.n = 0
    run.room = tempfile.mkdtemp(prefix="r-", dir=room)
    try:
        note = ROWS[name]()
        if not A.CURRENT.n or not note:
            raise Fail("nothing was checked")
        passed = True
    except Exception as exc:
        passed, note = False, detail(exc)
    finally:
        problems = run.cleanup()
    if problems:
        passed, note = False, f"cleanup: {'; '.join(problems)}; {note}"
    return passed, f"{note} ({A.CURRENT.n} checks)"


def reap_descendants():
    deadline = time.monotonic() + 5
    while True:
        try:
            while os.waitpid(-1, os.WNOHANG)[0]:
                pass
        except ChildProcessError:
            return
        kill_children(os.getpid())
        if time.monotonic() >= deadline:
            raise Fail("row descendants still running")
        time.sleep(0.03)


def real_bench(name, room):
    import running

    running.ROOM = room
    if len(SERVICE) != 1 or not os.path.samefile(running.helper_argv()[0], SERVICE[0]):
        raise Fail("real units require the built velody-queue as their exact helper")
    return running.Bench(name, memory_max="200M")


def watch_row(name, room):
    # Only the worker enters a mount namespace. Even after an abrupt exit the
    # supervisor sees plain directories, never busy mount points during cleanup.
    with tempfile.TemporaryFile(mode="w+", dir=room) as report:
        pid = os.fork()
        if pid == 0:
            with open(os.devnull, "rb") as null:
                os.dup2(null.fileno(), 0)
            try:
                if name in MOUNT_ROWS:
                    mount_namespace()
                result = run_row(name, room)
            except BaseException as exc:
                result = False, detail(exc)
            json.dump(result, report)
            report.flush()
            os._exit(0)
        fd = os.pidfd_open(pid)
        try:
            deadline = time.monotonic() + ROW_LIMIT
            while True:
                ready, _, _ = select.select([0, fd], [], [], max(0, deadline - time.monotonic()))
                if fd in ready:
                    _, status = os.waitpid(pid, 0)
                    report.seek(0)
                    if status:
                        return False, f"row process exited {os.waitstatus_to_exitcode(status)}: {report.read()[-500:]}"
                    return json.load(report)
                if 0 in ready or time.monotonic() >= deadline:
                    # Stop the row itself before draining the manager. An in-flight
                    # systemd client retains the shared gate until it finishes.
                    with contextlib.suppress(ProcessLookupError):
                        signal.pidfd_send_signal(fd, signal.SIGKILL)
                    return False, "judge interrupted" if 0 in ready else f"row timed out after {ROW_LIMIT} s"
        finally:
            os.close(fd)


def supervised(name):
    """One independent session and child subreaper per row. EOF on stdin
    includes the loss of the outer judge to SIGKILL. Never share a reaping
    scope across overlapping rows, including mount-namespace rows.
    """
    global REAL_BENCH
    os.umask(0o077)
    if ctypes.CDLL(None, use_errno=True).prctl(36, 1, 0, 0, 0):  # PR_SET_CHILD_SUBREAPER
        raise OSError(ctypes.get_errno(), "cannot set up descendant containment")
    room = tempfile.mkdtemp(prefix="vqr-run-" if name in REAL_ROWS else "vqk-", dir="/tmp")
    runtime = None
    try:
        if name in REAL_ROWS:
            import running

            root = os.path.join(running.XDG, os.path.basename(room))
            os.mkdir(root, 0o700)
            runtime = root
            REAL_BENCH = real_bench(name, room)
        passed, note = watch_row(name, room)
    except Exception as exc:
        passed, note = False, detail(exc)
    try:
        try:
            if REAL_BENCH is not None:
                # Close the gate and wait out even a launch whose caller was
                # interrupted between registration and the manager's reply.
                # If drain cannot prove absence, retain its registrations.
                REAL_BENCH.drain()
        finally:
            reap_descendants()
        try:
            if REAL_BENCH is not None:
                REAL_BENCH.calls()  # includes any refusal during teardown
                for event in REAL_BENCH.runs():
                    if event["ev"] in ("start", "grand_start") and running.worker_alive(event):
                        raise Fail(f"worker of {event['job']} still alive")
                if os.listdir(REAL_BENCH.fakehome):
                    raise Fail("a helper wrote under HOME instead of VELODY_QUEUE_HOME")
        finally:
            if runtime is not None:
                shutil.rmtree(runtime)
            shutil.rmtree(room)
    except Exception as exc:
        return False, f"cleanup: {detail(exc)}; {note}"
    return passed, note


def run_supervisor(name):
    started = time.monotonic()
    cmd = [sys.executable, "-I", "-B", str(SUITE), "--supervise", name]
    try:
        if INTERRUPTED:
            return False, f"interrupted by signal {INTERRUPTED}"
        with tempfile.TemporaryFile(mode="w+", errors="replace") as output:
            p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=output, stderr=subprocess.STDOUT, start_new_session=True)
            try:
                while not INTERRUPTED and time.monotonic() < started + ROW_LIMIT + 90:
                    try:
                        p.wait(timeout=0.2)
                        break
                    except subprocess.TimeoutExpired:
                        continue
                else:
                    if not INTERRUPTED:
                        raise Fail("row supervisor timed out")
            finally:
                p.stdin.close()
                p.wait(timeout=90)
            output.seek(0)
            text = output.read()
        if p.returncode:
            return False, f"row supervisor exited {p.returncode}: {text[-500:]}"
        passed, note = json.loads(text)
        if INTERRUPTED:
            return False, f"interrupted by signal {INTERRUPTED}; {note}"
        return passed is True, f"{note} ({time.monotonic() - started:.1f} s)"
    except Exception as exc:
        return False, detail(exc)


def interrupt(signum, _frame):
    global INTERRUPTED
    INTERRUPTED = signum


def main(argv):
    wanted = argv or list(ROWS)
    error = None
    if len(wanted) != len(set(wanted)) or any(name not in ROWS for name in wanted):
        error = "expected distinct row IDs K01 through K17"
    elif not SERVICE or not A.DRIVE or any(not os.path.isabs(cmd[0]) or not os.path.isfile(cmd[0]) or not os.access(cmd[0], os.X_OK) for cmd in (SERVICE, A.DRIVE)):
        error = "QUEUE_BIN and STORE_DRIVE must name absolute built executables"
    if error:
        results = [(False, error)] * len(wanted)
    else:
        for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            signal.signal(sig, interrupt)
        with concurrent.futures.ThreadPoolExecutor(min(8, len(wanted))) as pool:
            results = list(pool.map(run_supervisor, wanted))
    failed = 0
    for name, (passed, note) in zip(wanted, results, strict=True):
        failed += not passed
        line = f"{'PASS' if passed else 'FAIL'} {name}: {note}"
        print("".join(ch if ch.isprintable() else " " for ch in line), flush=True)
    print(f"{failed} failed, {len(wanted) - failed} passed, 0 skipped", flush=True)
    return 128 + INTERRUPTED if INTERRUPTED else int(bool(failed))


def launch_proof():
    """Exercise the real hand-launch/registration/drain path, replacing only
    its final manager transport. Never contact the user's bus for this proof.
    """
    with tempfile.TemporaryDirectory(prefix="vqr-run-", dir="/tmp") as room:
        directory = os.path.join(room, "vqr-" + secrets.token_hex(6))
        os.mkdir(directory, 0o700)
        helper = os.path.join(room, "velody-queue")
        calls = []

        class ProofManager(Manager):
            XDG = room
            live = False
            description = None

            def _exec(self, program, args, fd=None):
                args = list(args)
                calls.append(args)
                out = ""
                if program == "/usr/bin/systemd-run":
                    # The record must already be durable enough for the separate
                    # owner to find, before a manager could accept this unit.
                    record = json.loads(Path(self.registry, unit).read_text())
                    self.description = record["description"]
                    ok(fd is not None and not self.live and record["folder"] == folder, "launch was not registered")
                    opts = ["--collect", "--quiet", "--unit=" + unit, "--working-directory=" + folder, "--description=" + self.description]
                    for prop in (
                        "PrivateNetwork=yes",
                        "UMask=0077",
                        "RuntimeMaxSec=60",
                        "TimeoutStopSec=8",
                        "KillMode=control-group",
                        "StandardOutput=null",
                        "StandardError=null",
                        "MemoryMax=200M",
                        "MemorySwapMax=0",
                        "LimitCORE=0",
                        f"ExecStartPre={helper} claim {folder}",
                        f"ExecStopPost={helper} exit-record {folder}",
                    ):
                        opts.extend(("-p", prop))
                    env = dict(
                        TMPDIR=folder,
                        PATH=self.tools,
                        XDG_RUNTIME_DIR=self.xdg,
                        VELODY_QUEUE_RUNTIME_DIR=self.runtime,
                        VELODY_QUEUE_TEST_CONFIG=self.config,
                        VELODY_QUEUE_HOME=self.home,
                        VELODY_QUEUE_UNIT_PREFIX=self.prefix,
                        HOME=self.fakehome,
                    )
                    opts.extend(f"--setenv={k}={v}" for k, v in env.items())
                    ok(args == [*opts, "--", self.PYTHON, "-I", worker, folder], f"unsafe managed worker command: {args}")
                    self.live = True
                elif args[0] == "list-units" and args[-1] == self.prefix + "-*":
                    out = json.dumps([{"unit": unit}] if self.live else [])
                elif args[0] == "show" and args[-1] == unit and self.live:
                    out = f"Id={unit}\nLoadState=loaded\nTransient=yes\nDescription={self.description}\nWorkingDirectory={folder}\n"
                elif args == ["stop", unit] and self.live:
                    self.live = False
                else:
                    raise Fail(f"unapproved manager call: {args}")
                return subprocess.CompletedProcess(args, 0, out, "")

        peer = ProofManager(directory)
        os.mkdir(os.path.dirname(peer.xdg), 0o700)
        unit = f"{peer.prefix}-q-{'0' * 32}-a1.service"
        folder = os.path.join(peer.home, "work", "q-" + "0" * 32, "a1")
        worker = os.path.join(peer.workers, "podcast.py")
        peer.install(Path(SUITE.parent, "helpers", "manager.py").read_bytes(), helper, True, {"memory_max": "200M", "times": {}})
        os.makedirs(folder, mode=0o700)
        write_file(os.path.join(peer.workers, "qworker.py"), "")
        os.symlink("qworker.py", worker)
        peer.start_worker(unit, folder, "podcast", 8)
        ok(peer.live, "the exact hand-launch was not forwarded")
        peer.drain()
        ok(not peer.live and calls.count(["stop", unit]) == 1, "the owned launch was not drained")


def manager_proof():
    launch_proof()
    with tempfile.TemporaryDirectory(prefix="q10-manager-proof-") as d:
        prefix = "vqt-k05-0123456789ab"
        home = os.path.join(d, "home")
        os.mkdir(home, 0o700)
        exe = os.path.join(d, "manager")
        unit = prefix + "-q-" + "0" * 32 + "-a1.service"
        foreign = "vqt-k13-111111111111-q-" + "1" * 32 + "-a1.service"
        write_file(
            exe,
            f"#!{sys.executable} -IB\n"
            + """
import json, pathlib, sys
root = pathlib.Path(__file__).parent
args = sys.argv[1:]
with (root / 'forwarded').open('a') as f:
    f.write(json.dumps(args) + '\\n')
if args[1] == 'list-units':
    print((root / 'live').read_text())
elif args[1] == 'stop':
    (root / 'live').write_text('[]')
""",
            0o700,
        )
        write_file(os.path.join(d, "live"), json.dumps([{"unit": unit, "active": "active"}]))
        wrappers(d, prefix, (unit.removesuffix(".service"),), exe)
        env = {"PATH": os.path.join(d, "bin"), "HOME": home, "XDG_RUNTIME_DIR": d}

        def call(prog, *args):
            return subprocess.run([prog, "--user", *args], capture_output=True, text=True, env=env, cwd=d, timeout=5)

        wd = os.path.join(d, "work")
        os.mkdir(wd)
        trials = [
            ("systemctl", ["list-units", "--output=json"], 0),
            ("systemctl", ["show", "-p", "ActiveState,ControlGroup", prefix + "-*"], 0),
            ("systemctl", ["show", unit], 0),
            ("systemctl", ["stop", unit.replace("-a1.", "-a2.")], 2),
            ("systemctl", ["show"], 2),
            ("systemctl", ["stop", unit, foreign], 2),
            ("systemctl", ["kill", prefix + "-*"], 2),
            ("systemctl", ["list-units", "*"], 2),
            ("systemctl", ["show", unit, "--machine=outside"], 2),
            ("systemd-run", ["--unit", unit, "--working-directory", wd, "/bin/true"], 2),
            ("systemd-run", ["--unit=" + foreign, "--working-directory", wd, "/bin/true"], 2),
            ("systemd-run", ["--unit=" + unit, "--unit=" + foreign, "/bin/true"], 2),
            ("systemd-run", ["--unit=" + unit, "--timer-property=OnActiveSec=1", "/bin/true"], 2),
        ]
        for prog, args, expected in trials:
            r = call(prog, *args)
            if r.returncode != expected:
                raise RuntimeError((prog, args, expected, r.returncode, r.stderr))
        for index, args in enumerate((("list-units", "--all", "--output=json"), ("stop", unit), ("list-units", "--all", "--output=json"))):
            r = call("systemctl", *args)
            if r.returncode or (args[0] == "list-units" and bool(json.loads(r.stdout)) != (index == 0)):
                raise RuntimeError((args, r.returncode, r.stdout, r.stderr))
        got = [json.loads(l) for l in Path(d, "forwarded").read_text().splitlines()]
        refused = [e for e in manager_events(d) if "refused" in e]
        if len(got) != 6 or len(refused) != 10 or got[0][-1] != prefix + "-*" or got[4] != ["--user", "stop", unit] or Path(d, "live").read_text() != "[]":
            raise RuntimeError((got, refused))
        print("manager proof: isolated registered launch; 3 allowed, 10 refused before forwarding; owned unit stopped; no unit left")
    return 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--manager-proof"]:
        sys.exit(manager_proof())
    if len(sys.argv) == 3 and sys.argv[1] == "--supervise" and sys.argv[2] in ROWS:
        print(json.dumps(supervised(sys.argv[2])))
    else:
        sys.exit(main(sys.argv[1:]))
