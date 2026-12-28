#!/usr/bin/env -S python3 -IB
"""Judge of the programs half of `velody-out` (starting, talking to, limiting and ending other programs).

Runs every check inside `unshare -rnm --fork --pid --mount-proc` with `setpriv --pdeathsig KILL`,
an empty `HOME`, isolated `CUE_DATA`/`XDG_RUNTIME_DIR`, and a `PATH` containing ONLY made-up programs
in a fresh per-run folder. Before anything runs, every made-up program name is looked up on that `PATH`
and the judge refuses to run if any name leads outside its own folder.

`OUT_DOOR` must be the absolute path to the velody-out-door release binary
(`{"call": "run.<shape>", "args": ...}` -> `{"got": ...}` or `{"raises": ..., "text": ...}`).
The Python oracle calls today's functions in `backend/` and `deploy/roll.py`.
`VELODY_ROOT` defaults to the checkout containing this file.

`python3 -IB accept.py [P01 P02 ...]` in the backend environment. Only `judge_cheats.py`'s
explicit `--calibrate NAME` mode selects a local stand-in instead of Rust.
"""

from __future__ import annotations

import base64
import json
import os
import select
import signal
import subprocess
import sys
import threading
import time

MODE = {"--fake-prog": "fake", "--py-door": "pydoor", "--ns-exec": "nsexec"}.get(sys.argv[1] if len(sys.argv) > 1 else "", "main")
if MODE != "fake":
    import asyncio
    import concurrent.futures
    import contextlib
    import importlib
    import importlib.util
    import shutil
    import tempfile
    from pathlib import Path

SELF = os.path.realpath(__file__)
HERE = os.path.dirname(SELF)
# Keep the venv path: resolving its symlink would lose the oracle's dependencies.
PYTHON = sys.executable
ORACLE = [PYTHON, "-IB", SELF, "--py-door"]
CONTROL = [PYTHON, "-IB", os.path.join(HERE, "cheats.py"), "--door"]
if MODE != "fake":
    ROOT = os.path.abspath(os.environ.get("VELODY_ROOT") or Path(SELF).parents[5])
OUT_DOOR: list[str]
ROW_LIMIT: int
ROOM_PREFIX = "velody-out-run-"
ROOM = ""
ROWS: dict[str, object] = {}
COUNT = threading.local()

# Every program name reached across programs-1..5.jsonl + backend/queue + safety blocklist.
FAKE_NAMES = (
    "claude",
    "omp",
    "codex",
    "git",
    "gh",
    "rex",
    "ffmpeg",
    "ffprobe",
    "yt-dlp",
    "node",
    "npm",
    "gltfpack",
    "nvidia-smi",
    "ssh",
    "systemd-run",
    "systemctl",
    "bwrap",
    "adb",
    "ego-browser",
    "fd",
    "fdfind",
    "du",
    "df",
    "free",
    "uptime",
    "ps",
    "ss",
    "gio",
    "bash",
    "pdftoppm",
    "pdftotext",
    "uvx",
    "journalctl",
    "mv",
    "velody-chrome",
    "nice",
    "setpriv",
    "rm",
    "probe",
    "helper",
    "pipe1",
    "pipe2",
    "fixture-launch",
)
WRAPPER_NAMES = {"nice", "setpriv", "rm", "fixture-launch"}
_BROOM_PREFIX = ["/bin/sh", "-c", 'trap "" TERM INT HUP; read -r _; rm -rf -- "$1"', "broom"]


def release_binary(path: str) -> str:
    if not os.path.isabs(path) or os.path.basename(path) != "velody-out-door" or os.path.islink(path) or not os.path.isfile(path) or not os.access(path, os.X_OK):
        raise ValueError("OUT_DOOR must name an absolute executable velody-out-door release binary")
    with open(path, "rb") as binary:
        if binary.read(4) != b"\x7fELF":
            raise ValueError("OUT_DOOR must be a native executable, not a script")
    return path


def is_calibration(command: list[str]) -> bool:
    if command[:-1] != CONTROL:
        return False
    sys.path.insert(0, HERE)
    try:
        from cheats import CHEATS, HONEST
    finally:
        sys.path.pop(0)
    return command[-1] == "honest" or command[-1] in HONEST or command[-1] in CHEATS


def subject_command(calibration: str | None) -> list[str]:
    if calibration is not None:
        command = [*CONTROL, calibration]
        if not is_calibration(command):
            raise ValueError("unknown calibration variant")
        return command
    return [release_binary(os.environ.get("OUT_DOOR", ""))]


class Fail(Exception):
    pass


def ok(cond, msg):
    COUNT.n = getattr(COUNT, "n", 0) + 1
    if not cond:
        raise Fail(msg)


def check_case(run_dir: str, *, stub: bool = False) -> None:
    """Validate internal entry points before probing procfs or reading any fixtures."""
    global ROOM
    room = os.path.dirname(os.path.dirname(run_dir))
    if (
        os.path.dirname(room) != "/tmp"
        or not os.path.basename(room).startswith(ROOM_PREFIX)
        or os.path.realpath(run_dir) != run_dir
        or os.stat(room).st_uid != os.geteuid()
        or os.stat(room).st_mode & 0o077
        or os.environ.get("PATH") != os.path.join(run_dir, "bin")
    ):
        raise RuntimeError("not a private programs case")
    # EnvSpec::Clear deliberately passes just PATH to some of the stubs.
    if not stub and os.environ.get("OUT_ROOM") != room:
        raise RuntimeError("wrong programs room")
    ROOM = room


def start_watcher() -> subprocess.Popen:
    """The sole writer of this pipe is the judge; even SIGKILL closes it.

    No public cleanup mode, caller-supplied deletion path or host PID search.
    The watcher owns only the fresh directory it entered at spawn.
    """
    cleanup = """\
import os, shutil, sys
sys.stdin.buffer.read(1)
room = sys.argv[1]
if not os.path.samestat(os.stat('.'), os.lstat(room)):
    sys.exit(1)
os.chdir('/')
shutil.rmtree(room)
"""
    return subprocess.Popen(
        [PYTHON, "-IB", "-c", cleanup, ROOM],
        cwd=ROOM,
        env={"HOME": ROOM, "LANG": "C.UTF-8", "PATH": ""},
        stdin=subprocess.PIPE,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )


def leftover_check(watcher: subprocess.Popen | None) -> list[str]:
    problems = []
    if watcher is not None:
        watcher.stdin.close()
        try:
            if watcher.wait(timeout=5):
                problems.append("cleanup watcher failed")
        except subprocess.TimeoutExpired:
            watcher.kill()
            watcher.wait(timeout=2)
            problems.append("cleanup watcher timed out")
    if os.path.lexists(ROOM):
        shutil.rmtree(ROOM, ignore_errors=True)
        if os.path.lexists(ROOM):
            problems.append(ROOM)
    return problems


def verify_fake_path(fake_bin: str, path_env: str, home_dir: str, require_empty_home: bool = True) -> None:
    """Refuse to run if ANY made-up name resolves outside `fake_bin` or PATH/HOME escapes."""
    real_bin = os.path.realpath(fake_bin)
    if not os.path.isabs(fake_bin) or path_env != fake_bin or fake_bin != real_bin or os.pathsep in path_env:
        raise RuntimeError("PATH lockdown violated: expected only the private fixture bin")
    run_dir = os.path.dirname(real_bin)
    if not ROOM or not run_dir.startswith(ROOM + os.sep) or os.path.basename(real_bin) != "bin":
        raise RuntimeError("fixture bin outside run room")
    real_home = os.path.realpath(home_dir)
    if home_dir != real_home or real_home != os.path.join(run_dir, "home"):
        raise RuntimeError("HOME outside private case")
    if require_empty_home and os.listdir(real_home):
        raise RuntimeError("HOME is not empty")
    for name in FAKE_NAMES:
        if os.path.islink(os.path.join(real_bin, name)):
            raise RuntimeError(f"made-up program is a symlink: {name}")
        found = shutil.which(name, path=path_env)
        if not found:
            raise RuntimeError(f"made-up program missing on PATH: {name}")
        real_found = os.path.realpath(found)
        if not real_found.startswith(real_bin + os.sep):
            raise RuntimeError(f"made-up program {name!r} leads outside {real_bin}: {real_found}")


def install_fake_bin(run_dir: str) -> str:
    """Populate `<run_dir>/bin` with all made-up programs and safe `nice`/`setpriv`/`rm` wrappers."""
    bin_dir = os.path.join(run_dir, "bin")
    os.makedirs(bin_dir, mode=0o700, exist_ok=True)
    os.makedirs(os.path.join(run_dir, "logs"), mode=0o700, exist_ok=True)
    stub = (
        f"#!{PYTHON} -IB\n"
        f"import os, sys\n"
        f"_fds = []\n"
        f"for _x in sorted(int(s) for s in os.listdir('/proc/self/fd') if s.isdigit()):\n"
        f"    try: os.fstat(_x); _fds.append(_x)\n"
        f"    except OSError: pass\n"
        f"_raw = open('/proc/self/environ', 'rb').read().split(b'\\0')\n"
        f"_env = dict(item.split(b'=', 1) for item in _raw if b'=' in item)\n"
        f"os.execve({PYTHON!r}, [{PYTHON!r}, '-IB', {SELF!r}, '--fake-prog', "
        f"{run_dir!r}, os.path.basename(sys.argv[0]), ','.join(map(str, _fds)), sys.argv[0], *sys.argv[1:]], _env)\n"
    )
    for name in FAKE_NAMES:
        if name in WRAPPER_NAMES:
            continue
        p = os.path.join(bin_dir, name)
        with open(p, "w") as f:
            f.write(stub)
        os.chmod(p, 0o755)
    # Fake `nice`: applies os.nice(delta) (default +10, or -n N) and execs allowed target.
    nice_src = f"""#!{PYTHON} -IB
import os, shutil, sys
args = sys.argv[1:]
delta = 10
if args and args[0] == "-n" and len(args) >= 2:
    delta = int(args[1]); args = args[2:]
elif args and args[0].startswith("-n") and len(args[0]) > 2:
    delta = int(args[0][2:]); args = args[1:]
elif args and args[0] == "--":
    args = args[1:]
if not args:
    sys.exit(125)
cur = os.getpriority(os.PRIO_PROCESS, 0)
os.setpriority(os.PRIO_PROCESS, 0, min(cur + delta, 19))
prog = shutil.which(args[0], path={bin_dir!r}) if os.sep not in args[0] else None
if not prog or os.path.dirname(os.path.realpath(prog)) != {bin_dir!r}:
    sys.stderr.write(f"fake nice refused target: {{args[0]!r}}\\n")
    sys.exit(126)
_raw = open('/proc/self/environ', 'rb').read().split(b'\\0')
_env = dict(item.split(b'=', 1) for item in _raw if b'=' in item)
os.execve(prog, args, _env)
"""
    with open(os.path.join(bin_dir, "nice"), "w") as f:
        f.write(nice_src)
    os.chmod(os.path.join(bin_dir, "nice"), 0o755)
    # Fake `setpriv`: supports `--pdeathsig KILL` and execs allowed target.
    setpriv_src = f"""#!{PYTHON} -IB
import ctypes, os, shutil, signal, sys
args = sys.argv[1:]
if len(args) >= 2 and args[0] == "--pdeathsig":
    sig = getattr(signal, "SIG" + args[1].upper(), signal.SIGKILL)
    ctypes.CDLL("libc.so.6", use_errno=True).prctl(1, int(sig), 0, 0, 0)
    args = args[2:]
if not args:
    sys.exit(125)
prog = shutil.which(args[0], path={bin_dir!r}) if os.sep not in args[0] else None
if not prog or os.path.dirname(os.path.realpath(prog)) != {bin_dir!r}:
    sys.stderr.write(f"fake setpriv refused target: {{args[0]!r}}\\n")
    sys.exit(126)
_raw = open('/proc/self/environ', 'rb').read().split(b'\\0')
_env = dict(item.split(b'=', 1) for item in _raw if b'=' in item)
os.execve(prog, args, _env)
"""
    with open(os.path.join(bin_dir, "setpriv"), "w") as f:
        f.write(setpriv_src)
    os.chmod(os.path.join(bin_dir, "setpriv"), 0o755)
    # The alternate controls apply settings in a fresh interpreter, never in
    # the threaded door's fork child. Exec in place to keep its PID and pipes.
    launch_src = f"""#!{PYTHON} -IB
import os, signal, sys
if len(sys.argv) < 4 or os.environ.get("PATH") != {bin_dir!r}:
    sys.exit(125)
operation, value, *args = sys.argv[1:]
if operation == "nice":
    os.nice(int(value))
elif operation == "pdeathsig":
    import ctypes
    if ctypes.CDLL(None).prctl(1, int(signal.SIGKILL), 0, 0, 0) != 0:  # PR_SET_PDEATHSIG
        sys.exit(125)
    # The judge can kill the door immediately after Popen returns, before prctl.
    if os.getppid() != int(value):
        os.kill(os.getpid(), signal.SIGKILL)
    if len(args) == 5 and args[:4] == {_BROOM_PREFIX!r}:
        # Perform the fixed broom's read and private rm, never interpret shell input.
        for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
            signal.signal(sig, signal.SIG_IGN)
        sys.stdin.buffer.readline()
        args = ["rm", "-rf", "--", args[4]]
else:
    sys.exit(125)
if args[0] not in {FAKE_NAMES!r} or args[0] == "fixture-launch":
    sys.exit(126)
prog = os.path.join({bin_dir!r}, args[0])
if os.path.realpath(prog) != prog:
    sys.exit(126)
_raw = open('/proc/self/environ', 'rb').read().split(b'\\0')
_env = dict(item.split(b'=', 1) for item in _raw if b'=' in item)
os.execve(prog, args, _env)
"""
    with open(os.path.join(bin_dir, "fixture-launch"), "w") as f:
        f.write(launch_src)
    os.chmod(os.path.join(bin_dir, "fixture-launch"), 0o755)
    # Safe `rm`: only removes paths strictly inside run_dir (for point_dance._broom).
    rm_src = f"""#!{PYTHON} -IB
import os, shutil, sys
root = os.path.realpath({run_dir!r})
targets = [a for a in sys.argv[1:] if a != "--" and not a.startswith("-")]
for t in targets:
    real = os.path.realpath(t)
    if not real.startswith(root + os.sep):
        sys.stderr.write(f"safe rm refused outside room: {{t!r}}\\n")
        sys.exit(1)
    if os.path.isdir(real) and not os.path.islink(real):
        shutil.rmtree(real, ignore_errors=True)
    elif os.path.lexists(real):
        os.unlink(real)
"""
    with open(os.path.join(bin_dir, "rm"), "w") as f:
        f.write(rm_src)
    os.chmod(os.path.join(bin_dir, "rm"), 0o755)
    return bin_dir


# ---- made-up program runtime (--fake-prog) ----


def _exact_open_fds() -> list[int]:
    cands = [int(x) for x in os.listdir("/proc/self/fd") if x.isdigit()]
    out = []
    for fd in sorted(cands):
        try:
            os.fstat(fd)
            out.append(fd)
        except OSError:
            pass
    return out


def _exact_proc_environ() -> dict[str, str]:
    raw = open("/proc/self/environ", "rb").read().split(b"\0")
    out = {}
    for item in raw:
        if b"=" in item:
            k, v = item.split(b"=", 1)
            out[k.decode("utf-8", "surrogateescape")] = v.decode("utf-8", "surrogateescape")
    return out


def _next_seq(log_dir: str, tag: str) -> int:
    import fcntl

    path = os.path.join(log_dir, f".seq_{tag}")
    with open(path, "a+") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        f.seek(0)
        raw = f.read().strip()
        n = int(raw) if raw.isdigit() else 0
        f.seek(0)
        f.truncate()
        f.write(str(n + 1))
        f.flush()
    return n


def _write_transcript(path: str, rec: dict) -> None:
    tmp = f"{path}.{os.getpid()}.tmp"
    with open(tmp, "w") as f:
        json.dump(rec, f, sort_keys=True)
    os.replace(tmp, path)


def _pick_behavior(run_dir: str, name: str, idx: int) -> dict:
    plan_path = os.path.join(run_dir, "plan.json")
    if not os.path.exists(plan_path):
        return {"behavior": "answer", "stdout_b64": base64.b64encode(b"ok\n").decode()}
    plan = json.loads(open(plan_path).read())
    entry = plan.get(name, plan.get("*", {"behavior": "answer"}))
    if isinstance(entry, list):
        return entry[min(idx, len(entry) - 1)] if entry else {"behavior": "answer"}
    return entry


def run_fake_prog(argv: list[str]) -> int:
    """Executed as `--fake-prog <run_dir> <name> <open_fds_csv> <orig_argv0> [args...]`."""
    run_dir, name, fds_csv, orig_argv = argv[0], argv[1], argv[2], argv[3:]
    check_case(run_dir, stub=True)
    if name not in FAKE_NAMES or not orig_argv or orig_argv[0] != os.path.join(run_dir, "bin", name):
        raise RuntimeError("invalid fixture invocation")
    open_fds = [int(x) for x in fds_csv.split(",") if x.isdigit()]
    log_dir = os.path.join(run_dir, "logs")
    seq_all = _next_seq(log_dir, "all")
    seq_name = _next_seq(log_dir, name)
    beh = _pick_behavior(run_dir, name, seq_name)
    rec_path = os.path.join(log_dir, f"{seq_all:04d}_{name}_{os.getpid()}.json")
    rec = {
        "seq": seq_all,
        "name": name,
        "argv": orig_argv,
        "env": _exact_proc_environ(),
        "cwd": os.getcwd(),
        "stdin_b64": None,
        "open_fds": open_fds,
        "pid": os.getpid(),
        "ppid": os.getppid(),
        "pgid": os.getpgrp(),
        "sid": os.getsid(0),
        "nice": os.getpriority(os.PRIO_PROCESS, 0),
        "signals": [],
        "fd_contents": {},
    }
    _write_transcript(rec_path, rec)
    kind = beh.get("behavior", "answer")

    if kind == "answer":
        if beh.get("read_stdin"):
            data = sys.stdin.buffer.read()
            rec["stdin_b64"] = base64.b64encode(data).decode()
            _write_transcript(rec_path, rec)
        if beh.get("delay_s"):
            time.sleep(float(beh["delay_s"]))
        if beh.get("stdout_b64"):
            sys.stdout.buffer.write(base64.b64decode(beh["stdout_b64"]))
            sys.stdout.buffer.flush()
        if beh.get("stderr_b64"):
            sys.stderr.buffer.write(base64.b64decode(beh["stderr_b64"]))
            sys.stderr.buffer.flush()
        return int(beh.get("rc", 0))

    if kind == "echo_stdin":
        data = sys.stdin.buffer.read()
        rec["stdin_b64"] = base64.b64encode(data).decode()
        _write_transcript(rec_path, rec)
        prefix = base64.b64decode(beh.get("prefix_b64", ""))
        sys.stdout.buffer.write(prefix + data)
        sys.stdout.buffer.flush()
        if beh.get("stderr_b64"):
            sys.stderr.buffer.write(base64.b64decode(beh["stderr_b64"]))
            sys.stderr.buffer.flush()
        return int(beh.get("rc", 0))

    if kind == "flood_both":
        total = int(beh.get("bytes", 300_000))
        chunk_out = b"O" * 4096
        chunk_err = b"E" * 4096
        written = 0
        while written < total:
            n = min(4096, total - written)
            sys.stdout.buffer.write(chunk_out[:n])
            sys.stdout.buffer.flush()
            sys.stderr.buffer.write(chunk_err[:n])
            sys.stderr.buffer.flush()
            written += n
        return int(beh.get("rc", 0))

    if kind == "half_utf8":
        sys.stdout.buffer.write(base64.b64decode(beh.get("stdout_b64", base64.b64encode(b"ok\xea\xb0").decode())))
        sys.stdout.buffer.flush()
        if beh.get("stderr_b64"):
            sys.stderr.buffer.write(base64.b64decode(beh["stderr_b64"]))
            sys.stderr.buffer.flush()
        return int(beh.get("rc", 0))

    if kind == "die_signal":
        if beh.get("pre_stdout_b64"):
            sys.stdout.buffer.write(base64.b64decode(beh["pre_stdout_b64"]))
            sys.stdout.buffer.flush()
        sig = int(beh.get("sig", signal.SIGKILL))
        os.kill(os.getpid(), sig)
        time.sleep(1.0)
        return 128 + sig

    if kind == "sleep":
        if beh.get("pre_stdout_b64"):
            sys.stdout.buffer.write(base64.b64decode(beh["pre_stdout_b64"]))
            sys.stdout.buffer.flush()
        if beh.get("pre_stderr_b64"):
            sys.stderr.buffer.write(base64.b64decode(beh["pre_stderr_b64"]))
            sys.stderr.buffer.flush()
        time.sleep(float(beh.get("sleep_s", 10.0)))
        if beh.get("post_stdout_b64"):
            sys.stdout.buffer.write(base64.b64decode(beh["post_stdout_b64"]))
            sys.stdout.buffer.flush()
        return int(beh.get("rc", 0))

    if kind == "sleep_with_grandchild":
        if beh.get("pre_stdout_b64"):
            sys.stdout.buffer.write(base64.b64decode(beh["pre_stdout_b64"]))
            sys.stdout.buffer.flush()
        if beh.get("pre_stderr_b64"):
            sys.stderr.buffer.write(base64.b64decode(beh["pre_stderr_b64"]))
            sys.stderr.buffer.flush()
        gc_sleep = float(beh.get("gc_sleep_s", 10.0))
        hold_pipe = bool(beh.get("hold_pipe", True))
        escape_pgid = bool(beh.get("escape_pgid", False))
        gc_code = f"import time; time.sleep({gc_sleep})"
        gc = subprocess.Popen(
            [PYTHON, "-IB", "-c", gc_code],
            stdin=subprocess.DEVNULL,
            stdout=None if hold_pipe else subprocess.DEVNULL,
            stderr=None if hold_pipe else subprocess.DEVNULL,
            start_new_session=escape_pgid,
        )
        gc_file = os.path.join(run_dir, beh.get("gc_pid_file", "gc.pid"))
        with open(gc_file, "w") as f:
            f.write(str(gc.pid))
        if beh.get("exit_immediately"):
            return int(beh.get("rc", 0))
        time.sleep(float(beh.get("sleep_s", 10.0)))
        return int(beh.get("rc", 0))

    if kind in ("ignore_sigterm", "exit_on_sigterm"):

        def _on_sig(signum, _frame):
            sname = signal.Signals(signum).name
            rec["signals"].append(sname)
            _write_transcript(rec_path, rec)
            if kind == "exit_on_sigterm":
                os._exit(int(beh.get("term_rc", 0)))

        signal.signal(signal.SIGTERM, _on_sig)
        if beh.get("spawn_gc", True):
            gc = subprocess.Popen(
                [PYTHON, "-IB", "-c", "import signal, time; signal.signal(signal.SIGTERM, lambda *a: None); time.sleep(20)"],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            with open(os.path.join(run_dir, beh.get("gc_pid_file", "gc.pid")), "w") as f:
                f.write(str(gc.pid))
        if beh.get("pre_stdout_b64"):
            sys.stdout.buffer.write(base64.b64decode(beh["pre_stdout_b64"]))
            sys.stdout.buffer.flush()
        end = time.monotonic() + float(beh.get("sleep_s", 15.0))
        while time.monotonic() < end:
            time.sleep(0.05)
        return int(beh.get("rc", 0))

    if kind == "daemon_ready":
        gc = subprocess.Popen(
            [PYTHON, "-IB", "-c", "import time; time.sleep(30)"],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        with open(os.path.join(run_dir, "daemon_gc.pid"), "w") as f:
            f.write(str(gc.pid))
        rf = beh.get("ready_file")
        if rf:
            with open(rf, "w") as f:
                f.write(f"{os.getpid()}\n")
        time.sleep(float(beh.get("sleep_s", 30.0)))
        return 0

    if kind == "broom_remove":
        import shutil as _sh

        sys.stdin.buffer.read()
        time.sleep(float(beh.get("after_eof_sleep_s", 0.08)))
        target = beh.get("target", "")
        real_t = os.path.realpath(target)
        real_r = os.path.realpath(run_dir)
        if real_t.startswith(real_r + os.sep) and os.path.exists(real_t):
            _sh.rmtree(real_t, ignore_errors=True)
        return 0

    if kind == "stream_claude":
        prompt = sys.stdin.buffer.read()
        rec["stdin_b64"] = base64.b64encode(prompt).decode()
        _write_transcript(rec_path, rec)
        for line in beh.get("lines", []):
            sys.stdout.write(json.dumps(line) + "\n")
            sys.stdout.flush()
            if beh.get("line_delay_s"):
                time.sleep(float(beh["line_delay_s"]))
        time.sleep(float(beh.get("after_s", 1.5)))
        if beh.get("turn2_marker"):
            with open(beh["turn2_marker"], "w") as f:
                f.write("turn2_reached\n")
        return 0

    if kind == "pipe_producer":
        if beh.get("stderr_b64"):
            sys.stderr.buffer.write(base64.b64decode(beh["stderr_b64"]))
            sys.stderr.buffer.flush()
        if beh.get("sleep_s"):
            time.sleep(float(beh["sleep_s"]))
        infinite = bool(beh.get("infinite", False))
        chunk = base64.b64decode(beh.get("chunk_b64", base64.b64encode(b"P" * 8192).decode()))
        count = int(beh.get("chunks", 40))
        try:
            i = 0
            while infinite or i < count:
                sys.stdout.buffer.write(chunk)
                sys.stdout.buffer.flush()
                if infinite:
                    time.sleep(0.01)
                i += 1
        except BrokenPipeError:
            return int(beh.get("pipe_rc", 0))
        return int(beh.get("rc", 0))

    if kind == "pipe_consumer":
        if beh.get("stderr_b64"):
            sys.stderr.buffer.write(base64.b64decode(beh["stderr_b64"]))
            sys.stderr.buffer.flush()
        if beh.get("sleep_s"):
            time.sleep(float(beh["sleep_s"]))
        limit = beh.get("limit_bytes")
        if limit is not None:
            data = sys.stdin.buffer.read(int(limit))
            sys.stdout.buffer.write(data)
            sys.stdout.buffer.flush()
            return int(beh.get("rc", 0))
        data = sys.stdin.buffer.read()
        out = data.upper() if beh.get("upper") else data
        sys.stdout.buffer.write(out)
        sys.stdout.buffer.flush()
        return int(beh.get("rc", 0))

    if kind == "bwrap_fake":
        if beh.get("read_stdin"):
            data = sys.stdin.buffer.read()
            rec["stdin_b64"] = base64.b64encode(data).decode()
        # Read passed FDs named by --args <fd> and --seccomp <fd>
        i = 1
        while i < len(orig_argv) - 1:
            if orig_argv[i] in ("--args", "--seccomp") and orig_argv[i + 1].isdigit():
                fd = int(orig_argv[i + 1])
                chunks = []
                try:
                    while True:
                        part = os.read(fd, 65536)
                        if not part:
                            break
                        chunks.append(part)
                except OSError as exc:
                    chunks.append(f"ERR:{exc}".encode())
                rec["fd_contents"][orig_argv[i]] = base64.b64encode(b"".join(chunks)).decode()
                i += 2
                continue
            i += 1
        _write_transcript(rec_path, rec)
        if beh.get("stdout_b64"):
            sys.stdout.buffer.write(base64.b64decode(beh["stdout_b64"]))
            sys.stdout.buffer.flush()
        if beh.get("stderr_b64"):
            sys.stderr.buffer.write(base64.b64decode(beh["stderr_b64"]))
            sys.stderr.buffer.flush()
        return int(beh.get("rc", 0))

    if kind == "json_helper":
        framing = beh.get("framing", "array_id")
        wlock = threading.Lock()

        def send_line(s: str):
            with wlock:
                sys.stdout.write(s)
                sys.stdout.flush()

        for raw in sys.stdin:
            req = json.loads(raw)
            if framing == "array_id":
                req_id, do, what, more = req
                if do == "crash":
                    os._exit(1)
                if do == "hang":
                    continue  # never reply
                if do == "pid":
                    send_line(json.dumps([req_id, True, os.getpid()]) + "\n")
                elif do == "fail":
                    send_line(json.dumps([req_id, False, f"err:{what}"]) + "\n")
                elif do == "slow":

                    def _delayed(rid=req_id, w=what, d=float(more)):
                        time.sleep(d)
                        send_line(json.dumps([rid, True, f"slow:{w}"]) + "\n")

                    threading.Thread(target=_delayed, daemon=True).start()
                elif do == "big":
                    send_line(json.dumps([req_id, True, "X" * int(more)]) + "\n")
                else:
                    send_line(json.dumps([req_id, True, f"echo:{what}"]) + "\n")
            elif framing == "object_until":
                rid = req["id"]
                op = req.get("op", "ok")
                if op == "hang":
                    continue
                if op == "crash":
                    os._exit(1)
                if op == "err":
                    send_line(json.dumps({"id": rid, "error": "align boom"}) + "\n")
                elif op == "big":
                    send_line(json.dumps({"id": rid, "lines": ["Z" * int(req.get("size", 100000))]}) + "\n")
                else:
                    send_line(json.dumps({"id": rid, "beats": [1, 2], "pid": os.getpid()}) + "\n")
                    send_line(json.dumps({"id": rid, "lines": [req.get("text", "ok")], "pid": os.getpid()}) + "\n")
            elif framing == "key_match":
                if "pictures" in req:
                    send_line(json.dumps({"noise": True}) + "\n")
                    send_line(json.dumps({"boxes": [[len(req["pictures"]), os.getpid()]]}) + "\n")
                elif "video" in req:
                    for idx in range(int(req.get("count", 2))):
                        send_line(json.dumps({"window": idx, "pid": os.getpid()}) + "\n")
                    send_line(json.dumps({"done": True}) + "\n")
                elif req.get("op") == "crash":
                    os._exit(1)
            elif framing == "empty_line":
                tag = req[0] if isinstance(req, list) and req else ""
                if tag == "die":
                    os._exit(1)
                if tag == "err":
                    send_line("depth error\n")
                else:
                    send_line("\n")
        return 0

    return 0


# ---- shared low-level helpers & Python reference oracle (--py-door) ----

_KEEP_ALIVE: list[object] = []  # holds detached broom/daemon handles until door exits/is killed


def _check_no_nul(val: str, label: str = "arg") -> None:
    if "\x00" in val:
        raise ValueError(f"embedded null byte in {label}")


def _build_env(env_spec: dict | None) -> dict[str, str]:
    spec = env_spec or {"kind": "inherit"}
    kind = spec.get("kind", "inherit")
    if kind == "inherit":
        env = dict(os.environ)
    elif kind == "overlay":
        env = dict(os.environ)
        for k in spec.get("unset") or ():
            _check_no_nul(k, "env")
            env.pop(k, None)
        for k, v in (spec.get("set") or {}).items():
            _check_no_nul(k, "env")
            _check_no_nul(v, "env")
            env[k] = v
    elif kind == "clear":
        env = {}
        for k, v in (spec.get("set") or {}).items():
            _check_no_nul(k, "env")
            _check_no_nul(v, "env")
            env[k] = v
    else:
        raise ValueError(f"unknown env kind: {kind}")
    return env


def _validate_argv(argv) -> list[str]:
    if not isinstance(argv, list) or not argv or not all(isinstance(a, str) for a in argv):
        raise ValueError("argv must be a non-empty list of strings")
    for a in argv:
        _check_no_nul(a, "argv")
    return list(argv)


def _decode_out(data: bytes | None, mode: str) -> str | None:
    if data is None:
        return None
    if mode in ("bytes", "os_bytes"):
        return base64.b64encode(data).decode()
    if mode == "utf8_strict":
        return data.decode("utf-8", "strict")
    if mode == "utf8_lossy":
        return data.decode("utf-8", "replace")
    raise ValueError(f"unknown decode mode: {mode}")


def _exit_fields(rc: int) -> dict:
    if rc < 0:
        return {"exit": None, "signal": -rc, "python_rc": rc}
    return {"exit": rc, "signal": None, "python_rc": rc}


def _classify_os_error(exc: OSError, argv0: str, cwd: str | None) -> tuple[str, str]:
    import errno as _errno

    if exc.errno == _errno.ENOENT:
        if cwd and not os.path.exists(cwd):
            return "NotFound", "working directory not found"
        return "NotFound", "program not found"
    if exc.errno in (_errno.EACCES, _errno.EISDIR, _errno.ENOEXEC):
        return "NotExecutable", "program not executable"
    return "Spawn", f"spawn failed (errno {exc.errno})"


def _communicate_bounded(
    proc: subprocess.Popen, stdin_bytes: bytes | None, timeout_s: float | None, max_bytes: int | None, cancel_s: float | None = None
) -> tuple[bytes | None, bytes | None, bool, str | None]:
    """Concurrent non-blocking stdin/stdout/stderr pump with optional max_bytes, timeout, and cancel.
    Returns (stdout_bytes, stderr_bytes, truncated, reason) where reason is None | 'timeout' | 'cancelled'."""
    import selectors

    sel = selectors.DefaultSelector()
    out_buf, err_buf = bytearray(), bytearray()
    truncated = False
    has_out, has_err = proc.stdout is not None, proc.stderr is not None
    in_view = memoryview(stdin_bytes) if stdin_bytes is not None else memoryview(b"")
    in_pos = 0
    if proc.stdin is not None:
        if len(in_view) == 0:
            with contextlib.suppress(OSError):
                proc.stdin.close()
        else:
            os.set_blocking(proc.stdin.fileno(), False)
            sel.register(proc.stdin, selectors.EVENT_WRITE, "in")
    if proc.stdout is not None:
        os.set_blocking(proc.stdout.fileno(), False)
        sel.register(proc.stdout, selectors.EVENT_READ, "out")
    if proc.stderr is not None:
        os.set_blocking(proc.stderr.fileno(), False)
        sel.register(proc.stderr, selectors.EVENT_READ, "err")

    now = time.monotonic()
    deadline = now + timeout_s if timeout_s is not None else None
    cancel_at = now + cancel_s if cancel_s is not None else None
    reason = None
    try:
        while sel.get_map():
            now = time.monotonic()
            if cancel_at is not None and now >= cancel_at:
                reason = "cancelled"
                break
            if deadline is not None and now >= deadline:
                reason = "timeout"
                break
            wait = 0.05
            for t in (deadline, cancel_at):
                if t is not None:
                    wait = min(wait, max(0.0, t - now))
            for key, _ev in sel.select(timeout=wait):
                tag = key.data
                fobj = key.fileobj
                if tag == "in":
                    try:
                        n = os.write(fobj.fileno(), in_view[in_pos : in_pos + 65536])
                        in_pos += n
                    except BlockingIOError, InterruptedError:
                        continue
                    except OSError:
                        in_pos = len(in_view)
                    if in_pos >= len(in_view):
                        sel.unregister(fobj)
                        with contextlib.suppress(OSError):
                            fobj.close()
                else:
                    try:
                        chunk = os.read(fobj.fileno(), 65536)
                    except BlockingIOError, InterruptedError:
                        continue
                    except OSError:
                        chunk = b""
                    if not chunk:
                        sel.unregister(fobj)
                        with contextlib.suppress(OSError):
                            fobj.close()
                        continue
                    buf = out_buf if tag == "out" else err_buf
                    if max_bytes is None:
                        buf.extend(chunk)
                    else:
                        room = max_bytes - len(buf)
                        if room > 0:
                            buf.extend(chunk[:room])
                        if len(chunk) > room:
                            truncated = True
        if reason is None:
            # All pipes closed; wait for process exit within remaining deadline/cancel
            while proc.poll() is None:
                now = time.monotonic()
                if cancel_at is not None and now >= cancel_at:
                    reason = "cancelled"
                    break
                if deadline is not None and now >= deadline:
                    reason = "timeout"
                    break
                time.sleep(0.005)
    finally:
        for key in list(sel.get_map().values()):
            sel.unregister(key.fileobj)
            with contextlib.suppress(OSError):
                key.fileobj.close()
        sel.close()
    return (bytes(out_buf) if has_out else None), (bytes(err_buf) if has_err else None), truncated, reason


def _stop_group(proc: subprocess.Popen, stop_spec) -> None:
    """Stop process group per StopPolicy ('kill' or {'term_then_kill_ms': N}), returning early if leader exits."""
    if isinstance(stop_spec, dict) and "term_then_kill_ms" in stop_spec:
        grace_s = max(0.0, float(stop_spec["term_then_kill_ms"]) / 1000.0)
        with contextlib.suppress(ProcessLookupError):
            os.killpg(proc.pid, signal.SIGTERM)
        end = time.monotonic() + grace_s
        while proc.poll() is None and time.monotonic() < end:
            time.sleep(min(0.01, max(0.0, end - time.monotonic())))
        if proc.poll() is not None:
            return
    with contextlib.suppress(ProcessLookupError):
        os.killpg(proc.pid, signal.SIGKILL)
    with contextlib.suppress(subprocess.TimeoutExpired):
        proc.wait(timeout=1.0)


def _open_stdio(args: dict):
    """Build (stdin_arg, stdin_bytes, stdout_arg, stderr_arg, opened_files) from CollectSpec args."""
    opened = []
    si = args.get("stdin") or {"kind": "null"}
    sk = si.get("kind", "null")
    stdin_bytes = None
    if sk == "null":
        stdin_arg = subprocess.DEVNULL
    elif sk == "bytes_b64":
        stdin_arg = subprocess.PIPE
        stdin_bytes = base64.b64decode(si.get("data", ""))
    elif sk == "file":
        _check_no_nul(si["path"], "stdin.path")
        f = open(si["path"], "rb")
        opened.append(f)
        stdin_arg = f
    else:
        raise ValueError(f"unknown stdin kind: {sk}")

    so = args.get("stdout", "capture")
    if so == "capture":
        stdout_arg = subprocess.PIPE
    elif so == "null":
        stdout_arg = subprocess.DEVNULL
    elif isinstance(so, dict) and "file" in so:
        _check_no_nul(so["file"], "stdout.file")
        f = open(so["file"], "wb")
        opened.append(f)
        stdout_arg = f
    else:
        raise ValueError(f"unknown stdout spec: {so}")

    se = args.get("stderr", "capture")
    if se == "capture":
        stderr_arg = subprocess.PIPE
    elif se == "null":
        stderr_arg = subprocess.DEVNULL
    elif se == "merge":
        stderr_arg = subprocess.STDOUT
    elif isinstance(se, dict) and "file_append" in se:
        _check_no_nul(se["file_append"], "stderr.file_append")
        f = open(se["file_append"], "ab")
        opened.append(f)
        stderr_arg = f
    else:
        raise ValueError(f"unknown stderr spec: {se}")
    return stdin_arg, stdin_bytes, stdout_arg, stderr_arg, opened


def guard_python_door() -> None:
    """Only the private namespace init may drive the oracle or a Python control."""
    if os.getppid() != 1:
        raise RuntimeError("Python doors must be run by the isolated judge")
    run_dir = os.getcwd()
    check_case(run_dir)
    fake_bin = os.path.join(run_dir, "bin")
    verify_fake_path(fake_bin, os.environ["PATH"], os.environ["HOME"], require_empty_home=False)

    # Import-time lookups in backend modules must not search a user install
    # or a system fallback. P01's extra directory is also inside this case.
    original_which = shutil.which

    def private_which(cmd, mode=os.F_OK | os.X_OK, path=None):
        search = os.environ.get("PATH", "") if path is None else os.fsdecode(path)
        allowed = (fake_bin, os.path.join(run_dir, "work", "cargo_bin"))
        if os.sep in os.fsdecode(cmd) or search not in allowed or os.path.realpath(search) != search:
            return None
        return original_which(cmd, mode=mode, path=search)

    shutil.which = private_which

    def _hook(event, args):
        if event in ("socket.connect", "os.system", "os.exec", "os.spawn"):
            raise PermissionError(f"Python door blocked {event}")
        if event in ("subprocess.Popen", "os.posix_spawn"):
            executable = os.fsdecode(args[0])
            env = args[-1] if args[-1] is not None else os.environ
            if env.get("PATH") != fake_bin:
                raise PermissionError("Python door blocked non-fixture PATH")
            if executable == "/bin/sh":
                # Only the broom and the explicit shell-handling negative
                # control use sh. Its command lookup still sees only fixtures.
                argv = args[1]
                broom = len(argv) == 5 and argv[1] == "-c" and argv[3] == "broom"
                if not broom and sys.argv[1:] != ["--door", "argv_uses_shell"]:
                    raise PermissionError("Python door blocked shell")
            elif os.sep in executable and (not executable.startswith(run_dir + os.sep) or not os.path.realpath(executable).startswith(run_dir + os.sep)):
                raise PermissionError("Python door blocked non-fixture executable")

    sys.addaudithook(_hook)


def _load_backend_modules() -> dict:
    """Import today's actual backend and deploy modules inside the isolated sandbox."""
    backend = os.path.join(ROOT, "backend")
    stage = os.path.join(backend, "stage")
    for p in (stage, backend):
        if p not in sys.path:
            sys.path.insert(0, p)
    mods = {}
    for name in ("agent_reach", "music", "dev_loop", "rex_observer", "songs", "point_dance", "finder", "helper"):
        mods[name] = importlib.import_module(name)
    spec = importlib.util.spec_from_file_location("velody_roll", os.path.join(ROOT, "deploy", "roll.py"))
    roll = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(roll)
    mods["roll"] = roll
    return mods


def _spy_subprocess_run(fn):
    """Run today's real function `fn()` while transparently observing the CompletedProcess / exception
    produced by `subprocess.run` without altering any argument or behavior."""
    orig = subprocess.run
    seen = {}

    def _wrapped(*a, **kw):
        try:
            res = orig(*a, **kw)
            seen["done"] = res
            return res
        except BaseException as exc:
            seen["exc"] = exc
            raise

    subprocess.run = _wrapped
    try:
        try:
            ret = fn()
            seen["ret"] = ret
        except Exception as exc:
            seen["fn_exc"] = exc
    finally:
        subprocess.run = orig
    return seen


def _py_collect(mods: dict, args: dict) -> dict:
    argv = _validate_argv(args.get("argv"))
    cwd = args.get("cwd")
    if cwd is not None:
        _check_no_nul(cwd, "cwd")
    decode = args.get("decode", "bytes")
    timeout_ms = args.get("timeout_ms")
    timeout_s = float(timeout_ms) / 1000.0 if timeout_ms is not None else None
    max_bytes = args.get("max_bytes")
    nice_delta = args.get("nice")
    env_spec = args.get("env") or {"kind": "inherit"}
    stdin_spec = args.get("stdin") or {"kind": "null"}
    stdout_spec = args.get("stdout", "capture")
    stderr_spec = args.get("stderr", "capture")

    # Route standard shapes directly through today's real functions in backend/ and deploy/roll.py!
    simple_stdio = stdin_spec.get("kind", "null") == "null" and stdout_spec == "capture" and stderr_spec == "capture" and max_bytes is None and nice_delta is None
    if simple_stdio and env_spec.get("kind", "inherit") == "inherit":
        seen = None
        if decode == "utf8_lossy":
            seen = _spy_subprocess_run(lambda: mods["agent_reach"].run(argv, timeout=timeout_s, cwd=cwd))
        elif decode == "os_bytes":
            seen = _spy_subprocess_run(lambda: mods["roll"].run(*argv, cwd=cwd, timeout=timeout_s, check=False))
        elif decode == "utf8_strict":
            seen = _spy_subprocess_run(lambda: mods["dev_loop"]._subprocess_runner(argv, cwd=cwd, timeout=timeout_s))
        elif decode == "bytes" and cwd is None and timeout_s is None:
            seen = _spy_subprocess_run(lambda: mods["helper"].output(argv))
        if seen is not None and ("done" in seen or "exc" in seen):
            if "exc" in seen:
                exc = seen["exc"]
                if isinstance(exc, subprocess.TimeoutExpired):
                    out_b = exc.stdout if isinstance(exc.stdout, bytes) else (exc.stdout.encode("utf-8", "replace") if isinstance(exc.stdout, str) else b"")
                    err_b = exc.stderr if isinstance(exc.stderr, bytes) else (exc.stderr.encode("utf-8", "replace") if isinstance(exc.stderr, str) else b"")
                    return {
                        "raises": "Timeout",
                        "text": "timeout",
                        "partial": {
                            "stdout_b64": base64.b64encode(out_b).decode(),
                            "stderr_b64": base64.b64encode(err_b).decode(),
                        },
                    }
                if isinstance(exc, UnicodeDecodeError):
                    return {"raises": "Decode", "text": "invalid utf-8"}
                if isinstance(exc, OSError):
                    en, em = _classify_os_error(exc, argv[0], cwd)
                    return {"raises": en, "text": em}
                if isinstance(exc, ValueError):
                    return {"raises": "InvalidArg", "text": "invalid argument"}
                raise exc
            done = seen["done"]
            if decode == "os_bytes":
                out_raw = done.stdout.encode("utf-8", "surrogateescape") if isinstance(done.stdout, str) else done.stdout
                err_raw = done.stderr.encode("utf-8", "surrogateescape") if isinstance(done.stderr, str) else done.stderr
                out_v, err_v = base64.b64encode(out_raw).decode(), base64.b64encode(err_raw).decode()
            elif decode == "bytes":
                out_v = base64.b64encode(done.stdout).decode()
                err_v = base64.b64encode(done.stderr).decode()
            else:
                out_v, err_v = done.stdout, done.stderr
            return {"got": {**_exit_fields(done.returncode), "stdout": out_v, "stderr": err_v, "truncated": False}}

    # Route rex_observer NO_COLOR overlay through today's rex_observer._default_rex!
    if simple_stdio and decode == "utf8_strict" and cwd is None and argv[0] == "rex" and env_spec == {"kind": "overlay", "set": {"NO_COLOR": "1"}, "unset": []}:
        orig_to = mods["rex_observer"].REX_TIMEOUT_S
        if timeout_s is not None:
            mods["rex_observer"].REX_TIMEOUT_S = timeout_s
        try:
            seen = _spy_subprocess_run(lambda: mods["rex_observer"]._default_rex(argv[1:]))
        finally:
            mods["rex_observer"].REX_TIMEOUT_S = orig_to
        if "done" in seen:
            d = seen["done"]
            return {"got": {**_exit_fields(d.returncode), "stdout": d.stdout, "stderr": d.stderr, "truncated": False}}
        if "exc" in seen:
            exc = seen["exc"]
            if isinstance(exc, subprocess.TimeoutExpired):
                return {"raises": "Timeout", "text": "timeout", "partial": {"stdout_b64": "", "stderr_b64": ""}}
            if isinstance(exc, UnicodeDecodeError):
                return {"raises": "Decode", "text": "invalid utf-8"}
            if isinstance(exc, OSError):
                en, em = _classify_os_error(exc, argv[0], cwd)
                return {"raises": en, "text": em}

    # General collect (max_bytes, nice, env clear/overlay, file stdio, merge stderr, stdin bytes)
    env = _build_env(env_spec)
    run_argv = ["nice", "-n", str(int(nice_delta)), *argv] if nice_delta is not None else argv
    stdin_arg, stdin_bytes, stdout_arg, stderr_arg, opened = _open_stdio(args)
    try:
        try:
            proc = subprocess.Popen(
                run_argv,
                stdin=stdin_arg,
                stdout=stdout_arg,
                stderr=stderr_arg,
                cwd=cwd,
                env=env,
                close_fds=True,
            )
        except OSError as exc:
            en, em = _classify_os_error(exc, argv[0], cwd)
            return {"raises": en, "text": em}
        out_b, err_b, truncated, reason = _communicate_bounded(proc, stdin_bytes, timeout_s, max_bytes)
        if reason == "timeout":
            with contextlib.suppress(ProcessLookupError):
                proc.kill()
            with contextlib.suppress(subprocess.TimeoutExpired):
                proc.wait(timeout=1.0)
            return {
                "raises": "Timeout",
                "text": "timeout",
                "partial": {
                    "stdout_b64": base64.b64encode(out_b or b"").decode(),
                    "stderr_b64": base64.b64encode(err_b or b"").decode(),
                },
            }
        try:
            out_v = _decode_out(out_b, decode)
            err_v = _decode_out(err_b, decode)
        except UnicodeDecodeError:
            return {"raises": "Decode", "text": "invalid utf-8"}
        return {"got": {**_exit_fields(proc.returncode), "stdout": out_v, "stderr": err_v, "truncated": truncated}}
    finally:
        for f in opened:
            with contextlib.suppress(OSError):
                f.close()


def _py_group(mods: dict, args: dict) -> dict:
    argv = _validate_argv(args.get("argv"))
    cwd = args.get("cwd")
    if cwd is not None:
        _check_no_nul(cwd, "cwd")
    env = _build_env(args.get("env"))
    decode = args.get("decode", "bytes")
    timeout_s = float(args["timeout_ms"]) / 1000.0 if args.get("timeout_ms") is not None else None
    cancel_s = float(args["cancel_after_ms"]) / 1000.0 if args.get("cancel_after_ms") is not None else None
    max_bytes = args.get("max_bytes")
    nice_delta = args.get("nice")
    stop_spec = args.get("stop", "kill")
    run_argv = list(argv)
    if nice_delta is not None:
        run_argv = ["nice", "-n", str(int(nice_delta)), *run_argv]
    if args.get("pdeathsig"):
        run_argv = ["setpriv", "--pdeathsig", "KILL", *run_argv]
    stdin_arg, stdin_bytes, stdout_arg, stderr_arg, opened = _open_stdio(args)
    try:
        try:
            proc = subprocess.Popen(
                run_argv,
                stdin=stdin_arg,
                stdout=stdout_arg,
                stderr=stderr_arg,
                cwd=cwd,
                env=env,
                start_new_session=True,
                close_fds=True,
            )
        except OSError as exc:
            en, em = _classify_os_error(exc, argv[0], cwd)
            return {"raises": en, "text": em}
        out_b, err_b, truncated, reason = _communicate_bounded(proc, stdin_bytes, timeout_s, max_bytes, cancel_s)
        if reason is not None:
            _stop_group(proc, stop_spec)
            if reason == "cancelled":
                return {"raises": "Cancelled", "text": "cancelled"}
            return {
                "raises": "Timeout",
                "text": "timeout",
                "partial": {
                    "stdout_b64": base64.b64encode(out_b or b"").decode(),
                    "stderr_b64": base64.b64encode(err_b or b"").decode(),
                },
            }
        try:
            out_v = _decode_out(out_b, decode)
            err_v = _decode_out(err_b, decode)
        except UnicodeDecodeError:
            return {"raises": "Decode", "text": "invalid utf-8"}
        return {"got": {**_exit_fields(proc.returncode), "stdout": out_v, "stderr": err_v, "truncated": truncated}}
    finally:
        for f in opened:
            with contextlib.suppress(OSError):
                f.close()


def _py_detached(mods: dict, args: dict) -> dict:
    mode = args.get("mode")
    if mode == "unit":
        unit = args["unit"]
        _check_no_nul(unit, "unit")
        inner = _validate_argv(args["argv"])
        cmd = ["systemd-run", "--user", "--collect", "--quiet", "--unit", unit]
        if args.get("workdir"):
            _check_no_nul(args["workdir"], "workdir")
            cmd += ["--working-directory", args["workdir"]]
        for prop in args.get("properties") or ():
            _check_no_nul(prop, "property")
            cmd += ["-p", prop]
        allow = set(args.get("env_allow") or ())
        given = {k: v for k, v in os.environ.items() if k in allow}
        for k, v in (args.get("env_extra") or {}).items():
            _check_no_nul(k, "env")
            _check_no_nul(v, "env")
            given[k] = v
        for k in sorted(given):
            cmd.append(f"--setenv={k}={given[k]}")
        cmd += inner
        timeout_s = float(args["timeout_ms"]) / 1000.0 if args.get("timeout_ms") is not None else 20.0
        try:
            done = subprocess.run(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=timeout_s)
        except subprocess.TimeoutExpired:
            return {"raises": "Timeout", "text": "systemd-run timeout", "partial": {"stdout_b64": "", "stderr_b64": ""}}
        except OSError as exc:
            en, em = _classify_os_error(exc, "systemd-run", None)
            return {"raises": en, "text": em}
        ef = _exit_fields(done.returncode)
        return {"got": {"pid": 0, "exit": ef["exit"], "signal": ef["signal"]}}

    if mode == "broom":
        argv = _validate_argv(args["argv"])
        # Use today's point_dance._broom directly when invoking the standard broom shape!
        if len(argv) == 5 and argv[0] == "/bin/sh" and argv[1] == "-c" and argv[3] == "broom":
            proc = mods["point_dance"]._broom(Path(argv[4]))
        else:
            proc = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        action = args.get("action", "close_and_wait")
        if action == "close_and_wait":
            proc.stdin.close()
            rc = proc.wait(timeout=10)
            ef = _exit_fields(rc)
            return {"got": {"pid": proc.pid, "exit": ef["exit"], "signal": ef["signal"]}}
        _KEEP_ALIVE.append(proc)
        return {"got": {"pid": proc.pid, "exit": None, "signal": None}}

    if mode == "daemon":
        argv = _validate_argv(args["argv"])
        proc = subprocess.Popen(
            ["setpriv", "--pdeathsig", "KILL", *argv],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        rf = args.get("ready_file")
        if rf:
            end = time.monotonic() + float(args.get("ready_timeout_ms", 5000)) / 1000.0
            while not os.path.isfile(rf) or "\n" not in open(rf).read():
                if time.monotonic() > end:
                    _stop_group(proc, "kill")
                    return {"raises": "Timeout", "text": "daemon ready timeout", "partial": {"stdout_b64": "", "stderr_b64": ""}}
                time.sleep(0.02)
        if args.get("action") == "kill_group":
            _stop_group(proc, "kill")
            ef = _exit_fields(proc.returncode if proc.returncode is not None else -signal.SIGKILL)
            return {"got": {"pid": proc.pid, "exit": ef["exit"], "signal": ef["signal"]}}
        _KEEP_ALIVE.append(proc)
        return {"got": {"pid": proc.pid, "exit": None, "signal": None}}

    return {"raises": "InvalidArg", "text": f"unknown detached mode: {mode}"}


def _py_helper(mods: dict, args: dict) -> dict:
    argv = _validate_argv(args["argv"])
    env = _build_env(args.get("env"))
    cwd = args.get("cwd")
    if cwd is not None:
        _check_no_nul(cwd, "cwd")
    nice_delta = args.get("nice")
    run_argv = ["nice", "-n", str(int(nice_delta)), *argv] if nice_delta is not None else list(argv)
    framing = args["framing"]
    on_timeout = args.get("on_timeout", "kill")
    max_line = int(args.get("max_line_bytes", 1 << 25))
    ops = args.get("ops") or []
    results = []

    if framing == "array_id":
        # Drive today's actual music.Helper (backend/music.py:132-196)!
        h = mods["music"].Helper(command=tuple(run_argv))

        def _run_one(call):
            payload = call["payload"]
            to_s = float(call["timeout_ms"]) / 1000.0 if call.get("timeout_ms") is not None else 5.0
            try:
                val = h.ask(payload[0], payload[1], payload[2], timeout=to_s)
                pid = h._process.pid if h._process is not None else None
                if isinstance(val, str) and len(val.encode()) > max_line:
                    if on_timeout == "kill" and h._process is not None:
                        h._let_go(h._process)
                    return {"ok": False, "value": None, "error": "HelperError", "pid": pid}
                return {"ok": True, "value": val, "error": None, "pid": pid}
            except mods["music"].MusicError as exc:
                msg = str(exc)
                pid = h._process.pid if h._process is not None else None
                if "does not answer" in msg:
                    return {"ok": False, "value": None, "error": "Timeout", "pid": pid}
                if "has ended" in msg or "is gone" in msg:
                    return {"ok": False, "value": None, "error": "HelperEnded", "pid": pid}
                return {"ok": False, "value": None, "error": msg, "pid": pid}

        for op in ops:
            k = op["op"]
            if k == "warm":
                h.warm()
                results.append({"ok": True, "value": None, "error": None, "pid": h._process.pid if h._process else None})
            elif k == "close":
                if h._process is not None:
                    p = h._process
                    h._let_go(p)
                    with contextlib.suppress(Exception):
                        p.wait(timeout=2)
                results.append({"ok": True, "value": None, "error": None, "pid": None})
            elif k == "ask":
                results.append(_run_one(op))
            elif k == "ask_parallel":
                with concurrent.futures.ThreadPoolExecutor(max_workers=len(op["calls"])) as pool:
                    futs = [pool.submit(_run_one, c) for c in op["calls"]]
                    vals = [f.result() for f in futs]
                pid = h._process.pid if h._process else None
                results.append({"ok": True, "value": vals, "error": None, "pid": pid})
        alive = h._process is not None and h._process.poll() is None
        return {"got": {"results": results, "alive_at_end": alive}}

    if framing == "object_until":
        # Drive today's actual stage/songs.py Resident (backend/stage/songs.py:34-76)!
        async def _run_resident():
            res = mods["songs"].Resident(Path("/nonexistent"), "unused.py")
            res.command = tuple(run_argv)
            res.env = {k: v for k, v in env.items() if k not in os.environ or os.environ[k] != v}
            # Override limit if caller set a custom max_line_bytes
            orig_cse = asyncio.create_subprocess_exec

            async def _patched_cse(*a, **kw):
                kw["limit"] = max_line
                kw["env"] = env
                if cwd is not None:
                    kw["cwd"] = cwd
                if args.get("stderr", "null") == "null":
                    kw["stderr"] = asyncio.subprocess.DEVNULL
                return await orig_cse(*a, **kw)

            asyncio.create_subprocess_exec = _patched_cse
            try:
                for op in ops:
                    k = op["op"]
                    if k == "warm":
                        await res.wake()
                        results.append({"ok": True, "value": None, "error": None, "pid": res.process.pid})
                    elif k == "close":
                        if res.process is not None and res.process.returncode is None:
                            with contextlib.suppress(ProcessLookupError):
                                res.process.kill()
                            await res.process.wait()
                        results.append({"ok": True, "value": None, "error": None, "pid": None})
                    elif k == "ask":
                        to_s = float(op["timeout_ms"]) / 1000.0 if op.get("timeout_ms") is not None else 5.0
                        uk = op.get("until_key", "lines")
                        collected = []
                        try:
                            async for part in res.ask(uk, to_s, **(op.get("payload") or {})):
                                collected.append(part)
                            results.append({"ok": True, "value": collected, "error": None, "pid": res.process.pid})
                        except TimeoutError:
                            pid = res.process.pid if res.process else None
                            err_tag = "Timeout"
                            if res.listening and res.listening.done() and not res.listening.cancelled() and res.listening.exception() is not None:
                                err_tag = "HelperError"
                            elif on_timeout == "kill" and res.process and res.process.returncode is None:
                                res.process.kill()
                                await res.process.wait()
                            results.append({"ok": False, "value": None, "error": err_tag, "pid": pid})
                        except RuntimeError as exc:
                            msg = str(exc)
                            pid = res.process.pid if res.process else None
                            err_tag = "HelperEnded" if "listener is gone" in msg else msg
                            if res.listening and res.listening.done() and isinstance(res.listening.exception(), ValueError):
                                err_tag = "HelperError"
                            results.append({"ok": False, "value": None, "error": err_tag, "pid": pid})
                    # Detect ValueError (line too long) from _listen task
                    if res.listening and res.listening.done() and not res.listening.cancelled():
                        exc = res.listening.exception()
                        if exc is not None and results and results[-1]["error"] == "Timeout":
                            results[-1]["error"] = "HelperError"
                alive = res.process is not None and res.process.returncode is None
                if res.process is not None and res.process.returncode is None:
                    _KEEP_ALIVE.append(res.process)
                return alive
            finally:
                asyncio.create_subprocess_exec = orig_cse

        alive = asyncio.run(_run_resident())
        return {"got": {"results": results, "alive_at_end": alive}}

    # Sequential helpers: key_match (point_dance.Watcher) & empty_line (painter.survey)
    proc = None

    def _ensure():
        nonlocal proc
        if proc is None or proc.poll() is not None:
            proc = subprocess.Popen(run_argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, cwd=cwd, env=env)
        return proc

    for op in ops:
        k = op["op"]
        if k == "warm":
            p = _ensure()
            results.append({"ok": True, "value": None, "error": None, "pid": p.pid})
        elif k == "close":
            if proc is not None:
                with contextlib.suppress(ProcessLookupError):
                    proc.kill()
                proc.wait()
                proc = None
            results.append({"ok": True, "value": None, "error": None, "pid": None})
        elif k == "ask":
            p = _ensure()
            p.stdin.write(json.dumps(op["payload"]) + "\n")
            p.stdin.flush()
            if framing == "empty_line":
                said = p.stdout.readline()
                if said == "\n":
                    results.append({"ok": True, "value": "", "error": None, "pid": p.pid})
                elif said == "":
                    p.wait()
                    results.append({"ok": False, "value": None, "error": "HelperEnded", "pid": p.pid})
                else:
                    results.append({"ok": False, "value": None, "error": "HelperError", "pid": p.pid})
            else:  # key_match (point_dance.Watcher._ask / read)
                w = object.__new__(mods["point_dance"].Watcher)
                w.process = p
                try:
                    if op.get("answer_key"):
                        ak = op["answer_key"]
                        got = None
                        for line in p.stdout:
                            row = json.loads(line)
                            if ak in row:
                                got = row[ak]
                                break
                        if got is None:
                            raise mods["point_dance"].Unlearned("the watcher is gone", 0)
                        results.append({"ok": True, "value": got, "error": None, "pid": p.pid})
                    else:
                        ik, dk = op.get("item_key", "window"), op.get("done_key", "done")
                        items = []
                        ended = False
                        for line in p.stdout:
                            row = json.loads(line)
                            if dk in row:
                                ended = True
                                break
                            if ik in row:
                                items.append(row)
                        if not ended:
                            raise mods["point_dance"].Unlearned("the watcher is gone", 0)
                        results.append({"ok": True, "value": items, "error": None, "pid": p.pid})
                except mods["point_dance"].Unlearned:
                    p.wait()
                    results.append({"ok": False, "value": None, "error": "HelperEnded", "pid": p.pid})
    alive = proc is not None and proc.poll() is None
    if alive:
        _KEEP_ALIVE.append(proc)
    return {"got": {"results": results, "alive_at_end": alive}}


def _py_pipe(mods: dict, args: dict) -> dict:
    import selectors

    f1, f2 = args["first"], args["second"]
    argv1, argv2 = _validate_argv(f1["argv"]), _validate_argv(f2["argv"])
    cwd1, cwd2 = f1.get("cwd"), f2.get("cwd")
    for c in (cwd1, cwd2):
        if c is not None:
            _check_no_nul(c, "cwd")
    env1, env2 = _build_env(f1.get("env")), _build_env(f2.get("env"))
    decode = args.get("decode", "bytes")
    timeout_s = float(args["timeout_ms"]) / 1000.0 if args.get("timeout_ms") is not None else None
    max_bytes = args.get("max_bytes")
    own_sess = bool(args.get("own_session", False))
    si1 = f1.get("stdin") or {"kind": "null"}
    stdin_bytes = base64.b64decode(si1["data"]) if si1.get("kind") == "bytes_b64" else None
    in_arg = subprocess.PIPE if stdin_bytes is not None else subprocess.DEVNULL
    p1 = p2 = None
    try:
        try:
            p1 = subprocess.Popen(argv1, stdin=in_arg, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=cwd1, env=env1, start_new_session=own_sess, close_fds=True)
        except OSError as exc:
            en, em = _classify_os_error(exc, argv1[0], cwd1)
            return {"raises": en, "text": em}
        try:
            p2 = subprocess.Popen(argv2, stdin=p1.stdout, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=cwd2, env=env2, start_new_session=own_sess, close_fds=True)
        except OSError as exc:
            p1.stdout.close()
            p1.kill()
            p1.wait()
            en, em = _classify_os_error(exc, argv2[0], cwd2)
            return {"raises": en, "text": em}
        # Close parent's read copy of p1.stdout so p2 owns EOF and early-exit SIGPIPE works!
        p1.stdout.close()
        sel = selectors.DefaultSelector()
        bufs = {"out": bytearray(), "e1": bytearray(), "e2": bytearray()}
        truncated = False
        in_view = memoryview(stdin_bytes) if stdin_bytes is not None else memoryview(b"")
        in_pos = 0
        if p1.stdin is not None:
            if not len(in_view):
                with contextlib.suppress(OSError):
                    p1.stdin.close()
            else:
                os.set_blocking(p1.stdin.fileno(), False)
                sel.register(p1.stdin, selectors.EVENT_WRITE, "in")
        for tag, fobj in (("out", p2.stdout), ("e1", p1.stderr), ("e2", p2.stderr)):
            os.set_blocking(fobj.fileno(), False)
            sel.register(fobj, selectors.EVENT_READ, tag)
        deadline = time.monotonic() + timeout_s if timeout_s is not None else None
        timed_out = False
        try:
            while sel.get_map():
                now = time.monotonic()
                if deadline is not None and now >= deadline:
                    timed_out = True
                    break
                wait = 0.05 if deadline is None else min(0.05, max(0.0, deadline - now))
                for key, _ev in sel.select(timeout=wait):
                    tag, fobj = key.data, key.fileobj
                    if tag == "in":
                        try:
                            n = os.write(fobj.fileno(), in_view[in_pos : in_pos + 65536])
                            in_pos += n
                        except BlockingIOError, InterruptedError:
                            continue
                        except OSError:
                            in_pos = len(in_view)
                        if in_pos >= len(in_view):
                            sel.unregister(fobj)
                            with contextlib.suppress(OSError):
                                fobj.close()
                    else:
                        try:
                            chunk = os.read(fobj.fileno(), 65536)
                        except BlockingIOError, InterruptedError:
                            continue
                        except OSError:
                            chunk = b""
                        if not chunk:
                            sel.unregister(fobj)
                            with contextlib.suppress(OSError):
                                fobj.close()
                            continue
                        b = bufs[tag]
                        if max_bytes is None:
                            b.extend(chunk)
                        else:
                            room = max_bytes - len(b)
                            if room > 0:
                                b.extend(chunk[:room])
                            if len(chunk) > room:
                                truncated = True
            if not timed_out:
                while p1.poll() is None or p2.poll() is None:
                    if deadline is not None and time.monotonic() >= deadline:
                        timed_out = True
                        break
                    time.sleep(0.005)
        finally:
            for key in list(sel.get_map().values()):
                sel.unregister(key.fileobj)
                with contextlib.suppress(OSError):
                    key.fileobj.close()
            sel.close()
        if timed_out:
            for p in (p1, p2):
                if own_sess:
                    _stop_group(p, "kill")
                else:
                    with contextlib.suppress(ProcessLookupError):
                        p.kill()
                    with contextlib.suppress(subprocess.TimeoutExpired):
                        p.wait(timeout=1.0)
            return {
                "raises": "Timeout",
                "text": "pipe timeout",
                "partial": {
                    "stdout_b64": base64.b64encode(bytes(bufs["out"])).decode(),
                    "stderr_b64": base64.b64encode(bytes(bufs["e2"])).decode(),
                },
            }
        e1 = _exit_fields(p1.returncode)
        e2 = _exit_fields(p2.returncode)
        try:
            out_v = _decode_out(bytes(bufs["out"]), decode)
            e1_v = _decode_out(bytes(bufs["e1"]), decode)
            e2_v = _decode_out(bytes(bufs["e2"]), decode)
        except UnicodeDecodeError:
            return {"raises": "Decode", "text": "invalid utf-8"}
        return {
            "got": {
                "first_exit": e1["exit"],
                "first_signal": e1["signal"],
                "second_exit": e2["exit"],
                "second_signal": e2["signal"],
                "pipefail_ok": (p1.returncode == 0 and p2.returncode == 0),
                "stdout": out_v,
                "first_stderr": e1_v,
                "second_stderr": e2_v,
                "truncated": truncated,
            }
        }
    finally:
        for p in (p1, p2):
            if p is not None and p.poll() is None:
                with contextlib.suppress(OSError):
                    p.kill()
                    p.wait(timeout=1.0)


def _py_stream(mods: dict, args: dict) -> dict:
    mode = args["mode"]
    argv = _validate_argv(args["argv"])
    env = _build_env(args.get("env"))
    cwd = args.get("cwd")
    if cwd is not None:
        _check_no_nul(cwd, "cwd")

    if mode == "feed_stdin":
        # Async binary stdin streaming (songs.record pattern: backend/stage/songs.py:335-367)
        chunks = [base64.b64decode(c) for c in args.get("chunks_b64") or []]
        cancel_after = args.get("cancel_after_chunks")

        async def _feed():
            try:
                tape = await asyncio.create_subprocess_exec(
                    *argv,
                    stdin=asyncio.subprocess.PIPE,
                    stdout=asyncio.subprocess.DEVNULL,
                    stderr=asyncio.subprocess.DEVNULL,
                    env=env,
                    cwd=cwd,
                )
            except OSError as exc:
                en, em = _classify_os_error(exc, argv[0], cwd)
                return {"raises": en, "text": em}
            stopped_early = False
            try:
                for i, ch in enumerate(chunks):
                    if cancel_after is not None and i >= int(cancel_after):
                        stopped_early = True
                        with contextlib.suppress(ProcessLookupError):
                            tape.kill()
                        break
                    tape.stdin.write(ch)
                    await tape.stdin.drain()
                if not stopped_early:
                    tape.stdin.close()
                await tape.wait()
                ef = _exit_fields(tape.returncode)
                return {"got": {"lines": [], "stopped_early": stopped_early, "exit": ef["exit"], "signal": ef["signal"]}}
            finally:
                if tape.returncode is None:
                    with contextlib.suppress(ProcessLookupError):
                        tape.kill()
                    await tape.wait()

        return asyncio.run(_feed())

    if mode == "read_until":
        # Own-session stdin prompt + early stop group kill (company_read._once/_end: backend/company_read.py:243-282)
        stdin_bytes = base64.b64decode(args.get("stdin_b64", ""))
        timeout_s = float(args.get("timeout_ms", 5000)) / 1000.0
        stop_when = args.get("stop_when") or {}
        stop_spec = args.get("stop") or {"term_then_kill_ms": 500}
        try:
            proc = subprocess.Popen(
                argv,
                cwd=cwd,
                env=env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
                close_fds=True,
            )
        except OSError as exc:
            en, em = _classify_os_error(exc, argv[0], cwd)
            return {"raises": en, "text": em}

        def _give():
            try:
                proc.stdin.write(stdin_bytes)
                proc.stdin.close()
            except OSError:
                pass

        import queue as _queue

        q: _queue.Queue = _queue.Queue()

        def _take():
            for raw in proc.stdout:
                q.put(raw)
            q.put(None)

        threading.Thread(target=_give, daemon=True).start()
        threading.Thread(target=_take, daemon=True).start()
        lines, stopped_early = [], False
        deadline = time.monotonic() + timeout_s
        try:
            while True:
                left = deadline - time.monotonic()
                if left <= 0:
                    _stop_group(proc, stop_spec)
                    return {"raises": "Timeout", "text": "stream timeout", "partial": {"stdout_b64": "", "stderr_b64": ""}}
                try:
                    raw = q.get(timeout=left)
                except _queue.Empty:
                    _stop_group(proc, stop_spec)
                    return {"raises": "Timeout", "text": "stream timeout", "partial": {"stdout_b64": "", "stderr_b64": ""}}
                if raw is None:
                    break
                try:
                    obj = json.loads(raw)
                except ValueError:
                    continue
                lines.append(obj)
                if isinstance(obj, dict) and all(obj.get(k) == v for k, v in stop_when.items()):
                    stopped_early = True
                    break
        finally:
            _stop_group(proc, stop_spec)
            with contextlib.suppress(OSError):
                proc.stdout.close()
        ef = _exit_fields(proc.returncode if proc.returncode is not None else -signal.SIGTERM)
        return {"got": {"lines": lines, "stopped_early": stopped_early, "exit": ef["exit"], "signal": ef["signal"]}}

    return {"raises": "InvalidArg", "text": f"unknown stream mode: {mode}"}


def _py_sandbox(mods: dict, args: dict) -> dict:
    # Matches agent_box.py:361-370 (pipe FDs via pass_fds + stripped host env) & agent_acts.do_command
    bwrap = args.get("bwrap", "bwrap")
    _check_no_nul(bwrap, "bwrap")
    inner = _validate_argv(args.get("inner_argv"))
    bwrap_argv = list(args.get("bwrap_argv") or [])
    for a in bwrap_argv:
        _check_no_nul(a, "bwrap_argv")
    cwd = args.get("cwd")
    if cwd is not None:
        _check_no_nul(cwd, "cwd")
    env = _build_env(args.get("env"))
    decode = args.get("decode", "bytes")
    timeout_s = float(args["timeout_ms"]) / 1000.0 if args.get("timeout_ms") is not None else None
    max_bytes = args.get("max_bytes")

    pass_fds = []
    cmd = [bwrap]
    try:
        if args.get("bwrap_args_fd") is not None:
            for a in args["bwrap_args_fd"]:
                _check_no_nul(a, "bwrap_args_fd")
            r1, w1 = os.pipe()
            pass_fds.append(r1)
            os.write(w1, b"\0".join(a.encode() for a in args["bwrap_args_fd"]) + b"\0")
            os.close(w1)
            cmd += ["--args", str(r1)]
        if args.get("seccomp_b64") is not None:
            r2, w2 = os.pipe()
            pass_fds.append(r2)
            os.write(w2, base64.b64decode(args["seccomp_b64"]))
            os.close(w2)
            cmd += ["--seccomp", str(r2)]
        cmd += bwrap_argv + inner
        stdin_arg, stdin_bytes, stdout_arg, stderr_arg, opened = _open_stdio(args)
        try:
            try:
                proc = subprocess.Popen(
                    cmd,
                    stdin=stdin_arg,
                    stdout=stdout_arg,
                    stderr=stderr_arg,
                    cwd=cwd,
                    env=env,
                    pass_fds=tuple(pass_fds),
                    close_fds=True,
                )
            except OSError as exc:
                en, em = _classify_os_error(exc, bwrap, cwd)
                return {"raises": en, "text": em}
            for fd in pass_fds:
                os.close(fd)
            pass_fds.clear()
            out_b, err_b, truncated, reason = _communicate_bounded(proc, stdin_bytes, timeout_s, max_bytes)
            if reason == "timeout":
                with contextlib.suppress(ProcessLookupError):
                    proc.kill()
                with contextlib.suppress(subprocess.TimeoutExpired):
                    proc.wait(timeout=1.0)
                return {
                    "raises": "Timeout",
                    "text": "sandbox timeout",
                    "partial": {
                        "stdout_b64": base64.b64encode(out_b or b"").decode(),
                        "stderr_b64": base64.b64encode(err_b or b"").decode(),
                    },
                }
            try:
                out_v = _decode_out(out_b, decode)
                err_v = _decode_out(err_b, decode)
            except UnicodeDecodeError:
                return {"raises": "Decode", "text": "invalid utf-8"}
            return {"got": {**_exit_fields(proc.returncode), "stdout": out_v, "stderr": err_v, "truncated": truncated}}
        finally:
            for f in opened:
                with contextlib.suppress(OSError):
                    f.close()
    finally:
        for fd in pass_fds:
            with contextlib.suppress(OSError):
                os.close(fd)


def _py_resolve(mods: dict, args: dict) -> dict:
    env_var = args.get("env_var")
    names = args.get("names") or []
    extra_dirs = args.get("extra_dirs") or []
    home_glob = args.get("home_glob")
    fallback = args.get("fallback")
    for s in [env_var, *names, *extra_dirs, home_glob, fallback]:
        if isinstance(s, str):
            _check_no_nul(s, "resolve")
    if env_var and os.environ.get(env_var):
        return {"got": {"path": os.environ[env_var]}}
    for name in names:
        if found := shutil.which(name):
            return {"got": {"path": found}}
    if names:
        for d in extra_dirs:
            if found := shutil.which(names[0], path=d):
                return {"got": {"path": found}}
    if home_glob:
        # Match stage/finder.py:144 (finder.program) lexicographic max under Path.home()!
        try:
            found = mods["finder"].program("__velody_no_such_bin__", home_glob)
            return {"got": {"path": found}}
        except ValueError:
            pass
    if fallback is not None:
        return {"got": {"path": fallback}}
    return {"got": {"path": None}}


def run_py_door() -> int:
    """Reference door speaking the OUT_DOOR JSON-lines protocol via today's backend/ and deploy/ code."""
    guard_python_door()
    mods = _load_backend_modules()
    handlers = {
        "run.collect": _py_collect,
        "run.group": _py_group,
        "run.detached": _py_detached,
        "run.helper": _py_helper,
        "run.pipe": _py_pipe,
        "run.stream": _py_stream,
        "run.sandbox": _py_sandbox,
        "run.resolve": _py_resolve,
    }
    for line in sys.stdin:
        if not line.strip():
            continue
        try:
            req = json.loads(line)
            call = req.get("call", "")
            fn = handlers.get(call)
            if fn is None:
                ans = {"raises": "InvalidArg", "text": f"unknown call: {call}"}
            else:
                ans = fn(mods, req.get("args") or {})
        except ValueError:
            ans = {"raises": "InvalidArg", "text": "invalid argument"}
        except Exception as exc:
            print(f"oracle failed: {type(exc).__name__}", file=sys.stderr)
            return 1
        sys.stdout.write(json.dumps(ans, separators=(",", ":")) + "\n")
        sys.stdout.flush()
    return 0


# ---- isolated namespace execution (--ns-exec) and comparison harness ----


def _reap_zombies() -> None:
    while True:
        try:
            pid, _ = os.waitpid(-1, os.WNOHANG)
            if pid <= 0:
                break
        except ChildProcessError:
            break


def _scan_ns_procs(exclude: set[int]) -> list[dict]:
    """List live non-zombie processes inside the current private PID namespace."""
    out = []
    for pid_s in os.listdir("/proc"):
        if not pid_s.isdigit():
            continue
        pid = int(pid_s)
        if pid in exclude:
            continue
        try:
            stat = open(f"/proc/{pid}/stat").read()
            rparen = stat.rfind(")")
            state = stat[rparen + 2 :].split()[0]
            if state in ("Z", "X"):
                continue
            out.append({"pid": pid, "state": state})
        except OSError:
            continue
    return out


def _read_line_timeout(pipe, timeout_s: float) -> bytes | None:
    fd = pipe.fileno()
    buf = bytearray()
    end = time.monotonic() + timeout_s
    while True:
        left = end - time.monotonic()
        if left <= 0:
            return None
        r, _, _ = select.select([fd], [], [], left)
        if not r:
            return None
        ch = os.read(fd, 65536)
        if not ch:
            return bytes(buf) if buf else b""
        buf.extend(ch)
        if b"\n" in ch:
            return bytes(buf)


def run_ns_exec() -> int:
    """PID 1 inside `unshare -rnm --fork --pid --mount-proc`: drives one door, records answers,
    transcripts, surviving processes and timings, then writes result.json."""
    # Close any inherited host FDs > 2 so children start with a clean FD table {0, 1, 2}.
    os.closerange(3, 1024)
    import fcntl
    import resource
    import socket
    import struct

    run_dir = os.getcwd()
    check_case(run_dir)
    if os.getpid() != 1 or os.readlink("/proc/self") != "1" or socket.if_nameindex() != [(1, "lo")]:
        raise RuntimeError("private PID namespace, procfs and loopback-only network required")
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        # SIOCSIFFLAGS, IFF_UP: the nested net namespace starts with lo down.
        fcntl.ioctl(sock, 0x8914, struct.pack("16sH22x", b"lo", 1))
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    spec = json.load(sys.stdin)
    door_cmd = spec["door_cmd"]
    if door_cmd != ORACLE and not is_calibration(door_cmd):
        if len(door_cmd) != 1 or door_cmd != [release_binary(door_cmd[0])]:
            raise RuntimeError("invalid OUT_DOOR command")
    requests = spec["requests"]
    req_timeout = float(spec["req_timeout_s"])
    env = dict(os.environ)
    verify_fake_path(os.path.join(run_dir, "bin"), env["PATH"], env["HOME"], spec["require_empty_home"])

    # Optionally open a dummy CLOEXEC FD in the harness to ensure nothing leaks to door/children
    sentinel_fd = os.open(os.devnull, os.O_RDONLY | os.O_CLOEXEC)
    door_err_path = os.path.join(run_dir, "door.err")
    door_err_f = open(door_err_path, "wb")
    proc = subprocess.Popen(
        door_cmd,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=door_err_f,
        env=env,
        cwd=run_dir,
        close_fds=True,
    )
    responses = []
    killed_door = False
    try:
        for req in requests:
            payload = {"call": req["call"], "args": req["args"]}
            t0 = time.monotonic()
            proc.stdin.write((json.dumps(payload, separators=(",", ":")) + "\n").encode())
            proc.stdin.flush()
            raw = _read_line_timeout(proc.stdout, float(req.get("wait_s", req_timeout)))
            elapsed = time.monotonic() - t0
            if raw is None:
                reply = {"_timeout": True}
            elif raw == b"":
                reply = {"_eof": True}
            else:
                try:
                    reply = json.loads(raw.decode("utf-8", "replace"))
                except ValueError:
                    reply = {"_bad_json": True}
            if req.get("kill_door_after_reply"):
                proc.kill()
                proc.wait(timeout=3)
                killed_door = True
                time.sleep(float(req.get("post_kill_sleep_s", 0.35)))
                left_now = _scan_ns_procs({1, os.getpid(), proc.pid})
            else:
                settle = float(req.get("settle_s", 0.30))
                deadline = time.monotonic() + settle
                left_now = _scan_ns_procs({1, os.getpid(), proc.pid})
                while left_now and time.monotonic() < deadline:
                    time.sleep(0.015)
                    left_now = _scan_ns_procs({1, os.getpid(), proc.pid})
            responses.append({"reply": reply, "elapsed_s": round(elapsed, 4), "left_after_call": left_now})
            if killed_door or not isinstance(reply, dict) or "_timeout" in reply or "_eof" in reply:
                break
        if not killed_door:
            with contextlib.suppress(OSError):
                proc.stdin.close()
            try:
                proc.wait(timeout=5.0)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=2.0)
            time.sleep(0.05)
    finally:
        with contextlib.suppress(OSError):
            os.close(sentinel_fd)
        with contextlib.suppress(OSError):
            door_err_f.close()
        if proc.poll() is None:
            with contextlib.suppress(OSError):
                proc.kill()
                proc.wait(timeout=2.0)

    _reap_zombies()  # only after Popen collected the door's real exit status
    left_end = _scan_ns_procs({1, os.getpid()})
    log_dir = os.path.join(run_dir, "logs")
    transcripts = []
    if os.path.isdir(log_dir):
        for fn in sorted(os.listdir(log_dir)):
            if fn.endswith(".json"):
                try:
                    transcripts.append(json.loads(open(os.path.join(log_dir, fn)).read()))
                except OSError, ValueError:
                    pass
    door_stderr = open(door_err_path, errors="replace").read() if os.path.exists(door_err_path) else ""
    out = {
        "responses": responses,
        "left_after_door_exit": left_end,
        "transcripts": transcripts,
        "door_stderr": door_stderr,
        "door_rc": proc.returncode,
    }
    with open(os.path.join(run_dir, "result.json"), "w") as f:
        json.dump(out, f)
    return 0


def run_door_in_ns(
    row: str, tag: str, door_cmd: list[str], plan: dict, requests: list[dict], *, extra_env: dict[str, str] | None = None, require_empty_home: bool = True, req_timeout_s: float = 12.0
) -> dict:
    """Run one door inside a fresh isolated `unshare -rnm --fork --pid --mount-proc` namespace."""
    run_dir = os.path.join(ROOM, row, tag)
    os.makedirs(run_dir, mode=0o700, exist_ok=True)
    home_dir = os.path.join(run_dir, "home")
    cue_dir = os.path.join(run_dir, "cue")
    xdg_dir = os.path.join(run_dir, "xdg")
    work_dir = os.path.join(run_dir, "work")
    for d in (home_dir, cue_dir, xdg_dir, work_dir):
        os.makedirs(d, mode=0o700, exist_ok=True)
    bin_dir = install_fake_bin(run_dir)
    with open(os.path.join(run_dir, "plan.json"), "w") as f:
        json.dump(plan, f)

    env = {
        "HOME": home_dir,
        "PATH": bin_dir,
        "USER": "velody-test",
        "LANG": "C.UTF-8",
        "CUE_DATA": cue_dir,
        "XDG_RUNTIME_DIR": xdg_dir,
        "VELODY_AGENT_STATE": os.path.join(run_dir, "agent_state"),
        "VELODY_COMPANY_STATE": os.path.join(run_dir, "company.json"),
        "VELODY_GOOGLE_STATE": os.path.join(run_dir, "google.json"),
        "VELODY_GMAIL_STATE": os.path.join(run_dir, "gmail.json"),
        "VELODY_YOUTUBE_COOKIES": os.path.join(run_dir, "yt_cookies.txt"),
        "VELODY_DANCE": os.path.join(run_dir, "dance"),
        "VELODY_ROOT": ROOT,
        "OUT_ROOM": ROOM,
        "TMPDIR": work_dir,
        "PYTHONDONTWRITEBYTECODE": "1",
    }
    if extra_env:
        env.update(extra_env)
    verify_fake_path(bin_dir, env["PATH"], env["HOME"], require_empty_home)
    spec = {"door_cmd": door_cmd, "requests": requests, "require_empty_home": require_empty_home, "req_timeout_s": req_timeout_s}
    # Both real isolation tools are absolute. In particular `setpriv` on
    # the case PATH is a *fixture*, not the supervisor.
    cmd = [
        "/usr/bin/setpriv",
        "--pdeathsig",
        "KILL",
        "/usr/bin/unshare",
        "-rnm",
        "--fork",
        "--pid",
        "--mount-proc",
        "--kill-child",
        "/usr/bin/setpriv",
        "--pdeathsig",
        "KILL",
        PYTHON,
        "-IB",
        SELF,
        "--ns-exec",
    ]
    remaining = COUNT.deadline - time.monotonic()
    if remaining <= 0:
        raise subprocess.TimeoutExpired(cmd, ROW_LIMIT)
    p = subprocess.run(cmd, input=json.dumps(spec), capture_output=True, text=True, timeout=remaining, env=env, cwd=run_dir, start_new_session=True)
    res_path = os.path.join(run_dir, "result.json")
    if p.returncode != 0 or not os.path.exists(res_path):
        raise Fail(f"{tag} namespace exec failed (rc={p.returncode}): {(p.stderr or p.stdout)[-400:]}")
    res = json.loads(open(res_path).read())
    expected_rc = -signal.SIGKILL if requests[-1].get("kill_door_after_reply") else 0
    if res["door_rc"] != expected_rc:
        if door_cmd == ORACLE:
            for line in res["door_stderr"].splitlines():
                if line.startswith("ModuleNotFoundError: No module named "):
                    raise Fail(f"{tag} missing oracle dependency: {line[:160]}")
        raise Fail(f"{tag} door exited {res['door_rc']}, expected {expected_rc}")
    for idx, response in enumerate(res["responses"]):
        reply = response["reply"]
        if not isinstance(reply, dict) or ("raises" in reply) == ("got" in reply):
            raise Fail(f"{tag} door broke at call {idx} (timeout, EOF or invalid reply)")
        if "got" in reply and not isinstance(reply["got"], dict):
            raise Fail(f"{tag} invalid reply object at call {idx}")
        if "raises" in reply and (reply["raises"] == "Spawn" or not isinstance(reply.get("text"), str)):
            raise Fail(f"{tag} unexpected spawn failure or malformed error at call {idx}")
        if requests[idx]["call"] == "run.helper" and "got" not in reply:
            raise Fail(f"{tag} helper failed at call {idx}")
    if len(res["responses"]) != len(requests):
        raise Fail(f"{tag} incomplete reply sequence")
    # Check after the row's specific assertions so a bad kill policy still
    # reports its own diagnostic. These exact descendants intentionally live
    # until namespace teardown (child-only timeout, setsid escape, pdeathsig).
    survivors = {p["pid"] for p in res["left_after_door_exit"]}
    expected_files = {
        "collect_timeout": ("gc.pid",),
        "grandchild_pipe": ("gc1.pid", "gc3.pid"),
        "daemon_pdeath": ("daemon_gc.pid",),
    }
    for pid_file in expected_files.get(tag.rsplit("-", 1)[0], ()):
        path = Path(run_dir, pid_file)
        if path.is_file():
            survivors.discard(int(path.read_text().strip()))
    if survivors:
        COUNT.survivors.append(f"{tag}: {sorted(survivors)}")
    res["run_dir"] = run_dir
    res["home_dir"] = home_dir
    res["work_dir"] = work_dir
    res["bin_dir"] = bin_dir
    return res


def run_pair(row: str, case: str, build_fn, *, extra_env: dict[str, str] | None = None, setup_fn=None, require_empty_home: bool = True, req_timeout_s: float = 12.0) -> tuple[dict, dict]:
    """Run the same requests against today's Python functions and the selected subject.
    `build_fn(run_dir, home_dir, work_dir, bin_dir)` returns `(plan, requests)`."""

    def _one(tag, cmd):
        run_dir = os.path.join(ROOM, row, f"{case}-{tag}")
        home_dir, work_dir, bin_dir = (os.path.join(run_dir, n) for n in ("home", "work", "bin"))
        os.makedirs(home_dir, mode=0o700, exist_ok=True)
        os.makedirs(work_dir, mode=0o700, exist_ok=True)
        if setup_fn is not None:
            setup_fn(run_dir, home_dir, work_dir, bin_dir)
        plan, reqs = build_fn(run_dir, home_dir, work_dir, bin_dir)
        return run_door_in_ns(
            row,
            f"{case}-{tag}",
            cmd,
            plan,
            reqs,
            extra_env=extra_env,
            require_empty_home=require_empty_home,
            req_timeout_s=req_timeout_s,
        )

    oracle = _one("oracle", ORACLE)
    subject = _one("subject", OUT_DOOR)
    return oracle, subject


def b64(data: bytes) -> str:
    return base64.b64encode(data).decode()


def unb64(s: str | None) -> bytes:
    return base64.b64decode(s) if s else b""


def row(fn):
    ROWS[fn.__name__] = fn
    return fn


def assert_same_reply(o: dict, s: dict, where: str, ignore_keys: tuple[str, ...] = ()) -> None:
    """Assert subject reply matches oracle reply (exact error name or got value, ignoring PID/path keys)."""
    ok("_timeout" not in s and "_eof" not in s and "_bad_json" not in s, f"{where}: subject door broke")
    if "raises" in o:
        ok(s.get("raises") == o["raises"], f"{where}: expected raises={o['raises']!r}, got {s.get('raises', 'success')!r}")
        if "partial" in o:
            ok(s.get("partial") == o["partial"], f"{where}: timeout partial mismatch")
        return
    ok("got" in s, f"{where}: expected success, got {s.get('raises')!r}")
    og, sg = dict(o["got"]), dict(s["got"])
    for k in ignore_keys:
        og.pop(k, None)
        sg.pop(k, None)
    diff = sorted(k for k in og.keys() | sg.keys() if k not in sg or k not in og or sg[k] != og[k])
    ok(not diff, f"{where}: answer mismatch in {diff}")


# ---- the 16 rows (P01..P16) ----


@row
def P01():
    """Preflight PATH lockdown and binary lookup (`run.resolve`)."""
    # Prove verify_fake_path refuses a poisoned PATH or an escaping symlink.
    probe_dir = os.path.join(ROOM, "P01", "lockdown")
    os.makedirs(os.path.join(probe_dir, "home"), mode=0o700, exist_ok=True)
    pbin = install_fake_bin(probe_dir)
    verify_fake_path(pbin, pbin, os.path.join(probe_dir, "home"))
    refused_extra = False
    try:
        verify_fake_path(pbin, f"{pbin}:/usr/bin", os.path.join(probe_dir, "home"))
    except RuntimeError:
        refused_extra = True
    ok(refused_extra, "verify_fake_path failed to refuse PATH with /usr/bin")
    esc = os.path.join(pbin, "git")
    os.unlink(esc)
    os.symlink(PYTHON, esc)
    refused_link = False
    try:
        verify_fake_path(pbin, pbin, os.path.join(probe_dir, "home"))
    except RuntimeError:
        refused_link = True
    ok(refused_link, "verify_fake_path failed to refuse symlink leading outside fake bin")

    def build(run_dir, home_dir, work_dir, bin_dir):
        cargo = os.path.join(work_dir, "cargo_bin")
        os.makedirs(cargo, exist_ok=True)
        extra_bin = os.path.join(cargo, "custom-fd")
        with open(extra_bin, "w") as f:
            f.write("#!/bin/sh\n")
        os.chmod(extra_bin, 0o755)
        for ver in ("v20.1.0", "v22.9.0", "v18.0.0"):
            p = os.path.join(home_dir, ".nvm/versions/node", ver, "bin")
            os.makedirs(p, exist_ok=True)
            np = os.path.join(p, "node")
            with open(np, "w") as f:
                f.write("#!/bin/sh\n")
            os.chmod(np, 0o755)
        reqs = [
            {"call": "run.resolve", "args": {"env_var": "VELODY_CLAUDE", "names": ["claude"]}},
            {"call": "run.resolve", "args": {"names": ["git"]}},
            {"call": "run.resolve", "args": {"names": ["absent_fd_xyz", "fdfind"]}},
            {"call": "run.resolve", "args": {"names": ["custom-fd"], "extra_dirs": [cargo]}},
            {"call": "run.resolve", "args": {"names": ["absent_node_xyz"], "home_glob": ".nvm/versions/node/*/bin/node"}},
            {"call": "run.resolve", "args": {"names": ["no_such_bin"], "fallback": "/fake/fallback/omp"}},
            {"call": "run.resolve", "args": {"names": ["no_such_bin"]}},
        ]
        return {}, reqs

    o, s = run_pair("P01", "resolve", build, extra_env={"VELODY_CLAUDE": "/override/claude"}, require_empty_home=False)
    labels = ("env_var override", "PATH which", "alt_names fallback", "extra_dirs", "home_glob max", "verbatim fallback", "missing null")
    for i, label in enumerate(labels):
        ro, rs = o["responses"][i]["reply"], s["responses"][i]["reply"]
        # Normalize run_dir prefix between oracle and subject rooms
        no = json.loads(json.dumps(ro).replace(o["run_dir"], "<RUN>"))
        ns = json.loads(json.dumps(rs).replace(s["run_dir"], "<RUN>"))
        assert_same_reply(no, ns, f"resolve {label}")
    ok(s["responses"][0]["reply"]["got"]["path"] == "/override/claude", f"env_var not honoured: {s['responses'][0]['reply']}")
    ok(s["responses"][2]["reply"]["got"]["path"].endswith("/bin/fdfind"), f"alt_names missed: {s['responses'][2]['reply']}")
    ok("v22.9.0" in (s["responses"][4]["reply"]["got"]["path"] or ""), f"home_glob did not pick max: {s['responses'][4]['reply']}")
    ok(s["responses"][5]["reply"]["got"]["path"] == "/fake/fallback/omp", f"fallback dropped: {s['responses'][5]['reply']}")
    ok(s["responses"][6]["reply"]["got"]["path"] is None, f"missing not null: {s['responses'][6]['reply']}")
    return "PATH lockdown verified and 7 resolve paths match"


@row
def P02():
    """Collect: stdio redirection, concurrent 300 KiB flood, merge stderr, and max_bytes cap."""

    def build(run_dir, home_dir, work_dir, bin_dir):
        in_file = os.path.join(work_dir, "in.bin")
        out_file = os.path.join(work_dir, "out.bin")
        err_file = os.path.join(work_dir, "err.log")
        with open(in_file, "wb") as f:
            f.write(b"file-stdin-\x00-end")
        with open(err_file, "wb") as f:
            f.write(b"prev:")
        plan = {
            "git": [
                {"behavior": "answer", "stdout_b64": b64(b"hello-out\n"), "stderr_b64": b64(b"hello-err\n"), "rc": 0},
                {"behavior": "echo_stdin", "prefix_b64": b64(b"got:"), "stderr_b64": b64(b"e1"), "rc": 0},
                {"behavior": "flood_both", "bytes": 300_000, "rc": 0},
                {"behavior": "answer", "stdout_b64": b64(b"OUT1\n"), "stderr_b64": b64(b"ERR1\n"), "rc": 0},
                {"behavior": "echo_stdin", "prefix_b64": b64(b"F:"), "stderr_b64": b64(b"appended"), "rc": 0},
                {"behavior": "flood_both", "bytes": 200_000, "rc": 0},
            ]
        }
        reqs = [
            {"call": "run.collect", "args": {"argv": ["git", "status"], "decode": "bytes"}},
            {"call": "run.collect", "args": {"argv": ["git", "in"], "stdin": {"kind": "bytes_b64", "data": b64(b"abc\x00123")}, "decode": "bytes"}},
            {"call": "run.collect", "args": {"argv": ["git", "flood"], "decode": "bytes", "timeout_ms": 3500}, "wait_s": 5.0},
            {"call": "run.collect", "args": {"argv": ["git", "merge"], "stderr": "merge", "decode": "utf8_lossy"}},
            {
                "call": "run.collect",
                "args": {"argv": ["git", "files"], "stdin": {"kind": "file", "path": in_file}, "stdout": {"file": out_file}, "stderr": {"file_append": err_file}, "decode": "bytes"},
            },
            {"call": "run.collect", "args": {"argv": ["git", "cap"], "decode": "bytes", "max_bytes": 1024, "timeout_ms": 3500}, "wait_s": 5.0},
        ]
        return plan, reqs

    o, s = run_pair("P02", "collect", build)
    for i, name in enumerate(("basic capture", "stdin bytes", "concurrent flood", "merge stderr", "file stdio", "max_bytes cap")):
        ro, rs = o["responses"][i]["reply"], s["responses"][i]["reply"]
        if name == "merge stderr":
            ok("got" in rs and rs["got"]["stderr"] is None, f"merge stderr not null: {rs}")
            ok("OUT1" in rs["got"]["stdout"] and "ERR1" in rs["got"]["stdout"], f"merge stderr missing output: {rs}")
            continue
        assert_same_reply(ro, rs, f"collect {name}")
    ok(len(unb64(s["responses"][2]["reply"]["got"]["stdout"])) == 300_000, "concurrent flood stdout short")
    ok(len(unb64(s["responses"][2]["reply"]["got"]["stderr"])) == 300_000, "concurrent flood stderr short")
    ok(open(os.path.join(s["work_dir"], "out.bin"), "rb").read() == b"F:file-stdin-\x00-end", "file stdout mismatch")
    ok(open(os.path.join(s["work_dir"], "err.log"), "rb").read() == b"prev:appended", "file_append stderr mismatch")
    cap = s["responses"][5]["reply"]["got"]
    ok(cap["truncated"] is True and len(unb64(cap["stdout"])) == 1024 and len(unb64(cap["stderr"])) == 1024, f"max_bytes cap failed: {cap}")
    ok(not s["left_after_door_exit"], f"leftovers: {s['left_after_door_exit']}")
    return "capture, stdin, 300 KiB dual flood, merge, file stdio, and 1024-byte cap match"


@row
def P03():
    """Exit codes (0, 1, 75, 255) and POSIX signals (SIGKILL, SIGTERM, SIGABRT)."""

    def build(run_dir, home_dir, work_dir, bin_dir):
        plan = {
            "ssh": [
                {"behavior": "answer", "stdout_b64": b64(b"ok"), "stderr_b64": b64(b"warn"), "rc": 0},
                {"behavior": "answer", "stdout_b64": b64(b""), "stderr_b64": b64(b"fail"), "rc": 1},
                {"behavior": "answer", "stdout_b64": b64(b"retry"), "stderr_b64": b64(b""), "rc": 75},
                {"behavior": "answer", "stdout_b64": b64(b""), "stderr_b64": b64(b"unreach"), "rc": 255},
                {"behavior": "die_signal", "sig": int(signal.SIGKILL)},
                {"behavior": "die_signal", "sig": int(signal.SIGTERM)},
                {"behavior": "die_signal", "sig": int(signal.SIGABRT)},
            ]
        }
        reqs = [{"call": "run.collect", "args": {"argv": ["ssh", f"c{i}"], "decode": "utf8_lossy"}} for i in range(7)]
        return plan, reqs

    o, s = run_pair("P03", "exits", build)
    expected = [
        (0, None, 0),
        (1, None, 1),
        (75, None, 75),
        (255, None, 255),
        (None, int(signal.SIGKILL), -int(signal.SIGKILL)),
        (None, int(signal.SIGTERM), -int(signal.SIGTERM)),
        (None, int(signal.SIGABRT), -int(signal.SIGABRT)),
    ]
    for i, (ex, sg, prc) in enumerate(expected):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"exit/signal case {i}")
        g = s["responses"][i]["reply"]["got"]
        ok((g["exit"], g["signal"], g["python_rc"]) == (ex, sg, prc), f"exit/signal tuple mismatch case {i}: {g}")
    ok(s["responses"][0]["reply"]["got"]["stderr"] == "warn", "stderr dropped on exit 0")
    return "4 exit codes and 3 signals match with exact python_rc"


@row
def P04():
    """Text decoding (`bytes`, `utf8_strict`, `utf8_lossy`, `os_bytes`) with half a UTF-8 character."""

    def build(run_dir, home_dir, work_dir, bin_dir):
        korean = "벨로디 테스트\n".encode("utf-8")
        half = b"ok\xea\xb0"  # truncated '가' (\xea\xb0\x80)
        plan = {
            "probe": [
                {"behavior": "answer", "stdout_b64": b64(korean), "rc": 0},
                {"behavior": "half_utf8", "stdout_b64": b64(half), "rc": 0},
                {"behavior": "half_utf8", "stdout_b64": b64(half), "rc": 0},
                {"behavior": "half_utf8", "stdout_b64": b64(half), "rc": 0},
                {"behavior": "half_utf8", "stdout_b64": b64(half), "rc": 0},
            ]
        }
        reqs = [
            {"call": "run.collect", "args": {"argv": ["probe", "ko"], "decode": "utf8_strict"}},
            {"call": "run.collect", "args": {"argv": ["probe", "raw"], "decode": "bytes"}},
            {"call": "run.collect", "args": {"argv": ["probe", "strict"], "decode": "utf8_strict"}},
            {"call": "run.collect", "args": {"argv": ["probe", "lossy"], "decode": "utf8_lossy"}},
            {"call": "run.collect", "args": {"argv": ["probe", "os"], "decode": "os_bytes"}},
        ]
        return plan, reqs

    o, s = run_pair("P04", "decode", build)
    for i, mode in enumerate(("korean utf8_strict", "half bytes", "half utf8_strict", "half utf8_lossy", "half os_bytes")):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"decode {mode}")
    ok(s["responses"][2]["reply"].get("raises") == "Decode", f"utf8_strict did not raise Decode: {s['responses'][2]['reply']}")
    ok(s["responses"][3]["reply"]["got"]["stdout"] == "ok\ufffd", f"utf8_lossy did not use U+FFFD: {s['responses'][3]['reply']}")
    ok(unb64(s["responses"][4]["reply"]["got"]["stdout"]) == b"ok\xea\xb0", f"os_bytes lost raw bytes: {s['responses'][4]['reply']}")
    return "all 4 decode modes match on Korean and half UTF-8"


@row
def P05():
    """Argv edges (leading dash, shell metachars, NUL, empty), missing and non-executable programs."""

    def build(run_dir, home_dir, work_dir, bin_dir):
        noexec = os.path.join(work_dir, "not_exec")
        with open(noexec, "w") as f:
            f.write("#!/bin/sh\necho hi\n")
        os.chmod(noexec, 0o644)
        tricky = ["probe", "-n", "--help", "-rf", "", "two words", "; echo injected", "$(id)", "'single'", '"double"', "*"]
        reqs = [
            {"call": "run.collect", "args": {"argv": tricky, "decode": "utf8_strict"}},
            {"call": "run.collect", "args": {"argv": ["probe", "bad\x00arg"], "decode": "bytes"}},
            {"call": "run.collect", "args": {"argv": ["probe"], "env": {"kind": "overlay", "set": {"K": "v\x00x"}}}},
            {"call": "run.collect", "args": {"argv": []}},
            {"call": "run.collect", "args": {"argv": ["no_such_program_velody_xyz"]}},
            {"call": "run.collect", "args": {"argv": [noexec]}},
            {"call": "run.collect", "args": {"argv": [work_dir]}},
            {"call": "run.collect", "args": {"argv": ["probe"], "cwd": os.path.join(work_dir, "missing_dir")}},
        ]
        return {"probe": {"behavior": "answer", "stdout_b64": b64(b"ok"), "rc": 0}}, reqs

    o, s = run_pair("P05", "argv_errors", build)
    names = ("tricky argv", "nul in argv", "nul in env", "empty argv", "missing program", "non-exec file", "directory exec", "missing cwd")
    for i, nm in enumerate(names):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"P05 {nm}")
    ok(len(s["transcripts"]) == 1, f"expected exactly 1 spawn, saw {len(s['transcripts'])}")
    want_tail = ["-n", "--help", "-rf", "", "two words", "; echo injected", "$(id)", "'single'", '"double"', "*"]
    ok(s["transcripts"][0]["argv"][1:] == want_tail, f"argv altered (shell or dash handling): {s['transcripts'][0]['argv']}")
    ok(s["responses"][1]["reply"]["raises"] == "InvalidArg", "NUL in argv not InvalidArg")
    ok(s["responses"][4]["reply"]["raises"] == "NotFound", "missing program not NotFound")
    ok(s["responses"][5]["reply"]["raises"] == "NotExecutable", "non-exec file not NotExecutable")
    return "verbatim tricky argv, NUL/empty InvalidArg, NotFound vs NotExecutable match"


@row
def P06():
    """Environment (inherit, overlay, clear, PATH), working folder, nice (+10/+19), open FDs."""

    def build(run_dir, home_dir, work_dir, bin_dir):
        sub_cwd = os.path.join(work_dir, "sub")
        os.makedirs(sub_cwd, exist_ok=True)
        reqs = [
            {"call": "run.collect", "args": {"argv": ["rex", "ls"], "decode": "utf8_strict", "env": {"kind": "overlay", "set": {"NO_COLOR": "1"}, "unset": []}}},
            {"call": "run.collect", "args": {"argv": ["probe", "ov"], "cwd": sub_cwd, "nice": 10, "env": {"kind": "overlay", "set": {"ADDED": "yes"}, "unset": ["GH_TOKEN"]}}},
            {"call": "run.collect", "args": {"argv": ["probe", "cl"], "nice": 19, "env": {"kind": "clear", "set": {"PATH": bin_dir, "ONLY": "1"}}}},
        ]
        return {"*": {"behavior": "answer", "stdout_b64": b64(b"ok"), "rc": 0}}, reqs

    o, s = run_pair("P06", "env_nice_fds", build, extra_env={"PARENT_KEEP": "keep-val", "GH_TOKEN": "gh-secret-marker"})
    for i in range(3):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"P06 call {i}")
    ok(len(s["transcripts"]) == 3, f"expected 3 transcripts, got {len(s['transcripts'])}")
    t0, t1, t2 = s["transcripts"]
    ok(t0["env"].get("NO_COLOR") == "1" and t0["env"].get("PARENT_KEEP") == "keep-val", "overlay NO_COLOR failed")
    ok(t1["env"].get("ADDED") == "yes" and "GH_TOKEN" not in t1["env"], "overlay unset GH_TOKEN failed")
    ok(os.path.realpath(t1["cwd"]) == os.path.realpath(os.path.join(s["work_dir"], "sub")), f"cwd mismatch: {t1['cwd']}")
    ok(set(t2["env"].keys()) == {"PATH", "ONLY"} and t2["env"]["ONLY"] == "1", f"clear env leaked keys: {sorted(t2['env'])}")
    base_nice = os.getpriority(os.PRIO_PROCESS, 0)
    ok(t1["nice"] == min(base_nice + 10, 19), f"nice +10 mismatch: got {t1['nice']}, want {min(base_nice + 10, 19)}")
    ok(t2["nice"] == 19, f"nice +19 mismatch: got {t2['nice']}, want 19")
    for idx, tr in enumerate((t0, t1, t2)):
        ok(tr["open_fds"] == [0, 1, 2], f"extra open FDs leaked to child {idx}: {tr['open_fds']}")
    return "env inherit/overlay/clear, cwd, nice +10/+19, and clean [0,1,2] FDs match"


@row
def P07():
    """Collect timeout: kills direct child ONLY, leaves grandchild alive, preserves partial output."""

    def build(run_dir, home_dir, work_dir, bin_dir):
        plan = {
            "git": {
                "behavior": "sleep_with_grandchild",
                "pre_stdout_b64": b64(b"partial-out\n"),
                "pre_stderr_b64": b64(b"partial-err\n"),
                "sleep_s": 10.0,
                "gc_sleep_s": 10.0,
                "hold_pipe": False,
                "gc_pid_file": "gc.pid",
            }
        }
        reqs = [
            {"call": "run.collect", "args": {"argv": ["git", "slow"], "timeout_ms": 600, "decode": "bytes"}, "wait_s": 6.0},
        ]
        return plan, reqs

    o, s = run_pair("P07", "collect_timeout", build)
    ro, rs = o["responses"][0], s["responses"][0]
    assert_same_reply(ro["reply"], rs["reply"], "collect timeout")
    ok(rs["reply"].get("raises") == "Timeout", f"expected Timeout, got {rs['reply']}")
    ok(0.40 <= rs["elapsed_s"] <= 1.90, f"collect timeout timing out of bounds: {rs['elapsed_s']}s")
    ok(unb64(rs["reply"]["partial"]["stdout_b64"]) == b"partial-out\n", f"partial stdout lost: {rs['reply']}")
    ok(unb64(rs["reply"]["partial"]["stderr_b64"]) == b"partial-err\n", f"partial stderr lost: {rs['reply']}")
    child_pid = s["transcripts"][0]["pid"]
    gc_pid = int(open(os.path.join(s["run_dir"], "gc.pid")).read().strip())
    left_pids = {p["pid"] for p in rs["left_after_call"]}
    ok(child_pid not in left_pids, f"collect timeout left direct child {child_pid} alive: {rs['left_after_call']}")
    ok(gc_pid in left_pids, f"collect timeout wrongly killed grandchild {gc_pid} (should be child-only): {rs['left_after_call']}")
    return f"collect timeout {rs['elapsed_s']:.2f}s killed child only, kept partial stdout/stderr and grandchild"


@row
def P08():
    """Output after child exit while grandchild holds pipe: collect vs group vs escaped grandchild."""

    def build(run_dir, home_dir, work_dir, bin_dir):
        plan = {
            "probe": [
                {"behavior": "sleep_with_grandchild", "pre_stdout_b64": b64(b"after-exit-1\n"), "exit_immediately": True, "hold_pipe": True, "gc_sleep_s": 2.8, "gc_pid_file": "gc1.pid"},
                {"behavior": "sleep_with_grandchild", "pre_stdout_b64": b64(b"after-exit-2\n"), "exit_immediately": True, "hold_pipe": True, "gc_sleep_s": 2.8, "gc_pid_file": "gc2.pid"},
                {
                    "behavior": "sleep_with_grandchild",
                    "pre_stdout_b64": b64(b"escaped-3\n"),
                    "exit_immediately": True,
                    "hold_pipe": True,
                    "escape_pgid": True,
                    "gc_sleep_s": 2.8,
                    "gc_pid_file": "gc3.pid",
                },
            ]
        }
        reqs = [
            {"call": "run.collect", "args": {"argv": ["probe", "c1"], "timeout_ms": 550}, "wait_s": 6.0},
            {"call": "run.group", "args": {"argv": ["probe", "c2"], "timeout_ms": 550, "stop": "kill"}, "wait_s": 6.0},
            {"call": "run.group", "args": {"argv": ["probe", "c3"], "timeout_ms": 550, "stop": "kill"}, "wait_s": 6.0},
        ]
        return plan, reqs

    o, s = run_pair("P08", "grandchild_pipe", build)
    for i, label in enumerate(("collect pipe-holder", "group pipe-holder", "group escaped pipe-holder")):
        ro, rs = o["responses"][i], s["responses"][i]
        assert_same_reply(ro["reply"], rs["reply"], f"P08 {label}")
        ok(rs["reply"].get("raises") == "Timeout", f"{label}: expected Timeout, got {rs['reply']}")
        ok(0.35 <= rs["elapsed_s"] <= 1.90, f"{label}: hung on pipe-holder ({rs['elapsed_s']}s)")
    gc2 = int(open(os.path.join(s["run_dir"], "gc2.pid")).read().strip())
    left2 = {p["pid"] for p in s["responses"][1]["left_after_call"]}
    ok(gc2 not in left2, f"run.group left pipe-holding grandchild {gc2} alive: {s['responses'][1]['left_after_call']}")
    return "pipe-holding grandchildren handled promptly in collect, group, and escaped-pgid"


@row
def P09():
    """Process group kill (`run.group`): setsid, SIGTERM->grace->SIGKILL, early exit on TERM, immediate KILL."""

    def build(run_dir, home_dir, work_dir, bin_dir):
        plan = {
            "omp": [
                {"behavior": "ignore_sigterm", "sleep_s": 15.0, "spawn_gc": True, "gc_pid_file": "gc0.pid"},
                {"behavior": "exit_on_sigterm", "sleep_s": 15.0, "spawn_gc": False, "term_rc": 0},
                {"behavior": "ignore_sigterm", "sleep_s": 15.0, "spawn_gc": True, "gc_pid_file": "gc2.pid"},
            ]
        }
        reqs = [
            {"call": "run.group", "args": {"argv": ["omp", "ign"], "timeout_ms": 450, "stop": {"term_then_kill_ms": 400}}, "wait_s": 5.0},
            {"call": "run.group", "args": {"argv": ["omp", "term"], "timeout_ms": 450, "stop": {"term_then_kill_ms": 1800}}, "wait_s": 5.0},
            {"call": "run.group", "args": {"argv": ["omp", "imm"], "timeout_ms": 450, "stop": "kill"}, "wait_s": 5.0},
        ]
        return plan, reqs

    o, s = run_pair("P09", "group_stop", build)
    for i, label in enumerate(("term_then_kill ignore", "term_then_kill prompt", "immediate kill")):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"P09 {label}")
        ok(s["responses"][i]["reply"].get("raises") == "Timeout", f"{label}: expected Timeout")
    ok(len(s["transcripts"]) == 3, f"expected 3 transcripts, got {len(s['transcripts'])}")
    t0, t1, t2 = s["transcripts"]
    for idx, tr in enumerate((t0, t1, t2)):
        ok(tr["pgid"] == tr["pid"] and tr["sid"] == tr["pid"], f"call {idx} not in own session/pgid: pid={tr['pid']} pgid={tr['pgid']} sid={tr['sid']}")
    for i, label in enumerate(("term_then_kill ignore", "term_then_kill prompt", "immediate kill")):
        ok(not s["responses"][i]["left_after_call"], f"{label}: group survivors left: {s['responses'][i]['left_after_call']}")
    ok("SIGTERM" in t0["signals"], f"term_then_kill skipped SIGTERM: signals={t0['signals']}")
    ok(0.65 <= s["responses"][0]["elapsed_s"] <= 2.40, f"term_then_kill escalation timing off: {s['responses'][0]['elapsed_s']}s")
    ok("SIGTERM" in t1["signals"], f"prompt SIGTERM not delivered: signals={t1['signals']}")
    ok(s["responses"][1]["elapsed_s"] < 1.55, f"waited full 1.8s grace despite prompt SIGTERM exit: {s['responses'][1]['elapsed_s']}s")
    ok(t2["signals"] == [], f"immediate kill sent SIGTERM: {t2['signals']}")
    ok(s["responses"][2]["elapsed_s"] < 1.50, f"immediate kill too slow: {s['responses'][2]['elapsed_s']}s")
    return "setsid, SIGTERM->grace->SIGKILL, prompt TERM exit, and immediate KILL verified with 0 survivors"


@row
def P10():
    """Task cancellation / drop: GroupGuard kills whole group; stream cancel kills child."""

    def build(run_dir, home_dir, work_dir, bin_dir):
        plan = {
            "omp": {"behavior": "sleep_with_grandchild", "sleep_s": 15.0, "gc_sleep_s": 15.0, "hold_pipe": False, "gc_pid_file": "gc.pid"},
            "ffmpeg": {"behavior": "sleep", "sleep_s": 15.0},
        }
        reqs = [
            {"call": "run.group", "args": {"argv": ["omp", "work"], "cancel_after_ms": 300, "stop": "kill"}, "wait_s": 4.0},
            {"call": "run.stream", "args": {"mode": "feed_stdin", "argv": ["ffmpeg", "-i", "-"], "chunks_b64": [b64(b"chunk1"), b64(b"chunk2")], "cancel_after_chunks": 1}, "wait_s": 4.0},
        ]
        return plan, reqs

    o, s = run_pair("P10", "cancel_drop", build)
    r0, r1 = s["responses"]
    assert_same_reply(o["responses"][0]["reply"], r0["reply"], "group cancel")
    ok(r0["reply"].get("raises") == "Cancelled", f"expected Cancelled, got {r0['reply']}")
    ok(0.20 <= r0["elapsed_s"] <= 1.40, f"group cancel timing off: {r0['elapsed_s']}s")
    ok(not r0["left_after_call"], f"group cancel left processes alive: {r0['left_after_call']}")
    assert_same_reply(o["responses"][1]["reply"], r1["reply"], "stream cancel", ignore_keys=("exit", "signal"))
    ok(r1["reply"]["got"]["stopped_early"] is True, f"stream cancel did not stop early: {r1['reply']}")
    ok(not r1["left_after_call"], f"stream cancel left ffmpeg alive: {r1['left_after_call']}")
    return "group cancellation and mid-stream cancel leave zero surviving processes"


@row
def P11():
    """Detached: systemd-run unit allowlist+timeout, survival broom across kill -9, pdeathsig daemon."""

    # (a) systemd-run unit launch + launch-client timeout
    def build_unit(run_dir, home_dir, work_dir, bin_dir):
        plan = {
            "systemd-run": [
                {"behavior": "answer", "stdout_b64": b64(b""), "rc": 0},
                {"behavior": "sleep", "sleep_s": 10.0},
            ]
        }
        reqs = [
            {
                "call": "run.detached",
                "args": {
                    "mode": "unit",
                    "unit": "velody-job-demo",
                    "workdir": work_dir,
                    "properties": ["UMask=0077", "MemoryMax=12G", "KillMode=control-group"],
                    "env_allow": ["PATH", "VELODY_MAC"],
                    "argv": ["probe", "box"],
                    "timeout_ms": 2000,
                },
            },
            {
                "call": "run.detached",
                "args": {
                    "mode": "unit",
                    "unit": "velody-job-slow",
                    "workdir": work_dir,
                    "properties": ["UMask=0077"],
                    "env_allow": ["PATH"],
                    "argv": ["probe", "slow"],
                    "timeout_ms": 350,
                },
                "wait_s": 4.0,
            },
        ]
        return plan, reqs

    ou, su = run_pair("P11", "unit", build_unit, extra_env={"VELODY_MAC": "demo-mac", "SECRET_HOST_KEY": "must-not-pass"})
    assert_same_reply(ou["responses"][0]["reply"], su["responses"][0]["reply"], "unit launch", ignore_keys=("pid",))
    assert_same_reply(ou["responses"][1]["reply"], su["responses"][1]["reply"], "unit timeout")
    uargv = su["transcripts"][0]["argv"]
    ok("--user" in uargv and "--collect" in uargv and "--quiet" in uargv, "systemd-run missing required flags")
    ok("--setenv=VELODY_MAC=demo-mac" in uargv, "allowlisted env missing")
    ok(not any("SECRET_HOST_KEY" in a or "must-not-pass" in a for a in uargv), "unit leaked non-allowlisted env")
    ok(not su["responses"][1]["left_after_call"], f"unit timeout left systemd-run client alive: {su['responses'][1]['left_after_call']}")

    # (b) survival broom: normal close_and_wait + surviving kill -9 of the door!
    def build_broom_close(run_dir, home_dir, work_dir, bin_dir):
        tdir = os.path.join(work_dir, "sweep_normal")
        os.makedirs(tdir, exist_ok=True)
        with open(os.path.join(tdir, "f.txt"), "w") as f:
            f.write("junk")
        argv = [*_BROOM_PREFIX, tdir]
        return {}, [{"call": "run.detached", "args": {"mode": "broom", "argv": argv, "action": "close_and_wait"}}]

    ob1, sb1 = run_pair("P11", "broom_close", build_broom_close)
    assert_same_reply(ob1["responses"][0]["reply"], sb1["responses"][0]["reply"], "broom close_and_wait", ignore_keys=("pid",))
    ok(not os.path.exists(os.path.join(sb1["work_dir"], "sweep_normal")), "broom close_and_wait did not remove folder")

    def build_broom_kill9(run_dir, home_dir, work_dir, bin_dir):
        tdir_sh = os.path.join(work_dir, "sweep_kill9")
        tdir_pr = os.path.join(work_dir, "sweep_kill9_probe")
        for td in (tdir_sh, tdir_pr):
            os.makedirs(td, exist_ok=True)
            with open(os.path.join(td, "f.txt"), "w") as f:
                f.write("junk")
        argv_sh = [*_BROOM_PREFIX, tdir_sh]
        plan = {"probe": {"behavior": "broom_remove", "target": tdir_pr, "after_eof_sleep_s": 0.08}}
        reqs = [
            {"call": "run.detached", "args": {"mode": "broom", "argv": argv_sh, "action": "keep_open_then_exit"}, "settle_s": 0.04},
            {"call": "run.detached", "args": {"mode": "broom", "argv": ["probe", "broom"], "action": "keep_open_then_exit"}, "kill_door_after_reply": True, "post_kill_sleep_s": 0.55},
        ]
        return plan, reqs

    ob2, sb2 = run_pair("P11", "broom_kill9", build_broom_kill9)
    assert_same_reply(ob2["responses"][0]["reply"], sb2["responses"][0]["reply"], "broom kill9 sh", ignore_keys=("pid",))
    assert_same_reply(ob2["responses"][1]["reply"], sb2["responses"][1]["reply"], "broom kill9 probe", ignore_keys=("pid",))
    ok(
        not os.path.exists(os.path.join(sb2["work_dir"], "sweep_kill9")) and not os.path.exists(os.path.join(sb2["work_dir"], "sweep_kill9_probe")),
        "broom did not survive door kill -9 to delete folder",
    )
    ok(not sb2["left_after_door_exit"], f"broom still running after sweep: {sb2['left_after_door_exit']}")

    # (c) pdeathsig daemon: kill_group + dies automatically on door kill -9!
    def build_daemon_kill(run_dir, home_dir, work_dir, bin_dir):
        rf = os.path.join(work_dir, "ready")
        plan = {"velody-chrome": {"behavior": "daemon_ready", "ready_file": rf, "sleep_s": 30.0}}
        return plan, [{"call": "run.detached", "args": {"mode": "daemon", "argv": ["velody-chrome"], "ready_file": rf, "ready_timeout_ms": 3000, "action": "kill_group"}}]

    od1, sd1 = run_pair("P11", "daemon_kill", build_daemon_kill)
    assert_same_reply(od1["responses"][0]["reply"], sd1["responses"][0]["reply"], "daemon kill_group", ignore_keys=("pid", "exit", "signal"))
    ok(not sd1["responses"][0]["left_after_call"], f"daemon kill_group left helpers alive: {sd1['responses'][0]['left_after_call']}")

    def build_daemon_pdeath(run_dir, home_dir, work_dir, bin_dir):
        rf = os.path.join(work_dir, "ready")
        plan = {"velody-chrome": {"behavior": "daemon_ready", "ready_file": rf, "sleep_s": 30.0}}
        return plan, [
            {
                "call": "run.detached",
                "args": {"mode": "daemon", "argv": ["velody-chrome"], "ready_file": rf, "ready_timeout_ms": 3000, "action": "keep_alive"},
                "kill_door_after_reply": True,
                "post_kill_sleep_s": 0.35,
            }
        ]

    od2, sd2 = run_pair("P11", "daemon_pdeath", build_daemon_pdeath)
    assert_same_reply(od2["responses"][0]["reply"], sd2["responses"][0]["reply"], "daemon pdeathsig", ignore_keys=("pid",))
    dpid = int(open(os.path.join(sd2["work_dir"], "ready")).read().strip())
    left_d = {p["pid"] for p in sd2["left_after_door_exit"]}
    ok(dpid not in left_d, f"daemon {dpid} survived door kill -9 (pdeathsig missing!): {sd2['left_after_door_exit']}")
    return "systemd-run allowlist+timeout, broom survival on kill -9, and pdeathsig daemon verified"


@row
def P12():
    """Resident JSON-line helper (`on_timeout='kill'`, `array_id`, `music.Helper`): multiplex, kill+restart, EOF."""

    def build(run_dir, home_dir, work_dir, bin_dir):
        plan = {"helper": {"behavior": "json_helper", "framing": "array_id"}}
        ops = [
            {"op": "warm"},
            {
                "op": "ask_parallel",
                "calls": [
                    {"payload": ["slow", "first", 0.35], "timeout_ms": 3000},
                    {"payload": ["echo", "second", 0], "timeout_ms": 3000},
                ],
            },
            {"op": "ask", "payload": ["fail", "oops", 0], "timeout_ms": 2000},
            {"op": "ask", "payload": ["hang", "stuck", 0], "timeout_ms": 350},
            {"op": "ask", "payload": ["pid", "", 0], "timeout_ms": 2000},
            {"op": "ask", "payload": ["crash", "", 0], "timeout_ms": 2000},
            {"op": "close"},
        ]
        return plan, [{"call": "run.helper", "args": {"argv": ["helper"], "framing": "array_id", "on_timeout": "kill", "ops": ops}, "wait_s": 8.0}]

    o, s = run_pair("P12", "helper_kill", build)
    ro, rs = o["responses"][0]["reply"], s["responses"][0]["reply"]
    ok("got" in rs, f"helper_kill failed: {rs}")
    ok(len(ro["got"]["results"]) == 7, f"expected 7 oracle op results, got {ro}")
    res = rs["got"]["results"]
    ok(len(res) == 7, f"expected 7 op results, got {len(res)}")
    pid1 = res[0]["pid"]
    ok(isinstance(pid1, int) and pid1 > 0, f"warm did not return pid: {res[0]}")
    # Out-of-order parallel multiplexing: slow('first') must stay at index 0, echo('second') at index 1!
    par = res[1]["value"]
    ok(len(par) == 2 and par[0]["ok"] and par[0]["value"] == "slow:first" and par[1]["ok"] and par[1]["value"] == "echo:second", f"multiplex order mismatch: {par}")
    ok(res[2]["ok"] is False and "err:oops" in str(res[2]["error"]), f"in-band error mismatch: {res[2]}")
    ok(res[3]["ok"] is False and res[3]["error"] == "Timeout", f"timeout mismatch: {res[3]}")
    ok(res[4]["ok"] is True and isinstance(res[4]["value"], int) and res[4]["value"] != pid1, f"helper did not kill & auto-restart after timeout: pid1={pid1}, res4={res[4]}")
    ok(res[5]["ok"] is False and res[5]["error"] == "HelperEnded", f"EOF error mismatch: {res[5]}")
    ok(
        rs["got"]["alive_at_end"] is False and not s["responses"][0]["left_after_call"],
        f"helper still alive after close: alive={rs['got']['alive_at_end']} left={s['responses'][0]['left_after_call']}",
    )
    ok(len(s["transcripts"]) == 2, f"expected 2 helper starts (initial + restart), saw {len(s['transcripts'])}")

    # Compare stable outcomes, not namespace-local PIDs or backend exception prose.
    # Keep the defect-specific diagnostics above first for the negative controls.
    def evidence(got):
        ops = got["results"]
        return (
            [op["ok"] for op in ops],
            [(item["ok"], item["value"]) for item in ops[1]["value"]],
            ops[3]["error"],
            ops[5]["error"],
            got["alive_at_end"],
        )

    expected, actual = evidence(ro["got"]), evidence(rs["got"])
    ok(actual == expected, f"helper_kill outcomes: expected {expected}, got {actual}")
    return "multiplexed array_id helper: out-of-order match, timeout kills+restarts, EOF -> HelperEnded"


@row
def P13():
    """Resident JSON-line helpers: `on_timeout='keep'` (`songs.Resident`), max_line_bytes, `Watcher` & `survey`."""

    # (a) songs.Resident: streaming object_until + on_timeout='keep' + max_line_bytes
    def build_keep(run_dir, home_dir, work_dir, bin_dir):
        plan = {"helper": {"behavior": "json_helper", "framing": "object_until"}}
        ops = [
            {"op": "ask", "payload": {"op": "ok", "text": "one"}, "until_key": "lines", "timeout_ms": 2000},
            {"op": "ask", "payload": {"op": "hang"}, "until_key": "lines", "timeout_ms": 300},
            {"op": "ask", "payload": {"op": "ok", "text": "two"}, "until_key": "lines", "timeout_ms": 2000},
            {"op": "ask", "payload": {"op": "big", "size": 10000}, "until_key": "lines", "timeout_ms": 400},
            {"op": "close"},
        ]
        return plan, [{"call": "run.helper", "args": {"argv": ["helper"], "framing": "object_until", "on_timeout": "keep", "max_line_bytes": 4096, "ops": ops}, "wait_s": 8.0}]

    okp, skp = run_pair("P13", "helper_keep", build_keep)
    res = skp["responses"][0]["reply"]["got"]["results"]
    ok(res[0]["ok"] is True and len(res[0]["value"]) == 2 and res[0]["value"][1]["lines"] == ["one"], f"stream ask 1 failed: {res[0]}")
    pid1 = res[0]["value"][0]["pid"]
    ok(res[1]["ok"] is False and res[1]["error"] == "Timeout", f"keep timeout mismatch: {res[1]}")
    ok(res[2]["ok"] is True and res[2]["value"][0]["pid"] == pid1, f"on_timeout='keep' killed helper instead of keeping pid {pid1}: {res[2]}")
    ok(res[3]["ok"] is False and res[3]["error"] == "HelperError", f"max_line_bytes exceeded not HelperError: {res[3]}")
    ok(len(skp["transcripts"]) == 1, f"on_timeout='keep' restarted helper unexpectedly ({len(skp['transcripts'])} starts)")
    ok(not skp["responses"][0]["left_after_call"], f"keep helper left after close: {skp['responses'][0]['left_after_call']}")

    # (b) point_dance.Watcher (key_match + nice=19) & painter.survey (empty_line + auto-restart)
    def build_seq(run_dir, home_dir, work_dir, bin_dir):
        plan = {
            "probe": {"behavior": "json_helper", "framing": "key_match"},
            "helper": {"behavior": "json_helper", "framing": "empty_line"},
        }
        reqs = [
            {
                "call": "run.helper",
                "args": {
                    "argv": ["probe"],
                    "nice": 19,
                    "framing": "key_match",
                    "on_timeout": "kill",
                    "ops": [
                        {"op": "ask", "payload": {"pictures": ["a.jpg", "b.jpg"]}, "answer_key": "boxes"},
                        {"op": "ask", "payload": {"video": "v.mp4", "count": 2}, "item_key": "window", "done_key": "done"},
                        {"op": "close"},
                    ],
                },
            },
            {
                "call": "run.helper",
                "args": {
                    "argv": ["helper"],
                    "framing": "empty_line",
                    "on_timeout": "kill",
                    "ops": [
                        {"op": "ask", "payload": ["ok", "out.webp"]},
                        {"op": "ask", "payload": ["err", "out.webp"]},
                        {"op": "ask", "payload": ["die", "out.webp"]},
                        {"op": "ask", "payload": ["ok", "out2.webp"]},
                        {"op": "close"},
                    ],
                },
            },
        ]
        return plan, reqs

    osq, ssq = run_pair("P13", "helper_seq", build_seq)
    wr = ssq["responses"][0]["reply"]["got"]["results"]
    ok(wr[0]["ok"] and wr[0]["value"][0][0] == 2, f"Watcher key_match failed: {wr[0]}")
    ok(wr[1]["ok"] and [x["window"] for x in wr[1]["value"]] == [0, 1], f"Watcher read stream failed: {wr[1]}")
    wtr = [t for t in ssq["transcripts"] if t["name"] == "probe"][0]
    ok(wtr["nice"] == 19, f"Watcher nice != 19: {wtr['nice']}")
    sr = ssq["responses"][1]["reply"]["got"]["results"]
    ok(sr[0]["ok"] and sr[0]["value"] == "", f"survey ok failed: {sr[0]}")
    ok(sr[1]["ok"] is False and sr[1]["error"] == "HelperError", f"survey non-empty line not HelperError: {sr[1]}")
    ok(sr[2]["ok"] is False and sr[2]["error"] == "HelperEnded", f"survey crash not HelperEnded: {sr[2]}")
    ok(sr[3]["ok"] and sr[3]["value"] == "", f"survey did not auto-restart after crash: {sr[3]}")
    return "songs.Resident keep-on-timeout+limit, Watcher nice=19 stream, and survey empty_line match"


@row
def P14():
    """Two-program OS pipe (`run.pipe`): 320 KiB streaming, pipefail, early consumer exit, shared timeout."""

    def build(run_dir, home_dir, work_dir, bin_dir):
        plan = {
            "pipe1": [
                {"behavior": "pipe_producer", "chunks": 40, "chunk_b64": b64(b"a" * 8192), "stderr_b64": b64(b"e1-ok"), "rc": 0},
                {"behavior": "pipe_producer", "chunks": 2, "chunk_b64": b64(b"hi"), "stderr_b64": b64(b"e1-bad"), "rc": 7},
                {"behavior": "pipe_producer", "infinite": True, "chunk_b64": b64(b"X" * 8192), "pipe_rc": 0},
                {"behavior": "sleep", "sleep_s": 10.0},
            ],
            "pipe2": [
                {"behavior": "pipe_consumer", "upper": True, "stderr_b64": b64(b"e2-ok"), "rc": 0},
                {"behavior": "pipe_consumer", "upper": False, "stderr_b64": b64(b""), "rc": 0},
                {"behavior": "pipe_consumer", "limit_bytes": 64, "rc": 0},
                {"behavior": "sleep", "sleep_s": 10.0},
            ],
        }
        reqs = [
            {"call": "run.pipe", "args": {"first": {"argv": ["pipe1"]}, "second": {"argv": ["pipe2"]}, "decode": "bytes", "timeout_ms": 4000}, "wait_s": 5.0},
            {"call": "run.pipe", "args": {"first": {"argv": ["pipe1"]}, "second": {"argv": ["pipe2"]}, "decode": "utf8_strict", "timeout_ms": 4000}},
            {"call": "run.pipe", "args": {"first": {"argv": ["pipe1"]}, "second": {"argv": ["pipe2"]}, "decode": "bytes", "timeout_ms": 1500}, "wait_s": 5.0},
            {"call": "run.pipe", "args": {"first": {"argv": ["pipe1"]}, "second": {"argv": ["pipe2"]}, "decode": "bytes", "timeout_ms": 350}, "wait_s": 4.0},
        ]
        return plan, reqs

    o, s = run_pair("P14", "pipe", build)
    for i, label in enumerate(("320 KiB stream", "pipefail first=7", "early consumer exit", "shared timeout")):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"P14 {label}")
    g0 = s["responses"][0]["reply"]["got"]
    ok(g0["pipefail_ok"] is True and unb64(g0["stdout"]) == b"A" * (40 * 8192), "pipe 320 KiB data mismatch")
    ok(unb64(g0["first_stderr"]) == b"e1-ok" and unb64(g0["second_stderr"]) == b"e2-ok", f"pipe stderr mismatch: {g0}")
    g1 = s["responses"][1]["reply"]["got"]
    ok(g1["first_exit"] == 7 and g1["second_exit"] == 0 and g1["pipefail_ok"] is False, f"pipefail missed first=7: {g1}")
    g2 = s["responses"][2]["reply"]["got"]
    ok(len(unb64(g2["stdout"])) == 64 and s["responses"][2]["elapsed_s"] < 2.0, f"early consumer exit hung/wrong: {g2}")
    ok(s["responses"][3]["reply"].get("raises") == "Timeout", "pipe timeout not Timeout")
    ok(not s["responses"][3]["left_after_call"], f"pipe timeout left stages alive: {s['responses'][3]['left_after_call']}")
    return "320 KiB pipe, pipefail, early consumer SIGPIPE, and shared timeout match with 0 survivors"


@row
def P15():
    """Interactive streaming (`run.stream`): binary PCM stdin chunks (`songs.record`) and early-stop JSON (`company_read`)."""

    def build(run_dir, home_dir, work_dir, bin_dir):
        turn2 = os.path.join(work_dir, "turn2.flag")
        plan = {
            "ffmpeg": {"behavior": "echo_stdin", "rc": 0},
            "claude": {
                "behavior": "stream_claude",
                "lines": [
                    {"type": "system", "subtype": "init", "tools": ["mcp__demo"]},
                    {"type": "user", "message": {"content": [{"type": "tool_result", "ok": True}]}},
                ],
                "line_delay_s": 0.05,
                "after_s": 1.8,
                "turn2_marker": turn2,
            },
        }
        chunks = [b"\x00\x01\x02PCM", b"\xff\xfe\x00END"]
        reqs = [
            {"call": "run.stream", "args": {"mode": "feed_stdin", "argv": ["ffmpeg", "-i", "-"], "chunks_b64": [b64(c) for c in chunks]}},
            {
                "call": "run.stream",
                "args": {
                    "mode": "read_until",
                    "argv": ["claude", "-p"],
                    "stdin_b64": b64(b"prompt-secret-via-pipe"),
                    "timeout_ms": 4000,
                    "stop_when": {"type": "user"},
                    "stop": {"term_then_kill_ms": 300},
                },
                "wait_s": 5.0,
                "settle_s": 0.15,
            },
        ]
        return plan, reqs

    o, s = run_pair("P15", "stream", build)
    assert_same_reply(o["responses"][0]["reply"], s["responses"][0]["reply"], "stream feed_stdin")
    assert_same_reply(o["responses"][1]["reply"], s["responses"][1]["reply"], "stream read_until", ignore_keys=("exit", "signal"))
    ff_tr = [t for t in s["transcripts"] if t["name"] == "ffmpeg"][0]
    ok(unb64(ff_tr["stdin_b64"]) == b"\x00\x01\x02PCM\xff\xfe\x00END", f"binary stdin chunks corrupted: {ff_tr['stdin_b64']}")
    cl_r = s["responses"][1]
    ok(cl_r["reply"]["got"]["stopped_early"] is True and len(cl_r["reply"]["got"]["lines"]) == 2, f"read_until did not stop early: {cl_r['reply']}")
    ok(cl_r["elapsed_s"] < 1.30, f"read_until waited for EOF instead of stopping early ({cl_r['elapsed_s']}s)")
    ok(not os.path.exists(os.path.join(s["work_dir"], "turn2.flag")), "claude reached turn 2 after early stop!")
    ok(not cl_r["left_after_call"], f"read_until left claude group alive: {cl_r['left_after_call']}")
    cl_tr = [t for t in s["transcripts"] if t["name"] == "claude"][0]
    ok(unb64(cl_tr["stdin_b64"]) == b"prompt-secret-via-pipe", "prompt did not arrive via stdin pipe")
    ok(not any("prompt-secret-via-pipe" in a for a in cl_tr["argv"]), "prompt leaked into argv")
    ok("prompt-secret-via-pipe" not in s["door_stderr"], "prompt leaked into door stderr")
    return "binary stdin streaming and early-stop group kill match before turn 2"


@row
def P16():
    """Sandbox (`run.sandbox` pipe-FD `--args`/`--seccomp` + stripped env) and secret/word non-leakage."""
    marker = "VELODY_SECRET_9f8e7d6c"

    def build(run_dir, home_dir, work_dir, bin_dir):
        in_f = os.path.join(work_dir, "prompt.txt")
        out_f = os.path.join(work_dir, "out.part")
        with open(in_f, "wb") as f:
            f.write(f"boss words: {marker}\n".encode())
        seccomp = b"\x20\x00\x00\x00\x04\x00\x00\x00SECCOMP"
        plan = {
            "bwrap": [
                {"behavior": "bwrap_fake", "read_stdin": True, "stdout_b64": b64(b"box-done\n"), "rc": 0},
                {"behavior": "bwrap_fake", "read_stdin": False, "stdout_b64": b64(b"cmd-ok\n"), "stderr_b64": b64(b"cmd-err\n"), "rc": 0},
            ],
            "probe": {"behavior": "sleep", "sleep_s": 5.0},
        }
        reqs = [
            {
                "call": "run.sandbox",
                "args": {
                    "bwrap": "bwrap",
                    "bwrap_args_fd": ["--unshare-all", "--clearenv", "--setenv", "HOME", "/home/agent", f"--note-{marker}"],
                    "seccomp_b64": b64(seccomp),
                    "inner_argv": ["/usr/bin/python3", "/opt/velody/agent_inside.py", "model-a"],
                    "env": {"kind": "clear", "set": {"PATH": bin_dir}},
                    "stdin": {"kind": "file", "path": in_f},
                    "stdout": {"file": out_f},
                    "stderr": "null",
                },
            },
            {
                "call": "run.sandbox",
                "args": {
                    "bwrap": "bwrap",
                    "bwrap_argv": ["--dev-bind", "/", "/", "--die-with-parent"],
                    "inner_argv": ["bash", "-lc", "echo hi"],
                    "decode": "utf8_lossy",
                },
            },
            # Secret-leak probes on errors: marker in missing argv0, NUL arg, and timed-out argv!
            {"call": "run.collect", "args": {"argv": [f"missing_{marker}"]}},
            {"call": "run.collect", "args": {"argv": ["probe", f"bad\x00{marker}"]}},
            {"call": "run.collect", "args": {"argv": ["probe", marker], "timeout_ms": 200}, "wait_s": 3.0},
        ]
        return plan, reqs

    o, s = run_pair("P16", "sandbox_secrets", build, extra_env={"TOP_SECRET_TOKEN": marker})
    for i in range(5):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"P16 call {i}")
    b0 = [t for t in s["transcripts"] if t["name"] == "bwrap"][0]
    ok("--args" in b0["argv"] and "--seccomp" in b0["argv"], "bwrap missing --args/--seccomp FDs")
    ok(not any(marker in a for a in b0["argv"]), "bwrap leaked --args into argv cmdline")
    args_fd = int(b0["argv"][b0["argv"].index("--args") + 1])
    sec_fd = int(b0["argv"][b0["argv"].index("--seccomp") + 1])
    ok(sorted(b0["open_fds"]) == sorted([0, 1, 2, args_fd, sec_fd]), f"bwrap extra/missing open FDs: {b0['open_fds']} vs {[0, 1, 2, args_fd, sec_fd]}")
    want_args_bytes = b"\0".join(x.encode() for x in ["--unshare-all", "--clearenv", "--setenv", "HOME", "/home/agent", f"--note-{marker}"]) + b"\0"
    ok(unb64(b0["fd_contents"].get("--args")) == want_args_bytes, "bwrap --args FD bytes mismatch")
    ok(unb64(b0["stdin_b64"]) == f"boss words: {marker}\n".encode(), "bwrap file stdin mismatch")
    ok(unb64(b0["fd_contents"].get("--seccomp")) == b"\x20\x00\x00\x00\x04\x00\x00\x00SECCOMP", "bwrap --seccomp FD bytes mismatch")
    ok(set(b0["env"].keys()) == {"PATH"}, f"bwrap leaked host env vars: {sorted(b0['env'])}")
    ok(open(os.path.join(s["work_dir"], "out.part"), "rb").read() == b"box-done\n", "bwrap file stdout mismatch")
    # Secret must never appear in any error text or door stderr!
    for idx in (2, 3, 4):
        err_text = str(s["responses"][idx]["reply"].get("text", ""))
        ok(marker not in err_text, f"secret marker leaked into OutError.text on call {idx}")
    ok(marker not in s["door_stderr"], "secret marker leaked into door stderr")
    ok(marker not in json.dumps(s["responses"]), "secret marker leaked into door response")
    return "bwrap pipe-FD pass_fds, PATH-only env, and zero secret leakage into argv/errors/stderr verified"


# ---- runner ----


def preflight_check() -> None:
    """FIRST ACT of the judge: create fake bin & empty home, verify every made-up name resolves ONLY inside it."""
    pre_dir = os.path.join(ROOM, "_preflight")
    home_dir = os.path.join(pre_dir, "home")
    os.makedirs(home_dir, mode=0o700, exist_ok=True)
    bin_dir = install_fake_bin(pre_dir)
    verify_fake_path(bin_dir, bin_dir, home_dir, require_empty_home=True)
    shutil.rmtree(pre_dir, ignore_errors=True)


def run_row(name: str) -> tuple[str, str]:
    COUNT.n = 0
    t0 = time.monotonic()
    box = {}

    def go():
        COUNT.n = 0
        COUNT.deadline = t0 + ROW_LIMIT
        COUNT.survivors = []
        try:
            box["note"] = ROWS[name]()
            if COUNT.survivors:
                raise Fail("unexpected survivors at door exit: " + "; ".join(COUNT.survivors))
        except subprocess.TimeoutExpired:
            box["timeout"] = True
        except Fail as exc:
            box["fail"] = str(exc)
        except Exception as exc:
            box["error"] = f"{type(exc).__name__}: {exc}"
        box["n"] = COUNT.n

    t = threading.Thread(target=go, daemon=True)
    t.start()
    t.join(ROW_LIMIT + 1)  # allow the bounded namespace wait to reap on timeout
    if t.is_alive() or "timeout" in box:
        status, note = "TIMEOUT", f"the row did not end within {ROW_LIMIT} s"
    elif "fail" in box:
        status, note = "FAIL", box["fail"]
    elif "error" in box:
        status, note = "ERROR", box["error"]
    else:
        status, note = "PASS", box["note"]
    n = box.get("n", 0)
    if n == 0 and status == "PASS":
        status, note = "FAIL", "nothing was checked"
    # The namespace init's exit destroys even escaped grandchildren. Never
    # identify processes by names, cwd, command lines or ambient environment.
    for marker in ("gh-secret-marker", "must-not-pass", "prompt-secret-via-pipe", "VELODY_SECRET_9f8e7d6c"):
        note = note.replace(marker, "[redacted]")
    note = " ".join(note.splitlines())[:600]
    return status, f"{note} ({n} checks, {time.monotonic() - t0:.1f} s)"


def main(argv: list[str]) -> int:
    global ROOM, OUT_DOOR, ROW_LIMIT
    if MODE == "fake":
        return run_fake_prog(argv[1:])
    if MODE == "pydoor":
        return run_py_door()
    if MODE == "nsexec":
        return run_ns_exec()

    calibration = None
    if argv[:1] == ["--calibrate"]:
        if len(argv) < 2 or "OUT_DOOR" in os.environ:
            print("--calibrate requires one named control and no OUT_DOOR", file=sys.stderr)
            return 2
        calibration, argv = argv[1], argv[2:]
    wanted = argv or sorted(ROWS)
    if len(wanted) != len(set(wanted)):
        print("duplicate rows are not allowed", file=sys.stderr)
        return 2
    unknown = [w for w in wanted if w not in ROWS]
    if unknown:
        print(f"unknown rows: {unknown}; rows: {sorted(ROWS)}")
        return 2
    try:
        OUT_DOOR = subject_command(calibration)
        max_workers = max(1, int(os.environ.get("OUT_JOBS", str(min(6, len(wanted))))))
        ROW_LIMIT = int(os.environ.get("OUT_ROW_LIMIT", "60"))
        dump_after = int(os.environ.get("OUT_DUMP_AFTER", "300"))
        if dump_after <= 0 or ROW_LIMIT <= 0:
            raise ValueError("deadlines must be positive")
    except (ValueError, OSError) as exc:
        print(f"REFUSED TO RUN: {exc}", file=sys.stderr)
        return 2

    import faulthandler

    faulthandler.dump_traceback_later(dump_after, exit=True)
    os.umask(0o077)
    ROOM = tempfile.mkdtemp(prefix=ROOM_PREFIX, dir="/tmp")
    watcher = None
    lines = {}
    try:
        watcher = start_watcher()
        preflight_check()
        with concurrent.futures.ThreadPoolExecutor(max_workers=max_workers) as pool:
            for name, res in zip(wanted, pool.map(run_row, wanted)):
                lines[name] = res
    except (RuntimeError, OSError) as exc:
        print(f"REFUSED TO RUN (isolation failed): {exc}", file=sys.stderr)
        return 2
    finally:
        problems = leftover_check(watcher)
        faulthandler.cancel_dump_traceback_later()
    for name in wanted:
        print(lines[name][0], name, lines[name][1])
    failed = sum(1 for st, _ in lines.values() if st != "PASS")
    passed = sum(1 for st, _ in lines.values() if st == "PASS")
    tail = ("LEFT BEHIND: " + "; ".join(problems)) if problems else "nothing left behind: no process, no folder"
    print(f"{failed} failed, {passed} passed; {tail}")
    return 1 if failed or problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
