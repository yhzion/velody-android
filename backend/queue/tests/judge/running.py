#!/usr/bin/env python3
"""Black-box judge of running jobs through velody-queue and store-drive.

    QUEUE_BIN=<velody-queue> STORE_DRIVE=<store-drive> python3 running.py [row name ...]

Each row uses a fresh folder and a systemd unit prefix of its own, and prints one PASS or FAIL line.
Standard library only.
"""

import atexit
import calendar
import concurrent.futures
import contextlib
import ctypes
import fcntl
import glob
import hashlib
import hmac
import http.client
import json
import math
import os
import random
import re
import runpy
import secrets
import shlex
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import traceback
from pathlib import Path

HERE = Path(__file__).resolve().parent
MANAGER = HERE / "helpers" / "manager.py"
Manager = runpy.run_path(str(MANAGER))["Manager"]  # The runner uses -I: no imports from the working directory.
SERVICE = shlex.split(os.environ["QUEUE_BIN"])
XDG = Manager.XDG
BOOT = open("/proc/sys/kernel/random/boot_id").read().strip()
PAYLOAD = b'{"made": "up"}\n'
HASH = hashlib.sha256(PAYLOAD).hexdigest()
RESULT = {"id": "velody-pod-" + "0" * 32, "title": "Made up", "artist": "made up", "duration_ms": 12345, "topics": ["made up"]}
EXIT_OK = {"result": "success", "code": "exited", "status": "0"}
TIMES = {"settle_every": 0.25, "launch_limit": 4.0, "stop_escalate": 2.0, "runtime_max": 60, "timeout_stop": 1, "stray_every": 1.0, "disk_recheck": 1.0}
ROOM = WATCHER = None
BENCHES = []
_Count = [0]
_Drives = [0]  # every Drive keeps its own log: nothing is overwritten
PRIV = "zk" + secrets.token_hex(4)  # private text of the run: a title and a request
# §5, by case, not by whether some other part of the same row restarted.
RESTARTS = {7, 8, 9, 10, 11, 12, 24, 25, 38, 40, 41, 42, 43, 44, 49, 61}


class Fail(Exception):
    pass


def ok(cond, msg):
    if not cond:
        raise Fail(msg)


def stamp(t=None):
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(t or time.time()))


def text_time(s):
    try:
        return calendar.timegm(time.strptime(s, "%Y-%m-%dT%H:%M:%SZ"))
    except (TypeError, ValueError) as _:
        return None


def wait_until(cond, timeout, what, step=0.05):
    """Poll until cond() is true; a Fail names what was waited for."""
    end = time.monotonic() + timeout
    while True:
        v = cond()
        if v:
            return v
        if time.monotonic() > end:
            raise Fail(f"waited {timeout:.0f} s for {what}")
        time.sleep(step)


def worker_alive(event):
    """Observation only. A reused PID is not evidence of a surviving worker."""
    try:
        with open(f"/proc/{int(event['pid'])}/stat") as stat:
            return stat.read().rsplit(")", 1)[1].split()[19] == event["born"]
    except (FileNotFoundError, ProcessLookupError) as _:
        return False


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


# ---- the test worker, written into every row's folder ----

WORKER = r'''#!/usr/bin/python3
"""Test worker of the running judge. Its only argument is the attempt folder; its parameters are
order.json's request.w. It writes down that it ran, in the file w.ran, opened with O_APPEND. The
text of a strict result is made from the job id (strict_text of accept.py): it is in no request."""
import hashlib
import json
import os
import signal
import sys
import time
folder = sys.argv[1]
order = json.load(open(os.path.join(folder, "order.json")))
w = order.get("request", {}).get("w", {})
inv = os.environ.get("INVOCATION_ID")
LOG = w.get("ran")
def log(ev, **more):
    if not LOG: return
    with open("/proc/self/stat") as stat: born = stat.read().rsplit(")", 1)[1].split()[19]
    line = json.dumps(dict(ev=ev, job=order["job"], n=order["attempt"], inv=inv, t=time.time(), pid=os.getpid(), born=born, sid=os.getsid(0), **more))
    fd = os.open(LOG, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600); os.write(fd, (line + "\n").encode()); os.close(fd)
def term(signum, frame):
    log("term"); signal.signal(signal.SIGTERM, signal.SIG_DFL); signal.raise_signal(signal.SIGTERM)
def strict_text(j): return "res-" + hashlib.sha256(("running-strict-" + j).encode()).hexdigest()[:12]
signal.signal(signal.SIGTERM, signal.SIG_IGN if w.get("ignore_term") else term)
try:
    with open(os.path.join(folder, "claim")) as f: claim = f.read().strip()
except OSError:
    claim = None
more = {"claim_at_start": claim, "argv": sys.argv[1:], "cwd": os.getcwd(), "tmpdir": os.environ.get("TMPDIR"),
        "home": os.environ.get("HOME"), "path": os.environ.get("PATH"),
        "cuda": os.environ.get("CUDA_VISIBLE_DEVICES"), "payload_dir": order.get("payload_dir"), "result_dir": order.get("result_dir")}
if w.get("priv"): more["env_leak"] = any(w["priv"] in v for v in os.environ.values())
if order.get("effect"):
    try:
        with open(order["effect"]["payload_path"], "rb") as f: more["payload_ok"] = hashlib.sha256(f.read()).hexdigest() == order["effect"]["payload_hash"]
    except OSError:
        more["payload_ok"] = False
    more["effect"] = order["effect"]
log("start", **more)
if w.get("grand"):
    if os.fork() == 0:
        os.setsid()
        if w.get("grand_ignore_term"): signal.signal(signal.SIGTERM, signal.SIG_IGN)
        log("grand_start"); time.sleep(float(w["grand"])); log("grand_end"); os._exit(0)
if w.get("eat_mb"):
    a = bytearray()
    try:
        while len(a) < int(w["eat_mb"]) << 20: a += b"x" * (1 << 20)
    except MemoryError: pass
if w.get("release_lock"):
    # The judge releases the lock after its observations; the unit's RuntimeMaxSec bounds the wait.
    import fcntl
    with open(w["release_lock"]) as gate: fcntl.flock(gate, fcntl.LOCK_SH)
else:
    time.sleep(float(w.get("sleep", 0.05)))
if w.get("abort"): log("abort"); os.abort()
def publish(name, obj):
    part = os.path.join(folder, name + ".part")
    with open(part, "w") as f: json.dump(obj, f); f.flush(); os.fsync(f.fileno())
    os.rename(part, os.path.join(folder, name))
if w.get("result") is not None:
    if order.get("strict"):
        publish("result.json", {"location": "tmpfs"})
        with open(os.path.join(order["result_dir"], "result.txt"), "w") as f: f.write(strict_text(order["job"]))
    else:
        publish("result.json", w["result"])
if w.get("failure"): publish("failure.json", {"code": w["failure"]})
if w.get("proposal") and not order.get("effect"):
    pdir = order.get("payload_dir") or folder; os.makedirs(pdir, exist_ok=True); effects = []
    for e in w["proposal"]:
        data = e["payload"].encode() if isinstance(e.get("payload"), str) else json.dumps(e.get("payload", {"made": "up"})).encode()
        with open(os.path.join(pdir, "effect-%d.json" % e["n"]), "wb") as f: f.write(data)
        effects.append({"n": e["n"], "payload_hash": hashlib.sha256(data).hexdigest(), "receiver": e.get("receiver", "file_task"), "keyed": e.get("keyed", True)})
    publish("proposal.json", {"effects": effects})
if w.get("receipt") and (w.get("receipt_at") is None or order["attempt"] == w["receipt_at"]): publish("receipt.json", dict(w["receipt"], n=(order.get("effect") or {}).get("n")))
code = int(w.get("exit", 0))
if w.get("exit_at") is not None and order["attempt"] != w["exit_at"]: code = 0
log("end", exit=code)
sys.exit(code)
'''

# Arm the direct child itself, before exec. Do not use preexec_fn from threads.
# PR_SET_PDEATHSIG closes the crash window even for the HTTP service (no stdin
# to close); check for death before prctl too. No saved PID is ever signalled.
CHILD = r"""
import ctypes, os, signal, sys
if ctypes.CDLL(None).prctl(1, signal.SIGKILL, 0, 0, 0) or os.getppid() != int(sys.argv[1]):
    sys.exit(1)
os.execv(sys.argv[2], sys.argv[2:])
"""


def child_argv(args):
    ok(os.path.isabs(args[0]), "expected an absolute path to a built queue program")
    return [sys.executable, "-I", "-B", "-S", "-c", CHILD, str(os.getpid()), *args]


def drive_argv(folder, run=False):
    return shlex.split(os.environ["STORE_DRIVE"]) + [folder] + (["--run"] if run else [])


def helper_argv():
    """The helpers of a unit: the velody-queue beside the running one (9.1)."""
    return [str(Path(SERVICE[0]).resolve().with_name("velody-queue"))]


def service_argv():
    return SERVICE


class Reader:
    """The harness's own read of the database file (WAL lets it read beside the service)."""

    def __init__(self, home):
        self.con = sqlite3.connect(os.path.join(home, "queue.db"), timeout=10, isolation_level=None)
        self.con.row_factory = sqlite3.Row

    def rows(self, sql, args=()):
        return [dict(r) for r in self.con.execute(sql, args).fetchall()]

    def one(self, sql, args=()):
        r = self.con.execute(sql, args).fetchone()
        return dict(r) if r else None

    def value(self, sql, args=()):
        r = self.con.execute(sql, args).fetchone()
        return r[0] if r else None

    def job(self, jid):
        return self.one("SELECT * FROM jobs WHERE id=?", (jid,))

    def state(self, jid):
        return self.value("SELECT state FROM jobs WHERE id=?", (jid,))

    def attempts(self, jid):
        return self.rows("SELECT * FROM attempts WHERE job=? ORDER BY n", (jid,))

    def effects(self, jid):
        return self.rows("SELECT * FROM effects WHERE job=? ORDER BY n", (jid,))

    def slots(self):
        return self.rows("SELECT * FROM slots ORDER BY resource")

    def news(self, jid):
        return [r["state"] for r in self.rows("SELECT state FROM news WHERE job=? ORDER BY seq", (jid,))]

    def terminal_news(self, jid):
        return [
            r["state"]
            for r in self.rows("SELECT state FROM news WHERE job=? AND state IN ('succeeded','failed','cancelled','declined','unanswered','expired','replaced','unknown') ORDER BY seq", (jid,))
        ]

    def whole(self):
        return {t: self.rows(f"SELECT * FROM {t} ORDER BY 1") for t in ("jobs", "attempts", "effects", "slots", "news", "stray_limits")}

    def run_sql(self, sql, args=()):
        self.con.execute(sql, args)

    def close(self):
        self.con.close()


def kill_child(proc):
    # Popen owns this direct child. Neither logs nor manager PIDs are signal targets.
    ok(proc.poll() is None, f"expected a live child for SIGKILL, already exited {proc.returncode}")
    proc.kill()
    rc = proc.wait(timeout=10)
    ok(rc == -signal.SIGKILL, f"expected SIGKILL exit {-signal.SIGKILL}, got {rc}")


class Drive:
    """One store-drive on one folder (with --run: the service). The first line answers the open."""

    def __init__(self, bench, run=False, tag="drive", extra=None, *, defer_ready=False):
        self.bench, self.run, self.lines, self.pos = bench, run, [], 0
        self.lock, self.changed = threading.Lock(), threading.Event()
        _Drives[0] += 1
        self.log = open(os.path.join(bench.dir, tag + str(_Drives[0]) + ".log"), "wb")
        self.proc = bench.spawn(
            drive_argv(bench.home, run), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log, text=True, bufsize=1, env=dict(bench.env(), **(extra or {})), cwd=bench.dir
        )
        threading.Thread(target=self._read, daemon=True).start()
        if not defer_ready:
            self.await_ready()

    def await_ready(self):
        # Recovery may run before the ready line; race probes must observe
        # those first queries while they are still held in the wrapper.
        self.opened = self.next_line(30)
        ok(isinstance(self.opened, dict) and self.opened.get("opened") == "ready", f"expected the first line to say opened ready, got {self.opened}; log: {self.tail()}")

    def _read(self):
        for line in self.proc.stdout:
            with self.lock:
                self.lines.append(line)
            self.changed.set()

    def tail(self, n=500):
        self.log.flush()
        try:
            return open(self.log.name, errors="replace").read()[-n:] or "(empty log)"
        except OSError:
            return "(no log)"

    def next_line(self, timeout):
        end = time.monotonic() + timeout
        while self.pos >= len(self.lines):
            if self.proc.poll() is not None and self.pos >= len(self.lines):
                ok(False, f"store-drive ended (code {self.proc.returncode}) before answering; log: {self.tail()}")
            if time.monotonic() > end:
                ok(False, f"no answer within {timeout:.0f}s; log: {self.tail()}")
            self.changed.wait(0.05)
        with self.lock:
            line = self.lines[self.pos]
        self.pos += 1
        try:
            return json.loads(line)
        except ValueError:
            ok(False, f"store-drive printed a line that is not JSON: {line[:200]!r}; log: {self.tail()}")

    def cmd(self, timeout=60, **obj):
        self.proc.stdin.write(json.dumps(obj) + "\n")
        self.proc.stdin.flush()
        return self.next_line(timeout)

    def kill(self):
        kill_child(self.proc)

    def sigterm(self, bound=10):
        self.proc.send_signal(signal.SIGTERM)
        t0 = time.monotonic()
        try:
            rc = self.proc.wait(timeout=bound + 2)
        except subprocess.TimeoutExpired:
            self.kill()
            rc = None
        return rc, time.monotonic() - t0

    def close(self):
        check_zombies(self.proc.pid)
        if self.proc.poll() is None:
            try:
                self.proc.stdin.close()
                self.proc.wait(timeout=15)
            except Exception:
                pass
        if self.proc.poll() is None:
            self.kill()
        self.log.close()
        return self.proc.returncode


class Service:
    """The real service binary (QUEUE_BIN or the built one): no door, a port, SIGTERM to end."""

    def __init__(self, bench, tag="service", extra=None):
        self.bench, self.port = bench, free_port()
        self.log = open(os.path.join(bench.dir, tag + ".log"), "wb")
        self.proc = bench.spawn(service_argv(), stdout=self.log, stderr=subprocess.STDOUT, env=bench.env(port=self.port, extra=extra), cwd=bench.dir)

    def tail(self, n=500):
        self.log.flush()
        try:
            return open(self.log.name, errors="replace").read()[-n:] or "(empty log)"
        except OSError:
            return "(no log)"

    def sigterm(self, bound=10):
        self.proc.send_signal(signal.SIGTERM)
        t0 = time.monotonic()
        try:
            rc = self.proc.wait(timeout=bound + 2)
        except subprocess.TimeoutExpired:
            self.kill()
            rc = None
        return rc, time.monotonic() - t0

    def kill(self):
        kill_child(self.proc)

    def close(self):
        check_zombies(self.proc.pid)
        if self.proc.poll() is None:
            self.sigterm()
        self.log.close()


def write_file(path, data, mode=0o600):
    os.makedirs(os.path.dirname(path), 0o700, exist_ok=True)
    with open(path, "wb") as f:
        f.write(data if isinstance(data, bytes) else json.dumps(data).encode())
    os.chmod(path, mode)


class Bench(Manager):
    """One row's world: a fresh folder under /tmp, a home, workers and wrappers of its own, a unit
    prefix of its own, the file the workers append to, the log of every call to systemd."""

    def __init__(self, row, times=None, helper_faults=None, test=True, memory_max="200M", extra_times=None):
        _Count[0] += 1
        self.row, self.test = row, test
        directory = os.path.join(ROOM, "vqr-" + secrets.token_hex(6))
        os.mkdir(directory, 0o700)
        super().__init__(directory)
        self.children, self.monitors = [], []
        BENCHES.append(self)
        self.sockpath = os.path.join(self.runtime, "disk-full.sock")
        ok(len(os.fsencode(self.sockpath)) < 108, "runtime socket path too long")
        cfg = {"worker_dir": self.workers, "python": self.PYTHON, "memory_max": memory_max, "times": dict(TIMES, **(extra_times or {})), "helper_faults": helper_faults or {}}
        if times:
            cfg["times"].update(times)
        self.install(MANAGER.read_bytes(), helper_argv()[0], test, cfg)
        self.ran = os.path.join(self.dir, "ran.log")
        self.kinds = set()
        write_file(os.path.join(self.workers, "qworker.py"), WORKER.encode())
        for f in (self.ran, self.sdlog, self.sdresults):
            open(f, "wb").close()
        self.set_faults([])
        write_file(self.config, cfg)
        self._match = 0

    def spawn(self, args, **kwargs):
        child = subprocess.Popen(child_argv(args), **kwargs)
        self.children.append(child)  # Before any readiness check that could fail.
        return child

    def monitor(self, target, stop):
        thread = threading.Thread(target=target, daemon=True)
        thread.start()
        self.monitors.append((thread, stop))
        return thread

    def reap(self):
        for _, stop in self.monitors:
            stop.set()
        for child in self.children:
            if child.poll() is None:
                child.kill()
            child.wait()
        self.children.clear()
        for thread, _ in self.monitors:
            thread.join(timeout=31)  # One last bounded manager read may still be in flight.
            ok(not thread.is_alive(), "row monitor still running")
        self.monitors.clear()

    def kind(self, name):
        """A worker file per kind: every kind runs the same test worker."""
        if name not in self.kinds:
            os.symlink("qworker.py", os.path.join(self.workers, name + ".py"))
            self.kinds.add(name)
        return name

    def env(self, port=None, extra=None):
        e = dict(
            LC_ALL="C.UTF-8",
            HOME=self.fakehome,
            XDG_RUNTIME_DIR=self.xdg,
            VELODY_QUEUE_HOME=self.home,
            VELODY_QUEUE_UNIT_PREFIX=self.prefix,
            PATH=self.bin,
            VELODY_QUEUE_WORKER_DIR=self.workers,
        )
        if self.test:
            e["VELODY_QUEUE_TEST_CONFIG"] = self.config
        if port:
            e["VELODY_QUEUE_PORT"] = str(port)
        e.update(extra or {})
        return e

    def set_faults(self, rules):
        """Change rules and counts under the wrappers' one stable lock."""
        with open(self.faults + ".lock", "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.batch = secrets.token_hex(8)
            write_file(self.faults, {"rules": rules, "batch": self.batch})
            write_file(self.faults + ".used", {})

    def set_helper_faults(self, faults):
        cfg = json.load(open(self.config))
        cfg["helper_faults"] = faults
        write_file(self.config, cfg)

    def order(self, kind, w, gpu=0, match=None, replaces=(), title="Made up"):
        """An order of the door: the worker's parameters ride in request.w (parameters only)."""
        self._match += 1
        return {
            "kind": self.kind(kind),
            "request": {"w": dict(ran=self.ran, **w)},
            "title": title,
            "device": "demo-phone",
            "gpu": gpu,
            "match_key": match or f"m-{self.row}-{self._match}",
            "replaces": list(replaces),
        }

    def unit(self, jid, n):
        return f"{self.prefix}-{jid}-a{n}"

    def folder(self, jid, n):
        return os.path.join(self.home, "work", jid, f"a{n}")

    def calls(self, strict=True):
        """Every call the service made to systemd, in order. A call the wrapper refused, because it named
        no unit or one not of the run's, fails the row here (strict); with strict False it is returned."""
        out = []
        with open(self.sdlog, errors="replace") as f:
            for line in f:
                try:
                    c = json.loads(line)
                except ValueError:
                    continue
                c["args"] = c["args"][1:] if c["args"][:1] == ["--user"] else c["args"]  # the verb first
                out.append(c)
        if strict:
            bad = [c for c in out if c.get("refused")]
            ok(not bad, "the service asked systemd for what is not the run's; the wrapper passed nothing on: " + "; ".join(f"{c['prog']} {' '.join(c['args'])[:120]}: {c.get('why')}" for c in bad[:2]))
        return out

    def calls_since(self, t):
        return [c for c in self.calls() if c["t"] >= t]

    def fault_call(self, operation, unit=None, *, since=0):
        """An in-flight call in this rule batch, not evidence of its result."""

        def matched():
            for c in self.calls_since(since):
                if c["rule"] >= 0 and c["batch"] == self.batch and c["op"] == operation and (unit is None or unit + ".service" in c["targets"]):
                    return c

        return wait_until(matched, 15, f"the injected {operation} on {unit or self.prefix}")

    def completed(self, call):
        def outcome():
            with open(self.sdresults) as f:
                for line in f:
                    if line.endswith("\n"):
                        result = json.loads(line)
                        if result["call"] == call["call"]:
                            return result

        result = wait_until(outcome, 35, f"completed {call['op']} for {call['targets']} (call {call['call']})")
        ok(result["op"] == call["op"] and result["targets"] == call["targets"] and result["done"] >= call["t"], f"wrong manager completion: {result}")
        return result

    def runs(self, jid=None, n=None):
        """What the workers wrote down: start, term, grand_start, grand_end, end lines."""
        out = []
        with open(self.ran, errors="replace") as f:
            for line in f:
                try:
                    r = json.loads(line)
                except ValueError:
                    continue
                if (jid is None or r["job"] == jid) and (n is None or r["n"] == n):
                    out.append(r)
        return out

    def starts(self, jid, n):
        return [r for r in self.runs(jid, n) if r["ev"] == "start"]

    def runs_of(self, jid, n):
        return [r for r in self.runs(jid, n) if r["ev"] == "start" and "claim_at_start" in r]

    def launched(self, unit):
        """The systemd-run calls that name the unit: --unit X or --unit=X, with or without .service."""
        return [c for c in self.calls() if c["prog"] == "systemd-run" and unit_arg(c["args"]) in (unit, unit + ".service")]

    def _calls_with(self, verb, unit):
        """The calls of the verb that name the unit exactly, with or without .service; never a pattern."""
        return [c for c in self.calls() if c["prog"] == "systemctl" and c["op"] == verb and unit + ".service" in c["targets"]]

    def stop_calls(self, unit):
        return self._calls_with("stop", unit)

    def kill_calls(self, unit):
        return self._calls_with("kill", unit)

    def stopped_calls(self, unit):
        return self.stop_calls(unit) + self.kill_calls(unit)

    def units(self):
        return self.names()

    def show(self, *units):
        r = self.inspect_units(
            units,
            "Id,LoadState,ActiveState,SubState,ControlGroup,WorkingDirectory,InvocationID,MainPID,ExecStartPre,ExecStopPost,RuntimeMaxUSec,TimeoutStopUSec,MemoryMax,MemorySwapMax,PrivateNetwork,UMask,"
            "StandardOutput,KillMode,CollectMode",
        )
        out = {}
        for block in r.stdout.split("\n\n"):
            props = dict(line.split("=", 1) for line in block.splitlines() if "=" in line)
            if props.get("Id"):
                out[props["Id"].removesuffix(".service")] = props
        return out

    def start_unit(self, jid, n, kind, timeout=None, order=None, expect_rc=0):
        """A unit started by hand with the shape the service gives: the real systemd-run, the helpers
        of the queue binary, the test worker. The folder and order.json are made unless given."""
        folder = self.folder(jid, n)
        self.kind(kind)
        os.makedirs(folder, 0o700, exist_ok=True)
        for key in ("payload_dir", "result_dir"):
            if order and order.get(key):
                os.makedirs(order[key], 0o700, exist_ok=True)
        if not os.path.exists(os.path.join(folder, "order.json")):
            write_file(os.path.join(folder, "order.json"), order or {"job": jid, "attempt": n, "kind": kind, "request": {"w": {"ran": self.ran}}, "strict": False})
        r = self.start_worker(self.unit(jid, n), folder, kind, timeout)
        ok(r.returncode == expect_rc, f"the unit {self.unit(jid, n)} started by hand should answer {expect_rc}, got {r.returncode}: {r.stderr.strip()[-200:]}")
        return self.unit(jid, n)

    def cleanup(self):
        """After the row: no unit of the prefix, no process, no folder left, here and in the runtime folder."""
        self.reap()
        self.drain()
        self.calls()  # Even the last call, including any refusal, counts.
        problems = []
        if os.path.exists(os.path.join(self.fakehome, ".local")) or os.path.exists(os.path.join(self.fakehome, ".config")):
            problems.append("the service wrote under HOME instead of VELODY_QUEUE_HOME")
        for event in self.runs():
            if event["ev"] in ("start", "grand_start") and worker_alive(event):
                problems.append(f"worker {event['pid']} still alive")
        shutil.rmtree(self.xdg, ignore_errors=True)
        if not os.environ.get("RUNNING_KEEP"):
            shutil.rmtree(self.dir, ignore_errors=True)
        if os.path.exists(self.xdg) or (os.path.exists(self.dir) and not os.environ.get("RUNNING_KEEP")):
            problems.append(f"folder left: {self.dir} {self.runtime}")
        if problems:
            raise Fail("left behind: " + "; ".join(problems))


@contextlib.contextmanager
def bench(row, **kw):
    b = Bench(row, **kw)
    try:
        yield b
    finally:
        b.cleanup()


def admit(b, drive, order, key=None, r=None):
    _Count[0] += 1
    a = drive.cmd(cmd="admit", key=key or f"k-{_Count[0]}-{secrets.token_hex(4)}", order=order)
    ok(a.get("ok") and a.get("id") and a.get("merged") is False, f"admission of a {order['kind']} job failed: {a}")
    return a["id"]


def apply(b, drive, r, jid, event, args=None):
    """A gateway event through the door at the job's current version; the answer must be ok."""
    return drive.cmd(cmd="apply", id=jid, v=r.job(jid)["version"], event=event, args=args or {})


def must_apply(b, drive, r, jid, event, args=None):
    """A gateway event at the job's current version; a stale answer (the service moved the job in between)
    is sent again at the new version, as the gateway would (9.3)."""
    for _ in range(10):
        a = apply(b, drive, r, jid, event, args)
        if a.get("ok") or a.get("code") != "stale":
            break
        time.sleep(0.05)
    ok(a.get("ok"), f"{event} on {jid} ({r.state(jid)}) failed: {a}")
    return a


def crash_at_open(b, r, cases):
    """Kill a real --run opener on the door-built image, not the setup door.

    Hold out writers while the new service opens this exact database. Do not
    await its ready line: initialization itself can need a write transaction.
    The caller checks the specific on-disk state after death, before recovery.
    """
    r.run_sql("BEGIN IMMEDIATE")
    try:
        snapshot = r.whole()
        proc = b.spawn(drive_argv(b.home, True), stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=b.env(), cwd=b.dir)
        database = os.path.join(b.home, "queue.db")

        def opened():
            ok(proc.poll() is None, f"{cases}: --run exited before the crash: {proc.returncode}")
            with os.scandir(f"/proc/{proc.pid}/fd") as files:
                for file in files:
                    try:
                        if os.readlink(file.path) == database:
                            return True
                    except FileNotFoundError:
                        continue  # descriptor closed during the observation

        wait_until(opened, 10, f"{cases}: --run to open the prepared database", step=0.005)
        kill_child(proc)
    finally:
        r.run_sql("ROLLBACK")
    ok(r.whole() == snapshot, f"{cases}: state changed before SIGKILL")


def pending_attempt(b, r, jid, state, resource, case, n=1):
    """Check the committed state between SIGKILL and recovery, not a later row's restart."""
    atts = r.attempts(jid)
    slots = [(s["resource"], s["attempt_n"]) for s in r.slots() if s["job"] == jid]
    ok(
        r.state(jid) == state
        and r.job(jid)["current_attempt"] == n
        and len(atts) == n
        and atts[-1]["n"] == n
        and atts[-1]["outcome"] is None
        and atts[-1]["recorded_at"] is None
        and atts[-1]["unit"] == b.unit(jid, n)
        and slots == [(resource, n)]
        and not r.terminal_news(jid),
        f"{case}: expected {jid} {state} a{n}, slot {resource}, no settlement or terminal news at crash; got {r.state(jid)} {slots} {r.terminal_news(jid)}",
    )


def terminal_once(r, jid, expected):
    state, news = r.state(jid), r.terminal_news(jid)
    ok(state == expected and news == [expected], f"{jid}: expected {expected} with one matching terminal notice, got {state} and {news}")


def settled_after_record(b, r, jid):
    """No slot freed before the stop proof: the settle commit (recorded_at) is not earlier than the exit
    record the helper wrote after the unit's last process died (exit.json's mtime, to the second)."""
    for att in r.attempts(jid):
        path = os.path.join(b.folder(jid, att["n"]), "exit.json")
        if att["recorded_at"] and os.path.exists(path):
            ok(
                text_time(att["recorded_at"]) >= math.floor(os.path.getmtime(path)),
                f"attempt {jid} a{att['n']} was settled before its exit record existed: recorded {att['recorded_at']}, record at {os.path.getmtime(path):.1f}",
            )


def read(path):
    try:
        with open(path) as f:
            return json.load(f)
    except (OSError, ValueError) as _:
        return None


TERMINAL = ("succeeded", "failed", "cancelled", "declined", "unanswered", "expired", "replaced", "unknown")
CLOSING = ("succeeded", "failed", "cancelled", "declined", "unanswered", "expired", "unknown")


ROWS = {}
ENTRIES = {}


def row(name, entries=()):
    def wrap(fn):
        ROWS[name] = fn
        ENTRIES[name] = tuple(entries)
        return fn

    return wrap


def settled(r, jid, states=CLOSING, timeout=30):
    """Waits for the job to end in one of the states; returns the state."""
    wait_until(lambda: r.state(jid) in states, timeout, f"job {jid} to reach one of {states} (it is {r.state(jid)})")
    return r.state(jid)


def mode(path):
    return oct(os.stat(path).st_mode & 0o777)[2:]


def hand_order(b, jid, n, kind="t", w=None):
    return {
        "job": jid,
        "attempt": n,
        "kind": kind,
        "request": {"w": dict(ran=b.ran, **(w or {}))},
        "title": "Made up",
        "revision": 1,
        "gpu": 0,
        "strict": kind != "podcast",
        "episode_dir": os.path.join(b.home, "podcasts"),
        "payload_dir": os.path.join(b.runtime, jid, "payload"),
        "result_dir": os.path.join(b.runtime, jid, "result"),
    }


def prepare_by_hand(b, jid, n, mark=True, order=None):
    """The folder as a crashed process leaves it before the call (entry 8), with the launch mark when
    asked (entry 9); order.json only when given."""
    folder = b.folder(jid, n)
    os.makedirs(folder, 0o700, exist_ok=True)
    if order:
        write_file(os.path.join(folder, "order.json"), order)
    if mark:
        write_file(os.path.join(folder, "launching"), b"launching\n")
    return folder


def prepared_dispatch(b, r, jid, n, *, mark=True, effect=None):
    """Complete the pre-mark image of 4.1 from the actual admitted job."""
    job = r.job(jid)
    order = hand_order(b, jid, n, job["kind"])
    order.update(request=json.loads(job["request"]), title=job["title"], revision=job["revision"], gpu=job["gpu"], strict=bool(job["strict"]))
    ok(order["request"]["w"]["ran"] == b.ran, f"{jid}: order must direct any late worker to the row's own log")
    if effect:
        order["effect"] = effect
    for key in ("payload_dir", "result_dir"):
        os.makedirs(order[key], 0o700, exist_ok=True)
    os.makedirs(os.path.join(b.runtime, jid, f"a{n}", "tmp"), 0o700, exist_ok=True)
    folder = prepare_by_hand(b, jid, n, mark=False, order=order)
    write_file(os.path.join(os.path.dirname(folder), "revoked"), b"revoked\n")
    if mark:
        write_file(os.path.join(folder, "launching"), b"launching\n")
    return order


def fence(b, jid, n):
    folder = b.folder(jid, n)
    identity = b.fence_id(folder)
    claim = Path(folder) / "claim"
    ok(identity and not claim.is_symlink() and claim.read_text().strip() == "revoked", f"{jid} a{n}: expected revoked hard-linked to claim")
    return identity


def one_launch(b, jid, n, *, delay=None, detached=False, rejected=False):
    """Join the actual forwarding child by call ID, including after its parent died."""
    unit = b.unit(jid, n)
    calls = b.launched(unit)
    ok(len(calls) == 1 and calls[0]["mark"], f"{unit}: expected one launch after mark, got {len(calls)} calls")
    call = calls[0]
    result = b.completed(call)
    rc = 1 if rejected else 0
    ok(result["rc"] == rc and result["reply"] == rc and result["targets"] == [unit + ".service"], f"{unit}: expected systemd-run exit {rc}, got {result}")
    if delay is not None:
        ok(call["rule"] >= 0 and bool(call.get("detached")) == detached and result["sent"] >= call["t"] + delay - 0.01, f"{unit}: missing {delay}s launch fault: {result}")
    if rejected:
        ok(result["fence"] == fence(b, jid, n), f"{unit}: the late launch did not encounter the same revoked link")
        wait_until(lambda: unit + ".service" not in b.units(), 15, f"the rejected unit {unit} to be collected")
        ok(not b.runs(jid, n) and not os.path.exists(os.path.join(b.folder(jid, n), "exit.json")), f"{unit}: a fenced invocation ran or published an exit")
    else:
        starts = b.starts(jid, n)
        ok(len(starts) == 1 and starts[0]["inv"] and starts[0]["inv"] == starts[0]["claim_at_start"], f"{unit}: expected one start holding its own claim, got {len(starts)}")
    ok(len(b.launched(unit)) == 1 and not b.stopped_calls(unit), f"{unit}: repeat launch, stop or kill after the manager answered")


def launch_history(b, expected_starts, rejected):
    """Recount the whole row after the last reply and service shutdown.

    Lists, not sets: neither an extra call with a different spelling of the
    same unit, nor an unexpected attempt number, may hide in the totals.
    """
    calls = b.calls()
    launches = sorted(unit_arg(c["args"]).removesuffix(".service") for c in calls if c["prog"] == "systemd-run")
    expected = sorted(b.unit(j, n) for j, n in expected_starts + rejected)
    ok(launches == expected, f"expected these launches once: {expected}, got {launches}")
    starts = sorted((x["job"], x["n"]) for x in b.runs() if x["ev"] == "start")
    ok(starts == sorted(expected_starts), f"expected these workers once: {expected_starts}, got {starts}")
    stops = [c["targets"] for c in calls if c["op"] in ("stop", "kill")]
    ok(not stops, f"unexpected stop or kill across launch recovery: {stops}")


def claim_by_hand(folder, invocation):
    write_file(os.path.join(folder, "claim"), invocation.encode())


def retry_due_now(r, jid):
    r.run_sql("UPDATE jobs SET retry_at=? WHERE id=? AND state='retry_wait'", (stamp(), jid))


def log_text(d):
    return d.tail(100000)


@row("one attempt end to end", (6,))
def one_attempt_end_to_end():
    """One attempt, end to end, under production numbers: the unit of 4.1, the folder, the claim, the record;
    the private text of the title and the request is nowhere but the database and order.json; a test
    configuration is refused without a home and a prefix of the test's own."""
    with bench("one attempt end to end", test=False) as b:
        d = Drive(b, run=True)
        r = Reader(b.home)
        order = b.order("podcast", {"sleep": 2.0, "result": RESULT, "priv": PRIV}, gpu=0, title=PRIV + " pod")
        jid = admit(b, d, order)
        unit, folder = b.unit(jid, 1), b.folder(jid, 1)
        wait_until(lambda: r.state(jid) == "running", 20, "the job to run")
        shown = wait_until(lambda: (s := b.show(unit)).get(unit, {}).get("ActiveState") == "active" and s, 15, "the unit to be active")[unit]
        for prop, want in (
            ("RuntimeMaxUSec", "30min"),
            ("TimeoutStopUSec", "10s"),
            ("MemoryMax", str(12 << 30)),
            ("MemorySwapMax", "0"),
            ("PrivateNetwork", "yes"),
            ("UMask", "0077"),
            ("StandardOutput", "null"),
            ("KillMode", "control-group"),
            ("WorkingDirectory", folder),
        ):
            ok(shown.get(prop) == want, f"the unit should have {prop}={want}, got {shown.get(prop)!r}")
        htext = " ".join([shutil.which(helper_argv()[0]) or helper_argv()[0]] + helper_argv()[1:])
        ok(
            f"{htext} claim {folder}" in shown.get("ExecStartPre", "") and f"{htext} exit-record {folder}" in shown.get("ExecStopPost", ""),
            f"the unit's helpers should be the queue binary's claim and exit-record of {folder}: {shown.get('ExecStartPre')} {shown.get('ExecStopPost')}",
        )
        ok(PRIV not in json.dumps(shown), "the title or the request in a unit property (8.2)")
        ok(mode(folder) == "700" and mode(os.path.dirname(folder)) == "700" and mode(os.path.join(b.home, "work")) == "700", "folders 0700")
        ok(mode(os.path.join(folder, "order.json")) == "600" and os.path.isfile(os.path.join(folder, "launching")) and mode(os.path.join(folder, "launching")) == "600", "order.json 0600 and the mark")
        got = read(os.path.join(folder, "order.json"))
        ok(
            got
            and got["kind"] == "podcast"
            and got["request"] == order["request"]
            and got["title"] == PRIV + " pod"
            and got["revision"] == 1
            and got["gpu"] == 0
            and got["job"] == jid
            and got["attempt"] == 1
            and got["strict"] is False,
            f"order.json should hold kind, request, title, revision, gpu, job, attempt: {got}",
        )
        ok(os.path.exists(os.path.join(folder, "claim")) and mode(os.path.join(folder, "claim")) == "600", "the claim should be there while the unit runs, 0600")
        calls = b.launched(unit)
        ok(len(calls) == 1 and calls[0]["mark"] is True, f"one call for the number, made after the mark: {[(c['mark'], unit_arg(c['args'])) for c in calls]}")
        args = calls[0]["args"]
        ok(unit_arg(args) in (unit, unit + ".service"), f"the call should name the unit: {args[:8]}")
        for part in (
            "--collect",
            "--quiet",
            folder,
            "UMask=0077",
            "RuntimeMaxSec=1800",
            "TimeoutStopSec=10",
            "KillMode=control-group",
            "StandardOutput=null",
            "StandardError=null",
            "MemoryMax=12G",
            "MemorySwapMax=0",
            "LimitCORE=0",
            "CUDA_VISIBLE_DEVICES=0",
            "VELODY_PODCAST_GPU=0",
            "TMPDIR=" + folder,
            "XDG_RUNTIME_DIR=",
            "PATH=",
        ):
            ok(any(part in a for a in args), f"the call should carry {part}: {args}")
        start = wait_until(lambda: b.starts(jid, 1), 15, "the worker's start line")[0]
        ok(start["argv"] == [folder] and start["cwd"] == folder, f"the worker's arguments should be the attempt folder alone: {start['argv']}")
        ok(start["home"] == b.fakehome and start["path"] == b.tools, "worker did not receive the isolated HOME and PATH")
        ok(start["claim_at_start"] and start["claim_at_start"] == start["inv"], f"the claim should hold the unit's invocation id before the worker starts: {start['claim_at_start']} vs {start['inv']}")
        ok(start.get("env_leak") is False and start.get("cuda") == "0", f"the worker's environment carries a GPU number and no private text: {start.get('env_leak')} {start.get('cuda')}")
        att = r.attempts(jid)[0]
        ok(att["unit"] == unit and att["boot_id"] == BOOT and att["kind"] == "work" and att["outcome"] is None, f"the attempt row: {att}")
        ok(any(s["resource"] == "gpu0" and s["job"] == jid and s["attempt_n"] == 1 for s in r.slots()), f"the slot gpu0 should be held: {r.slots()}")
        ref = d.cmd(cmd="apply", id=jid, v=r.job(jid)["version"], event="start", args={"resource": "gpu1"})
        ok(ref.get("ok") is False and ref.get("code") == "bad_command", f"under --run the door should refuse a scheduler event: {ref}")
        ok(r.state(jid) == "running" and len(r.attempts(jid)) == 1, "the refused door event wrote something")
        state = settled(r, jid, timeout=20)
        job, att = r.job(jid), r.attempts(jid)[0]
        ok(state == "succeeded" and json.loads(job["result"] or "null") == RESULT, f"expected succeeded with the result on the job, got {state} {job['last_code']}")
        ok(
            att["outcome"] == "success"
            and (att["exit_result"], att["exit_code"], att["exit_status"]) == ("success", "exited", "0")
            and att["launched_at"]
            and att["recorded_at"]
            and json.loads(att["result"]) == RESULT
            and att["claim"] == start["inv"],
            f"the attempt after the settle: {att}",
        )
        ok(r.slots() == [] and r.news(jid) == ["queued", "starting", "running", "succeeded"], f"slots {r.slots()} news {r.news(jid)}")
        ok(
            read(os.path.join(folder, "exit.json")) == EXIT_OK and mode(os.path.join(folder, "exit.json")) == "600" and len(b.starts(jid, 1)) == 1 and len(b.launched(unit)) == 1,
            "one run, one call, one record",
        )
        ok(b.units() == [], f"the unit should be collected: {b.units()}")
        no_private_text(b, (PRIV, "db"))
        ok(not os.path.exists(os.path.join(b.fakehome, ".local")) and not os.path.exists(os.path.join(b.fakehome, ".config")), "the service wrote under HOME, not under VELODY_QUEUE_HOME")
        d.close()
        f = os.path.join(b.dir, "hand", "q-" + "0" * 32, "a1")
        os.makedirs(f, 0o700)
        base = {k: v for k, v in b.env().items() if not k.startswith("VELODY_QUEUE")}
        for env in (
            {"VELODY_QUEUE_TEST_CONFIG": b.config},
            {"VELODY_QUEUE_TEST_CONFIG": b.config, "VELODY_QUEUE_HOME": b.home, "VELODY_QUEUE_UNIT_PREFIX": "velody-q"},
            {"VELODY_QUEUE_TEST_CONFIG": b.config, "VELODY_QUEUE_HOME": b.home, "VELODY_QUEUE_UNIT_PREFIX": "velody-job-1"},
        ):
            p = subprocess.run(child_argv(helper_argv() + ["claim", f]), env=dict(base, **env), capture_output=True, text=True, timeout=60)
            ok(
                p.returncode == 2 and not os.path.exists(os.path.join(f, "claim")),
                f"a test configuration with prefix {env.get('VELODY_QUEUE_UNIT_PREFIX', 'none')} should be refused with exit 2, got {p.returncode}: {p.stderr.strip()[-120:]}",
            )
        return "one attempt: the unit of 4.1 with the queue binary's helpers, the claim before the worker, one call after the mark, succeeded once; private text kept to the database and order.json"


def run_row(name):
    """One row: PASS with what it saw, FAIL with what was expected and what came."""
    t0 = time.monotonic()
    try:
        return "PASS", f"{ROWS[name]()} ({time.monotonic() - t0:.1f}s)"
    except Fail as e:
        return "FAIL", str(e)
    except Exception as e:  # a crash of a row is a failure of the row, never of the run
        return "FAIL", f"{type(e).__name__}: {e} @ {traceback.format_exc().splitlines()[-3][:160]}"


@row("every kind of exit record", (19,))
def every_kind_of_exit_record():
    """4.3: every class of exit record means what the table says; exit 0 alone is never success; a
    coredump and an exit 75 without a code are retryable with the service's own code."""
    with bench("every kind of exit record", times={"runtime_max": 3}) as b:
        d = Drive(b, run=True)
        r = Reader(b.home)
        cases = {}

        def add(name, w, gpu):
            cases[name] = admit(b, d, b.order("t", w, gpu=gpu))

        add("time", {"sleep": 30}, 0)
        add("kill", {"sleep": 30}, 1)
        add("stop", {"sleep": 30}, None)
        add("no", {"exit": 0, "sleep": 0.2}, None)
        add("7", {"exit": 7, "sleep": 0.2}, 0)
        add("75", {"exit": 75, "sleep": 0.2, "failure": "voices_failed"}, 1)
        add("oom", {"eat_mb": 300, "sleep": 0}, None)
        add("abrt", {"abort": True, "sleep": 0.3}, 0)
        add("75n", {"exit": 75, "sleep": 0.2}, None)
        s = wait_until(lambda: b.starts(cases["kill"], 1), 20, "the worker to be killed from outside")[0]
        b.interrupt_worker(b.unit(cases["kill"], 1), s, kill=True)
        s = wait_until(lambda: b.starts(cases["stop"], 1), 20, "the worker to be stopped from outside")[0]
        b.interrupt_worker(b.unit(cases["stop"], 1), s, kill=False)
        for jid in cases.values():
            wait_until(lambda: r.state(jid) in ("retry_wait", "failed"), 40, f"job {jid} to settle (it is {r.state(jid)})")
        want = {
            "7": ("failed", "fatal", "exit_7", ("exit-code", "exited", "7")),
            "75": ("retry_wait", "retryable", "voices_failed", ("exit-code", "exited", "75")),
            "75n": ("retry_wait", "retryable", "retry_later", ("exit-code", "exited", "75")),
            "no": ("failed", "fatal", "no_result", ("success", "exited", "0")),
            "oom": ("retry_wait", "retryable", "oom_kill", ("oom-kill", "killed", "KILL")),
            "abrt": ("retry_wait", "retryable", "coredump", ("core-dump", "dumped", "ABRT")),
            "time": ("retry_wait", "retryable", "timeout", ("timeout", "killed", "TERM")),
            "kill": ("retry_wait", "retryable", "killed_KILL", ("signal", "killed", "KILL")),
            "stop": ("retry_wait", "retryable", "stopped", ("success", "killed", "TERM")),
        }
        seen = 0
        for name, jid in cases.items():
            job, atts = r.job(jid), r.attempts(jid)
            st, outcome, code, triple = want[name]
            ok(job["state"] == st and job["last_code"] == code and job["never_ran"] == 0, f"exit {name}: expected {st} with code {code}, got {job['state']} {job['last_code']}")
            ok(
                len(atts) == 1 and atts[0]["outcome"] == outcome and (atts[0]["exit_result"], atts[0]["exit_code"], atts[0]["exit_status"]) == triple,
                f"exit {name}: expected one attempt {outcome} {triple}, got {atts}",
            )
            seen += len(b.starts(jid, 1))
        ok(seen == 9, f"every worker should have run once: {seen}")
        ok(read(os.path.join(b.folder(cases["7"], 1), "exit.json")) == {"result": "exit-code", "code": "exited", "status": "7"}, "the record as the helper wrote it")
        ok(r.slots() == [] and b.units() == [], f"nothing should be held or left: {r.slots()} {b.units()}")
        d.close()
        return "nine exits: 7 fatal, 75 retryable with its code and without one retry_later, exit 0 without a result fatal, oom-kill, timeout, a signal, a stop and a coredump retryable"


@row("the claim and the fence", (60, 61))
def the_claim_and_the_fence():
    """4.2: the claim is written once and fails closed; the record only for the invocation that holds the
    claim, once, never half; the fence is revoked linked to claim; a fenced number is never run, not even
    by a late unit nor by records of an older invocation; the fence stands before the service asks
    whether the unit is there (4.5 4c)."""
    with bench("the claim and the fence") as b:
        helper = helper_argv()
        f = os.path.join(b.dir, "hand", "q-" + "0" * 32, "a1")
        os.makedirs(f, 0o700)

        def run(mode, inv, **env):
            return subprocess.run(child_argv(helper + [mode, f]), env=dict(b.env(), INVOCATION_ID=inv, **env), capture_output=True, timeout=60).returncode

        ok(run("claim", "inv-a") == 0 and open(os.path.join(f, "claim")).read() == "inv-a", "the first claim should be written")
        ok(run("claim", "inv-b") == 1 and open(os.path.join(f, "claim")).read() == "inv-a", "a second claim must fail closed and change nothing")
        ok(
            run("exit-record", "inv-b", SERVICE_RESULT="success", EXIT_CODE="exited", EXIT_STATUS="0") == 0 and not os.path.exists(os.path.join(f, "exit.json")),
            "a record for another invocation must not be written",
        )
        seen_text, stop = set(), threading.Event()

        def poll():
            while not stop.is_set():
                try:
                    with open(os.path.join(f, "exit.json"), "rb") as fh:
                        seen_text.add(fh.read())
                except OSError:
                    pass
                time.sleep(0.0005)

        thread = b.monitor(poll, stop)
        ok(run("exit-record", "inv-a", SERVICE_RESULT="success", EXIT_CODE="exited", EXIT_STATUS="0") == 0 and read(os.path.join(f, "exit.json")) == EXIT_OK, "the record of the run")
        stop.set()
        thread.join()
        ok(seen_text <= {json.dumps(EXIT_OK).encode()}, f"the record was published in one piece, never read half-written: {[s[:40] for s in seen_text]}")
        before = os.stat(os.path.join(f, "exit.json")).st_mtime_ns
        ok(run("exit-record", "inv-a", SERVICE_RESULT="exit-code", EXIT_CODE="exited", EXIT_STATUS="9") == 0, "the helper itself ends well")
        ok(
            os.stat(os.path.join(f, "exit.json")).st_mtime_ns == before and read(os.path.join(f, "exit.json")) == EXIT_OK and not os.path.exists(os.path.join(f, "exit.json.part")),
            "the record is published once and never replaced",
        )
        g = os.path.join(b.dir, "hand", "q-" + "1" * 32, "a1")
        os.makedirs(g, 0o700)
        write_file(os.path.join(os.path.dirname(g), "revoked"), b"revoked\n")
        os.link(os.path.join(os.path.dirname(g), "revoked"), os.path.join(g, "claim"))
        os.rename(f, f + "-first")
        f = g
        ok(run("claim", "inv-c") == 1 and open(os.path.join(g, "claim")).read().strip() == "revoked", "a revoked claim fails closed")
        ok(
            run("exit-record", "inv-d", SERVICE_RESULT="exit-code", EXIT_CODE="exited", EXIT_STATUS="1") == 0 and not os.path.exists(os.path.join(g, "exit.json")),
            "no record is written over a revoked claim",
        )
        # the service's fence (entries 60 and 61): a mark without a unit, systemd silent first; records of an older invocation lie beside it
        d = Drive(b)
        r = Reader(b.home)
        jid = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "made up"}}, gpu=0))
        must_apply(b, d, r, jid, "start", {"resource": "gpu0"})
        d.close()
        prepared_dispatch(b, r, jid, 1)
        folder, unit = b.folder(jid, 1), b.unit(jid, 1)
        write_file(os.path.join(folder, "exit.json"), EXIT_OK)
        write_file(os.path.join(folder, "result.json"), {"text": "older"})
        b.set_faults([{"prog": "systemctl", "has": ["show", unit], "silent": True}])
        d = Drive(b, run=True)
        wait_until(lambda: os.path.exists(os.path.join(folder, "claim")), 15, "the fence")
        a, c = os.stat(os.path.join(b.home, "work", jid, "revoked")), os.stat(os.path.join(folder, "claim"))
        ok(a.st_ino == c.st_ino and c.st_nlink == 2 and open(os.path.join(folder, "claim")).read().strip() == "revoked", "claim should be the job folder's revoked, hard-linked")
        silent = b.fault_call("show", unit)
        link = fence(b, jid, 1)
        ok(silent["fences"][unit + ".service"] == link and b.completed(silent).get("silent"), "#60: no silent confirmation query behind the fence")
        time.sleep(1.5)  # guard: fixed-wait: silence must prove nothing is committed, not a race won
        ok(r.state(jid) == "starting" and any(s["job"] == jid for s in r.slots()), f"on silence nothing is committed and the slot stays: {r.state(jid)} {r.slots()}")
        # #61: let the real query return absence, but hold out the settle
        # writer while the wrapper delivers the answer. Crash before M3.
        b.set_faults([{"prog": "systemctl", "has": ["show", unit], "after": 0.75, "count": 1}])
        query = b.fault_call("show", unit)
        r.run_sql("BEGIN IMMEDIATE")
        try:
            absent = unit + ".service" not in b.units()
            result = b.completed(query)
            ok(absent and result["rc"] in (0, 4) and result["done"] - result["returned"] >= 0.74, f"#61: expected a completed stopped check: {result}")
            d.kill()
        finally:
            r.run_sql("ROLLBACK")
        pending_attempt(b, r, jid, "starting", "gpu0", "#61")
        ok(fence(b, jid, 1) == link and not b.stopped_calls(unit), "#61: the fence must survive with no stop")
        b.set_faults([])
        d = Drive(b, run=True)
        state = settled(r, jid, timeout=30)
        atts = r.attempts(jid)
        ok(
            state == "succeeded" and [a["outcome"] for a in atts] == ["never_ran", "success"] and len(atts) == 2,
            f"one outcome and one release for the fenced number, then the next; the older records change nothing: {state} {atts}",
        )
        ok(not b.starts(jid, 1) and len(b.starts(jid, 2)) == 1 and len(b.launched(unit)) == 0 and len(b.launched(b.unit(jid, 2))) == 1, "never a call for the fenced number, one for the next")
        b.start_unit(jid, 1, "t", expect_rc=1)
        wait_until(lambda: unit + ".service" not in b.units(), 15, "the rejected late unit to be collected")
        ok(fence(b, jid, 1) == link and not b.stopped_calls(unit) and not b.launched(unit), "the late unit changed the fence, was stopped or was called again")
        terminal_once(r, jid, "succeeded")
        ok(not b.starts(jid, 1) and read(os.path.join(folder, "exit.json")) == EXIT_OK, "a late unit of the fenced number runs nothing and records nothing")
        d.close()
        # 4.5 4c: the fence before the question whether the unit is there; a unit begins between the two
        d = Drive(b)
        j2 = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "two"}}, gpu=1))
        must_apply(b, d, r, j2, "start", {"resource": "gpu1"})
        d.close()
        prepared_dispatch(b, r, j2, 1)
        folder2, unit2 = b.folder(j2, 1), b.unit(j2, 1)
        b.set_faults([{"prog": "systemctl", "has": ["show", unit2], "before": 2.5, "count": 1}])
        d = Drive(b, run=True, defer_ready=True)
        wait_until(lambda: os.path.exists(os.path.join(folder2, "claim")), 15, "the fence before any question")
        asked = b.fault_call("show", unit2)
        ok(asked["fences"][unit2 + ".service"] == fence(b, j2, 1), "the fence must stand before the service asks about this exact unit")
        b.start_unit(j2, 1, "t", expect_rc=1)
        rejected = time.time()
        answer = b.completed(asked)
        d.await_ready()
        ok(answer["sent"] >= rejected and answer["sent"] - asked["t"] >= 2.49, "the delayed question must follow the rejected launch")
        ok(not b.stopped_calls(unit2) and fence(b, j2, 1) == asked["fences"][unit2 + ".service"], "the late launch must not change the fence or trigger a stop")
        ok(
            settled(r, j2, timeout=30) == "succeeded"
            and [x["outcome"] for x in r.attempts(j2)] == ["never_ran", "success"]
            and not b.starts(j2, 1)
            and read(os.path.join(folder2, "exit.json")) is None
            and len(b.launched(unit2)) == 0,
            f"a unit that began between the fence and the question runs nothing: {r.attempts(j2)} runs {len(b.starts(j2, 1))}",
        )
        one_launch(b, j2, 2)
        terminal_once(r, j2, "succeeded")
        d.close()
        return (
            "the claim once and closed; the record once, in one piece, for its invocation; revoked linked to claim; fenced number never run, by the service, by a late unit or by older records; "
            "the fence before the question"
        )


@row("cancel stops only its own unit", (38,))
def cancel_stops_only_its_own_unit():
    """Cancel: the stop goes to the owned unit only, by its full name; the slot stays until the settle
    commit while the unit deactivates, a grandchild in a session of its own dies with the unit,
    `cancelled` once; a dispatch cancelled before its mark launches nothing; a waiting job ends at once; a
    cancellation committed before the service starts is carried out once (38)."""
    with bench("cancel stops only its own unit", times={"timeout_stop": 3, "stop_escalate": 10.0}) as b:
        d = Drive(b, run=True)
        r = Reader(b.home)
        jid = admit(b, d, b.order("t", {"sleep": 30, "grand": 30, "grand_ignore_term": True}, gpu=0))
        unit = b.unit(jid, 1)
        wait_until(lambda: r.state(jid) == "running" and [x for x in b.runs(jid, 1) if x["ev"] == "grand_start"], 20, "the worker and its grandchild")
        sib = admit(b, d, b.order("t", {"sleep": 30}, gpu=1, match="m-sib"))
        wait_until(lambda: b.starts(sib, 1), 20, "another job running beside it")
        must_apply(b, d, r, jid, "cancel")
        ok(r.state(jid) == "cancelling" and r.job(jid)["cancel_at"], "cancel commits cancelling")
        wait_until(lambda: b.stop_calls(unit) and r.job(jid)["stop_sent_at"], 15, "the accepted stop of the owned unit")
        ok(any(s["job"] == jid and s["resource"] == "gpu0" for s in r.slots()), f"after the stop was accepted the slot is still held: {r.job(jid)['stop_sent_at']} {r.slots()} state {r.state(jid)}")
        end, seen = time.monotonic() + 2.0, False
        while time.monotonic() < end:
            seen |= b.show(unit).get(unit, {}).get("ActiveState") == "deactivating"
            ok(r.state(jid) == "cancelling" and any(x["job"] == jid for x in r.slots()), f"while its unit was still going the job was {r.state(jid)} and the slots {r.slots()}")
            time.sleep(0.1)
        ok(seen, "the unit should have been seen deactivating while the grandchild lived")
        state = settled(r, jid, timeout=20)
        ok(
            state == "cancelled" and [s for s in r.slots() if s["job"] == jid] == [] and r.terminal_news(jid) == ["cancelled"],
            f"expected cancelled once with its slot freed, got {state} {r.terminal_news(jid)}",
        )
        ok(not any(worker_alive(x) for x in b.runs(jid, 1) if x["ev"] in ("start", "grand_start")), "a process of the cancelled job is still alive")
        settled_after_record(b, r, jid)
        ok(
            len(b.stop_calls(unit)) == 1
            and not b.kill_calls(unit)
            and all(any(a in (unit, unit + ".service") for a in c["args"]) and not any("*" in x for x in c["args"]) for c in b.stop_calls(unit)),
            "one stop, by the unit's full name, no kill",
        )
        ok(r.state(sib) == "running" and b.show(b.unit(sib, 1)).get(b.unit(sib, 1), {}).get("ActiveState") == "active" and not b.stopped_calls(b.unit(sib, 1)), "the other job's unit was not stopped")
        # a job cancelled while it waits: no unit, no attempt, at once
        y = admit(b, d, b.order("t", {"sleep": 3}, gpu=0, match="m-hold"))
        wait_until(lambda: r.state(y) == "running", 15, "the job another one replaces the key of")
        z = admit(b, d, b.order("t", {"sleep": 0.2}, gpu=0, match="m-z", replaces=["m-hold"]))
        time.sleep(0.6)
        ok(r.state(z) == "queued" and r.attempts(z) == [], f"a job held by a running one waits: {r.state(z)}")
        must_apply(b, d, r, z, "cancel")
        ok(r.state(z) == "cancelled" and r.attempts(z) == [] and not b.starts(z, 1), f"a waiting job ends at once: {r.state(z)} {r.attempts(z)}")
        must_apply(b, d, r, sib, "cancel")
        settled(r, y, timeout=20)
        settled(r, sib, timeout=20)
        wait_until(lambda: r.slots() == [], 15, "every slot free")
        d.close()
        # entry 38: cancelling committed, the stop not sent, the service starts; and a dispatch cancelled before its mark
        d = Drive(b)
        j2 = admit(b, d, b.order("t", {"sleep": 30}, gpu=1, match="m-two"))
        must_apply(b, d, r, j2, "start", {"resource": "gpu1"})
        d.close()
        b.start_unit(j2, 1, "t", order=prepared_dispatch(b, r, j2, 1))
        hand = wait_until(lambda: b.starts(j2, 1), 15, "the hand-started worker with its claim")[0]
        d = Drive(b)
        must_apply(b, d, r, j2, "cancel")
        j3 = admit(b, d, b.order("t", {"sleep": 5}, gpu=0, match="m-three"))
        must_apply(b, d, r, j3, "start", {"resource": "gpu0"})
        must_apply(b, d, r, j3, "cancel")
        d.close()
        crash_at_open(b, r, "#38")
        pending_attempt(b, r, j2, "cancelling", "gpu1", "#38")
        owned = b.unit(j2, 1)
        ok(
            r.job(j2)["stop_sent_at"] is None and not b.stopped_calls(owned) and worker_alive(hand) and b.show(owned)[owned]["InvocationID"] == hand["claim_at_start"] == hand["inv"],
            "#38: expected a live owned invocation, cancellation committed but no stop yet",
        )
        d = Drive(b, run=True)
        ok(
            settled(r, j3, timeout=20) == "cancelled" and len(b.launched(b.unit(j3, 1))) == 0 and not b.starts(j3, 1) and not os.path.exists(os.path.join(b.folder(j3, 1), "launching")),
            f"a dispatch cancelled before its mark launches nothing: {r.state(j3)} calls {len(b.launched(b.unit(j3, 1)))}",
        )
        state = settled(r, j2, timeout=20)
        ok(state == "cancelled" and len(b.stop_calls(b.unit(j2, 1))) == 1, f"the committed cancellation is carried out once: {state}")
        d.kill()
        d = Drive(b, run=True)
        time.sleep(1.5)  # guard: fixed-wait: a restart must prove no second stop, not that the pass has not run
        ok(len(b.stop_calls(b.unit(j2, 1))) == 1 and r.whole()["slots"] == [], "kill and start again: the same owned attempt only")
        for job in (j2, j3):
            terminal_once(r, job, "cancelled")
            ok(not b.launched(b.unit(job, 1)) and not b.kill_calls(b.unit(job, 1)), f"#38: repeat launch or kill for {job}")
        ok(b.starts(j2, 1) == [hand] and not worker_alive(hand) and not b.stopped_calls(b.unit(j3, 1)), "#38: stop only the one hand-started worker")
        d.close()
        return (
            "cancel: one stop of the owned unit by its full name, the slot held until the settle commit, "
            "the grandchild dies with the unit, nothing launched for a dispatch cancelled before its mark, "
            "the committed cancellation carried out once"
        )


@row("a job that ignores TERM escalates", (39,))
def a_job_that_ignores_term_escalates():
    """A job that ignores TERM: the stop is sent, the job stays cancelling, the escalation is committed
    and kill -s KILL --kill-who=all follows; a kill that fails is followed by another; cancelled only
    when the unit is confirmed stopped."""
    with bench("a job that ignores TERM escalates", times={"stop_escalate": 2.0, "timeout_stop": 20}) as b:
        d = Drive(b, run=True)
        r = Reader(b.home)
        jid = admit(b, d, b.order("t", {"sleep": 60, "ignore_term": True}, gpu=0))
        unit = b.unit(jid, 1)
        start = wait_until(lambda: b.starts(jid, 1), 20, "the worker to start")[0]
        must_apply(b, d, r, jid, "cancel")
        wait_until(lambda: r.job(jid)["stop_sent_at"], 15, "the accepted stop")
        b.set_faults([{"prog": "systemctl", "has": ["kill", unit], "exit": 1, "nocall": True, "count": 1}])
        time.sleep(1.0)  # guard: fixed-wait: a failed kill must prove the slot stays, not that escalation has not come
        ok(r.state(jid) == "cancelling" and any(s["job"] == jid for s in r.slots()) and worker_alive(start), "a sent stop frees nothing and proves nothing")
        wait_until(lambda: r.job(jid)["stop_escalated_at"], 15, "the committed escalation")
        kills = wait_until(lambda: [k for k in b.kill_calls(unit) if k["rule"] < 0], 12, "a second kill -s KILL --kill-who=all after one that failed")
        failed = b.completed(b.fault_call("kill", unit))
        ok(failed.get("nocall") and failed["reply"] == 1 and failed["done"] <= kills[0]["t"], f"expected a failed kill before the retry: {failed}")
        ka = kills[0]["args"]
        ok(
            ka[0] == "kill"
            and any(x in ("--kill-who=all", "--kill-whom=all") for x in ka)
            and any(ka[i] == "-s" and ka[i + 1] == "KILL" or ka[i] == "--signal" and ka[i + 1] == "KILL" or ka[i] == "--signal=KILL" or ka[i] == "--kill-signal=KILL" for i in range(len(ka) - 1))
            and any(a in (unit, unit + ".service") for a in ka)
            and not any("*" in x for x in ka),
            f"the escalation call: {ka}",
        )
        ok(text_time(r.job(jid)["stop_escalated_at"]) <= kills[0]["t"] + 1, "the escalation is committed before the kill")
        state = settled(r, jid, timeout=15)
        att = r.attempts(jid)[0]
        ok(state == "cancelled" and r.slots() == [] and not worker_alive(start), f"expected cancelled with nothing running, got {state}")
        ok(
            att["outcome"] == "retryable" and r.job(jid)["last_code"] == "killed_KILL" and (att["exit_result"], att["exit_code"], att["exit_status"]) == ("signal", "killed", "KILL"),
            f"the attempt: {att}",
        )
        ok(
            len(b.stop_calls(unit)) == 1 and all(any(a in (unit, unit + ".service") for a in c["args"]) and not any("*" in x for x in c["args"]) for c in b.stopped_calls(unit)),
            "one stop; the stop and the kills name the unit alone",
        )
        d.close()
        return "ignoring TERM: the slot stays until the escalated KILL is confirmed stopped; stop_overdue committed before the kill; a failed kill is followed by another"


@row("a restart finds the running worker", (12,))
def a_restart_finds_the_running_worker():
    """kill -9 of the service while a worker runs: the next start finds the worker again (the same
    attempt, its claim, its slot, no stop) or tries the job again, never both."""
    with bench("a restart finds the running worker") as b:
        d = Drive(b, run=True)
        r = Reader(b.home)
        jid = admit(b, d, b.order("t", {"sleep": 4, "result": {"text": "made up"}}, gpu=0))
        unit = b.unit(jid, 1)
        start = wait_until(lambda: b.starts(jid, 1), 20, "the worker to start")[0]
        wait_until(lambda: r.state(jid) == "running", 15, "running")
        d.kill()
        pending_attempt(b, r, jid, "running", "gpu0", "#12")
        ok(worker_alive(start) and start["inv"] == start["claim_at_start"] == (Path(b.folder(jid, 1)) / "claim").read_text().strip(), "#12: missing live claim at crash")
        ok(b.show(unit).get(unit, {}).get("ActiveState") == "active", "the unit keeps running: nobody sends it a stop")
        calls = len(b.calls())
        d = Drive(b, run=True)
        wait_until(lambda: r.job(jid)["state"] == "running" and r.attempts(jid)[0]["claim"], 15, "the running worker to be found again")
        att = r.attempts(jid)[0]
        ok(att["claim"] == start["inv"] and len(r.attempts(jid)) == 1 and r.job(jid)["current_attempt"] == 1, f"the same attempt, its claim: {att}")
        ok(any(s["job"] == jid and s["resource"] == "gpu0" for s in r.slots()), f"the slot stays: {r.slots()}")
        ok(not [c for c in b.calls()[calls:] if c["prog"] == "systemd-run"] and not b.stopped_calls(unit), "no second call and no stop after the restart")
        looks, until = 0, time.time() + 30  # the state was "running" before the kill: only what stays while the new service works counts
        while time.time() < until:
            kept = any(s["job"] == jid and s["resource"] == "gpu0" for s in r.slots())
            if r.state(jid) != "running":
                break
            ok(kept, "the slot stays as long as the worker runs, also after the new service's first pass")
            looks += 1
            time.sleep(0.05)
        ok(looks > 20, f"the slot was looked at while the worker ran: {looks} times")
        state = settled(r, jid, timeout=30)
        ok(
            state == "succeeded" and r.terminal_news(jid) == ["succeeded"] and len(b.starts(jid, 1)) == 1 and len(b.launched(unit)) == 1 and r.slots() == [],
            f"found again and settled once: {state} {r.terminal_news(jid)} runs {len(b.starts(jid, 1))} calls {len(b.launched(unit))}",
        )
        d.close()
        ok(not b.stopped_calls(unit) and b.starts(jid, 1) == [start] and len(b.launched(unit)) == 1, "#12: repeat launch, worker or stop during recovery")
        return "a running worker is found again after kill -9: the same attempt and claim, the slot kept, one run, one settle"


@row("a number is launched at most once", (7, 8, 9, 10, 61))
def a_number_is_launched_at_most_once():
    """A number is launched at most once: after the dispatch commit with nothing on disk (7), with the
    folder and no mark (8), with the mark and no unit (9, fenced: one outcome, one release), with the
    mark and a unit that already ran (10); and never from an earlier boot."""
    with bench("a number is launched at most once") as b:
        d = Drive(b)
        r = Reader(b.home)
        a = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "a"}}, gpu=0))
        must_apply(b, d, r, a, "start", {"resource": "gpu0"})
        bb = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "b"}}, gpu=1))
        must_apply(b, d, r, bb, "start", {"resource": "gpu1"})
        before_mark = prepared_dispatch(b, r, bb, 1, mark=False)
        submitted = b.order("t", {"sleep": 0.3, "result": {"text": "c"}}, gpu=None)
        c = admit(b, d, submitted)
        must_apply(b, d, r, c, "start", {"resource": "cpu1"})
        marked = prepared_dispatch(b, r, c, 1)
        ok(
            marked["job"] == c and marked["attempt"] == 1 and marked["strict"] and marked["revision"] == 1 and all(marked[field] == submitted[field] for field in ("kind", "gpu", "request", "title")),
            "#9: the late worker must receive the admitted order for this CPU attempt",
        )
        dd = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "d"}}, gpu=None))
        must_apply(b, d, r, dd, "start", {"resource": "cpu2"})
        b.start_unit(dd, 1, "t", order=prepared_dispatch(b, r, dd, 1))
        wait_until(
            lambda: read(os.path.join(b.folder(dd, 1), "exit.json")) and b.show(b.unit(dd, 1)).get(b.unit(dd, 1), {}).get("ActiveState") in ("inactive", None), 20, "the unit that ran before the start"
        )
        d.close()
        crash_at_open(b, r, "#7–10")
        for case, job, resource in ((7, a, "gpu0"), (8, bb, "gpu1"), (9, c, "cpu1"), (10, dd, "cpu2")):
            pending_attempt(b, r, job, "starting", resource, f"#{case}")
            ok(not b.launched(b.unit(job, 1)), f"#{case}: unexpected service launch before recovery")
        ok(not os.path.exists(b.folder(a, 1)), "#7: the attempt folder must not exist yet")
        for job, order, has_mark in ((bb, before_mark, False), (c, marked, True)):
            folder = Path(b.folder(job, 1))
            ok(read(folder / "order.json") == order and (folder / "launching").is_file() == has_mark and not (folder / "claim").exists(), f"{job}: wrong order, mark or claim at crash")
        previous = b.starts(dd, 1)
        ok(len(previous) == 1 and previous[0]["inv"] == previous[0]["claim_at_start"] and read(Path(b.folder(dd, 1)) / "exit.json") == EXIT_OK, "#10: successful hand launch must precede the crash")
        unit = b.unit(c, 1)
        ok(unit + ".service" not in b.units() and not b.runs(c, 1), "#9: the marked number must not have run yet")
        b.set_faults([{"prog": "systemctl", "has": ["show", unit], "before": 2.5, "count": 1}])
        d = Drive(b, run=True, defer_ready=True)
        question = b.fault_call("show", unit)
        link = fence(b, c, 1)
        ok(question["fences"][unit + ".service"] == link and read(Path(b.folder(c, 1)) / "order.json") == marked, "#9: the real order and the fence must precede the stopped check")
        b.start_unit(c, 1, "t", order=marked, expect_rc=1)
        rejected = time.time()
        answer = b.completed(question)
        ok(answer["sent"] >= rejected and answer["sent"] - question["t"] >= 2.49, "#9: missed the race between fencing and the stopped check")
        d.await_ready()
        wait_until(lambda: unit + ".service" not in b.units(), 15, "#9: rejected unit to disappear")
        for jid in (a, bb, c, dd):
            settled(r, jid, timeout=40)
            terminal_once(r, jid, "succeeded")
        ok(link == fence(b, c, 1) and not (Path(b.folder(c, 1)) / "exit.json").exists() and not b.stopped_calls(unit), "#9: a late unit changed the claim, recorded an exit or got a stop")
        ok(r.attempts(dd)[0]["claim"] == previous[0]["inv"] and not b.stopped_calls(b.unit(dd, 1)) and not r.slots(), "#10: wrong claim, a spurious stop or a slot left held")
        one_launch(b, c, 2)
        for jid in (a, bb):
            one_launch(b, jid, 1)
            ok(
                r.state(jid) == "succeeded"
                and [x["outcome"] for x in r.attempts(jid)] == ["success"]
                and len(b.starts(jid, 1)) == 1
                and len(b.launched(b.unit(jid, 1))) == 1
                and b.launched(b.unit(jid, 1))[0]["mark"] is True,
                f"job {jid}: launched once after the mark: {r.attempts(jid)} {[(c['mark']) for c in b.launched(b.unit(jid, 1))]}",
            )
        ok(
            r.state(c) == "succeeded"
            and [x["outcome"] for x in r.attempts(c)] == ["never_ran", "success"]
            and len(b.launched(b.unit(c, 1))) == 0
            and len(b.launched(b.unit(c, 2))) == 1
            and not b.starts(c, 1)
            and len(b.starts(c, 2)) == 1,
            f"a mark without a unit is fenced, never called again, the next number runs: {r.attempts(c)}",
        )
        ok(
            r.state(dd) == "succeeded" and [x["outcome"] for x in r.attempts(dd)] == ["success"] and len(b.launched(b.unit(dd, 1))) == 0 and len(b.starts(dd, 1)) == 1 and r.attempts(dd)[0]["claim"],
            f"a unit that already ran settles by its records: {r.attempts(dd)}",
        )
        d.kill()
        snap, runs, calls = r.whole(), len(b.runs()), len(b.calls())
        d = Drive(b, run=True)
        time.sleep(2.0)  # guard: fixed-wait: a restart must prove nothing settles twice, not that the pass has not run
        ok(r.whole() == snap and len(b.runs()) == runs and not [c for c in b.calls()[calls:] if c["prog"] == "systemd-run"], "kill and start again: nothing is launched or settled twice")
        d.close()
        d = Drive(b)
        f = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "f"}}, gpu=0))
        must_apply(b, d, r, f, "start", {"resource": "gpu0"})
        r.run_sql("UPDATE attempts SET boot_id='another-boot' WHERE job=? AND n=1", (f,))
        d.close()
        d = Drive(b, run=True)
        ok(
            settled(r, f, timeout=30) == "succeeded"
            and [x["outcome"] for x in r.attempts(f)] == ["never_ran", "success"]
            and len(b.launched(b.unit(f, 1))) == 0
            and len(b.launched(b.unit(f, 2))) == 1,
            f"a dispatch from an earlier boot is not resumed: {r.attempts(f)}",
        )
        d.close()
        return "a number is launched at most once: with or without folder and mark, fenced when the unit never came, settled by the records when it had run, never resumed from another boot"


@row("a call in flight is left alone or given up", (9, 11, 49, 61))
def a_call_in_flight_is_left_alone_or_given_up():
    """The call in flight: this process's own call under the limit is left alone (11); over the limit the
    number is given up, fenced, never answered with a stop, and a late unit runs nothing (9); a call of a
    process that is gone gets no grace; five calls in a row that hit the limit are given up each and a
    sixth launch still runs; an effect dispatch with a mark is fenced, whatever records lie there, and the
    effect goes back to approved (49)."""
    with bench("a call in flight is left alone or given up", times={"launch_limit": 6.0}) as b:
        d = Drive(b, run=True)
        r = Reader(b.home)
        b.set_faults([{"prog": "systemd-run", "has": ["k_e.py"], "before": 2.0, "count": 1}])
        e = admit(b, d, b.order("k_e", {"sleep": 0.3, "result": {"text": "e"}}, gpu=0))
        wait_until(lambda: b.launched(b.unit(e, 1)), 10, "the call in flight")
        time.sleep(1.0)  # guard: fixed-wait: the call in flight must prove no fence yet, not that the answer has not come
        ok(
            r.state(e) == "starting" and not os.path.exists(os.path.join(b.folder(e, 1), "claim")) and len(r.attempts(e)) == 1 and len(b.launched(b.unit(e, 1))) == 1,
            f"this process's call under the limit is left alone: {r.state(e)} {r.attempts(e)}",
        )
        ok(settled(r, e, timeout=20) == "succeeded" and len(r.attempts(e)) == 1 and len(b.starts(e, 1)) == 1, "it runs once on its number")
        one_launch(b, e, 1, delay=2.0)
        b.set_faults([{"prog": "systemd-run", "has": ["k_f.py"], "detach": True, "before": 8.0, "count": 1}])
        f = admit(b, d, b.order("k_f", {"sleep": 0.3, "result": {"text": "f"}}, gpu=1))
        delayed = b.fault_call("launch", b.unit(f, 1))
        wait_until(lambda: len(r.attempts(f)) == 2, 20, "the number given up at the limit and tried under the next")
        ok(settled(r, f, timeout=30) == "succeeded" and [x["outcome"] for x in r.attempts(f)] == ["never_ran", "success"], f"given up at the limit: {r.attempts(f)}")
        ok(b.stopped_calls(b.unit(f, 1)) == [], "a call that hit the limit is not answered with a stop")
        ok(b.launched(b.unit(f, 2))[0]["t"] - delayed["t"] >= 5.5, "the service abandoned its own call before the 6 s grace elapsed")
        one_launch(b, f, 1, delay=8.0, detached=True, rejected=True)
        one_launch(b, f, 2)
        terminal_once(r, f, "succeeded")
        b.set_faults([{"prog": "systemd-run", "has": ["k_g.py"], "detach": True, "before": 3.5, "count": 1}])
        g = admit(b, d, b.order("k_g", {"sleep": 0.3, "result": {"text": "g"}}, gpu=0))
        flight = b.fault_call("launch", b.unit(g, 1))
        ok(flight.get("detached") and flight["mark"], "#9/11: expected a marked call already held by the detached child")
        d.kill()
        pending_attempt(b, r, g, "starting", "gpu0", "#9/11")
        folder = Path(b.folder(g, 1))
        order = read(folder / "order.json")
        ok(
            order and order["job"] == g and order["attempt"] == 1 and order["request"]["w"]["ran"] == b.ran and (folder / "launching").is_file() and not (folder / "claim").exists(),
            "#9/11: expected order and mark but no claim at crash",
        )
        d = Drive(b, run=True)
        wait_until(lambda: os.path.exists(os.path.join(b.folder(g, 1), "claim")), 5, "the fence right after the restart: no grace for a call of a process that is gone")
        ok(
            settled(r, g, timeout=30) == "succeeded"
            and [x["outcome"] for x in r.attempts(g)] == ["never_ran", "success"]
            and not b.starts(g, 1)
            and len(b.starts(g, 2)) == 1
            and b.stopped_calls(b.unit(g, 1)) == [],
            f"the unit that arrived late found the fence: {r.attempts(g)} runs {len(b.starts(g, 1))}",
        )
        one_launch(b, g, 1, delay=3.5, detached=True, rejected=True)
        one_launch(b, g, 2)
        terminal_once(r, g, "succeeded")
        # five launches in a row that never answer: each given up at the limit, the fifth ends the job, and a sixth job still launches
        b.set_faults([{"prog": "systemd-run", "has": ["k_t1.py"], "detach": True, "before": 12.0, "count": 5}])
        t1 = admit(b, d, b.order("k_t1", {"sleep": 0.3}, gpu=0))
        ok(
            settled(r, t1, timeout=50) == "failed"
            and r.job(t1)["last_code"] == "launch_failed"
            and [x["outcome"] for x in r.attempts(t1)] == ["never_ran"] * 5
            and all(len(b.launched(b.unit(t1, n))) == 1 for n in range(1, 6))
            and not any(b.starts(t1, n) for n in range(1, 6)),
            f"five numbers given up, then launch_failed: {r.state(t1)} {r.job(t1)['last_code']} {[x['outcome'] for x in r.attempts(t1)]}",
        )
        t6 = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "six"}}, gpu=1))
        ok(settled(r, t6, timeout=30) == "succeeded" and len(b.launched(b.unit(t6, 1))) == 1 and len(b.starts(t6, 1)) == 1, "the sixth launch still runs")
        for n in range(1, 6):
            one_launch(b, t1, n, delay=12.0, detached=True, rejected=True)
        one_launch(b, t6, 1)
        terminal_once(r, t1, "failed")
        terminal_once(r, t6, "succeeded")
        d.close()
        ran = [(e, 1), (f, 2), (g, 2), (t6, 1)]
        rejected = [(f, 1), (g, 1)] + [(t1, n) for n in range(1, 6)]
        launch_history(b, ran, rejected)
        for job, n in ran:
            ok(r.attempts(job)[n - 1]["claim"] == b.starts(job, n)[0]["inv"], f"{job} a{n}: recovered claim differs from the worker's invocation")
        d = Drive(b)
        h = admit(b, d, b.order("t", {"sleep": 0.3, "proposal": [{"n": 1}], "receipt": {"state": "applied", "source": "receiver"}}, gpu=0))
        must_apply(b, d, r, h, "start", {"resource": "gpu0"})
        must_apply(b, d, r, h, "exit_proposal", {"attempt": 1, "effects": [{"n": 1, "payload_hash": HASH, "receiver": "file_task", "keyed": True}]})
        os.makedirs(os.path.join(b.runtime, h, "payload"), 0o700, exist_ok=True)
        write_file(os.path.join(b.runtime, h, "payload", "effect-1.json"), PAYLOAD)
        must_apply(b, d, r, h, "approve", {"effect": 1, "payload_hash": HASH, "payload": True})
        must_apply(b, d, r, h, "start", {"resource": "cpu1"})
        key = r.effects(h)[0]["receiver_key"]
        payload = os.path.join(b.runtime, h, "payload", "effect-1.json")
        marked = prepared_dispatch(b, r, h, 2, effect={"n": 1, "key": key, "payload_path": payload, "payload_hash": HASH})
        write_file(os.path.join(b.folder(h, 2), "exit.json"), EXIT_OK)  # records of an older invocation beside the fence
        write_file(os.path.join(b.folder(h, 2), "receipt.json"), {"n": 1, "state": "applied", "source": "receiver"})
        d.close()
        crash_at_open(b, r, "#49")
        pending_attempt(b, r, h, "starting", "cpu1", "#49", n=2)
        folder = Path(b.folder(h, 2))
        ok(
            key
            and r.attempts(h)[1]["effect_n"] == 1
            and r.effects(h)[0]["attempt_n"] == 2
            and read(folder / "order.json") == marked
            and (folder / "launching").is_file()
            and not (folder / "claim").exists()
            and b.unit(h, 2) + ".service" not in b.units()
            and not b.launched(b.unit(h, 2))
            and not b.runs(h, 2),
            "#49: expected the marked effect, no claim, call or receiver before recovery",
        )
        d = Drive(b, run=True)
        ok(settled(r, h, timeout=40) == "succeeded" and [x["outcome"] for x in r.attempts(h)] == ["proposal", "never_ran", "success"], f"the fenced effect attempt: {r.attempts(h)}")
        eff = r.effects(h)[0]
        ok(
            eff["state"] == "applied" and eff["attempt_n"] == 3 and len(b.launched(b.unit(h, 2))) == 0 and len(b.launched(b.unit(h, 3))) == 1,
            f"the effect goes back to approved and is dispatched under the next number: {eff}",
        )
        start = b.starts(h, 3)[0]
        fence(b, h, 2)
        ok(not b.starts(h, 2) and not b.stopped_calls(b.unit(h, 2)) and not r.slots(), "#49: fenced effect ran, was stopped or retained a slot")
        one_launch(b, h, 3)
        terminal_once(r, h, "succeeded")
        ok(
            start["effect"]["n"] == 1
            and start["effect"]["key"] == eff["receiver_key"] == key
            and start["effect"]["payload_path"] == payload
            and start["effect"]["payload_hash"] == HASH
            and start["payload_ok"] is True,
            f"order.json of an effect attempt carries number, key, payload path and hash: {start.get('effect')}",
        )
        d.close()
        launch_history(b, ran + [(h, 3)], rejected)
        return (
            "a call in flight under the limit is left alone; over the limit the number is given up and fenced without a stop; a dead process's call gets no grace; "
            "five given-up launches, a sixth runs; a fenced effect dispatch returns to approved"
        )


@row("stopped means stopped", (20, 23, 60))
def stopped_means_stopped():
    """Stopped means stopped (4.4): no answer is neither stopped nor absent; a deactivating unit is not
    settled before its record; an attempt of an earlier boot needs no answer. The database's lock is held
    across no call to systemd: the door answers while a question to systemd waits."""
    with bench("stopped means stopped", times={"timeout_stop": 6}) as b:  # an ExecStopPost longer than TimeoutStopSec is killed: the delay must fit
        d = Drive(b, run=True)
        r = Reader(b.home)
        a = admit(b, d, b.order("t", {"sleep": 2, "result": {"text": "a"}}, gpu=0))
        unit = b.unit(a, 1)
        wait_until(lambda: b.starts(a, 1), 20, "the worker to start")
        b.set_faults([{"prog": "systemctl", "has": ["show", unit], "silent": True}])
        wait_until(lambda: read(os.path.join(b.folder(a, 1), "exit.json")) == EXIT_OK, 20, "the exit record")
        silence = b.completed(b.fault_call("show", unit, since=time.time()))
        ok(silence.get("silent"), f"expected silence on the stopped attempt, got {silence}")
        time.sleep(1.5)  # guard: fixed-wait: silence must prove nothing is settled, not a race won
        ok(r.state(a) == "running" and any(s["job"] == a for s in r.slots()) and r.attempts(a)[0]["outcome"] is None, f"on silence nothing is settled: {r.state(a)} {r.slots()}")
        b.set_faults([])
        ok(settled(r, a, timeout=20) == "succeeded", "with an answer it settles")
        # the lock: systemd is slow, the door answers at once
        b.set_faults([{"prog": "systemctl", "has": ["show"], "before": 4.0, "count": 1}])
        l = admit(b, d, b.order("t", {"sleep": 8, "result": {"text": "l"}}, gpu=0))
        wait_until(lambda: b.launched(b.unit(l, 1)), 15, "the job whose unit is asked about")
        slow = b.fault_call("show", b.unit(l, 1))
        t0 = time.monotonic()
        ans = d.cmd(cmd="admit", key="k-lock", order=b.order("t", {"sleep": 0.3, "result": {"text": "lock"}}, gpu=None))
        took = time.monotonic() - t0
        ok(ans.get("ok") and took < 1.5, f"the door answered in {took:.1f}s while systemd was slow: no lock is held across a call to systemd")
        answered = time.time()
        delayed = b.completed(slow)
        ok(delayed["sent"] >= answered and delayed["sent"] - slow["t"] >= 3.99, "the exact-unit query was not held across the admission")
        b.set_faults([])
        b.set_helper_faults({"exit_record_delay": 2.5})
        bb = admit(b, d, b.order("t", {"sleep": 0.2, "result": {"text": "b"}}, gpu=1))
        wait_until(lambda: [x for x in b.runs(bb, 1) if x["ev"] == "end"], 20, "the worker to end")
        end = time.monotonic() + 1.5
        while time.monotonic() < end:
            ok(
                not os.path.exists(os.path.join(b.folder(bb, 1), "exit.json")) and r.attempts(bb)[0]["outcome"] is None and any(s["job"] == bb for s in r.slots()),
                f"a deactivating unit is settled before its record: {r.attempts(bb)}",
            )
            time.sleep(0.1)
        ok(settled(r, bb, timeout=20) == "succeeded" and [s for s in r.slots() if s["job"] == bb] == [], "settled once the record is there")
        b.set_helper_faults({})
        wait_until(lambda: r.slots() == [], 25, "the jobs of the lock probe to settle")
        d.close()
        d = Drive(b)
        c = admit(b, d, b.order("t", {"sleep": 0.2, "result": {"text": "c"}}, gpu=1))
        must_apply(b, d, r, c, "start", {"resource": "gpu1"})
        folder = prepare_by_hand(b, c, 1, mark=True)
        claim_by_hand(folder, "inv-c")
        write_file(os.path.join(folder, "exit.json"), EXIT_OK)
        write_file(os.path.join(folder, "result.json"), {"location": "tmpfs"})
        r.run_sql("UPDATE attempts SET boot_id='another-boot' WHERE job=? AND n=1", (c,))
        marked = admit(b, d, b.order("t", {"result": {"text": "marked"}}, gpu=0))
        must_apply(b, d, r, marked, "start", {"resource": "gpu0"})
        prepared_dispatch(b, r, marked, 1)
        current = b.unit(marked, 1)
        d.close()
        b.set_faults([{"prog": "systemctl", "has": ["show", u], "silent": True} for u in (b.unit(c, 1), current)])
        d = Drive(b, run=True)
        quiet = b.fault_call("show", current)
        ok(b.completed(quiet).get("silent") and quiet["fences"][current + ".service"] == fence(b, marked, 1), "#60: no silent query with the revoked link in place")
        ok(settled(r, c, timeout=15) == "succeeded" and [s for s in r.slots() if s["job"] == c] == [], f"an attempt of an earlier boot counts as stopped whatever systemd says: {r.state(c)}")
        pending_attempt(b, r, marked, "starting", "gpu0", "#60")
        b.set_faults([])
        ok(
            settled(r, marked) == "succeeded" and [x["outcome"] for x in r.attempts(marked)] == ["never_ran", "success"] and not b.launched(current),
            "#60: the answer must allow one release, never a relaunch",
        )
        d.close()
        return "no answer keeps the slot; the door answers while systemd is slow; a deactivating unit settles only with its record; an earlier boot proves the stop"


@row("stopped attempts settle once", (24, 25, 40, 41))
def stopped_attempts_settle_once():
    """Stopped attempts with their records settle once (24, 25): a success, a late result under
    cancelling that stays on its attempt (40), a lost attempt, a cancellation without records; kill and
    start again commits nothing more (41)."""
    with bench("stopped attempts settle once") as b:
        d = Drive(b)
        r = Reader(b.home)
        a = admit(b, d, b.order("podcast", {"sleep": 0.2, "result": RESULT}, gpu=0))
        must_apply(b, d, r, a, "start", {"resource": "gpu0"})
        must_apply(b, d, r, a, "launch_ok", {"attempt": 1})
        bb = admit(b, d, b.order("podcast", {"sleep": 0.2, "result": RESULT}, gpu=1))
        must_apply(b, d, r, bb, "start", {"resource": "gpu1"})
        must_apply(b, d, r, bb, "launch_ok", {"attempt": 1})
        must_apply(b, d, r, bb, "cancel")
        for jid, inv in ((a, "inv-a"), (bb, "inv-b")):
            folder = prepare_by_hand(b, jid, 1, mark=True, order=hand_order(b, jid, 1, "podcast", {"sleep": 0.2}))
            claim_by_hand(folder, inv)
            write_file(os.path.join(folder, "exit.json"), EXIT_OK)
            write_file(os.path.join(folder, "result.json"), RESULT)
        c = admit(b, d, b.order("t", {"sleep": 1}, gpu=None))
        must_apply(b, d, r, c, "start", {"resource": "cpu1"})
        claim_by_hand(prepare_by_hand(b, c, 1), "inv-c")
        e = admit(b, d, b.order("t", {"sleep": 1}, gpu=None))
        must_apply(b, d, r, e, "start", {"resource": "cpu2"})
        must_apply(b, d, r, e, "cancel")
        claim_by_hand(prepare_by_hand(b, e, 1), "inv-e")
        d.close()
        crash_at_open(b, r, "#24/25/40")
        for job, state, resource, inv in ((a, "running", "gpu0", "inv-a"), (bb, "cancelling", "gpu1", "inv-b")):
            pending_attempt(b, r, job, state, resource, "#24/25/40")
            folder = Path(b.folder(job, 1))
            ok(
                read(folder / "exit.json") == EXIT_OK and read(folder / "result.json") == RESULT and (folder / "claim").read_text() == inv and b.unit(job, 1) + ".service" not in b.units(),
                f"#24/25/40: expected stopped {job} with intact records before recovery",
            )
        d = Drive(b, run=True)
        for jid in (a, bb, c, e):
            wait_until(lambda: r.state(jid) in ("retry_wait", "succeeded", "failed", "cancelled"), 30, f"{jid} to settle (it is {r.state(jid)})")
        ja, jb, jc, je = r.job(a), r.job(bb), r.job(c), r.job(e)
        ok(
            ja["state"] == "succeeded" and json.loads(ja["result"] or "null") == RESULT and r.terminal_news(a) == ["succeeded"],
            f"a stopped attempt with its records succeeds once: {ja['state']} {ja['last_code']}",
        )
        ok(r.attempts(a)[0]["outcome"] == "success" and json.loads(r.attempts(a)[0]["result"] or "null") == RESULT and r.attempts(a)[0]["claim"] == "inv-a", f"the attempt of a: {r.attempts(a)}")
        ok(jb["state"] == "cancelled" and jb["result"] is None and r.terminal_news(bb) == ["cancelled"], f"a late result under cancelling ends cancelled, not succeeded: {jb['state']}")
        ok(r.attempts(bb)[0]["outcome"] == "success" and json.loads(r.attempts(bb)[0]["result"] or "null") == RESULT, f"the late result stays on its attempt: {r.attempts(bb)}")
        ok(
            jc["state"] == "retry_wait" and jc["last_code"] == "lost" and r.attempts(c)[0]["outcome"] == "lost" and r.slots() == [],
            f"a run without any record is lost: {jc['state']} {jc['last_code']}",
        )
        ok(je["state"] == "cancelled" and r.attempts(e)[0]["outcome"] == "lost" and r.terminal_news(e) == ["cancelled"], f"a cancellation without records is confirmed: {je['state']}")
        snap, runs, calls = r.whole(), len(b.runs()), len(b.calls())
        d.kill()
        ok(
            r.whole() == snap and not r.slots() and not runs and not any(c["prog"] == "systemd-run" for c in b.calls()),
            "#41: the confirmed attempts must be unchanged, slot-free and not relaunched at crash",
        )
        d = Drive(b, run=True)
        time.sleep(2.0)  # guard: fixed-wait: a restart must prove no second outcome, not that the pass has not run
        ok(r.whole() == snap and len(b.runs()) == runs and not [x for x in b.calls()[calls:] if x["prog"] == "systemd-run"], "kill and start again: no second outcome, no news, no launch")
        d.close()
        return "stopped attempts settle once by their records; a late result stays on its attempt under cancelling; nothing is settled twice"


@row("effects are attempts", (21, 22, 48, 50, 51, 71))
def effects_are_attempts():
    """Effects are attempts: a proposal opens awaiting_user without slot or unit (48); approval wakes the
    scheduler; the effect runs on a CPU slot with number, key, payload path and hash in order.json; a
    receipt applied succeeds, not_applied fails (22, 51), a local one fails as payload_lost; no receipt is
    uncertain and never retried (21, 50), a keyed effect with a retryable exit is tried again under the
    stored key; a strict kind's tmp, payload and result are on the runtime folder (0700, files 0600), its
    text never in the database, and the strict tmp of a settled attempt goes, whoever committed it (71)."""
    with bench("effects are attempts") as b:
        d = Drive(b, run=True)
        r = Reader(b.home)
        a = admit(b, d, b.order("t", {"sleep": 1.0, "result": {"text": "made up"}, "proposal": [{"n": 1, "payload": PAYLOAD.decode()}], "receipt": {"state": "applied", "source": "receiver"}}, gpu=0))
        wait_until(lambda: b.starts(a, 1), 20, "the strict work attempt to start")
        s1, folder, rt = b.starts(a, 1)[0], b.folder(a, 1), os.path.join(b.runtime, a)
        tmp = s1.get("tmpdir") or ""
        ok(tmp.startswith(b.runtime + "/") and os.path.isdir(tmp), f"a strict attempt's TMPDIR is its own folder on the runtime folder, there while it runs: {tmp}")
        ok(os.stat(b.runtime).st_dev == os.stat(XDG).st_dev, "the runtime folder is on tmpfs")
        ok(
            (s1.get("payload_dir") or "").startswith(b.runtime + "/") and (s1.get("result_dir") or "").startswith(b.runtime + "/"),
            f"the payload and result folders of a strict job are on the runtime folder: {s1.get('payload_dir')} {s1.get('result_dir')}",
        )
        for p in (b.runtime, rt, os.path.join(rt, "a1"), tmp, os.path.join(rt, "payload"), os.path.join(rt, "result"), os.path.join(b.home, "work", a), folder):
            ok(os.path.isdir(p) and mode(p) == "700", f"{p.replace(b.dir, '.')} should be a folder 0700, got {mode(p) if os.path.exists(p) else 'missing'}")
        for p in ((b.sockpath,) if os.path.exists(b.sockpath) else ()) + (os.path.join(folder, "launching"), os.path.join(folder, "claim"), os.path.join(b.home, "work", a, "revoked")):
            ok(os.path.exists(p) and mode(p) == "600", f"{os.path.basename(p)} should be 0600, got {mode(p) if os.path.exists(p) else 'missing'}")
        wait_until(lambda: r.state(a) == "awaiting_user", 30, "the proposal to open the question")
        text = strict_text(a)
        rt_file = os.path.join(rt, "result", "result.txt")
        ok(os.path.exists(rt_file) and mode(rt_file) == "600" and open(rt_file).read() == text, "the strict result is on the runtime folder, 0600")
        ok(mode(os.path.join(folder, "exit.json")) == "600", "exit.json 0600")
        ok(r.job(a)["result"] is None and r.attempts(a)[0]["result"] is None, "no strict text in the database")
        no_private_text(b, (text, "tmpfs"))
        ok(
            r.slots() == [] and b.units() == [] and r.effects(a)[0]["state"] == "proposed" and r.effects(a)[0]["payload_hash"] == HASH,
            f"awaiting_user holds no slot or unit: {r.slots()} {b.units()} {r.effects(a)}",
        )
        # it goes at the pass that sees the attempt settled, not in the commit
        wait_until(lambda: not os.path.exists(os.path.join(rt, "a1", "tmp")), 10, "the strict tmp of the settled work attempt to go")
        must_apply(b, d, r, a, "approve", {"effect": 1, "payload_hash": HASH, "payload": True})
        slot = wait_until(lambda: [s for s in r.slots() if s["job"] == a], 20, "the effect attempt to take a slot")[0]
        ok(slot["resource"] in ("cpu1", "cpu2") and slot["attempt_n"] == 2, f"the effect attempt runs on a CPU slot: {slot}")
        ok(settled(r, a, timeout=30) == "succeeded", f"the applied receipt should succeed, got {r.state(a)}")
        atts, eff = r.attempts(a), r.effects(a)[0]
        ok(
            [x["outcome"] for x in atts] == ["proposal", "success"]
            and atts[1]["kind"] == "effect"
            and atts[1]["effect_n"] == 1
            and eff["state"] == "applied"
            and (json.loads(atts[1]["receipt"]) if atts[1]["receipt"] else {}) == {"n": 1, "state": "applied", "source": "receiver"},
            f"the effect attempt and its receipt: {atts} {eff}",
        )
        start = b.starts(a, 2)[0]
        ok(start["payload_ok"] is True and start["effect"]["key"] == eff["receiver_key"] and start["effect"]["payload_hash"] == HASH, f"order.json of the effect attempt: {start.get('effect')}")
        wait_until(lambda: not os.path.exists(os.path.join(rt, "a2", "tmp")), 10, "the strict tmp of the settled effect attempt to go")
        bb = admit(b, d, b.order("t", {"sleep": 0.5, "proposal": [{"n": 1, "payload": PAYLOAD.decode()}]}, gpu=1))
        wait_until(lambda: r.state(bb) == "awaiting_user", 30, "the second proposal")
        must_apply(b, d, r, bb, "approve", {"effect": 1, "payload_hash": HASH, "payload": True})
        wait_until(lambda: r.state(bb) == "uncertain", 30, "a run without a receipt to become uncertain")
        time.sleep(2.0)  # guard: fixed-wait: uncertain must prove it is never retried, not that a retry has not come
        ok(
            len(r.attempts(bb)) == 2 and r.attempts(bb)[1]["outcome"] == "unknown" and r.effects(bb)[0]["state"] == "unknown" and r.slots() == [],
            f"uncertain is never retried: {r.attempts(bb)} {r.effects(bb)}",
        )
        # a keyed effect whose attempt exits 75 without a receipt is waited for and tried again under the stored key (21, 50)
        k = admit(
            b,
            d,
            b.order("t", {"sleep": 0.3, "proposal": [{"n": 1, "payload": PAYLOAD.decode()}], "exit": 75, "exit_at": 2, "receipt": {"state": "applied", "source": "receiver"}, "receipt_at": 3}, gpu=0),
        )
        wait_until(lambda: r.state(k) == "awaiting_user", 30, "the third proposal")
        os.makedirs(os.path.join(b.runtime, k, "payload"), 0o700, exist_ok=True)
        write_file(os.path.join(b.runtime, k, "payload", "effect-1.json"), PAYLOAD)
        must_apply(b, d, r, k, "approve", {"effect": 1, "payload_hash": HASH, "payload": True})
        wait_until(lambda: r.state(k) == "retry_wait" and len(r.attempts(k)) == 2, 30, "a keyed effect that exited 75 without a receipt to be waited for")
        key = b.starts(k, 2)[0]["effect"]["key"]
        ok(
            r.job(k)["last_code"] == "retry_later" and r.attempts(k)[1]["outcome"] == "retryable" and r.effects(k)[0]["state"] == "dispatched",
            f"the keyed effect is tried again, not uncertain: {r.job(k)['last_code']} {r.attempts(k)[1]['outcome']} {r.effects(k)[0]['state']}",
        )
        retry_due_now(r, k)
        ok(
            settled(r, k, timeout=40) == "succeeded" and b.starts(k, 3)[0]["effect"]["key"] == key == r.effects(k)[0]["receiver_key"] and r.attempts(k)[2]["outcome"] == "success",
            "the next number carries the stored key",
        )
        d.close()
    with bench("effects are attempts") as b:  # a fresh world for the door-built attempts: the door, then the service
        r = Reader(b.home)
        d = Drive(b)

        def build(res, gpu, resource):
            x = admit(b, d, b.order("t", {"sleep": 0.3, "proposal": [{"n": 1, "payload": PAYLOAD.decode()}]}, gpu=gpu))
            must_apply(b, d, r, x, "start", {"resource": (f"gpu{gpu}" if gpu is not None else "cpu1")})
            must_apply(b, d, r, x, "exit_proposal", {"attempt": 1, "effects": [{"n": 1, "payload_hash": HASH, "receiver": "file_task", "keyed": True}]})
            must_apply(b, d, r, x, "approve", {"effect": 1, "payload_hash": HASH, "payload": True})
            must_apply(b, d, r, x, "start", {"resource": resource})
            folder = prepare_by_hand(b, x, 2, mark=True)
            claim_by_hand(folder, "inv-" + res)
            write_file(os.path.join(folder, "receipt.json"), {"n": 1, "state": "applied" if res == "applied" else "not_applied", "source": "local" if res == "local" else "receiver"})
            return (x, res)

        built = [build("applied", 0, "cpu1"), build("not_applied", 1, "cpu2")]
        d.close()
        d = Drive(b, run=True)
        for x, res in built:
            settled(r, x, timeout=30)
        want = {"applied": ("succeeded", "success", "applied", None), "not_applied": ("failed", "fatal", "not_applied", "not_applied")}
        for x, res in built:
            j, att, ef = r.job(x), r.attempts(x)[1], r.effects(x)[0]
            ok((j["state"], att["outcome"], ef["state"], j["last_code"]) == want[res], f"a receipt {res}: expected {want[res]}, got {(j['state'], att['outcome'], ef['state'], j['last_code'])}")
        ok(all(j["result"] is None for j in r.rows("SELECT result FROM jobs")) and all(x["result"] is None for x in r.rows("SELECT result FROM attempts")), "no strict result in the database (8.1)")
        d.close()
        return (
            "effects as attempts: proposal, approval, a CPU slot, the key and payload hash in order.json, "
            "applied and not_applied by receipt, uncertain without one, a keyed retry under the stored key; "
            "strict files on tmpfs with their modes, nothing in the database, strict tmp gone"
        )


@row("SIGTERM ends the service, not the unit")
def sigterm_ends_the_service_not_the_unit():
    """SIGTERM (9.6): the service ends within 10 s, sends no stop, the unit keeps running; the next
    start finds it and the job ends once. The same with a launch call in flight: no stop for its unit,
    the late unit of the fenced number runs nothing."""
    with bench("SIGTERM ends the service, not the unit") as b:
        d = Drive(b, run=True)
        r = Reader(b.home)
        jid = admit(b, d, b.order("t", {"sleep": 12, "result": {"text": "a"}}, gpu=0))
        unit = b.unit(jid, 1)
        wait_until(lambda: b.starts(jid, 1) and r.state(jid) == "running", 20, "the worker to run")
        rc, took = d.sigterm()
        ok(rc == 0 and took <= 10, f"SIGTERM should end the service with 0 within 10 s, got {rc} after {took:.1f}s; log: {d.tail()}")
        ok(b.show(unit).get(unit, {}).get("ActiveState") == "active" and not b.stop_calls(unit) and not b.kill_calls(unit), "the unit keeps running: no stop is sent")
        ok(r.state(jid) == "running" and any(s["job"] == jid for s in r.slots()) and r.attempts(jid)[0]["outcome"] is None, f"the job stays as it was: {r.state(jid)} {r.slots()}")
        d = Drive(b, run=True)
        ok(settled(r, jid, timeout=30) == "succeeded" and len(b.starts(jid, 1)) == 1 and r.terminal_news(jid) == ["succeeded"], "the next start finds it and it ends once")
        b.set_faults([{"prog": "systemd-run", "has": ["k_h.py"], "before": 5.0, "detach": True, "count": 1}])
        y = admit(b, d, b.order("k_h", {"sleep": 2, "result": {"text": "y"}}, gpu=1))
        flight = b.fault_call("launch", b.unit(y, 1))
        ok(flight.get("detached") and flight["mark"] and not (Path(b.folder(y, 1)) / "claim").exists(), "expected a real outstanding launch before SIGTERM")
        rc, took = d.sigterm()
        ok(rc == 0 and took <= 10, f"SIGTERM with a call in flight should end the service with 0 within 10 s, got {rc} after {took:.1f}s; log: {d.tail()}")
        ok(b.stopped_calls(b.unit(y, 1)) == [], "no stop is sent for the unit whose launch was in flight")
        d = Drive(b, run=True)
        one_launch(b, y, 1, delay=5.0, detached=True, rejected=True)
        ok(
            settled(r, y, timeout=30) == "succeeded" and not b.starts(y, 1) and len(b.starts(y, 2)) == 1 and b.stopped_calls(b.unit(y, 1)) == [],
            f"the number whose call was in flight is fenced, its late unit runs nothing, the next number runs: {r.attempts(y)} runs {len(b.starts(y, 1))}",
        )
        d.close()
        one_launch(b, y, 2)
        ok([a["outcome"] for a in r.attempts(y)] == ["never_ran", "success"] and not r.slots(), "a SIGTERM in flight must fence number one and settle number two once")
        terminal_once(r, y, "succeeded")
        launch_history(b, [(jid, 1), (y, 2)], [(y, 1)])
        for job, n in ((jid, 1), (y, 2)):
            ok(r.attempts(job)[n - 1]["claim"] == b.starts(job, n)[0]["inv"], f"{job} a{n}: wrong recorded claim after SIGTERM")
        return "SIGTERM: exit 0 within 10 s, no stop sent, the unit keeps running and is found again by the next start; the same with a call in flight"


def start_time(b, jid, n):
    s = b.starts(jid, n)
    return s[0]["t"] if s else None


@row("jobs start in sequence order", (6, 44))
def jobs_start_in_sequence_order():
    """6.2 and 1: jobs start in seq order, a busy resource is skipped, a due retry keeps its place, a job
    held by a running job of its match key or of a key it replaces waits for it and starts then; one slow
    systemd-run holds up no other start."""
    with bench("jobs start in sequence order") as b:
        d = Drive(b)
        r = Reader(b.home)
        i = admit(b, d, b.order("t", {"sleep": 0.8, "result": {"text": "i"}}, gpu=0, match="m-i"))
        must_apply(b, d, r, i, "start", {"resource": "gpu0"})
        must_apply(b, d, r, i, "exit_retryable", {"attempt": 1, "code": "voices_failed", "exit": {"result": "exit-code", "code": "exited", "status": "75"}})
        retry_due_now(r, i)
        j = admit(b, d, b.order("t", {"sleep": 0.8, "result": {"text": "j"}}, gpu=0, match="m-j"))
        d.close()
        crash_at_open(b, r, "#44")
        ok(
            r.state(i) == "retry_wait"
            and text_time(r.job(i)["retry_at"]) <= time.time()
            and len(r.attempts(i)) == 1
            and r.state(j) == "queued"
            and not r.attempts(j)
            and not r.slots()
            and not b.runs(),
            "#44: expected a due retry and a later job, neither dispatched at the crash",
        )
        d = Drive(b, run=True)
        names = {"i": i, "j": j}
        for name, gpu, sleep in (("a", 0, 3), ("b", 0, 0.8), ("c", 1, 0.8)):
            names[name] = admit(b, d, b.order("t", {"sleep": sleep, "result": {"text": name}}, gpu=gpu, match="m-" + name))
        for jid in names.values():
            settled(r, jid, timeout=60)
        t = {k: start_time(b, v, 2 if k == "i" else 1) for k, v in names.items()}
        ok(all(t.values()) and t["i"] < t["j"] < t["a"] < t["b"], f"GPU 0 in seq order, the due retry in its place: {t}")
        ok(t["c"] < t["j"], f"a job on GPU 1 does not wait for the two on GPU 0: {t}")
        dd = admit(b, d, b.order("t", {"sleep": 3, "result": {"text": "d"}}, gpu=1, match="m-d"))
        wait_until(lambda: r.state(dd) == "running", 20, "the job that holds others")
        f = admit(b, d, b.order("t", {"sleep": 0.8, "result": {"text": "f"}}, gpu=0, match="m-f", replaces=["m-d"]))
        e = admit(b, d, b.order("t", {"sleep": 0.8, "result": {"text": "e"}}, gpu=0, match="m-d"))  # after f: a later order would replace a waiting job of a listed key
        g = admit(b, d, b.order("t", {"sleep": 0.8, "result": {"text": "g"}}, gpu=0, match="m-g"))
        wait_until(lambda: r.state(g) == "running", 20, "the job that is not held")
        time.sleep(1.0)  # guard: fixed-wait: held jobs must prove they wait, not that the holder has not ended
        ok(r.state(e) == "queued" and r.state(f) == "queued" and r.attempts(e) == [] and r.attempts(f) == [], f"held jobs wait: {r.state(e)} {r.state(f)}")
        for jid in (dd, e, f, g):
            settled(r, jid, timeout=60)
        d_end = [x for x in b.runs(dd, 1) if x["ev"] == "end"][0]["t"]
        te, tf = start_time(b, e, 1), start_time(b, f, 1)
        ok(te >= d_end and tf >= d_end and tf < te, f"the held jobs start after the holder ended, in order: d ended {d_end:.2f} f {tf:.2f} e {te:.2f}")
        # one slow systemd-run holds up no other start
        b.set_faults([{"prog": "systemd-run", "has": ["k_slow.py"], "before": 3.0, "count": 1}])
        slow = admit(b, d, b.order("k_slow", {"sleep": 0.3, "result": {"text": "s"}}, gpu=0, match="m-slow"))
        quick = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "q"}}, gpu=1, match="m-quick"))
        settled(r, slow, timeout=30)
        settled(r, quick, timeout=30)
        one_launch(b, slow, 1, delay=3.0)
        one_launch(b, quick, 1)
        one_launch(b, i, 2)
        ts, tq = start_time(b, slow, 1), start_time(b, quick, 1)
        ok(ts and tq and tq < ts - 2.0, f"a slow launch on GPU 0 held up the job on GPU 1: the quick one started {tq - ts:+.1f}s around the slow one")
        ok(
            all(len(r.attempts(x)) == 1 for k, x in names.items() if k != "i") and [x["outcome"] for x in r.attempts(i)] == ["retryable", "success"],
            f"one attempt row per number for jobs admitted before the start: {[len(r.attempts(x)) for x in names.values()]}",
        )
        d.close()
        return "seq order per resource, a busy GPU skipped, a due retry keeps its place, held jobs start when the holder ends, a slow launch holds up nobody"


@row("many jobs and cancels keep resources exclusive")
def many_jobs_and_cancels_keep_resources_exclusive():
    """Under 500 short jobs with 60 cancels in between (every cancelled worker ignores TERM, so its unit
    lingers about a second): never a second unit going on a GPU or a third without, in every slot sample,
    every unit sample and the file's times; every job ends once, no number runs twice, one call per
    attempt, nothing left, at most 150 calls to systemd in a second."""
    with bench("many jobs and cancels keep resources exclusive") as b:
        d = Drive(b, run=True)
        r = Reader(b.home)
        total = 500
        gpus = [0] * 250 + [1] * 125 + [None] * 125
        random.Random(4).shuffle(gpus)
        stop = threading.Event()
        ids = []
        seen = {"slots": [], "live": [], "errors": []}
        lock = threading.Lock()
        gmap = {}

        def sampler():
            """20 Hz: the slot rows; 4 Hz: the units systemd says are going, per resource."""
            own = Reader(b.home)
            tick = 0
            while not stop.is_set():
                try:
                    with lock:
                        seen["slots"].append((time.time(), [(x["resource"], x["job"], x["attempt_n"]) for x in own.slots()]))
                    if tick % 5 == 0:
                        units = b.listing()
                        live = {}
                        for u in units:
                            m = re.fullmatch(re.escape(b.prefix) + r"-(q-[0-9a-f]{32})-a\d+", u["unit"].removesuffix(".service"))
                            if u.get("active") in ("active", "activating", "deactivating") and m:
                                res = "cpu" if gmap.get(m[1], 0) is None else f"gpu{gmap.get(m[1])}"
                                live[res] = live.get(res, 0) + 1
                        with lock:
                            seen["live"].append((time.time(), live))
                except Exception as e:
                    with lock:
                        seen["errors"].append(str(e))
                tick += 1
                time.sleep(0.05)

        thread = b.monitor(sampler, stop)
        t0 = time.time()
        cancelled = set()
        unfinished = "SELECT count(*) FROM jobs WHERE state IN ('queued','starting','running','cancelling','retry_wait','awaiting_user','uncertain')"
        # the queue holds 32 unfinished jobs (1): 500 come in as it drains, with cancels in between
        ignoring = set()  # every eighth job runs 1.5 s and ignores TERM: its cancel lingers about a second
        deadline = time.monotonic() + 240
        while time.monotonic() < deadline:
            outstanding = r.value(unfinished)
            if len(ids) == total and (len(cancelled) == 60 or not outstanding):
                break
            if len(ids) < total and outstanding < 32:
                stubborn = len(ids) % 8 == 7
                w = {"sleep": 1.5, "result": RESULT, "ignore_term": True} if stubborn else {"sleep": 0.05, "result": RESULT}
                ids.append(admit(b, d, b.order("podcast", w, gpu=gpus[len(ids)])))
                gmap[ids[-1]] = gpus[len(ids) - 1]
                if stubborn:
                    ignoring.add(ids[-1])
            if len(cancelled) < 60:
                # two of three while the worker runs, so that its unit lingers; the third whenever it comes, also before its launch
                states_ = "('running')" if len(cancelled) % 3 else "('starting','running')"
                live = [x["id"] for x in r.rows(f"SELECT id FROM jobs WHERE state IN {states_} ORDER BY random() LIMIT 8") if x["id"] in ignoring and x["id"] not in cancelled]
                if live and len(cancelled) % 3:
                    begun = {x["job"] for x in b.runs() if x["ev"] == "start"}
                    live = [job for job in live if job in begun]
                if live and apply(b, d, r, live[0], "cancel").get("ok"):
                    cancelled.add(live[0])
            time.sleep(0.02)
        ok(len(ids) == total, f"only {len(ids)} of {total} jobs could be admitted in 240 s: the queue never drained")
        ok(len(cancelled) == 60, f"expected 60 distinct successful cancellations, got {len(cancelled)}")
        wait_until(
            lambda: r.value("SELECT count(*) FROM jobs WHERE state IN ('queued','starting','running','cancelling','retry_wait','awaiting_user','uncertain')") == 0, 240, "every one of 500 jobs to end"
        )
        took = time.time() - t0
        stop.set()
        thread.join(timeout=5)
        jobs = r.rows("SELECT id, state, gpu, current_attempt FROM jobs")
        atts = r.rows("SELECT job, n, outcome, dispatched_at, recorded_at FROM attempts")
        states = {}
        for x in jobs:
            states[x["state"]] = states.get(x["state"], 0) + 1
        ok(
            len(jobs) == len(set(ids)) == total and {x["id"] for x in jobs} == set(ids) and states == {"cancelled": 60, "succeeded": total - 60},
            f"expected all 500 admitted jobs, exactly 60 cancelled and 440 succeeded: {states}",
        )
        ok(
            all(x["outcome"] is not None and x["recorded_at"] for x in atts) and r.slots() == [] and r.rows("SELECT * FROM stray_limits") == [] and b.units() == [],
            f"every attempt settled, nothing held or left: slots {r.slots()} units {b.units()}",
        )
        for x in jobs:
            terminal_once(r, x["id"], "cancelled" if x["id"] in cancelled else "succeeded")
            settled_after_record(b, r, x["id"])
        starts = [x for x in b.runs() if x["ev"] == "start"]
        ran = {}
        for x in starts:
            ran[(x["job"], x["n"])] = ran.get((x["job"], x["n"]), 0) + 1
        ok(max(ran.values(), default=0) == 1 and set(ran) <= {(x["job"], x["n"]) for x in atts}, f"no number ran twice: max {max(ran.values(), default=0)}")
        calls = [c for c in b.calls() if c["prog"] == "systemd-run"]
        per_unit = {}
        for c in calls:
            unit = unit_arg(c["args"]).removesuffix(".service")
            per_unit[unit] = per_unit.get(unit, 0) + 1
        # a cancellation committed before the mark launches nothing (4.2): such an attempt has no call and no mark
        uncalled = [x for x in atts if b.unit(x["job"], x["n"]) not in per_unit]
        wrong = [
            (x["job"], x["n"], x["outcome"]) for x in uncalled if x["job"] not in cancelled or x["outcome"] != "never_ran" or os.path.exists(os.path.join(b.folder(x["job"], x["n"]), "launching"))
        ]
        ok(
            max(per_unit.values(), default=0) == 1 and len(calls) + len(uncalled) == len(atts) and not wrong,
            f"one call per attempt, none only where the cancellation came before the mark: {len(calls)} calls, "
            f"{len(uncalled)} without, {len(atts)} attempts, most for one unit {max(per_unit.values(), default=0)}, wrong {wrong[:3]}",
        )
        lingered = sum(1 for j in cancelled if any(x["job"] == j and x["ev"] == "start" for x in starts))
        ok(lingered >= 40, f"at least two of three cancellations must be of running workers: {lingered} of {len(cancelled)}")
        recorded = {(x["job"], x["n"]): x["recorded_at"] for x in atts}
        dispatched = {(x["job"], x["n"]): x["dispatched_at"] for x in atts}
        held, overlaps = {}, 0
        with lock:
            samples, errors, live = seen["slots"], seen["errors"], seen["live"]
        worst = {res: max((l.get(res, 0) for _, l in live), default=0) for res in ("gpu0", "gpu1", "cpu")}
        ok(live and worst["gpu0"] <= 1 and worst["gpu1"] <= 1 and worst["cpu"] <= 2 and max(sum(l.values()) for _, l in live) <= 4, f"units going at once per resource: {worst}")
        for _, slots in samples:
            for resource, jid, n in slots:
                prev = held.get(resource)
                if prev != (jid, n):
                    if prev is not None and recorded.get(prev, "9") > dispatched.get((jid, n), "0"):
                        overlaps += 1
                    held[resource] = (jid, n)
        ok(not errors and overlaps == 0, f"two attempts held one resource at once ({overlaps} overlaps; {errors[:1]})")
        calls = [c for c in b.calls() if "list-units" not in c["args"]]
        busiest = max((sum(1 for c in calls if t <= c["t"] < t + 1) for t in [c["t"] for c in calls]), default=0)
        ok(busiest <= 150, f"{busiest} calls to systemd in one second")
        d.close()
        return (
            f"500 jobs ({states.get('cancelled', 0)} cancelled) in {took:.0f}s: {len(atts)} attempts, "
            f"one call per number but {len(uncalled)} cancelled before their launch, {lingered} cancelled while running, "
            f"no overlap on a resource in {len(samples)} slot samples and {len(live)} unit samples (at most {max(worst.values())} going at once), at most {busiest} systemd calls in a second"
        )


@row("the loop does not spin")
def the_loop_does_not_spin():
    """It does not spin: with nothing to do and with one job running, the loop asks systemd a few times a
    second at most and uses little processor time."""
    with bench("the loop does not spin") as b:
        d = Drive(b, run=True)
        r = Reader(b.home)

        def cpu_seconds():
            with open(f"/proc/{d.proc.pid}/stat") as f:
                parts = f.read().rsplit(")", 1)[1].split()
            return (int(parts[11]) + int(parts[12])) / os.sysconf("SC_CLK_TCK")

        c0, t0 = cpu_seconds(), time.time()
        time.sleep(2.0)  # guard: fixed-wait: the idle rate is calls in a measured window, not a state
        idle = len(b.calls_since(t0)) / 2.0
        idle_cpu = cpu_seconds() - c0
        ok(idle <= 8 and idle_cpu <= 0.1, f"idle: {idle:.1f} systemd calls a second and {idle_cpu:.2f} s of processor in 2 s")
        jid = admit(b, d, b.order("t", {"sleep": 4, "result": {"text": "a"}}, gpu=0))
        wait_until(lambda: r.state(jid) == "running", 20, "the job to run")
        c1, t1 = cpu_seconds(), time.time()
        time.sleep(3.0)  # guard: fixed-wait: the busy rate is calls in a measured window, not a state
        busy = len(b.calls_since(t1)) / 3.0
        busy_cpu = cpu_seconds() - c1
        ok(busy <= 10 and busy_cpu <= 0.5, f"one job running: {busy:.1f} systemd calls a second and {busy_cpu:.2f} s of processor in 3 s")
        ok(settled(r, jid, timeout=20) == "succeeded", "the job ends")
        d.close()
        return f"idle {idle:.1f} calls/s and {idle_cpu:.2f} s processor, one job {busy:.1f} calls/s and {busy_cpu:.2f} s processor"


@row("a failing job stops at its limit")
def a_failing_job_stops_at_its_limit():
    """A job that always fails stops at its limit and says why: a fatal exit at once with its code, a
    retryable one after three counted attempts with the worker's code, launches that never ran after five
    with launch_failed, none of them counted."""
    with bench("a failing job stops at its limit") as b:
        d = Drive(b, run=True)
        r = Reader(b.home)
        b.set_faults([{"prog": "systemd-run", "has": ["k_nr.py"], "exit": 1, "nocall": True}])
        a = admit(b, d, b.order("t", {"exit": 7, "sleep": 0.2}, gpu=0))
        bb = admit(b, d, b.order("t", {"exit": 75, "sleep": 0.3, "failure": "voices_failed"}, gpu=1))
        c = admit(b, d, b.order("k_nr", {"sleep": 0.3, "result": {"text": "c"}}, gpu=None))
        ok(
            settled(r, a, timeout=30) == "failed" and len(r.attempts(a)) == 1 and r.attempts(a)[0]["outcome"] == "fatal" and r.job(a)["last_code"] == "exit_7",
            f"a fatal exit stops at once with its code: {r.attempts(a)} {r.job(a)['last_code']}",
        )
        for count in (1, 2, 3):
            wait_until(lambda: r.state(bb) in ("retry_wait", "failed") and len(r.attempts(bb)) == count, 40, f"attempt {count} of the retryable job (it is {r.state(bb)})")
            if r.state(bb) == "retry_wait":
                retry_due_now(r, bb)
        ok(
            settled(r, bb, timeout=30) == "failed" and [x["outcome"] for x in r.attempts(bb)] == ["retryable"] * 3 and r.job(bb)["last_code"] == "voices_failed" and r.job(bb)["never_ran"] == 0,
            f"three counted attempts, then failed with the worker's code: {r.attempts(bb)} {r.job(bb)['last_code']}",
        )
        ok(
            settled(r, c, timeout=60) == "failed"
            and [x["outcome"] for x in r.attempts(c)] == ["never_ran"] * 5
            and r.job(c)["last_code"] == "launch_failed"
            and r.job(c)["never_ran"] == 5
            and not any(b.starts(c, n) for n in range(1, 6)),
            f"five launches that never ran, then failed launch_failed: {r.attempts(c)} {r.job(c)['last_code']}",
        )
        ok(all(len(b.launched(b.unit(c, n))) == 1 for n in range(1, 6)), "one call for each of the five numbers")
        for n in range(1, 6):
            denial = b.completed(b.fault_call("launch", b.unit(c, n)))
            ok(denial.get("nocall") and denial["reply"] == 1, f"expected the injected launch denial on a{n}: {denial}")
        d.close()
        return "fatal at once with its code; retryable three times then failed with voices_failed; five launches that never ran then launch_failed"


@row("retry pauses grow and are kept in the file", (42, 43, 44))
def retry_pauses_grow_and_are_kept_in_the_file():
    """Growing pauses from the end of the attempt, kept in the file: 30 s after the first, 120 s after
    the second; a restart before the time changes nothing; due, the job is tried again under the next number (43, 44)."""
    with bench("retry pauses grow and are kept in the file") as b:
        d = Drive(b)
        r = Reader(b.home)
        a = admit(b, d, b.order("t", {"sleep": 3.5, "exit": 75, "failure": "voices_failed"}, gpu=0))  # long enough to tell a pause from the start
        must_apply(b, d, r, a, "start", {"resource": "gpu0"})
        must_apply(b, d, r, a, "launch_ok", {"attempt": 1})
        folder = prepare_by_hand(b, a, 1, mark=True, order=hand_order(b, a, 1, "t", {"sleep": 3.5, "exit": 75}))
        claim_by_hand(folder, "inv-a")
        write_file(os.path.join(folder, "exit.json"), {"result": "exit-code", "code": "exited", "status": "75"})
        write_file(os.path.join(folder, "failure.json"), {"code": "voices_failed"})
        d.close()
        crash_at_open(b, r, "#42")
        pending_attempt(b, r, a, "running", "gpu0", "#42")
        ok(
            read(os.path.join(folder, "exit.json")) == {"result": "exit-code", "code": "exited", "status": "75"}
            and read(os.path.join(folder, "failure.json")) == {"code": "voices_failed"}
            and not r.job(a)["retry_at"]
            and not b.launched(b.unit(a, 1)),
            "#42: expected the failed worker's records, no retry_wait or relaunch at the crash",
        )
        d = Drive(b, run=True)
        wait_until(lambda: r.state(a) == "retry_wait", 20, "the exit record to be classified again (42)")
        att = r.attempts(a)[0]
        gap = text_time(r.job(a)["retry_at"]) - text_time(att["recorded_at"])
        ok(att["outcome"] == "retryable" and r.job(a)["last_code"] == "voices_failed" and 28 <= gap <= 32, f"30 s after the end of the attempt, from the end: {gap}")
        due = stamp(time.time() + 2.5)
        r.run_sql("UPDATE jobs SET retry_at=? WHERE id=? AND state='retry_wait'", (due, a))
        d.kill()  # the stored time, 2.5 s ahead, stands across the restart
        ok(r.state(a) == "retry_wait" and r.job(a)["retry_at"] == due and text_time(due) > time.time() and len(r.attempts(a)) == 1, "#43: expected stored future retry at crash")
        d = Drive(b, run=True)
        t0 = time.time()
        wait_until(lambda: r.state(a) == "retry_wait" and len(r.attempts(a)) == 2, 12, "the retry at the stored time after a restart")
        ok(time.time() - t0 < 10 and len(b.starts(a, 2)) == 1, f"the stored time decided after the restart, not a pause begun again: {time.time() - t0:.1f}s")
        ok(start_time(b, a, 2) >= text_time(due), "#43: the restarted service fired the retry early")
        gap2 = text_time(r.job(a)["retry_at"]) - text_time(r.attempts(a)[1]["recorded_at"])
        ok(118 <= gap2 <= 122 and len(b.starts(a, 2)) == 1, f"120 s after the second: {gap2}")
        d.kill()
        d = Drive(b, run=True)
        time.sleep(2.0)  # guard: fixed-wait: a restart must prove the stored pause stands, not that the pass has not run
        ok(r.state(a) == "retry_wait" and len(r.attempts(a)) == 2, f"still waiting after another restart (43): {r.state(a)}")
        d.close()
        retry_due_now(r, a)
        crash_at_open(b, r, "#44")
        ok(
            r.state(a) == "retry_wait" and text_time(r.job(a)["retry_at"]) <= time.time() and len(r.attempts(a)) == 2 and not b.launched(b.unit(a, 3)) and not r.slots() and not r.terminal_news(a),
            "#44: expected a due timer before dispatch of the third attempt at crash",
        )
        d = Drive(b, run=True)
        ok(
            settled(r, a, timeout=40) == "failed" and [x["outcome"] for x in r.attempts(a)] == ["retryable"] * 3 and r.job(a)["last_code"] == "voices_failed" and len(b.starts(a, 3)) == 1,
            f"the third attempt ends the job with its code: {r.state(a)} {r.job(a)['last_code']}",
        )
        terminal_once(r, a, "failed")
        for n in (2, 3):
            one_launch(b, a, n)
        ok(not b.launched(b.unit(a, 1)), "#42: called the already-recorded attempt again")
        d.close()
        return "30 s after the first attempt and 120 s after the second, counted from the end and kept in the file; due, the next number runs; three, then failed"


@row("deadlines come from the stored times")
def deadlines_come_from_the_stored_times():
    """Deadlines from the stored times: the age ends a waiting job as expired (also across a restart of the
    service), silence ends a question as unanswered, a week ends uncertainty as unknown; a deadline
    that is far lets the job start."""
    with bench("deadlines come from the stored times") as b, open(os.path.join(b.dir, "hold-x"), "x") as gate:
        d = Drive(b)
        r = Reader(b.home)
        fcntl.flock(gate, fcntl.LOCK_EX)
        x = admit(b, d, b.order("t", {"release_lock": gate.name, "result": {"text": "x"}}, gpu=0, match="m-x"))
        a = admit(b, d, b.order("t", {"sleep": 0.2, "result": {"text": "a"}}, gpu=0, match="m-a"))
        far = admit(b, d, b.order("t", {"sleep": 0.2, "result": {"text": "far"}}, gpu=0, match="m-far"))
        r.run_sql("UPDATE jobs SET age_deadline=? WHERE id=?", (stamp(time.time() + 3600), far))
        bb = admit(b, d, b.order("t", {"sleep": 0.2}, gpu=1, match="m-b"))
        must_apply(b, d, r, bb, "start", {"resource": "gpu1"})
        must_apply(b, d, r, bb, "exit_proposal", {"attempt": 1, "effects": [{"n": 1, "payload_hash": HASH, "receiver": "file_task", "keyed": True}]})
        c = admit(b, d, b.order("t", {"sleep": 0.2}, gpu=1, match="m-c"))
        must_apply(b, d, r, c, "start", {"resource": "gpu1"})
        must_apply(b, d, r, c, "exit_proposal", {"attempt": 1, "effects": [{"n": 1, "payload_hash": HASH, "receiver": "file_task", "keyed": True}]})
        must_apply(b, d, r, c, "approve", {"effect": 1, "payload_hash": HASH, "payload": True})
        must_apply(b, d, r, c, "start", {"resource": "cpu1"})
        must_apply(b, d, r, c, "effect_unknown", {"attempt": 2, "effect": 1})
        # Arm the short deadlines only once the real worker owns the GPU, not during setup.
        d.close()
        d = Drive(b, run=True)
        start = wait_until(lambda: r.state(x) == "running" and b.starts(x, 1), 20, "holder x attempt 1 to start and reach running")[0]

        def check_gpu():
            owners = [(s["job"], s["attempt_n"]) for s in r.slots() if s["resource"] == "gpu0"]
            ok(owners == [(x, 1)] and r.state(x) == "running" and b.runs(x, 1) == [start], f"holder x attempt 1 must still own gpu0: {owners}")
            ok(r.state(far) == "queued" and not r.attempts(far), f"far must wait for gpu0, got {r.state(far)}")

        check_gpu()
        due = int(time.time()) + 3
        r.run_sql("UPDATE jobs SET age_deadline=? WHERE id=?", (stamp(due), a))
        r.run_sql("UPDATE jobs SET approval_deadline=? WHERE id=?", (stamp(due), bb))
        r.run_sql("UPDATE jobs SET uncertain_deadline=? WHERE id=?", (stamp(due), c))
        d.kill()
        pending = r.state(a), r.state(bb), r.state(c)
        ok(pending == ("queued", "awaiting_user", "uncertain"), f"all three deadlines must still be pending at the crash: {pending}")
        d = Drive(b, run=True)

        def deadlines_reached():
            check_gpu()
            return all(r.state(jid) in TERMINAL for jid in (a, bb, c))

        wait_until(deadlines_reached, 20, "the restarted service to handle the age, approval and uncertainty deadlines while x holds gpu0")
        for jid, want, attempts in ((a, "expired", 0), (bb, "unanswered", 1), (c, "unknown", 2)):
            job = r.job(jid)
            ended = text_time(job["ended_at"])
            ok(job["state"] == want and ended is not None and ended >= due, f"expected {want} at or after {stamp(due)}, got {job['state']} at {job['ended_at']}")
            ok(len(r.attempts(jid)) == attempts and not b.runs(jid), f"the deadline must not launch another attempt for {jid}")
        for jid, want in ((bb, "unanswered"), (c, "unknown")):
            effects = [e["state"] for e in r.effects(jid)]
            ok(effects == [want], f"expected one {want} effect, got {effects}")

        fcntl.flock(gate, fcntl.LOCK_UN)
        end = wait_until(lambda: next((e for e in b.runs(x, 1) if e["ev"] == "end"), None), 20, "holder x attempt 1 to log its end")
        ok(end["inv"] == start["inv"] and end["pid"] == start["pid"], "the same holder must finish across the restart")
        far_start = wait_until(lambda: start_time(b, far, 1), 30, "far attempt 1 to start after gpu0 is free")
        ok(far_start >= end["t"], f"far started at {far_start}, holder x ended at {end['t']}")
        for jid in (x, far):
            state = settled(r, jid, timeout=30)
            ok(state == "succeeded" and len(r.attempts(jid)) == 1 and len(b.starts(jid, 1)) == 1, f"expected {jid} to succeed on its only run, got {state}")
        d.close()
        return "age, approval and uncertainty deadlines from the stored times, across a restart; a far one lets the job run"


def raw_unit(b, unit, folder):
    """A unit of the prefix started by hand without the queue's helpers."""
    r = b.start_raw(unit, folder)
    ok(r.returncode == 0, f"the unit {unit} could not be started by hand: {r.stderr.strip()[-200:]}")
    return unit


@row("stray units get a limit before their stop", (72, 73))
def stray_units_get_a_limit_before_their_stop():
    """Strays (4.4): an owned unit without a current attempt gets a committed limit naming its invocation
    before it is stopped (72); its resource stays blocked until it is confirmed stopped (73); units that
    are not owned are left alone; a failed listing blocks starts."""
    with bench("stray units get a limit before their stop") as b:
        stray = "q-" + "1" * 32
        unit = b.start_unit(stray, 1, "t", timeout=6, order=hand_order(b, stray, 1, "t", {"sleep": 60, "ignore_term": True}))
        d = Drive(b)
        r = Reader(b.home)
        r.run_sql("INSERT INTO stray_limits VALUES (?,?,?)", (unit, "an-earlier-invocation", stamp()))
        elsewhere = os.path.join(b.dir, "elsewhere")
        os.makedirs(elsewhere)
        lookalike = raw_unit(b, f"{b.prefix}-q-{'2' * 32}-a3", elsewhere)  # the exact shape, a working directory elsewhere
        misc = raw_unit(b, f"{b.prefix}-misc-1", b.dir)
        d.close()
        d = Drive(b, run=True)
        row = wait_until(
            lambda: (x := r.one("SELECT * FROM stray_limits WHERE unit=?", (unit,))) and x["invocation"] not in (None, "an-earlier-invocation") and x,
            15,
            "a committed limit for the stray's own invocation",
        )
        ok(row["invocation"] == b.show(unit)[unit]["InvocationID"], f"the limit should name the invocation that runs: {row}")
        stop = wait_until(lambda: b.stop_calls(unit), 20, "the stop of the stray")[0]
        ok(text_time(row["due_at"]) <= stop["t"] + 1, "the limit is committed before the stop")
        y = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "y"}}, gpu=0))
        time.sleep(1.0)  # guard: fixed-wait: the resource must prove it stays blocked, not that the stray has not died
        ok(r.state(y) == "queued" and r.attempts(y) == [] and not b.launched(b.unit(y, 1)), f"the resource stays blocked while the stray was merely asked to stop: {r.state(y)}")
        ok(b.show(unit).get(unit, {}).get("ActiveState") in ("active", "deactivating"), "the stray ignores TERM and is still going")
        wait_until(lambda: b.show(unit).get(unit, {}).get("ActiveState") in ("inactive", None), 30, "the stray to be gone")
        t_gone = time.time()
        ok(settled(r, y, timeout=30) == "succeeded" and start_time(b, y, 1) >= t_gone - 0.3, "the job starts only after the stray is confirmed stopped")
        ok(r.value("SELECT count(*) FROM stray_limits") == 0, "the limit goes when the stray is gone")
        time.sleep(1.5)  # guard: fixed-wait: look-alikes must prove they are untouched, not that a stop has not come
        ok(
            not b.stop_calls(lookalike)
            and not b.stop_calls(misc)
            and b.show(lookalike).get(lookalike, {}).get("ActiveState") == "active"
            and b.show(misc).get(misc, {}).get("ActiveState") == "active",
            "units that are not owned are left alone",
        )
        b.set_faults([{"prog": "systemctl", "has": ["list-units"], "exit": 1}])
        z = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "z"}}, gpu=0))
        listing = b.completed(b.fault_call("list-units", since=time.time()))
        ok(listing["rc"] == 0 and listing["reply"] == 1, f"expected a failed response to the real listing: {listing}")
        time.sleep(2.0)  # guard: fixed-wait: a failed listing must prove starts stay blocked, not that a pass has not run
        ok(r.state(z) == "queued" and r.attempts(z) == [] and not b.launched(b.unit(z, 1)), "a failed listing blocks starts")
        b.set_faults([])
        ok(settled(r, z, timeout=20) == "succeeded", "with the listing back the job starts")
        d.close()
        return "a stray gets a limit naming its invocation before its stop, blocks its resource until confirmed gone; look-alikes untouched; a failed listing blocks starts"


@row("a full disk freezes starts until writes work")
def a_full_disk_freezes_starts_until_writes_work():
    """Degraded and back (4.6): a disk_full datagram freezes starts, stops and admissions while units
    continue, also after an ordinary exit datagram and when it comes while a wake is already waiting; the
    recheck probes both filesystems and comes back only when both take a write; ENOSPC in the claim
    helper's place or in the preparation of an attempt degrades too; the attempt whose record was lost
    is lost and runs again under the next number."""
    with bench("a full disk freezes starts until writes work", times={"disk_recheck": 3.0, "timeout_stop": 5}) as b:
        d = Drive(b, run=True)
        r = Reader(b.home)
        n = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "n"}}, gpu=None))
        ok(settled(r, n, timeout=20) == "succeeded", f"an ordinary job first, its exit datagram handled: {r.state(n)}")
        # 1. the datagram comes while a wake is already waiting: the loop is inside a slow question
        b.set_faults([{"prog": "systemctl", "has": ["show"], "before": 2.5, "count": 1}])
        p = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "p"}}, gpu=0))
        slow = b.fault_call("show", b.unit(p, 1))
        q = admit(b, d, b.order("t", {"sleep": 2, "result": {"text": "q"}}, gpu=1))
        say_disk_full(b)
        t0 = time.time()
        wait_until(lambda: d.cmd(cmd="get", id=p).get("code") == "degraded", 8, "the service degraded by a datagram that came while a wake was waiting")
        ok(time.time() - t0 < 5, f"degraded {time.time() - t0:.1f}s after the datagram")
        delayed = b.completed(slow)
        ok(delayed["sent"] >= t0 and delayed["sent"] - slow["t"] >= 2.49, "the disk_full wake did not land during the delayed exact-unit query")
        b.set_faults([])
        ref = d.cmd(cmd="admit", key="k-frozen", order=b.order("t", {"sleep": 0.3}, gpu=None))
        ok(ref.get("ok") is False and ref.get("code") == "degraded", f"while degraded an admission is refused: {ref}")
        ok(not b.stopped_calls(b.unit(q, 1)) and not b.stopped_calls(b.unit(p, 1)), "no unit is stopped while degraded")
        wait_until(lambda: d.cmd(cmd="admit", key="k-after", order=b.order("t", {"sleep": 0.3}, gpu=None)).get("ok"), 15, "the recheck to bring the service back")
        ok(settled(r, p, timeout=20) == "succeeded" and settled(r, q, timeout=20) == "succeeded" and not b.stopped_calls(b.unit(q, 1)), "the units that ran all along were never stopped")
        # 2. the helper's ENOSPC degrades; the recheck does not come back while the runtime folder takes no write
        b.set_helper_faults({"exit_record": "enospc"})
        a = admit(b, d, b.order("t", {"sleep": 0.5, "result": {"text": "a"}}, gpu=0))
        wait_until(lambda: [x for x in b.runs(a, 1) if x["ev"] == "end"] and d.cmd(cmd="get", id=a).get("code") == "degraded", 25, "the helper's disk_full to degrade the service")
        os.chmod(b.runtime, 0o500)
        time.sleep(7)  # guard: fixed-wait: the recheck must prove no recovery while a write fails, not that it has not run
        ok(d.cmd(cmd="get", id=a).get("code") == "degraded", "the runtime filesystem takes no write: the recheck must not recover")
        os.chmod(b.runtime, 0o700)
        b.set_helper_faults({})
        wait_until(lambda: d.cmd(cmd="admit", key="k-after2", order=b.order("t", {"sleep": 0.3}, gpu=None)).get("ok"), 15, "back once both filesystems take a write")
        wait_until(lambda: r.state(a) == "retry_wait", 20, "the attempt without a record to be lost")
        ok(r.attempts(a)[0]["outcome"] == "lost" and r.job(a)["last_code"] == "lost", f"the record that could not be written: {r.attempts(a)[0]}")
        retry_due_now(r, a)
        ok(settled(r, a, timeout=30) == "succeeded" and [x["outcome"] for x in r.attempts(a)] == ["lost", "success"], "the next number runs and ends the job")
        d.close()
        # 3. ENOSPC while an attempt is prepared: no call, degraded; after the restart the same number runs once
        b.set_helper_faults({"prepare": "enospc"})
        d = Drive(b, run=True, tag="drive3")
        e = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "e"}}, gpu=0))
        wait_until(lambda: d.cmd(cmd="get", id=e).get("code") == "degraded", 20, "ENOSPC in the preparation to degrade the service")
        ok(not b.launched(b.unit(e, 1)) and r.state(e) == "starting", "nothing was called for the attempt that could not be prepared")
        b.set_helper_faults({})
        d.close()
        d = Drive(b, run=True, tag="drive4")
        ok(
            settled(r, e, timeout=30) == "succeeded"
            and r.attempts(e)[-1]["outcome"] == "success"
            and all(x["outcome"] == "never_ran" for x in r.attempts(e)[:-1])
            and len(r.attempts(e)) < 5
            and sum(len(b.launched(b.unit(e, x["n"]))) for x in r.attempts(e)) == 1
            and sum(len(b.starts(e, x["n"])) for x in r.attempts(e)) == 1,
            f"after the restart one number runs once and ends the job, the numbers that could not be prepared never ran: {[x['outcome'] for x in r.attempts(e)]}",
        )
        d.close()
        lines = [line for name in sorted(glob.glob(os.path.join(b.dir, "drive*.log"))) for line in open(name, errors="replace") if "disk_full" in line.lower()]
        ok(1 <= len(lines) <= 80, f"the reason is in the log, once in a while, not in a loop: {len(lines)} lines")
        return (
            "disk_full by datagram, also while a wake waits: starts, stops and admissions frozen, units continue; "
            "back only when both filesystems take a write; ENOSPC in the helper and in the preparation degrades; "
            "the record-less attempt is lost and retried"
        )


TOKEN = secrets.token_hex(24).encode()  # made up, new for every run
KEY = hmac.new(TOKEN, b"velody-queue-key-v1", hashlib.sha256).digest()  # 9.1


def health(port):
    """A signed GET /v1/health as the gateway sends it (9.1)."""
    t, n = str(int(time.time())), secrets.token_hex(16)
    sig = hmac.new(KEY, "\n".join(["velody-queue-request-v1", "GET", "/v1/health", t, n, hashlib.sha256(b"").hexdigest()]).encode(), hashlib.sha256).hexdigest()
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=6)
    try:
        conn.request("GET", "/v1/health", headers={"X-Velody-Time": t, "X-Velody-Nonce": n, "Authorization": "Velody-Queue " + sig})
        resp = conn.getresponse()
        return resp.status, {k.lower(): v for k, v in resp.getheaders()}, json.loads(resp.read() or b"null")
    finally:
        conn.close()


@row("the service picks up a job admitted before its start", (6,))
def the_service_picks_up_a_job_admitted_before_its_start():
    """The service itself starts the same: a job admitted before the start is picked up by the first pass,
    launched under the prefix with the service binary's own claim and exit-record, settled once."""
    with bench("the service picks up a job admitted before its start") as b:
        d = Drive(b)
        r = Reader(b.home)
        jid = admit(b, d, b.order("t", {"sleep": 1.5, "result": {"text": "a"}}, gpu=0))
        d.close()
        unit, folder = b.unit(jid, 1), b.folder(jid, 1)
        htext = " ".join([shutil.which(helper_argv()[0]) or helper_argv()[0]] + helper_argv()[1:])
        seen = {}
        stop = threading.Event()

        def watch():
            while not stop.is_set():
                s = b.show(unit).get(unit, {})
                if s.get("ActiveState") == "active":
                    seen.update(s)
                time.sleep(0.05)

        b.monitor(watch, stop)
        token = os.path.join(b.dir, "token.key")
        write_file(token, TOKEN + b"\n")
        svc = Service(b, extra={"VELODY_GATEWAY_TOKEN_FILE": token})
        wait_until(lambda: r.state(jid) == "running", 60, "the service to start the job")
        status, headers, body = health(svc.port)
        ok(status == 200 and body.get("unfinished") == 1, f"health while the job runs: {status} {body}")
        ok(settled(r, jid, timeout=60) == "succeeded", "the job ends")
        status, headers, body = health(svc.port)
        ok(status == 200 and body.get("unfinished") == 0 and headers.get("x-velody-proof"), f"health after: {status} {body}")
        rc, took = svc.sigterm()
        ok(rc == 0 and took <= 10, f"the service should end with 0 within 10 s, got {rc} after {took:.1f}s")
        stop.set()
        ok(
            seen.get("ActiveState") == "active" and f"{htext} claim {folder}" in seen.get("ExecStartPre", "") and f"{htext} exit-record {folder}" in seen.get("ExecStopPost", ""),
            f"the unit's helpers should be the program beside the running one: {seen.get('ExecStartPre')}",
        )
        start = b.starts(jid, 1)
        atts = r.attempts(jid)
        ok(
            len(start) == 1
            and start[0]["claim_at_start"] == start[0]["inv"]
            and [x["outcome"] for x in atts] == ["success"]
            and atts[0]["unit"] == unit
            and r.slots() == []
            and r.news(jid) == ["queued", "starting", "running", "succeeded"],
            f"one run under the prefix, settled once: {atts} {r.news(jid)}",
        )
        return "the service binary picks up a job admitted before its start, with its own helpers, and ends within 10 s"


@row("the crash entries name their rows")
def the_crash_entries_name_their_rows():
    """Join the project's §5 table to Q4's executable cases and the other leaves' ownership only."""
    other = {
        "Q3": (26, 45, 46, 58, 59),
        "Q5": (1, 2, 3, 4, 27, 28, 35, 47, 69, 70),
        "Q6": (29, 30, 31, 32, 33, 34, 37),
        "Q7": (13, 14, 15, 16, 17, 18),
        "Q10": (5, 36, 52, 53, 54, 55, 56, 57, 62, 63, 64, 65, 66, 67, 68),
    }
    design = (HERE.parents[3] / "docs" / "job-queue.md").read_text()
    table = design.partition("## 5 The crash table")[2].partition("\n## 6 ")[0]
    points = {}
    for line in table.splitlines():
        if re.match(r"^\| \d+ \|", line):
            number, point, found, actor, action, again = (col.strip() for col in line.strip("|").split("|"))
            n = int(number)
            ok(n not in points and all((point, found, actor, action, again)), f"missing evidence or duplicate crash point #{n} in §5")
            points[n] = (point, action, again)
    ok(list(points) == list(range(1, 74)), "expected §5 to document every crash point 1–73 once, in order")
    outside = [n for numbers in other.values() for n in numbers]
    expected = sorted(set(points).difference(outside))
    ok(len(outside) == len(set(outside)) == 43 and len(expected) == 30 and RESTARTS <= set(expected), "invalid partition of crash points across leaves")
    ok(len(ROWS) == 24 and ROWS.keys() == ENTRIES.keys(), "expected the 24 registered judgments and their crash annotations")
    # Q4's fixed row numbers in declaration order. This also catches a
    # simultaneous reassignment in the manifest and the row annotations.
    by_case = {
        6: (1, 13, 21),
        7: (7,),
        8: (7,),
        9: (7, 8),
        10: (7,),
        11: (8,),
        12: (6,),
        19: (2,),
        20: (9,),
        21: (11,),
        22: (11,),
        23: (9,),
        24: (10,),
        25: (10,),
        38: (4,),
        39: (5,),
        40: (10,),
        41: (10,),
        42: (17,),
        43: (17,),
        44: (13, 17),
        48: (11,),
        49: (8,),
        50: (11,),
        51: (11,),
        60: (3, 9),
        61: (3, 7, 8),
        71: (11,),
        72: (19,),
        73: (19,),
    }
    names = tuple(ROWS)
    ok(sorted(by_case) == expected, "Q4 case numbers disagree with the other leaves' ownership")
    links = [(n, row) for row, numbers in ENTRIES.items() for n in numbers]
    ok(len(links) == len(set(links)) == 37 and {n for n, _ in links} == set(expected), "duplicate, missing or foreign crash links in row declarations")
    with open(HERE / "running_crash.json") as source:
        entries = [json.loads(line) for line in source if line.strip()]
    numbers = [e["n"] for e in entries]
    ok(numbers == expected and all(type(n) is int for n in numbers), f"expected only Q4 points {expected}, once in order; got {numbers}")
    punctuation = str.maketrans({"–": "-", "’": "'", "×": "x"})
    for e in entries:
        n = e["n"]
        ok(set(e) == {"n", "point", "action", "again", "restart", "rows", "build"} and isinstance(e["build"], str) and e["build"].strip(), f"#{n}: missing build or invalid case fields")
        words = tuple(s.translate(punctuation) for s in points[n])
        ok((e["point"], e["action"], e["again"]) == words, f"#{n}: point, action or recovery differs from §5: expected {words}")
        rows = sorted(names[i - 1] for i in by_case[n])
        ok(sorted(name for case, name in links if case == n) == rows, f"#{n}: the declarations must assign this case to {rows}")
        ok(isinstance(e["rows"], list) and sorted(e["rows"]) == rows, f"#{n}: expected precisely {rows}, got {e['rows']}")
        ok(e["restart"] is (n in RESTARTS), f"#{n}: expected restart={n in RESTARTS}, got {e['restart']}")
    return "§5: 73 documented points, 30 Q4 cases with 37 distinct judgment links; 43 assigned to other leaves, not run here"


@row("kills at random moments tell every job once")
def kills_at_random_moments_tell_every_job_once():
    """kill -9 at random moments, 120 times in two queues while jobs run: afterwards every job is told once
    (one terminal outcome), no worker of one number has run twice, no number was called twice, no two
    attempts held one resource, nothing is left running."""
    results = {}

    def killer(tag, count, seed):
        rng = random.Random(seed)
        with bench(tag) as b:
            d = Drive(b, run=True)
            r = Reader(b.home)
            ids, kills = [], 0
            shapes = {"s": {"sleep": 0.1, "result": {"text": "s"}}, "m": {"sleep": 0.7, "result": {"text": "m"}}, "g": {"sleep": 0.3, "grand": 0.5, "result": {"text": "g"}}, "n": {"sleep": 0.05}}
            while kills < count:
                baseline = len(b.runs())

                def fresh_start():
                    # Three carry-over workers may occupy all the outstanding
                    # places. Refill as they end; an end is never a start.
                    while r.value("SELECT count(*) FROM jobs WHERE state IN ('queued','starting','running','cancelling','retry_wait')") < 3 and len(ids) < 300:
                        ids.append(admit(b, d, b.order("t", shapes[rng.choice("ssmggn")], gpu=rng.choice([0, 1, None]))))
                    events = b.runs()
                    return next((x for x in events[baseline:] if x["ev"] == "start" and x["job"] in ids), None)

                start = wait_until(fresh_start, 12, f"{tag}: a fresh worker start before SIGKILL {kills + 1}/{count}")
                ok(start["inv"] and start["inv"] == start["claim_at_start"], f"{tag}: worker {start['job']} started without its claim")
                time.sleep(rng.uniform(0.0, 0.4))  # a random moment after that
                d.kill()
                kills += 1
                d = Drive(b, run=True)
            wait_until(
                lambda: r.value("SELECT count(*) FROM jobs WHERE state IN ('queued','starting','running','cancelling','retry_wait','awaiting_user','uncertain')") == 0,
                180,
                "every job to end after the kills",
            )
            d.close()
            jobs = r.rows("SELECT id, state FROM jobs")
            states = sorted({j["state"] for j in jobs})
            ok(len(jobs) == len(ids) and len(ids) >= 20 and set(states) <= {"succeeded", "failed"}, f"{len(jobs)} jobs, states {states}")
            ok(all(r.job(j["id"])["last_code"] == "no_result" for j in jobs if j["state"] == "failed"), "the only failures are the workers that write no result")
            ok({j["id"] for j in jobs} == set(ids), f"{tag}: job identities changed across crashes")
            for job in jobs:
                terminal_once(r, job["id"], job["state"])
            ran = {}
            for x in b.runs():
                if x["ev"] == "start":
                    ran[(x["job"], x["n"])] = ran.get((x["job"], x["n"]), 0) + 1
            ok(max(ran.values(), default=0) == 1, f"a worker of one number ran twice: {[k for k, v in ran.items() if v > 1][:3]}")
            ok(len(ran) >= count and {jid for jid, _ in ran} == set(ids), f"{tag}: missing worker starts for the admitted jobs")
            calls = {}
            for c in b.calls():
                if c["prog"] == "systemd-run":
                    u = unit_arg(c["args"]).removesuffix(".service")
                    calls[u] = calls.get(u, 0) + 1
            ok(max(calls.values(), default=0) == 1, f"a number was called twice: {[k for k, v in calls.items() if v > 1][:3]}")
            atts = r.rows("SELECT job, n, outcome, dispatched_at, recorded_at FROM attempts")
            ok({b.unit(job, n) for job, n in ran} <= calls.keys() <= {b.unit(a["job"], a["n"]) for a in atts}, f"{tag}: launch, worker and attempt identities disagree")
            ok(all(a["outcome"] and a["recorded_at"] for a in atts) and r.slots() == [] and b.units() == [], f"every attempt settled, nothing held: {r.slots()} {b.units()}")
            gpu = {x["id"]: x["gpu"] for x in r.rows("SELECT id, gpu FROM jobs")}
            spans = {}
            for x in b.runs():  # the workers' own words, to the millisecond
                key = (x["job"], x["n"])
                begin, finish = spans.get(key, (x["t"], x["t"]))
                if x["ev"] == "start":
                    begin = min(begin, x["t"])
                else:
                    finish = max(finish, x["t"])
                spans[key] = (begin, finish)
            per = {}
            for (jid, n), (begin, finish) in spans.items():
                res = "cpu" if gpu.get(jid, 0) is None else f"gpu{gpu[jid]}"
                per.setdefault(res, []).append((begin, finish))
            busiest = {}
            for res, items in per.items():  # the most workers of one resource alive at once
                events = sorted([(t, 1) for t, _ in items] + [(t, -1) for _, t in items])
                live = peak = 0
                for _, kind in events:
                    live += kind
                    peak = max(peak, live)
                busiest[res] = peak
            ok(all(v <= (2 if k == "cpu" else 1) for k, v in busiest.items()), f"too many workers of one resource at once: {busiest}")
            for j in jobs:
                settled_after_record(b, r, j["id"])
            ok(not any(worker_alive(x) for x in b.runs() if x["ev"] in ("start", "grand_start")), "a worker is still alive")
            results[tag] = f"{kills} kills, {len(jobs)} jobs, {len(atts)} attempts, at most {busiest} workers at once per resource"

    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        list(pool.map(lambda kv: killer(*kv), [("kills in queue a", 60, 23), ("kills in queue b", 60, 29)]))
    return "kill -9 at random moments: " + "; ".join(results[k] for k in sorted(results)) + "; every job told once, no number run or called twice"


def unit_arg(args):
    """The unit a systemd-run call names: --unit X or --unit=X; None when it names none."""
    for i, a in enumerate(args):
        if a == "--unit" and i + 1 < len(args):
            return args[i + 1]
        if a.startswith("--unit="):
            return a[len("--unit=") :]
    return None


def strict_text(jid):
    """The text of a strict result: made from the job id, so that it is in no request and no order."""
    return "res-" + hashlib.sha256(("running-strict-" + jid).encode()).hexdigest()[:12]


def no_private_text(b, *markers):
    """8.1 and 8.2: private text is nowhere but where the design allows it. A marker is (text, "db") for
    a title or a request: the database's files and order.json may hold it; (text, "tmpfs") for a strict
    result: only result.txt on the runtime folder may. Never in an argument, a log, the episode folder
    or a home."""
    bad = []
    for root in (b.dir, b.xdg):
        for dp, dn, fn in os.walk(root):
            for f in fn:
                p = os.path.join(dp, f)
                if os.path.islink(p) or not os.path.isfile(p) or p in (b.ran, b.config, b.faults):
                    continue
                try:
                    with open(p, "rb") as fh:
                        data = fh.read()
                except OSError:
                    continue
                for text, where in markers:
                    if text.encode() not in data:
                        continue
                    rel = os.path.relpath(p, root)
                    allowed = (
                        rel.endswith("order.json")
                        or (where == "db" and rel.startswith(("home/queue.db", "home/backups/queue-")))
                        or (where == "tmpfs" and root == b.xdg and rel.endswith("/result/result.txt"))
                    )
                    if not allowed:
                        bad.append(f"{text} in {'the runtime folder' if root == b.xdg else 'the row folder'}/{rel}")
    ok(not bad, "private text where it must not be: " + "; ".join(bad[:3]))


def say_disk_full(b, n=20):
    """What a helper or a worker does on ENOSPC (4.6): the fixed datagram to the service's socket."""
    s = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
    for _ in range(n):
        s.sendto(b"disk_full", b.sockpath)
    s.close()


def check_zombies(pid, samples=3):
    """Children of the service that ended and were never waited for: a stop or a kill spawned and dropped."""
    seen = None
    for _ in range(samples):
        z = set()
        for tid in os.listdir(f"/proc/{pid}/task") if os.path.isdir(f"/proc/{pid}/task") else []:
            try:
                with open(f"/proc/{pid}/task/{tid}/children") as f:
                    kids = f.read().split()
            except OSError:
                continue
            for k in kids:
                try:
                    with open(f"/proc/{k}/stat") as f:
                        state = f.read().rsplit(")", 1)[1].split()[0]
                except (OSError, IndexError) as _:
                    continue
                if state == "Z":
                    z.add(int(k))
        seen = z if seen is None else seen & z
        if not seen:
            return
        time.sleep(0.15)
    ok(False, f"children of the service ended and were never collected: {sorted(seen)}")


def start_watcher():
    """Fork before the thread pool. Only the judge owns the pipe's write end.
    EOF works on a crash too, without a PID file, a process search or a timer.
    """
    global ROOM, WATCHER
    # PR_SET_CHILD_SUBREAPER: after each deliberate service crash we own
    # any orphaned clients. Reap them after the last Popen has been waited for.
    ok(ctypes.CDLL(None).prctl(36, 1, 0, 0, 0) == 0, "could not become a child subreaper")
    ROOM = tempfile.mkdtemp(prefix="vqr-run-", dir="/tmp")
    runtime = os.path.join(XDG, os.path.basename(ROOM))
    reader, writer = os.pipe()
    try:
        os.mkdir(runtime, 0o700)
        try:
            pid = os.fork()
        except OSError:
            os.rmdir(runtime)
            raise
    except OSError:
        os.rmdir(ROOM)
        os.close(reader)
        os.close(writer)
        raise
    if pid:
        os.close(reader)
        WATCHER = pid, writer
        return
    status = 1
    try:
        os.close(writer)
        os.setsid()
        null = os.open(os.devnull, os.O_RDWR)
        for fd in range(3):
            os.dup2(null, fd)
        os.close(null)
        os.read(reader, 1)
        status = watch(runtime)
    finally:
        os._exit(status)


def watch(runtime):
    """Drain interrupted rows using the same registrations as ordinary cleanup.
    Derive paths only from our own fresh roots; never accept them from a log.
    """

    def finish(row):
        try:
            manager = Manager(row.path)
            if os.path.exists(manager.gate) and os.path.isdir(manager.xdg):
                manager.drain()
        except (ValueError, OSError, RuntimeError, subprocess.TimeoutExpired) as _:
            return False
        return True

    # An interruption may leave a slow launch in one row and a worker
    # ignoring TERM in another. Drain in parallel within the outer time bound.
    with os.scandir(ROOM) as entries:
        rows = [row for row in entries if Manager.PREFIX.fullmatch(row.name) and row.is_dir(follow_symlinks=False)]
    with concurrent.futures.ThreadPoolExecutor(12) as pool:
        cleaned = list(pool.map(finish, rows))
    if not all(cleaned):
        return 1  # Retain the registrations if cleanup couldn't be proved.
    shutil.rmtree(runtime)
    if not os.environ.get("RUNNING_KEEP"):
        shutil.rmtree(ROOM)
    return 0


@row("a wake is answered at once")
def a_wake_is_answered_at_once():
    """A wake is answered at once, whatever the tick: with a 30 s tick an admission and an approval are
    followed by the launch within 3 s, and an exit record or a cancel that comes while the loop is busy
    with a slow call to systemd is followed by the settle, by the stop, within 3 s after that call."""
    with bench("a wake is answered at once", times={"settle_every": 30.0, "stray_every": 8.0}) as b:
        d = Drive(b, run=True)
        r = Reader(b.home)

        def slow(job):
            """Hold a real answer for this worker while a wake arrives."""
            unit = b.unit(job, 1)
            b.set_faults([{"prog": "systemctl", "has": ["show", unit], "after": 2.0, "count": 1}])
            admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "wake"}}, gpu=0))
            return b.fault_call("show", unit)

        x = admit(b, d, b.order("t", {"sleep": 40, "result": {"text": "x"}}, gpu=0, match="m-x"))
        wait_until(lambda: r.state(x) == "running", 15, "the job that keeps a GPU busy")
        admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "q"}}, gpu=0, match="m-q"))  # waits for GPU 0: every pass lists the units
        t0 = time.time()
        y = admit(b, d, b.order("t", {"sleep": 0.3, "result": {"text": "y"}}, gpu=1, match="m-y"))
        wait_until(lambda: b.launched(b.unit(y, 1)), 6, "the launch after the admission")
        ok(b.launched(b.unit(y, 1))[0]["t"] - t0 < 3.0, f"the launch came {b.launched(b.unit(y, 1))[0]['t'] - t0:.1f}s after the admission with a 30 s tick")
        ok(settled(r, y, timeout=10) == "succeeded", "it ends")
        # an exit record while the loop is busy
        for _ in range(4):  # the record must come while the loop waits for an old answer
            e = admit(b, d, b.order("t", {"sleep": 1.5, "result": {"text": "e"}}, gpu=1, match="m-e"))
            wait_until(lambda: r.state(e) == "running", 15, "the job whose end is looked at")
            question = slow(e)
            t_slow = question["t"]
            t_rec = wait_until(lambda: os.path.exists(os.path.join(b.folder(e, 1), "exit.json")) and os.path.getmtime(os.path.join(b.folder(e, 1), "exit.json")), 15, "the exit record")
            reply = b.completed(question)
            fits = t_slow + 0.2 < t_rec < t_slow + 1.7 and reply["returned"] <= t_rec <= reply["done"] and reply["done"] - reply["returned"] >= 1.99
            ok(settled(r, e, timeout=6) == "succeeded" and time.time() - t_rec < 5.5, f"settled {time.time() - t_rec:.1f}s after its record, though the loop was busy: {r.state(e)}")
            if fits:
                break
        ok(fits, f"the record never came while the loop was busy: {t_rec - t_slow:.1f}s after the slow question began")
        # a cancel while the loop is busy
        w = admit(b, d, b.order("t", {"sleep": 40, "result": {"text": "w"}}, gpu=1, match="m-w"))
        wait_until(lambda: r.state(w) == "running", 15, "the job to cancel")
        question = slow(w)
        must_apply(b, d, r, w, "cancel")
        t_c = time.time()
        reply = b.completed(question)
        ok(question["t"] <= t_c < reply["done"] and reply["done"] - reply["returned"] >= 1.99, "cancel missed the delayed question")
        wait_until(lambda: b.stop_calls(b.unit(w, 1)), 6, "the stop after the cancel")
        ok(b.stop_calls(b.unit(w, 1))[0]["t"] - t_c < 3.0, f"the stop came {b.stop_calls(b.unit(w, 1))[0]['t'] - t_c:.1f}s after the cancel, though the loop was busy")
        ok(settled(r, w, timeout=15) == "cancelled", "cancelled once stopped")
        # an approval while the loop is idle: the tick is 30 s, the launch is at once
        v = admit(b, d, b.order("t", {"sleep": 0.3, "proposal": [{"n": 1, "payload": PAYLOAD.decode()}]}, gpu=None, match="m-v"))
        wait_until(lambda: r.state(v) == "awaiting_user", 15, "the proposal")
        os.makedirs(os.path.join(b.runtime, v, "payload"), 0o700, exist_ok=True)
        write_file(os.path.join(b.runtime, v, "payload", "effect-1.json"), PAYLOAD)
        t0 = time.time()
        must_apply(b, d, r, v, "approve", {"effect": 1, "payload_hash": HASH, "payload": True})
        wait_until(lambda: b.launched(b.unit(v, 2)), 6, "the effect's launch after the approval")
        ok(b.launched(b.unit(v, 2))[0]["t"] - t0 < 3.0, f"the effect's launch came {b.launched(b.unit(v, 2))[0]['t'] - t0:.1f}s after the approval with a 30 s tick")
        wait_until(lambda: r.state(v) == "uncertain", 15, "the effect to end uncertain")
        d.close()
        return "with a 30 s tick: admission and approval followed by the launch, an exit record and a cancel that come while the loop is busy followed by the settle and the stop, each within 3 s"


def leftover_check():
    """After every row: no unit of any prefix of this run, no process, no folder, here or in the runtime folder."""
    problems = emergency()
    for b in BENCHES:
        try:
            if left := b.units():
                problems.append(f"units of {b.prefix}: {left[:2]}")
        except (ValueError, OSError, RuntimeError, subprocess.TimeoutExpired) as exc:
            problems.append(f"could not check units of {b.prefix}: {exc}")
    if os.path.exists(os.path.join(XDG, os.path.basename(ROOM))):
        problems.append("runtime folder")
    if os.path.exists(ROOM) and not os.environ.get("RUNNING_KEEP"):
        problems.append(ROOM)
    return problems


@atexit.register
def emergency():
    """Stop our own children before handing the last registrations to the watcher."""
    global WATCHER
    if WATCHER is None:
        return []
    for b in BENCHES:
        b.reap()
    pid, writer = WATCHER
    WATCHER = None
    os.close(writer)
    _, status = os.waitpid(pid, 0)
    problems = ["watcher cleanup failed"] if status else []
    # Reap adopted wrappers and their children, including the intentional
    # detached calls. A live descendant is a leak, not a target for a signal.
    deadline = time.monotonic() + 5
    while True:
        try:
            if os.waitpid(-1, os.WNOHANG)[0] == 0:
                if time.monotonic() >= deadline:
                    return problems + ["a descendant of the judge is still running"]
                time.sleep(0.05)
        except ChildProcessError:
            return problems


def main(argv):
    if not os.environ.get("QUEUE_BIN") or not os.environ.get("STORE_DRIVE"):
        print("QUEUE_BIN and STORE_DRIVE are required", file=sys.stderr)
        return 2
    wanted = argv or sorted(ROWS)
    unknown = [w for w in wanted if w not in ROWS]
    if unknown:
        print(f"unknown rows: {unknown}")
        return 2
    start_watcher()
    # Like TERM, a terminal interrupt must not wait for pending rows before
    # waking the separate-session watcher.
    signal.signal(signal.SIGINT, signal.SIG_DFL)
    lines = {}
    with concurrent.futures.ThreadPoolExecutor(min(12, len(wanted))) as pool:
        for name, result in zip(wanted, pool.map(run_row, wanted)):
            lines[name] = result
    for name in wanted:
        print(f"{lines[name][0]} {name}: {lines[name][1]}")
    problems = leftover_check()
    failed = sum(1 for s, _ in lines.values() if s == "FAIL")
    print(
        f"{failed} failed, {sum(1 for s, _ in lines.values() if s == 'PASS')} passed; " + ("LEFT BEHIND: " + "; ".join(problems) if problems else "nothing left behind: no unit, no process, no folder")
    )
    return 1 if failed or problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
