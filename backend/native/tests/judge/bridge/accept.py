#!/usr/bin/env python3
"""Acceptance judge for the bridge as a Rust service (#372 W3).

Runs the pinned Python bridge and the candidate in a fresh network, PID and mount namespace
(unshare -rnpf --kill-child --mount-proc, loopback only). Each service has a private HOME,
CUE_DATA and PATH with a fake rex. Only the fixture directory is overmounted: CI checkouts
and the release executable may themselves be under /tmp.

  BRIDGE_BIN   absolute executable path; HOST PORT are appended (except for default/env tests)
  ROWS         comma list of a subset, e.g. ROWS=R05,R17
  BRIDGE_TREE  root for the static row R16 (default: the repository)
  BRIDGE_REPO  local project root containing REF_REV and FOUNDATION (checkout fetch-depth: 0)

Prints row verdicts as they finish. On a hard deadline prints TIMEOUT and exits the namespace.
Only R16 can run without a binary. Calibration is explicit via cheats.py or judge_cheats.py.
"""

from __future__ import annotations

from contextlib import ExitStack
import fcntl
import hashlib
import importlib.util
import io
import json
import os
import random
import re
import selectors
import shlex
import signal
import socket
import struct
import shutil
import subprocess
import sys
import tempfile
import tarfile
import threading
import time
import tomllib
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = Path(os.environ.get("BRIDGE_REPO") or HERE.parents[4]).resolve()
TREE = Path(os.environ.get("BRIDGE_TREE") or REPO).resolve()
TOOL_PATH = os.pathsep.join(p for p in os.environ.get("PATH", "").split(os.pathsep) if os.path.isabs(p))
REF_REV = "0e195f0dc3219b408b403eed3672322106c930fc"  # Velody 1.2.44 (#365)
FOUNDATION = "b976e0b232947fbf9357ef22f7e79fe5a69c9412"  # native workspace and source-ID implementation
REF_FILES = ("backend/server.py", "backend/media_route.py", "backend/model_choice.py", "backend/contracts")
ALL_ROWS = [f"R{n:02d}" for n in range(1, 18)]
RUN = [r.strip().upper() for r in os.environ.get("ROWS", "").split(",") if r.strip()] or list(ALL_ROWS)
RESULTS: list[tuple[str, str]] = []
TAG = {True: "PASS", False: "FAIL", None: "SKIP"}
NAMED = ("content-type", "content-length", "content-range", "accept-ranges")
BANNED = (
    "content-encoding",
    "transfer-encoding",
    "cache-control",
    "etag",
    "last-modified",
    "location",
    "expires",
    "vary",
    "age",
    "pragma",
    "if-modified-since",
    "if-none-match",
    "content-location",
    "refresh",
)
TOKEN = re.compile(rb"^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$")
STATUS = re.compile(rb"^HTTP/(\d)\.(\d) (\d{3})(?: |\r?$)")
ROW_LIMITS = dict(R02=95, R03=35, R10=45, R11=35, R12=85, R13=45, R14=40, R15=55, R16=30)
MIB = 1 << 20
RESET = (ConnectionResetError, BrokenPipeError)
RESET_NOTE = "line: ConnectionResetError"
U64_MAX = (1 << 64) - 1


def report(row: str, ok: bool | None, detail: str = "") -> None:
    RESULTS.append((row, TAG[ok]))
    print(f"{TAG[ok]} {row}{': ' + detail if detail else ''}", flush=True)


def timed(row, run, seconds=25):
    def expired(*_):
        os.write(1, f"TIMEOUT {row}: {seconds:g}s wall limit\n".encode())
        os._exit(124)  # PID 1 exits; socket workers and services die with it.

    previous = signal.signal(signal.SIGALRM, expired)
    old = signal.getitimer(signal.ITIMER_REAL)
    seconds = min(seconds, old[0]) if old[0] else seconds
    signal.setitimer(signal.ITIMER_REAL, seconds)
    started = time.monotonic()
    try:
        return run()
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, previous)
        if old[0]:
            signal.setitimer(signal.ITIMER_REAL, max(0.001, old[0] - (time.monotonic() - started)))


def free_port() -> int:
    """Below the ports from which connections go out: one of those could sit on it before the server that is given it does."""
    while True:
        port = random.randrange(20000, 32000)
        with socket.socket() as s:
            try:
                s.bind(("127.0.0.1", port))
            except OSError:
                continue
            return port


def _tool(name: str) -> str:
    path = shutil.which(name, path=TOOL_PATH)
    if not path:
        sys.exit(f"bridge judge needs {name} on PATH")
    return os.path.abspath(path)


def alone() -> None:
    """The namespace of our own; exec, so the PID the caller knows is the one whose death ends everything."""
    if sys.argv[1:2] != ["--private"]:
        keep = ("PATH", "ROWS", "BRIDGE_BIN", "BRIDGE_REPO", "BRIDGE_TREE", "BRIDGE_ERR", "BRIDGE_FIXTURE_TREE")
        env = {key: os.environ[key] for key in keep if key in os.environ}
        try:
            os.execve(_tool("unshare"), ["unshare", "-rnpf", "--kill-child", "--mount-proc", sys.executable, "-IB", str(HERE / "accept.py"), "--private", *sys.argv[1:]], env)
        except OSError as exc:
            sys.exit(f"cannot run in a namespace of its own (unshare -rnpf --kill-child --mount-proc): {exc}")
    del sys.argv[1]
    if os.getpid() != 1 or socket.if_nameindex() != [(1, "lo")]:
        sys.exit("bridge judge requires a fresh PID and loopback-only network namespace")
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:  # what `ip link set lo up` does, without the tool
        ifr = struct.pack("16sH14s", b"lo", 0, b"\0" * 14)
        flags = struct.unpack("16sH14s", fcntl.ioctl(s, 0x8913, ifr))[1]
        if flags & 1:
            sys.exit("loopback already up; refusing to reuse a network namespace")
        fcntl.ioctl(s, 0x8914, struct.pack("16sH14s", b"lo", flags | 0x41, b"\0" * 14))


def _pinned(rev: str, operation: str, *args: str) -> bytes:
    # No ambient git settings, replacement refs, credential helpers, lazy fetches or transports.
    env = {key: os.environ[key] for key in ("HOME", "PATH", "TMPDIR")}
    env.update(
        GIT_CONFIG_NOSYSTEM="1",
        GIT_CONFIG_GLOBAL=os.devnull,
        GIT_ATTR_NOSYSTEM="1",
        GIT_NO_REPLACE_OBJECTS="1",
        GIT_TERMINAL_PROMPT="0",
        GIT_ALLOW_PROTOCOL="",
        GIT_NO_LAZY_FETCH="1",
        GIT_OPTIONAL_LOCKS="0",
        GIT_CEILING_DIRECTORIES=str(REPO.parent),
    )
    cmd = [
        _tool("git"),
        "--no-pager",
        "-C",
        str(REPO),
        "-c",
        "credential.helper=",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.attributesFile=/dev/null",
        operation,
        *args,
    ]
    result = subprocess.run(cmd, stdin=subprocess.DEVNULL, env=env, capture_output=True)
    if result.returncode:
        reason = result.stderr.decode(errors="replace").strip()
        sys.exit(f"cannot read pinned bridge reference {rev} via git {operation} in BRIDGE_REPO={REPO}; local history required (checkout fetch-depth: 0): {reason}")
    return result.stdout


def materialize(dest: Path) -> Path:
    """Today's code from git at REF_REV; the folder with server.py."""
    dest.mkdir(parents=True)
    data = _pinned(REF_REV, "archive", "--format=tar", REF_REV, *REF_FILES)
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as archive:
        archive.extractall(dest, filter="data")
    backend = dest / "backend"
    # The one thing the bridge does otherwise than at REF_REV: it does not ask the conversation server that is gone.
    server = (backend / "server.py").read_text()
    kept = [line for line in server.splitlines(keepends=True) if "HARU_HEALTH" not in line]
    if len(kept) != len(server.splitlines()) - 2:
        sys.exit(f"{REF_REV}: server.py does not name the removed dependency in two lines")
    (backend / "server.py").write_text("".join(kept))
    return backend


# --- what a caller sees --------------------------------------------------------------


class Answer:
    """One answer as read. ``headers`` is a list: two of one name are two."""

    def __init__(self, status=None, version="", headers=(), body=b"", closed=False, interim=0, note="", took=0.0):
        self.status, self.version, self.headers, self.body = status, version, list(headers), body
        self.closed, self.interim, self.note, self.took = closed, interim, note, took

    def values(self, name: str) -> list[str]:
        return [value for key, value in self.headers if key == name]

    def shape(self) -> str:
        return f"{self.status} {self.headers} {len(self.body)} bytes{'' if self.closed else ', line open'} {self.note}"


def read_answer(s: socket.socket, method=b"GET", head_wait=10.0, body_wait=90.0, eof_wait=3.0) -> Answer:
    buf = bytearray()
    interim = 0

    def more(wait: float):
        s.settimeout(wait)
        return s.recv(1 << 16)

    def done(closed: bool, note: str = "") -> Answer:
        return Answer(body=bytes(buf), closed=closed, interim=interim, note=note)

    try:
        while True:
            if buf and not (buf.startswith(b"HTTP/") or b"HTTP/".startswith(buf)):
                while True:
                    chunk = more(head_wait)
                    if not chunk:
                        return done(True)
                    buf += chunk
            if b"\r\n\r\n" not in buf:
                chunk = more(head_wait)
                if not chunk:
                    return done(True, "closed before the end of the head" if buf else "")
                buf += chunk
                continue
            head, _, rest = bytes(buf).partition(b"\r\n\r\n")
            found = STATUS.match(head)
            if not found:
                return done(False, f"no status line: {head[:40]!r}")
            status = int(found[3])
            if not 100 <= status < 200:
                break
            if status != 100 or interim:
                return Answer(status=status, interim=interim, note="unexpected informational response")
            interim = 1
            buf = bytearray(rest)
        headers, note = [], ""
        for line in head.split(b"\r\n")[1:]:
            name, sep, value = line.partition(b":")
            if not sep or not TOKEN.match(name):
                note = note or f"header line {line[:30]!r}"
                continue
            headers.append((name.lower().decode(), value.strip(b" \t").decode("latin-1")))
        answer = Answer(status, f"{found[1].decode()}.{found[2].decode()}", headers, interim=interim, note=note)
        lengths = answer.values("content-length")
        body = bytearray(rest)
        try:
            if method == b"HEAD" or status in (204, 304):
                pass
            elif len(lengths) == 1 and lengths[0].isdigit():
                need = int(lengths[0])
                while len(body) < need:
                    chunk = more(body_wait)
                    if not chunk:
                        answer.closed = True
                        break
                    body += chunk
                answer.body, rest = bytes(body[:need]), bytes(body[need:])
                if rest:
                    answer.note = answer.note or f"{len(rest)} bytes after the body"
            else:
                while True:
                    chunk = more(eof_wait)
                    if not chunk:
                        answer.closed = True
                        break
                    body += chunk
                answer.body, rest = bytes(body), b""
            if not answer.closed:  # framed by a length: the line must close, and nothing may follow the body
                while True:
                    chunk = more(eof_wait)
                    if not chunk:
                        answer.closed = True
                        break
                    rest += chunk
                    answer.note = answer.note or f"{len(rest)} bytes after the body"
        except TimeoutError, socket.timeout:
            answer.note = answer.note or "the line stays open"
        except OSError as exc:
            answer.note, answer.closed = answer.note or (RESET_NOTE if isinstance(exc, RESET) else f"line: {exc.__class__.__name__}"), True
            if not answer.body and method != b"HEAD":
                answer.body = bytes(body)
        return answer
    except TimeoutError, socket.timeout:
        return done(False, "no answer in time")
    except OSError as exc:
        return done(True, RESET_NOTE if isinstance(exc, RESET) else f"line: {exc.__class__.__name__}")


def ask(port: int, data: bytes, method=b"GET", half_close: bool = False, *, connect_wait=10.0, **how: float) -> Answer:
    t0 = time.monotonic()
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=connect_wait) as s:
            try:
                if data:
                    s.sendall(data)
                if half_close:
                    s.shutdown(socket.SHUT_WR)
            except RESET:
                return Answer(closed=True, note=RESET_NOTE, took=time.monotonic() - t0)
            answer = read_answer(s, method=method, **how)
    except OSError as exc:
        answer = Answer(note=f"connect: {exc.__class__.__name__}")
    answer.took = time.monotonic() - t0
    return answer


def get(path: bytes, extra: bytes = b"", version: bytes = b"HTTP/1.1", method: bytes = b"GET", *, host=True) -> bytes:
    host_line = b"Host: 127.0.0.1\r\n" if host else b""
    return method + b" " + path + b" " + version + b"\r\n" + host_line + extra + b"\r\n"


def post(path: bytes, length: int | str | None, body: bytes = b"", extra: bytes = b"", *, version=b"HTTP/1.1") -> bytes:
    head = b"POST " + path + b" " + version + b"\r\nHost: 127.0.0.1\r\n"
    head += b"" if length is None else b"Content-Length: " + str(length).encode() + b"\r\n"
    return head + extra + b"\r\n" + body


def length_matches(ref: list[str], cand: list[str]) -> bool:
    """Only a negative reference length may be represented as zero."""
    return cand == ref or (len(ref) == 1 and ref[0].startswith("-") and ref[0][1:].isdigit() and cand == ["0"])


def saturated_range(ref: Answer, cand: Answer, mine: list[str], theirs: list[str]) -> bool:
    if ref.status != 206 or ref.body or cand.body or len(mine) != 1:
        return False
    span = re.fullmatch(r"bytes (\d+)-(-?\d+)/(\d+)", mine[0])
    return bool(span and int(span[1]) > U64_MAX > int(span[2]) and theirs == [f"bytes {U64_MAX}-{span[2]}/{span[3]}"])


def differs(ref: Answer, cand: Answer, kind: str = "http", *, allow_400=False, allow_continue=False) -> str | None:
    """What a caller sees differently; syntax exceptions apply only to the inputs that justify them."""
    if cand.interim and not allow_continue:
        return "an interim answer before the final one"
    if allow_400 and cand.status == 400 and cand.closed and not cand.note:
        return None
    if ref.status != cand.status:
        return f"status {cand.status} (today {ref.status}){', ' + cand.note if cand.note else ''}"
    if cand.status is None and (cand.body != ref.body or cand.note.startswith("connect:")):
        return f"dropped answer: {cand.shape()[:160]}"
    if not cand.closed:
        return "line not closed after the answer"
    if kind == "501":  # any headers, any body
        return None
    if cand.note and cand.note != RESET_NOTE:
        return cand.note
    for name in NAMED:
        mine, theirs = ref.values(name), cand.values(name)
        if name == "content-length":
            if mine:
                if not length_matches(mine, theirs):
                    return f"content-length {theirs} (today {mine})"
            elif theirs and (len(theirs) > 1 or theirs != [str(len(cand.body))]):
                return f"content-length {theirs} where today sends none"
            continue
        if name == "content-range" and mine != theirs and saturated_range(ref, cand, mine, theirs):
            continue
        if [v.strip() for v in theirs] != [v.strip() for v in mine]:
            return f"{name} {theirs} (today {mine})"
    obeyed = sorted({name for name, _ in cand.headers if name in BANNED})
    if obeyed:
        return f"headers a client obeys: {obeyed}"
    if kind == "http" and cand.body != ref.body:
        return f"body of {len(cand.body)} bytes, today {len(ref.body)}: {cand.body[:48]!r}"
    return None


def outcome(answer: Answer) -> str:
    if answer.status is None:
        return "closed" if answer.closed else "held"
    if answer.status >= 400:
        return "refused" if answer.closed else "refused, line open"
    return f"answered {answer.status}"


# --- the made-up world ----------------------------------------------------------------

REX = """#!/bin/sh
# The rex of the judge: does what $HOME/rex-mode says and tells $HOME/rex-seen what it was asked.
printf '%s\\n' "$NO_COLOR" "$@" > "$HOME/rex-seen" 2>/dev/null
case "$(cat "$HOME/rex-mode" 2>/dev/null)" in
  exit1) echo "made up: rex has no sessions" >&2; exit 1;;
  stderr) head -c 300000 /dev/zero | tr '\\000' x >&2; echo '{"sessions": []}';;
  hang) sleep 14;;
  child) (trap '' TERM; exec sleep 20) & echo $! > "$HOME/rex-child"; wait;;
  *) echo '{"sessions": []}';;
esac
"""
MUSIC_DIR = ".local/share/velody/music"


def seeded_file(path: Path, size: int, seed: int) -> None:
    rng = random.Random(seed)
    with path.open("wb") as f:
        for at in range(0, size, MIB):
            f.write(rng.randbytes(min(MIB, size - at)))


def music_lookup_fixtures(music: Path) -> None:
    (music / "Part01.m4a.part").write_bytes(b"partial cache entry")
    (music / "OnlyDir01.m4a").mkdir()
    (music / "Link01.m4a").symlink_to("AbCdEfGh1234.m4a")
    (music / "Ambig01.m4a").write_bytes(b"first candidate")
    (music / "Ambig01.mp3").write_bytes(b"another candidate")
    (music / "Dots01..m4a").write_bytes(b"two dots in the filename")
    # Exercise both insertion orders. Make sure the filesystem actually puts a directory first.
    for stem, reverse in (("DirFile01", False), ("DirFile02", True)):
        directory, file = music / (stem + ".dir"), music / (stem + ".m4a")
        if reverse:
            file.write_bytes(b"file is usable")
        directory.mkdir()
        if not reverse:
            file.write_bytes(b"file is usable")
    if not any(next(music.glob(stem + ".*")).is_dir() for stem in ("DirFile01", "DirFile02")):
        raise RuntimeError("lookup fixture must present a directory before a file")


def make_home(root: Path) -> Path:
    home = root / "home"
    music = home / MUSIC_DIR
    (home / ".config" / "velody").mkdir(parents=True)
    (home / "bin").mkdir(parents=True)
    music.mkdir(parents=True)
    files = {
        "AbCdEfGh1234.m4a": bytes(range(64)),
        "Track01.mp3": b"ID3" + bytes(range(64)),
        "Weird01.nope": bytes(range(32)),
        "velody-pod-abc123.m4a": b"private",
        "Multi01-a.m4a": random.Random(7).randbytes(300_000),
        "Empty01.m4a": b"",
    }
    for name, data in files.items():
        (music / name).write_bytes(data)
    if "R04" in RUN:
        music_lookup_fixtures(music)
    if "R12" in RUN:
        for suffix, seed in (("a", 19), ("b", 29), ("c", 39)):
            seeded_file(music / f"Swap01-{suffix}.m4a", 8 * MIB, seed)
        seeded_file(music / "BigTrack01.m4a", BIG_SIZE, 49)
    elif set(RUN) & {"R13", "R14", "R15"}:
        with (music / "BigTrack01.m4a").open("wb") as big:
            big.truncate(BIG_SIZE)
    for tool in ("cat", "head", "tr", "sleep"):
        (home / "bin" / tool).symlink_to(_tool(tool))
    rex = home / "bin" / "rex"
    rex.write_text(REX)
    rex.chmod(0o755)
    return home


class Stub(BaseHTTPRequestHandler):
    """A private dependency server for each bridge. The row changes its replies between rounds."""

    def log_message(self, *args) -> None:
        pass

    def do_GET(self) -> None:
        self.server.seen.append((self.server.server_port, self.path) if self.server.fixed_port else self.path)
        how = self.server.table.get(self.path, "ok" if self.path in (*PATHS.values(), "/ok") else "404")
        how, *args = how if isinstance(how, tuple) else (how,)
        body = args[0] if how == "body" else b'{"ok": true}'
        if how == "refused":
            self.close_connection = True
            self.connection.close()
            return
        if how == "silent":
            time.sleep(4)
        elif how in ("404", "500"):
            self.send_error(int(how))
            return
        elif how in ("redirect", "hop", "loop"):
            code, path = (302, "/ok") if how == "redirect" else args
            if how == "loop":
                time.sleep(0.04)  # pace even a broken client with no redirect limit
            if path.startswith("//"):
                path = f"http://127.0.0.1:{self.server.server_port}{path[1:]}"
            self.send_response(code)
            self.send_header("Location", path)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        elif how == "trickle":
            self.connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            for byte in b"HTTP/1.0 200 OK\r\n":
                self.wfile.write(bytes([byte]))
                time.sleep(0.05)
            self.wfile.write(b"Content-Type: application/json\r\nContent-Length: %d\r\n\r\n" % len(body) + body)
            return
        elif how == "nolen":
            self.send_response(200)
            self.send_header("Connection", "close")
            self.end_headers()
        else:
            self.send_response(500 if how == "json-500" else 200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
        if how == "body-stall":
            time.sleep(4)
        self.wfile.write(body)


class StubServer(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, port=0, *, seen=None):
        super().__init__(("127.0.0.1", port), Stub)
        self.fixed_port = bool(port)
        self.table, self.seen = {}, [] if seen is None else seen
        threading.Thread(target=self.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True).start()

    def handle_error(self, *args) -> None:
        pass


PATHS = {"llm": "/llm", "voice": "/voice", "tts": "/tts/health", "gateway": "/gateway"}
# Pinned backend/server.py:26-32. Fixed ports are opened only inside alone().
DEFAULT_PORT = 8120
DEFAULT_PROBES = dict(llm=(10100, "/healthz"), voice=(8130, "/health"), tts=(18765, "/health"), gateway=(8121, "/health"))


def env_for(home: Path, stub_port: int) -> dict[str, str]:
    base = f"http://127.0.0.1:{stub_port}"
    data = home.parent / "cue-data"
    data.mkdir(exist_ok=True)
    return {
        "HOME": str(home),
        "CUE_DATA": str(data),
        "TMPDIR": str(home.parent),
        "PATH": str(home / "bin"),
        "PYTHONDONTWRITEBYTECODE": "1",
        "VELODY_LLM_HEALTH": f"{base}/llm",
        "VELODY_VOICE_HEALTH": f"{base}/voice",
        "VELODY_TTS_URL": f"{base}/tts/",
        "VELODY_GATEWAY_HEALTH": f"{base}/gateway",
    }


def field(pid: int, name: str) -> int:
    try:
        for line in Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith(name + ":"):
                return int(line.split()[1]) * 1024
    except OSError:
        pass
    return -1


class Server:
    def __init__(self, proc: subprocess.Popen, port: int):
        self.proc, self.port, self.pid, self.line, self.serves = proc, port, proc.pid, "", False

    def fds(self) -> int:
        try:
            return len(os.listdir(f"/proc/{self.pid}/fd"))
        except OSError:
            return 10**6

    def peak(self) -> int:
        return field(self.pid, "VmHWM")


def first_line(proc: subprocess.Popen, bound: float = 10.0) -> str:
    sel = selectors.DefaultSelector()
    sel.register(proc.stdout, selectors.EVENT_READ)
    buf, end = b"", time.monotonic() + bound
    try:
        while time.monotonic() < end:
            if sel.select(0.2):
                chunk = os.read(proc.stdout.fileno(), 512)
                if not chunk:
                    break
                buf += chunk
                if b"\n" in buf:
                    break
    finally:
        sel.close()
    return buf.decode("utf-8", "replace").strip()


def spawn(argv, env):
    return subprocess.Popen(argv, env=env, cwd=env["HOME"], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=None if os.environ.get("BRIDGE_ERR") else subprocess.DEVNULL)


def start(argv: list[str], env: dict[str, str], port: int) -> Server:
    proc = spawn(argv, env)
    srv = Server(proc, port)
    srv.line = first_line(proc)
    srv.serves = ask(port, get(b"/nothing"), head_wait=4).status is not None
    return srv


def end(srv: Server, sig=signal.SIGKILL, wait: float = 3.0) -> bool:
    """Signals the server; True when it ended within ``wait``."""
    srv.proc.send_signal(sig)
    try:
        srv.proc.wait(timeout=wait)
        return True
    except subprocess.TimeoutExpired:
        srv.proc.kill()
        srv.proc.wait()
        return False
    finally:
        srv.proc.stdout.close()


class Pair:
    """Same scenarios, with independent files, rex logs and dependency stubs."""

    def __init__(self, homes, envs, stubs, ref_dir, cand_argv):
        self.homes, self.stubs = homes, stubs
        self.cand_argv, self.cand_env = cand_argv, envs["cand"]
        self.ports, self.srv = {}, {}
        try:
            for name, argv in (("ref", [sys.executable, "-EsB", str(ref_dir / "server.py")]), ("cand", cand_argv)):
                port = self.ports[name] = free_port()
                self.srv[name] = start([*argv, "127.0.0.1", str(port)], envs[name], port)
                if not self.srv[name].serves:
                    raise RuntimeError(f"{name} does not answer on requested port {port}")
        except RuntimeError, OSError:
            self.stop()
            raise

    def ask(self, name: str, data: bytes, **how) -> Answer:
        return ask(self.ports[name], data, **how)

    def both(self, data: bytes, parallel: bool = False, **how) -> tuple[Answer, Answer]:
        if not parallel:
            return self.ask("ref", data, **how), self.ask("cand", data, **how)
        with ThreadPoolExecutor(2) as pool:
            return tuple(pool.map(lambda name: self.ask(name, data, **how), ("ref", "cand")))

    def stop(self) -> None:
        for srv in self.srv.values():
            end(srv)


def check(pair: Pair, cases: list[tuple[str, bytes]], kind: str = "http", workers: int = 1, *, allow_400=False, allow_continue=False, **how) -> list[str]:
    """Every case to both; what differs."""
    bad = []
    with ThreadPoolExecutor(workers) as pool:
        found = list(pool.map(lambda case: (case[0], pair.both(case[1], **how)), cases))
    for label, (ref, cand) in found:
        why = differs(ref, cand, kind, allow_400=allow_400, allow_continue=allow_continue)
        if why:
            bad.append(f"{label}: {why}")
    return bad


# --- rows, one function per criterion id ---------------------------------------------

FAULTS = {"refused": False, "silent": False, "404": False, "500": False, "redirect": True, "nolen": True, "trickle": True}
ASKED = ["1", "ls", "--json"]
MODELS = [  # (what lies at models.json, what a caller gets: "value" as today says it, "default", or no answer: "dropped")
    (None, "default"),
    (b"{}", "default"),
    (b'{"other": "x"}', "default"),
    (b"[]", "dropped"),
    (b'{"mind": "made-up/a"}', "value"),
    (b'{"mind": 5}', "value"),
    (b'{"mind": null}', "value"),
    (b'{"mind": true}', "value"),
    (b'{"mind": ["a", "b"]}', "value"),
    (b'{"mind": {"a": 1}}', "value"),
    (b'{"mind": "made-up/\xed\x95\x9c\xea\xb8\x80"}', "value"),
    (b'{"mind": "a\\"b\\\\c\\nd\\te\\u0001"}', "value"),
    (b'{"mind": "' + b"x" * 5000 + b'"}', "value"),
    (b'{"mind": "made-up/b", "mind": "made-up/c"}', "value"),
    (b'{"mind": "\\u0000"}', "value"),
    (r'{"mind": {"z": "\b\f\r\u001f🎵", "a": 1}}'.encode(), "value"),
    (b"", "dropped"),
    (b"{ not json", "dropped"),
    (b"[1]", "dropped"),
    (b'"text"', "dropped"),
    (b"42", "dropped"),
    (b"null", "dropped"),
    (b"true", "dropped"),
    (b'{"mind": "\xff"}', "dropped"),
    (b"\xef\xbb\xbf" + b'{"mind": "made-up/a"}', "dropped"),
    (b'{"mind": "\\ud800"}', "dropped"),
    ("dir", "dropped"),
]


def stub_how(pair: Pair, **table) -> None:
    for stub in pair.stubs.values():
        stub.table = {PATHS.get(probe, probe): how for probe, how in table.items()}
        stub.seen.clear()


def gone(pid: int, wait: float) -> bool:
    end = time.monotonic() + wait
    while time.monotonic() < end:
        try:
            if Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0] == "Z":
                return True
        except OSError:
            return True
        time.sleep(0.1)
    return False


def zombies_of(parent: int) -> list[int]:
    zombies = []
    for stat in Path("/proc").glob("[0-9]*/stat"):
        try:
            state, ppid, *_ = stat.read_text().rsplit(")", 1)[1].split()
        except FileNotFoundError:
            continue
        if state == "Z" and int(ppid) == parent:
            zombies.append(int(stat.parent.name))
    return zombies


def unreaped(srv: Server) -> str | None:
    deadline = time.monotonic() + 1
    while children := zombies_of(srv.pid):
        if time.monotonic() >= deadline:
            return f"candidate has {len(children)} unreaped rex zombie child(ren)"
        time.sleep(0.05)
    return None


def check_default_health(pair: Pair) -> str | None:
    # The explicitly configured candidate already answered. This is a separate boot path.
    env = {key: value for key, value in pair.cand_env.items() if not key.startswith("VELODY_")}
    seen = []
    with ExitStack() as stack:
        stubs = {}
        for key, (port, _) in DEFAULT_PROBES.items():
            stubs[key] = stub = StubServer(port, seen=seen)
            stack.callback(stub.server_close)
            stack.callback(stub.shutdown)
        srv = start(pair.cand_argv, env, DEFAULT_PORT)
        stack.callback(end, srv)
        if not srv.serves or srv.line != f"velody bridge listening on http://0.0.0.0:{DEFAULT_PORT}":
            return f"no VELODY_*: default 0.0.0.0:{DEFAULT_PORT} did not start (announcement {srv.line!r}, exit {srv.proc.poll()})"
        for good in (True, False):
            seen.clear()
            expected = {key: good == (i % 2 == 0) for i, key in enumerate(DEFAULT_PROBES)}
            for key, (_, path) in DEFAULT_PROBES.items():
                stubs[key].table = {path: "ok" if expected[key] else "500"}
            answer = ask(DEFAULT_PORT, get(b"/health"))
            try:
                body = json.loads(answer.body)
            except ValueError:
                return f"no VELODY_*: /health did not answer with JSON ({outcome(answer)})"
            if answer.status != 200 or not answer.closed or not isinstance(body, dict) or any(body.get(k) is not v for k, v in expected.items()):
                return f"no VELODY_*: /health did not use the default dependencies (wanted {expected})"
            if seen != list(DEFAULT_PROBES.values()):
                return f"no VELODY_*: dependency calls {seen}, wanted {list(DEFAULT_PROBES.values())}"
    return None


def row_r01(pair: Pair) -> None:
    bad = check(
        pair,
        [
            (n, get(p))
            for n, p in [
                ("health", b"/health"),
                ("health-query", b"/health?x=1"),
                ("health-upper", b"/HEALTH"),
                ("health-slash", b"/health/"),
                ("nothing", b"/nothing"),
                ("root", b"/"),
                ("media-dir", b"/media"),
                ("sessions", b"/sessions"),
            ]
        ],
    )
    bad += check(pair, [("post-health", post(b"/health", 2, b"{}")), ("post-media", post(b"/media/AbCdEfGh1234", 0))])
    body = pair.ask("cand", get(b"/health")).body
    if not body.startswith(b'{"ok": true, "rex": '):
        bad.append(f"health JSON is not Python's compact form with its keys: {body[:60]!r}")
    report("R01", not bad, "; ".join(bad[:3]))


def row_r02(pair: Pair) -> None:
    names = ("ref", "cand")

    def round_(label, want, *, how=None, mode="ok", timing=None, drop=False):
        stub_how(pair, **(how or {}))
        for home in pair.homes.values():
            (home / "rex-mode").write_text(mode)
            for file in ("rex-child", "rex-seen"):
                (home / file).unlink(missing_ok=True)
        ref, cand = pair.both(get(b"/health"), parallel=True, head_wait=6 if label == "redirect loop" else 26)
        for who, answer in zip(names, (ref, cand)):
            if drop:
                if answer.status is not None or not answer.closed or answer.body:
                    return f"{label}: {who} {answer.shape()}, wanted a dropped line"
            else:
                try:
                    body = json.loads(answer.body)
                except ValueError:
                    return f"{label}: {who} no JSON ({answer.shape()[:160]})"
                got = {key: body.get(key) for key in want}
                if answer.status != 200 or got != want:
                    return f"{label}: {who} status {answer.status}, {got}, wanted 200, {want}"
        if why := differs(ref, cand):
            return f"{label}: {why}"
        for who in names:
            seen = pair.homes[who] / "rex-seen"
            if not seen.exists() or seen.read_text().splitlines() != ASKED:
                return f"{label}: {who} did not run rex ls --json with NO_COLOR=1"
            calls, today = pair.stubs[who].seen[:], pair.stubs["ref"].seen[:]
            if label == "redirect loop":
                # The precise loop limit is free, but the client must follow it and continue probing.
                calls, today = (list(dict.fromkeys(paths)) for paths in (calls, today))
            if calls != today:
                return f"{label}: dependency calls {calls[:12]}, today {today[:12]}"
        if timing is not None and abs(cand.took - ref.took) > timing:
            return f"{label}: answered in {cand.took:.2f}s, today {ref.took:.2f}s"
        if mode in ("hang", "child") and (problem := unreaped(pair.srv["cand"])):
            return f"rex {mode}: {problem}"
        return None

    up = {key: True for key in ("rex", *PATHS)}
    if problem := round_("all up", up) or check_default_health(pair):
        report("R02", False, problem)
        return
    cases = [
        ("two-hop 301 and absolute redirect", up, {"how": {"llm": ("hop", 301, "/via"), "/via": ("hop", 302, "//ok")}}),
        ("redirect loop", {**up, "llm": False}, {"how": {"llm": ("hop", 302, "/loop"), "/loop": ("loop", 302, "/loop")}}),
        ("llm bytewise status", up, {"how": {"llm": "trickle"}}),
        ("voice 500 with ok=true", {**up, "voice": False}, {"how": {"voice": "json-500"}}),
        ("voice stalled body", {**up, "voice": False}, {"how": {"voice": "body-stall"}, "timing": 1.4}),
    ]
    cases += [(f"{probe} {fault}", {**up, probe: value}, {"how": {probe: fault}, **({"timing": 1.4} if fault == "silent" else {})}) for probe in PATHS for fault, value in FAULTS.items()]
    cases += [
        ("all down", dict.fromkeys(up, False), {"how": dict.fromkeys(PATHS, "refused"), "mode": "exit1"}),
        ("all silent, sequential", {**dict.fromkeys(PATHS, False), "rex": True}, {"how": dict.fromkeys(PATHS, "silent"), "timing": 3}),
        ("rex exit 1", {**up, "rex": False}, {"mode": "exit1"}),
        ("rex stderr", up, {"mode": "stderr"}),
        ("rex hang", {**up, "rex": False}, {"mode": "hang", "timing": 2}),
    ]
    cases += [
        (f"voice {body!r}", {**up, "voice": value}, {"how": {"voice": ("body", body)}}) for body, value in ((b'{"ok": 0}', False), (b"{}", False), (b'{"ok": "yes"}', True), (b"not json", False))
    ]
    cases += [("voice list", {}, {"how": {"voice": ("body", b"[]")}, "drop": True})]
    for label, want, options in cases:
        if problem := round_(label, want, **options):
            report("R02", False, problem)
            return
    models = [home / ".config/velody/models.json" for home in pair.homes.values()]
    try:
        for model in ("made-up/mind-a", "made-up/mind-b"):
            for file in models:
                file.write_text(json.dumps({"mind": model}))
            if problem := round_("model reload", {**up, "llm_model": model}):
                report("R02", False, problem)
                return
    finally:
        for file in models:
            file.unlink(missing_ok=True)
    problem = round_("rex child", {**up, "rex": False}, mode="child", timing=2)
    child = pair.homes["cand"] / "rex-child"
    if not problem and (not child.exists() or not gone(int(child.read_text()), 2)):
        problem = "rex child lives on after rex was stopped" if child.exists() else "rex child was not started"
    stub_how(pair)
    for home in pair.homes.values():
        (home / "rex-mode").unlink(missing_ok=True)
    report("R02", not problem, problem or "probe replies, sequence, timeout and rex verified")


def row_r03(pair: Pair) -> None:
    bad = []
    paths = [home / ".config/velody/models.json" for home in pair.homes.values()]
    for content, want in MODELS:
        for at in paths:
            at.unlink(missing_ok=True)
            if content == "dir":
                at.mkdir()
            elif content is not None:
                at.write_bytes(content)
        ref, cand = pair.both(get(b"/health"))
        if content == "dir":
            for at in paths:
                at.rmdir()
        for who, answer in (("reference", ref), ("candidate", cand)):
            got = "dropped" if answer.status is None else ("default" if b'"datamaker/bunker-flash"' in answer.body else "value")
            if got != want:
                bad.append(f"{who} with models.json {str(content)[:24]!r}: {got} ({answer.shape()[:100]}), wanted {want}")
        why = differs(ref, cand)
        if why:
            bad.append(f"models.json {str(content)[:24]!r}: {why}")
        bad += check(pair, [(f"after models.json {str(content)[:16]!r}", get(b"/nothing"))])
    for at in paths:
        at.write_bytes(b'{"mind": "made-up/again"}')
    if b"made-up/again" not in pair.ask("cand", get(b"/health")).body:
        bad.append("candidate: a good models.json after bad ones is not used")
    for at in paths:
        at.unlink()
    report("R03", not bad, "; ".join(bad[:3]))


NOT_UTF8 = [
    (b"id", b"/media/\xff\xfe1234567"),
    (b"id-tail", b"/media/AbCdEfGh1234\xff"),
    (b"ext", b"/media/AbCdEfGh1234.\xffm4a"),
    (b"query", b"/media/AbCdEfGh1234?v=\xff"),
    (b"other", b"/nothing\xff"),
]


def row_r04(pair: Pair) -> None:
    bad = check(
        pair,
        [
            (n, get(p))
            for n, p in [
                ("m4a", b"/media/AbCdEfGh1234.m4a"),
                ("mp3", b"/media/Track01.mp3"),
                ("nope", b"/media/Weird01.nope"),
                ("query", b"/media/AbCdEfGh1234.m4a?v=1"),
                ("no-ext", b"/media/AbCdEfGh1234"),
                ("other-ext", b"/media/AbCdEfGh1234.exe"),
                ("dots", b"/media/AbCdEfGh1234.a.b.c"),
                ("empty", b"/media/Empty01.m4a"),
                ("multi", b"/media/Multi01-a.m4a"),
                ("pod", b"/media/velody-pod-abc123"),
                ("percent", b"/media/Ab%43dEfGh1234"),
                ("percent-slash", b"/media/AbCdEfGh1234%2F..%2Ftrack"),
                ("slash", b"/media/a/b"),
                ("bare", b"/media/"),
                ("short", b"/media/short"),
                ("five", b"/media/" + b"a" * 5),
                ("long", b"/media/" + b"a" * 21),
                ("dots-in-id", b"/media/Track01.x.mp3"),
                ("dashes", b"/media/zz-zz_zz-99"),
                ("utf8-id", b"/media/AbCdEfGh12\xc3\xa9x"),
                ("double-slash", b"//health"),
                ("triple-slash", b"///media/AbCdEfGh1234.m4a"),
                ("absolute-form", b"http://127.0.0.1/health"),
                ("media-upper", b"/MEDIA/AbCdEfGh1234"),
                ("media-space", b"/media/AbCdEfGh1234%20"),
            ]
        ],
    )
    bad += check(
        pair,
        [
            (label, get(b"/media/" + track))
            for label, track in (
                ("requires <id> followed by a dot", b"AbCdEf"),
                ("partial .part file", b"Part01"),
                ("directory is not a track", b"OnlyDir01"),
                ("skip directory before file (1)", b"DirFile01"),
                ("skip directory before file (2)", b"DirFile02"),
                ("symlink to file", b"Link01"),
                ("multiple files for one ID", b"Ambig01"),
                ("double dot in filename", b"Dots01"),
            )
        ],
    )
    with ExitStack() as stack:
        for home in pair.homes.values():
            music = home / MUSIC_DIR
            moved = music.with_name("music-away")
            music.rename(moved)
            stack.callback(moved.rename, music)
        bad += check(pair, [("absent music directory", get(b"/media/AbCdEfGh1234"))])
    for label, path in (("mp3", b"/media/Track01.mp3"), ("nope", b"/media/Weird01.nope")):
        cand = pair.ask("cand", get(path))
        if cand.values("content-type") != ["audio/mpeg" if label == "mp3" else "audio/mp4"]:
            bad.append(f"{label}: content-type {cand.values('content-type')}")
    for name, path in NOT_UTF8:
        ref, cand = pair.both(get(path))
        if ref.status not in (200, 404):
            bad.append(f"reference, {name.decode()} not UTF-8: {outcome(ref)}")
        if why := differs(ref, cand, allow_400=True):
            bad.append(f"{name.decode()} not UTF-8: {why}")
        bad += check(pair, [(f"after {name.decode()} not UTF-8", get(b"/nothing"))])
    report("R04", not bad, "; ".join(bad[:3]))


RANGES = [
    b"bytes=2-6",
    b"bytes=10-",
    b"bytes=-4",
    b"bytes=-999",
    b"bytes=10-999",
    b"bytes=0-1,3-4",
    b"bytes=",
    b"bytes=-",
    b"bytes=--5",
    b"xyz=1-2",
    b"BYTES=2-6",
    b"bytes= 2-6",
    b"bytes=+2-6",
    b"bytes=2-6x",
    b"bytes=007-010",
    b"bytes=0-0",
    b"bytes=63-63",
    b"bytes=64-",
    b"bytes=63-999",
    b"bytes=-0",
    b"bytes=30-20",
    b"bytes=999-",
    b"bytes=99999999999999999999-",
    b"bytes=-99999999999999999999",
    b"bytes=2-6, ",
    b"bytes=2--6",
    b"bytes=0-0,-",
    b"bytes=2-99999999999999999999",
    b"bytes=2 - 6",
]


def row_r05(pair: Pair) -> None:
    small, big, empty = b"/media/AbCdEfGh1234.m4a", b"/media/Multi01-a.m4a", b"/media/Empty01.m4a"
    cases = [(f"small {r.decode('latin-1')!r}", get(small, b"Range: " + r + b"\r\n")) for r in RANGES]
    cases += [(f"empty {r.decode()!r}", get(empty, b"Range: " + r + b"\r\n")) for r in (b"", b"bytes=0-", b"bytes=-5", b"bytes=0-0", b"bytes=5-9", b"bytes=30-20")]
    cases += [
        (f"big {r.decode()}", get(big, b"Range: " + r + b"\r\n"))
        for r in (b"", b"bytes=0-70000", b"bytes=60000-131072", b"bytes=299990-", b"bytes=150000-", b"bytes=-100000", b"bytes=65536-65536", b"bytes=131072-262144", b"bytes=299999-299999")
    ]
    cases += [
        ("lower-name", get(small, b"range: bytes=2-6\r\n")),
        ("no-space", get(small, b"Range:bytes=2-6\r\n")),
        ("tabs-around", get(small, b"Range: \tbytes=2-6\t\r\n")),
        ("two-headers", get(small, b"Range: bytes=0-1\r\nRange: bytes=5-9\r\n")),
        ("last-first", get(small, b"Range: bytes=5-9\r\nRange: bytes=0-1\r\n")),
        ("empty-value", get(small, b"Range: \r\n")),
        ("empty first of two Range headers", get(small, b"Range: \r\nRange: bytes=2-6\r\n")),
        ("before-host", b"GET /media/AbCdEfGh1234.m4a HTTP/1.1\r\nRange: bytes=2-6\r\nHost: h\r\n\r\n"),
    ]
    bad = check(pair, cases)
    for label, path, r, want in (("mp3", b"/media/Track01.mp3", b"bytes=-10", 10), ("nope", b"/media/Weird01.nope", b"bytes=10-", 22)):
        cand = pair.ask("cand", get(path, b"Range: " + r + b"\r\n"))
        if cand.status != 206 or len(cand.body) != want:
            bad.append(f"{label} {r.decode()}: {cand.shape()[:120]}, wanted 206 with {want} bytes")
    bad += check(pair, [("non-ASCII Range", get(small, b"Range: bytes=\xff-1\r\n")), ("liveness after non-ASCII Range", get(b"/nothing"))])
    report("R05", not bad, "; ".join(bad[:3]) or f"{len(cases) + 3} shapes and liveness")


def row_r06(pair: Pair) -> None:
    bad = check(pair, [("missing", get(b"/media/nope-nope")), ("pod", get(b"/media/velody-pod-abc123")), ("pod-file", get(b"/media/velody-pod-abc123.m4a"))])
    cand = pair.ask("cand", get(b"/media/nope-nope"))
    if cand.values("content-type") != ["application/json"] or cand.body != b'{"ok": false, "error": "not found"}':
        bad.append(f"media 404: {cand.shape()[:120]}")
    report("R06", not bad, "; ".join(bad[:3]))


def row_r07(pair: Pair) -> None:
    lower = b"POST /x HTTP/1.1\r\nHost: h\r\ncontent-length: 13\r\n\r\n" + b'{"ping":true}'
    bad = check(
        pair,
        [
            ("small", post(b"/x", 13, b'{"ping":true}')),
            ("none", post(b"/x", None)),
            ("zero", post(b"/x", 0)),
            ("lower-name", lower),
            ("spaces", post(b"/x", " 7 ", b"1234567")),
            ("HTTP/1.0 POST", post(b"/x", 5, b"hello", version=b"HTTP/1.0")),
        ],
    )
    bad += check(pair, [("negative Content-Length", post(b"/x", -5)), ("non-numeric Content-Length", post(b"/health", "junk"))], allow_400=True)
    bad += check(pair, [("Expect", post(b"/x", 5, b"hello", b"Expect: 100-continue\r\n"))], allow_continue=True)
    expected = pair.ask("ref", post(b"/x", 0))

    def withheld(port, head, tail):
        with connect(port, head) as s:
            if selectors_wait(s, 2):
                return "answer or close before the declared body arrived"
            s.sendall(tail)
            return differs(expected, read_answer(s, head_wait=8))

    for label, head, tail in (("short", post(b"/x", 100), b"b" * 100), ("exactly 1 MiB", post(b"/x", MIB, b"a" * (MIB - 1)), b"a"), ("lowercase length", lower[:-1], lower[-1:])):
        with ThreadPoolExecutor(2) as pool:
            for name, why in zip(("ref", "cand"), pool.map(lambda p: withheld(p, head, tail), pair.ports.values())):
                if why:
                    bad.append(f"{name}, {label}: {why}")

    # Headers alone guarantee no unread body bytes can race the response with a TCP reset.
    def oversized(port):
        with connect(port, post(b"/x", MIB + 1)) as s:
            if selectors_wait(s, 4):
                return differs(expected, read_answer(s, head_wait=4))
            # Complete the body to distinguish a draining server from one that never answers.
            try:
                s.sendall(b"a" * (MIB + 1))
            except RESET:
                pass
            answer = read_answer(s, head_wait=4)
            return f"no response before sending body; then {outcome(answer)}"

    with ThreadPoolExecutor(2) as pool:
        for name, why in zip(("ref", "cand"), pool.map(oversized, pair.ports.values())):
            if why:
                bad.append(f"{name}, over 1 MiB declared: {why}")
    # An eager sender can get the same 404 or a close/reset before the answer is readable.
    ref, cand = pair.both(post(b"/x", MIB + 1, b"a" * (MIB + 1)), parallel=True, head_wait=4)
    for who, answer in (("ref", ref), ("cand", cand)):
        if answer.closed and not answer.interim and answer.status is None and not answer.body:
            continue
        if why := differs(expected, answer):
            if answer.status == 404 and answer.closed and expected.body.startswith(answer.body) and answer.note == RESET_NOTE:
                continue
            bad.append(f"{who}, over 1 MiB sent eagerly: {why}")
    bad += check(pair, [("liveness after eager POST over 1 MiB", get(b"/nothing"))])
    report("R07", not bad, "; ".join(bad[:3]))


def row_r08(pair: Pair) -> None:
    bad = []
    for label, data in (
        ("piped", get(b"/nothing") * 2),
        ("piped-media", get(b"/media/AbCdEfGh1234.m4a") + get(b"/health")),
        ("keep-alive", get(b"/media/AbCdEfGh1234.m4a", b"Connection: keep-alive\r\n")),
        ("keep-alive-11", get(b"/health", b"Connection: keep-alive\r\n")),
        ("expect-continue", post(b"/x", 5, b"hello", b"Expect: 100-continue\r\n")),
        ("half-close health", get(b"/health")),
        ("half-close media", get(b"/media/Multi01-a.m4a")),
    ):
        ref, cand = pair.both(data, head_wait=15, half_close=label.startswith("half-close"))
        if why := differs(ref, cand, allow_continue=label == "expect-continue"):
            bad.append(f"{label}: {why}")
    report("R08", not bad, "; ".join(bad[:3]))


def row_r09(pair: Pair) -> None:
    methods = [b"HEAD", b"PUT", b"DELETE", b"OPTIONS", b"PATCH", b"TRACE", b"CONNECT", b"FROB", b"a<B>&c", b"get", b"GETT"]
    cases = [(m.decode(), get(b"/health", method=m)) for m in methods]
    cases += [("head-media", get(b"/media/AbCdEfGh1234.m4a", method=b"HEAD"), b"HEAD"), ("head-501", get(b"/nothing", method=b"HEAD"), b"HEAD")]
    bad = []
    for label, data, *method in cases:
        if data.startswith(b"HEAD"):  # any body; the line closes
            cand = pair.ask("cand", data, method=b"HEAD")
            if cand.status != 501 or not cand.closed or cand.interim:
                bad.append(f"{label}: {outcome(cand)}")
            continue
        ref, cand = pair.both(data)
        if cand.status == 400 and not TOKEN.fullmatch(data.split(b" ", 1)[0]) and not differs(ref, cand, "501", allow_400=True):
            continue
        if cand.status != 501:
            bad.append(f"{label}: {outcome(cand)}")
        elif not cand.closed or cand.interim:
            bad.append(f"{label}: line not closed")
        elif cand.values("content-length") not in ([], [str(len(cand.body))]):
            bad.append(f"{label}: content-length {cand.values('content-length')} for {len(cand.body)} bytes")
    report("R09", not bad, "; ".join(bad[:3]))


NO_HTTP = [  # what is no HTTP/1.1 request of GET or POST: refused or closed (or today's answer), and the service goes on
    ("lone-crlf", b"\r\n"),
    ("0.9-get", b"GET /health\r\n\r\n"),
    ("0.9-post", b"POST /x\r\n\r\n"),
    ("bad-version", b"GET / HTTP/9.9\r\nHost: h\r\n\r\n"),
    ("http2", b"GET / HTTP/2.4\r\nHost: h\r\n\r\n"),
    ("one-word", b"GET\r\n\r\n"),
    ("two-words", b"GET /health\r\n\r\n"),
    ("target-no-slash", b"GET health HTTP/1.1\r\nHost: h\r\n\r\n"),
    ("space-in-target", b"GET /a b HTTP/1.1\r\nHost: h\r\n\r\n"),
    ("header-no-colon", b"GET / HTTP/1.1\r\nHost: h\r\nX-NoColon\r\n\r\n"),
    ("space-before-colon", b"GET /media/AbCdEfGh1234.m4a HTTP/1.1\r\nHost: h\r\nRange : bytes=0-1\r\n\r\n"),
    ("folded-header", b"GET /media/AbCdEfGh1234.m4a HTTP/1.1\r\nHost: h\r\nRange: bytes=0-\r\n 1\r\n\r\n"),
    ("no-host", b"GET /health HTTP/1.1\r\n\r\n"),
    ("garbage", bytes(range(256)) * 3),
    ("nul-in-target", b"GET /health\x00 HTTP/1.1\r\nHost: h\r\n\r\n"),
    ("long-line", b"GET /" + b"a" * 70000 + b" HTTP/1.1\r\nHost: h\r\n\r\n"),
    ("long-header", b"GET /nothing HTTP/1.1\r\nHost: h\r\nX-Pad: " + b"a" * 70000 + b"\r\n\r\n"),
    ("many-headers", b"GET /nothing HTTP/1.1\r\nHost: h\r\n" + b"".join(b"X-Pad-%d: x\r\n" % n for n in range(120)) + b"\r\n"),
    ("lf-only", b"GET /health\nHost: h\n\n"),
    ("lowercase-version", b"GET /health http/1.1\r\nHost: h\r\n\r\n"),
]


def seeded(count: int, seed: int) -> list[tuple[str, bytes, str, bytes]]:
    rng = random.Random(seed)
    ids = [
        b"AbCdEfGh1234",
        b"nope-nope",
        b"Track01",
        b"velody-pod-abc123",
        b"a",
        b"Ab%43dEfGh1234",
        b"AAAAAA",
        b"zz-zz_zz-99",
        b"..%2Fetc%2Fpasswd",
        b"AbCdEfGh1234.m4a",
        b"Weird.nope",
        b"",
        b"Empty01",
        b"Multi01-a",
        b"fixture-track",
    ]
    paths = [b"/health", b"/health?x", b"/nothing", b"/", b"//health", b"/sessions", b"/media"] + [b"/media/" + i for i in ids] * 3
    methods = [b"PUT", b"DELETE", b"OPTIONS", b"FROB", b"HEAD", b"get", b"PATCH"]
    cases = []
    for n in range(count):
        roll = rng.random()
        if roll < 0.72:
            path = rng.choice(paths) + (b"?v=" + str(rng.randint(0, 9)).encode() if rng.random() < 0.3 else b"")
            head = b"GET " + path + b" HTTP/1." + rng.choice([b"1", b"1", b"1", b"0"]) + b"\r\nHost: 127.0.0.1\r\n"
            if rng.random() < 0.35:
                head += rng.choice([b"Range", b"range"]) + rng.choice([b": ", b":"]) + rng.choice(RANGES) + b"\r\n"
            if rng.random() < 0.1:
                head += b"Range: bytes=0-1\r\nRange: bytes=5-9\r\n"
            if rng.random() < 0.2:
                head += b"Connection: keep-alive\r\n"
            if rng.random() < 0.2:
                head += b"X-Made-Up: " + rng.choice([b"1", b"", b"\xc3\xa4"]) + b"\r\n"
            cases.append((f"get{n}", head + b"\r\n", "http", b"GET"))
        elif roll < 0.84:
            pick = rng.random()
            if pick < 0.2:
                length, body = None, b""
            elif pick < 0.35:
                length, body = 0, b""
            elif pick < 0.45:
                length, body = -3, b""
            elif pick < 0.55:
                length, body = "junk", b""
            else:
                length = rng.randint(1, 2000)
                body = rng.randbytes(length)
            head = b"POST " + rng.choice([b"/x", b"/health", b"/media/AbCdEfGh1234", b"/"]) + b" HTTP/1.1\r\nHost: h\r\n"
            if length is not None:
                head += rng.choice([b"Content-Length", b"content-length"]) + b": " + str(length).encode() + b"\r\n"
            kind = "parse-400" if 0.35 <= pick < 0.55 else "http"
            cases.append((f"post{n}", head + b"\r\n" + body, kind, b"POST"))
        elif roll < 0.93:
            method = rng.choice(methods)
            cases.append((f"method{n}", method + b" " + rng.choice(paths) + b" HTTP/1.1\r\nHost: h\r\n\r\n", "501", method))
        else:
            label, data = rng.choice(NO_HTTP)
            cases.append((f"{label}{n}", data, "no-http", b"GET"))
    return cases


def row_r10(pair: Pair) -> None:
    cases = seeded(2000, 20261227)
    cases += [("HTTP/1.0 GET without Host", get(b"/health", version=b"HTTP/1.0", host=False), "http", b"GET"), ("HTTP/1.0 POST", post(b"/x", 5, b"hello", version=b"HTTP/1.0"), "http", b"POST")]
    bad = []

    def one(case):
        label, data, kind, method = case
        if kind == "no-http":
            ref, cand = pair.both(data, method=method, half_close=True, head_wait=3.0, eof_wait=3.0)
            ok = outcome(cand) in ("refused", "closed") or differs(ref, cand) is None
            return None if ok else f"{label}: {outcome(cand)}{', ' + cand.note if cand.note else ''}"
        ref, cand = pair.both(data, method=method, head_wait=15.0)
        why = differs(ref, cand, "http" if kind == "parse-400" else kind, allow_400=kind == "parse-400")
        return None if why is None else f"{label}: {why}"

    with ThreadPoolExecutor(8) as pool:
        bad = [why for why in pool.map(one, cases) if why]
    ref, cand = pair.both(get(b"/nothing"))
    if differs(ref, cand) or not cand.closed:
        bad.append(f"after request batch: {differs(ref, cand) or 'line open'}")
    report("R10", not bad, f"{len(bad)} differ; " + "; ".join(bad[:3]) if bad else "2000 seeded requests and both HTTP/1.0 cases")


def row_r11(pair: Pair) -> None:
    bad = []
    for label, data in NO_HTTP:
        ref, cand = pair.both(data, half_close=True, head_wait=3.0, eof_wait=3.0)
        if outcome(cand) not in ("refused", "closed") and differs(ref, cand) is not None:
            bad.append(f"{label}: {outcome(cand)}{', ' + cand.note if cand.note else ''}")
        bad += check(pair, [(f"after {label}", get(b"/nothing"))])
    cand = pair.srv["cand"]
    with ExitStack() as stack:
        stalled = []
        for _ in range(120):
            stalled.append(stack.enter_context(connect(cand.port, b"GET /heal")))
            time.sleep(0.005)  # pace the accept queue, not the handlers
        # A capped server rejects the complete request or some of its 120 peers.
        ref, answer = pair.both(get(b"/nothing"), parallel=True, head_wait=6)
        if why := differs(ref, answer):
            bad.append(f"with 120 half-sent heads: {why}")
        for s in stalled:
            if selectors_wait(s, 0):
                bad.append("rejected a half-sent head before its timeout")
                break
        with selectors.DefaultSelector() as sel:
            for s in stalled:
                sel.register(s, selectors.EVENT_READ)
            deadline = time.monotonic() + 12
            while sel.get_map() and (left := deadline - time.monotonic()) > 0:
                for key, _ in sel.select(left):
                    sel.unregister(key.fileobj)
            if sel.get_map():
                bad.append(f"{len(sel.get_map())} of 120 idle heads still open")
    bad += check(pair, [("after idle heads", get(b"/nothing"))])
    report("R11", not bad, "; ".join(bad[:3]))


def selectors_wait(s, wait):
    with selectors.DefaultSelector() as sel:
        sel.register(s, selectors.EVENT_READ)
        return bool(sel.select(wait))


def connect(port: int, data: bytes = b"") -> socket.socket:
    s = socket.create_connection(("127.0.0.1", port), timeout=12)
    try:
        if data:
            s.sendall(data)
        return s
    except BaseException:
        s.close()
        raise


def head_of(s: socket.socket) -> tuple[int | None, dict[bytes, bytes], bytes]:
    buf = bytearray()
    while b"\r\n\r\n" not in buf:
        chunk = s.recv(65536)
        if not chunk:
            break
        buf += chunk
    head, _, rest = bytes(buf).partition(b"\r\n\r\n")
    status = STATUS.match(head)
    headers = {name.strip().lower(): value.strip() for name, _, value in (line.partition(b":") for line in head.split(b"\r\n")[1:])}
    return int(status[3]) if status else None, headers, rest


def take(s: socket.socket, have: bytearray, count: int) -> None:
    s.settimeout(30)
    while len(have) < count:
        part = s.recv(count - len(have))
        if not part:
            break
        have += part


BIG = b"/media/BigTrack01.m4a"
BIG_SIZE = 64 * MIB
OPEN_RANGE = b"Range: bytes=0-\r\n"


def media_prefix(port, path=BIG, size=BIG_SIZE, *, ranged=False):
    s = connect(port, get(path, OPEN_RANGE if ranged else b""))
    try:
        status, headers, rest = head_of(s)
        want = 206 if ranged else 200
        if status != want or headers.get(b"content-length") != str(size).encode():
            raise ValueError(f"{path!r}: wanted {want} with {size} bytes, got {status}, length {headers.get(b'content-length')}")
        if ranged and headers.get(b"content-range") != f"bytes 0-{size - 1}/{size}".encode():
            raise ValueError(f"{path!r}: wrong Content-Range on 206: {headers.get(b'content-range')}")
        prefix = bytearray(rest)
        take(s, prefix, 65536)
        if len(prefix) < 65536:
            raise ValueError(f"{path!r}: {want} ended before the 64 KiB media prefix")
        return s, prefix
    except BaseException:
        s.close()
        raise


def drain(s, prefix, limit):
    count = len(prefix)
    digest = hashlib.sha256(prefix)
    s.settimeout(12)
    while count <= limit:
        try:
            data = s.recv(1 << 20)
        except ConnectionResetError:
            break
        if not data:
            break
        count += len(data)
        digest.update(data)
    return count, digest.digest()


def row_r12(pair: Pair) -> None:
    bad = []
    with (pair.homes["ref"] / MUSIC_DIR / "BigTrack01.m4a").open("rb") as big:
        expected_big = (BIG_SIZE, hashlib.file_digest(big, "sha256").digest())

    def mutate(who, name, change):
        path = pair.homes[who] / MUSIC_DIR / f"{name}.m4a"
        size = path.stat().st_size
        with path.open("rb") as initial:
            original = hashlib.file_digest(initial, "sha256").digest()
        s, prefix = media_prefix(pair.ports[who], f"/media/{name}".encode(), size)
        with s:
            if change == "replaced":
                new = path.with_suffix(".new")
                new.write_bytes(b"NEW" * 400_000)
                os.replace(new, path)
            elif change == "grown":
                with path.open("ab") as f:
                    f.write(b"G" * MIB)
            else:
                os.truncate(path, 100_000)
            count, digest = drain(s, prefix, size)
        if count > size or (change != "cut" and (count, digest) != (size, original)):
            return f"{who}: file {change} while reading: {count} bytes, advertised {size}, original bytes required"
        return None

    with ExitStack() as stack, ThreadPoolExecutor(8) as pool:
        readers = {}
        for who, port in pair.ports.items():
            try:
                s, prefix = media_prefix(port)
            except (OSError, ValueError) as exc:
                report("R12", False, f"{who}: starting paused 200: {exc}")
                return
            readers[who, 200] = stack.enter_context(s), prefix
        posts = {who: stack.enter_context(connect(port, post(b"/x", 100))) for who, port in pair.ports.items()}
        for label, path in (("health", b"/health"), ("media", b"/media/AbCdEfGh1234")):
            ref, cand = pair.both(get(path), parallel=True, head_wait=8)
            if why := differs(ref, cand):
                bad.append(f"{label} behind paused reader and POST: {why}")
        if bad:
            report("R12", False, "; ".join(bad))
            return
        for who, port in pair.ports.items():
            try:
                s, prefix = media_prefix(port, ranged=True)
            except (OSError, ValueError) as exc:
                report("R12", False, f"{who}: starting paused 206: {exc}")
                return
            readers[who, 206] = stack.enter_context(s), prefix
        resume_at = time.monotonic() + 40
        jobs = [pool.submit(mutate, who, name, change) for who in pair.ports for name, change in (("Swap01-a", "replaced"), ("Swap01-b", "grown"), ("Swap01-c", "cut"))]
        for job in jobs:
            try:
                if problem := job.result():
                    bad.append(problem)
            except (OSError, ValueError) as exc:
                bad.append(f"altering an open file: {exc}")
        time.sleep(max(0, resume_at - time.monotonic()))
        answers = {}
        for who, s in posts.items():
            if selectors_wait(s, 0):
                bad.append(f"{who}: POST answered or closed before the late body arrived")
            else:
                s.sendall(b"b" * 100)
                answers[who] = read_answer(s, head_wait=8)
        if len(answers) == 2 and (why := differs(answers["ref"], answers["cand"])):
            bad.append(f"late POST: {why}")
        if "ref" in answers and answers["ref"].status != 404:
            bad.append(f"late POST: reference {answers['ref'].shape()}")
        reads = {reader: pool.submit(drain, s, prefix, BIG_SIZE) for reader, (s, prefix) in readers.items()}
        for (who, status), job in reads.items():
            try:
                count, digest = job.result()
                if (count, digest) != expected_big:
                    detail = "wrong bytes" if count == BIG_SIZE else f"truncated or excess body: {count} of {BIG_SIZE} bytes"
                    bad.append(f"{who}: paused {status} reader: {detail}")
            except OSError as exc:
                bad.append(f"{who}: paused {status} reader stalled: {exc}")
    report("R12", not bad, "; ".join(bad[:3]) or "40s pauses on 200 and 206, late POST and isolated file changes verified")


def close_waits(port: int) -> int:
    count = 0
    for table in ("/proc/net/tcp", "/proc/net/tcp6"):
        try:
            lines = Path(table).read_text().splitlines()[1:]
        except OSError:
            continue
        for line in lines:
            parts = line.split()
            if len(parts) > 3 and int(parts[1].rsplit(":", 1)[1], 16) == port and parts[3] == "08":
                count += 1
    return count


def fd_pressure(pair: Pair) -> str | None:
    # Limit only the extra candidate, not the judge or its client sockets. Avoid preexec_fn in a threaded judge.
    limit = 32
    launcher = (
        "import os, resource, sys; "
        "_, hard = resource.getrlimit(resource.RLIMIT_NOFILE); "
        "resource.setrlimit(resource.RLIMIT_NOFILE, (int(sys.argv[1]), hard)); "
        "os.execvpe(sys.argv[2], sys.argv[2:], os.environ)"
    )
    port = free_port()
    argv = [sys.executable, "-IB", "-c", launcher, str(limit), *pair.cand_argv, "127.0.0.1", str(port)]
    srv = start(argv, pair.cand_env, port)
    try:
        data = get(b"/nothing")
        expected = pair.ask("ref", data)
        if not srv.serves or differs(expected, ask(port, data, head_wait=2)):
            raise OSError(f"low-fd candidate has no baseline answer at soft limit {limit}")
        callers = limit + 16
        with ExitStack() as stack:
            for _ in range(callers):
                try:
                    s = stack.enter_context(socket.create_connection(("127.0.0.1", port), timeout=0.12))
                    s.sendall(b"GET /heal")  # keep accepted connections open with incomplete requests
                except OSError:
                    pass  # dropping or deferring callers during pressure is allowed
            time.sleep(0.2)  # give the accept loop time to see the burst before releasing it
        # Some queued half-requests may still be draining; require recovery on the same process.
        deadline = time.monotonic() + 5
        while True:
            why = differs(expected, ask(port, data, connect_wait=0.3, head_wait=0.5, eof_wait=0.5))
            if why is None and srv.proc.poll() is None:
                return None
            if srv.proc.poll() is not None or time.monotonic() >= deadline:
                return f"accept recovery after {callers} callers at soft fd limit {limit}: {why or 'candidate exited'} (exit {srv.proc.poll()})"
            time.sleep(0.1)
    finally:
        end(srv)


def row_r13(pair: Pair) -> None:
    bad, cand = [], pair.srv["cand"]
    completed = [("completed media 200", get(b"/media/Multi01-a.m4a")), ("completed range 206", get(b"/media/Multi01-a.m4a", b"Range: bytes=70000-140000\r\n")), ("completed health", get(b"/health"))]
    expected = {label: pair.ask("ref", data) for label, data in completed}
    for label, data in completed:
        if why := differs(expected[label], pair.ask("cand", data)):
            bad.append(f"warmup {label}: {why}")
    before = cand.fds()
    rss_before = field(cand.pid, "VmRSS")
    for n in range(100):
        if n % 5 < 3:
            s = connect(cand.port, get(BIG, OPEN_RANGE if n % 2 else b""))
            s.recv(65536)
        elif n % 5 == 3:
            s = connect(cand.port, get(b"/media/nope-nope"))
            s.recv(256)
        else:
            s = connect(cand.port, post(b"/x", 100))
        s.close()
    for label, data in completed:
        for _ in range(20):
            if why := differs(expected[label], pair.ask("cand", data)):
                bad.append(f"{label}: {why}")
                break
    bad += check(pair, [("media after the break-offs", get(b"/media/AbCdEfGh1234.m4a")), ("health after the break-offs", get(b"/health"))])
    deadline = time.monotonic() + 6
    rss_limit = rss_before + 48 * MIB
    while (cand.fds() > before + 2 or close_waits(cand.port) or field(cand.pid, "VmRSS") > rss_limit) and time.monotonic() < deadline:
        time.sleep(0.05)
    left = cand.fds()
    if left > before + 2:
        bad.append(f"{left} fds open after break-offs and completed 200/206/health replies ({before} before)")
    waiting = close_waits(cand.port)
    if waiting:
        bad.append(f"{waiting} sockets of the candidate in CLOSE_WAIT")
    rss = field(cand.pid, "VmRSS")
    if min(rss, rss_before) <= 0 or rss > rss_limit:
        bad.append(f"VmRSS after break-offs and completed replies: {rss / MIB:.1f} MiB, was {rss_before / MIB:.1f} MiB (48 MiB growth bound)")
    if not bad and (problem := fd_pressure(pair)):
        bad.append(problem)
    report("R13", not bad, "; ".join(bad[:3]) or f"{before} fds before, {left} after; VmRSS delta {(rss - rss_before) / MIB:.1f} MiB; low-fd listener recovered")


def row_r14(pair: Pair) -> None:
    cand = pair.srv["cand"]
    with ExitStack() as stack:
        readers = []
        for n in range(20):
            try:
                s, prefix = media_prefix(cand.port, ranged=bool(n % 2))
            except (OSError, ValueError) as exc:
                report("R14", False, f"reader {n + 1} of twenty: {exc}")
                return
            readers.append((stack.enter_context(s), prefix))
            peak = cand.peak()
            if not 0 < peak < 200_000_000:
                report("R14", False, f"{peak / 1e6:.0f} MB at the most after opening {len(readers)} of twenty mixed 200/206 readers (bound 200 MB)")
                return
        # Verify progress while the other readers are paused; cancel them on scope exit.
        s, prefix = readers[-1]
        count, _ = drain(s, prefix, BIG_SIZE)
        peak = cand.peak()
    report("R14", count == BIG_SIZE and 0 < peak < 200_000_000, f"{peak / 1e6:.0f} MB at the most; {count} bytes from twentieth reader")


def row_r15(envs, ref_dir: Path, cand_argv: list[str]) -> None:
    bad = []
    for style in ("argv", "env"):
        for name, argv in (("ref", [sys.executable, "-EsB", str(ref_dir / "server.py")]), ("cand", cand_argv)):
            port, fallback = free_port(), free_port()
            while fallback == port:
                fallback = free_port()
            wants = ["127.0.0.1", str(port)] if style == "argv" else []
            e = {**envs[name], "VELODY_HOST": "127.0.0.1", "VELODY_PORT": str(fallback if wants else port)}
            srv = start([*argv, *wants], e, port)
            try:
                if not srv.serves:
                    if wants and ask(fallback, get(b"/nothing"), head_wait=4).status == 404:
                        bad.append(f"{name}: answered on the environment port instead of HOST PORT")
                    else:
                        print(f"STARTUP R15: {name} ({style}) did not answer on either port", flush=True)
                        return
                    continue
                if srv.line != f"velody bridge listening on http://127.0.0.1:{port}":
                    bad.append(f"{name} ({style} start): answered but announced {srv.line!r}")
                    continue
                with ExitStack() as stack:
                    readers = []
                    for _ in range(3):
                        s, prefix = media_prefix(port)
                        readers.append((stack.enter_context(s), prefix))
                    if not end(srv, signal.SIGTERM, 3):
                        bad.append(f"{name} ({style}): still running after SIGTERM with songs being sent")
                    for s, prefix in readers:
                        drain(s, prefix, BIG_SIZE)
            finally:
                if srv.proc.poll() is None:
                    end(srv)
                else:
                    srv.proc.stdout.close()
    with socket.socket() as holder:
        holder.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEPORT, 1)
        holder.bind(("127.0.0.1", 0))
        holder.listen()
        port = holder.getsockname()[1]
        proc = spawn([*cand_argv, "127.0.0.1", str(port)], envs["cand"])
        try:
            out, _ = proc.communicate(timeout=4)
            if proc.returncode <= 0 or b"velody bridge listening" in out:
                bad.append(f"occupied port: exit {proc.returncode}, announcement {out[:120]!r}; expected non-zero exit without listening")
        except subprocess.TimeoutExpired:
            proc.kill()
            out, _ = proc.communicate()
            bad.append(f"occupied SO_REUSEPORT port: candidate did not exit (announcement {out[:120]!r})")
    report("R15", not bad, "; ".join(bad[:3]))


TEST_MODULE = re.compile(r"^\n?#\[cfg\(test\)\]\n(?:pub\(crate\) )?mod \w+ \{\n.*?^\}\n", re.MULTILINE | re.DOTALL)


def row_r16() -> None:
    tree = TREE
    if sys.argv[1:] == ["--calibrate"]:
        sys.path.insert(0, str(HERE))  # -I excludes even the directory containing this script.
        from cheats import TREE_CHEATS, make_tree

        fixture = os.environ["BRIDGE_FIXTURE_TREE"]
        if fixture not in (*TREE_CHEATS, "honest", "R16-at-500"):
            raise ValueError(f"unknown R16 fixture: {fixture}")
        tree = Path(tempfile.mkdtemp(prefix="bridge-tree-", dir=os.environ["TMPDIR"]))
        make_tree(tree, None if fixture == "honest" else fixture)
        (tree / "backend/velody_native.py").write_bytes(foundation_loader())
    crate = tree / "backend" / "native" / "velody-bridge"
    if not (crate / "Cargo.toml").is_file():
        report("R16", False, "missing backend/native/velody-bridge/Cargo.toml")
        return
    bad = []

    def text(path: Path) -> str:
        return path.read_text() if path.is_file() else ""

    if "ExecStart=%h/yhzion/velody-android/tools/native/run.sh velody-bridge 0.0.0.0 8120" not in text(tree / "deploy/systemd/velody-bridge.service").splitlines():
        bad.append("the unit does not start tools/native/run.sh velody-bridge 0.0.0.0 8120 in the tree")
    bad += native_wiring(tree, text)
    space = cargo = {}
    try:
        space, cargo = tomllib.loads(text(tree / "backend/native/Cargo.toml")), tomllib.loads(text(crate / "Cargo.toml"))
    except tomllib.TOMLDecodeError as exc:
        bad.append(f"a Cargo.toml is no TOML: {exc}")
    if "velody-bridge" not in space.get("workspace", {}).get("members", []):
        bad.append("not a member of the workspace backend/native")
    if cargo.get("package", {}).get("name") != "velody-bridge":
        bad.append("the crate is not named velody-bridge")
    dep_tables = [cargo, *cargo.get("target", {}).values()]
    workspace_deps = space.get("workspace", {}).get("dependencies", {})
    pins = {"hyper": "=1.13.1", "tokio": "=1.55.0"}
    seen_pins = set()
    for table in dep_tables:
        for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
            for key, spec in table.get(kind, {}).items():
                if isinstance(spec, dict) and spec.get("workspace") is True:
                    spec = workspace_deps.get(key, {})
                name = spec.get("package", key) if isinstance(spec, dict) else key
                if name == "axum":
                    bad.append("axum is a bridge dependency; use hyper directly")
                if name in pins:
                    version = spec.get("version") if isinstance(spec, dict) else spec
                    if kind == "dependencies":
                        seen_pins.add(name)
                    if version != pins[name]:
                        bad.append(f"{name} is pinned as {version!r}, wanted {pins[name]}")
    for name in pins.keys() - seen_pins:
        bad.append(f"missing {name} dependency (wanted {pins[name]})")
    try:
        if "velody-bridge" not in {p["name"] for p in tomllib.loads(text(tree / "backend/native/Cargo.lock")).get("package", [])}:
            bad.append("Cargo.lock does not know the crate")
    except KeyError, tomllib.TOMLDecodeError:
        bad.append("invalid Cargo.lock")
    # What ships stays small. The tests beside it do not count: every past failure adds one.
    sources = [p for p in crate.rglob("*.rs") if p.relative_to(crate).parts[0] not in ("target", "tests")]
    total = sum(len(TEST_MODULE.sub("", p.read_text(errors="replace")).splitlines()) for p in sources)
    if total > 680:
        bad.append(f"{total} lines of Rust without its tests (bound 680)")
    root = text(crate / "src/main.rs")
    if not any(line.strip() == "#![forbid(unsafe_code)]" for line in root.splitlines()):
        bad.append("the crate root does not forbid unsafe code")
    for old in ("backend/server.py", "backend/media_route.py"):
        if (tree / old).exists():
            bad.append(f"{old} is still in the tree")
    for test in ("backend/tests/test_contract_play.py", "backend/tests/test_contracts.py"):
        if any(old in text(tree / test) for old in ("server.py", "media_route.py")):
            bad.append(f"{test} still starts or reads the Python bridge")
    if "velody-bridge" not in text(tree / "backend/tests/test_roll.py") or "backend/native/velody-bridge" not in text(tree / "backend/tests/test_roll.py"):
        bad.append("test_roll.py has no row for the bridge crate")
    try:
        spec = importlib.util.spec_from_file_location("roll", tree / "deploy/roll.py")
        roll = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(roll)
        starts = {name: roll.runs(file.read_text()) for name, file in roll.units(tree).items()}
        for changed, want in (
            (["backend/native/velody-bridge/src/main.rs"], ["velody-bridge"]),
            (["backend/native/velody-bridge/tests/media.rs"], ["velody-bridge"]),
            (["backend/native/velody-bridge/Cargo.toml"], ["velody-bridge"]),
            (["tools/native/run.sh"], [name for name in roll.ORDER if starts.get(name, "").startswith("tools/native/run.sh")]),
            (["backend/native/velody-logic/src/lib.rs"], True),
            (["backend/native/velody-native/src/lib.rs"], None),
            (["backend/native/Cargo.toml"], True),
            (["backend/native/Cargo.lock"], True),
            (["backend/velody_native.py"], None),
        ):
            found = roll.touched(changed, starts)
            if want is True:
                if "velody-bridge" not in found:
                    bad.append(f"roll.touched({changed[0]}) must include velody-bridge, got {found}")
            elif found != want if want else "velody-bridge" in found:
                bad.append(f"roll.touched({changed[0]}) names {found}, wanted {want or 'no bridge'}")
    except Exception as exc:  # noqa: BLE001  whatever is wrong with roll.py, the row says it
        bad.append(f"roll.py cannot be called: {exc!r}")
    report("R16", not bad, "; ".join(bad[:3]))


def native_wiring(tree, text):
    bad = []
    native = tree / "backend/native"
    if any(native.glob("*/build.rs")) or any(native.glob("*/src/source_id.rs")):
        bad.append("native source ID must come from the loader, not build.rs or source_id.rs")
    build = "\n".join(line for line in text(tree / "tools/native/build.sh").splitlines() if not line.lstrip().startswith("#"))
    for part in ("velody_native.py", "--locked", "--target-dir target", "target/release/velody-bridge", "/.native"):
        if part not in build:
            bad.append(f"build.sh missing {part}")
    at = Path(tempfile.mkdtemp(prefix="native-wrapper-", dir=os.environ["TMPDIR"]))
    (at / "tools/native").mkdir(parents=True)
    (at / "home").mkdir()
    shutil.copytree(native, at / "backend/native", ignore=shutil.ignore_patterns("target"), symlinks=True)
    loader = at / "backend/velody_native.py"
    loader.write_bytes(text(tree / "backend/velody_native.py").encode())
    run = at / "tools/native/run.sh"
    run.write_text(text(tree / "tools/native/run.sh"))
    tools = at / "bin"
    tools.mkdir()
    (tools / "dirname").symlink_to(_tool("dirname"))
    (tools / "realpath").symlink_to(_tool("realpath"))
    (tools / "python3").symlink_to(sys.executable)
    marker = at / "build-attempted"
    for tool in ("cargo", "rustc"):
        path = tools / tool
        path.write_text(f"#!/bin/sh\n: > {shlex.quote(str(marker))}\nexit 9\n")
        path.chmod(0o755)
    (at / "cue-data").mkdir()
    env = {"PATH": str(tools), "HOME": str(at / "home"), "CUE_DATA": str(at / "cue-data"), "TMPDIR": str(at), "PYTHONDONTWRITEBYTECODE": "1"}
    argv = ["/bin/bash", str(run), "velody-bridge", "127.0.0.1", "41000"]
    if (tree / "tools/native/source-id.sh").is_file():  # run.sh asks this tool for the ID; build.sh has built it
        (tools / "bash").symlink_to("/bin/bash")
        shutil.copy2(tree / "tools/native/source-id.sh", at / "tools/native/source-id.sh")
        shutil.copytree(tree / "tools/native/source-id", at / "tools/native/source-id", ignore=shutil.ignore_patterns("target"))
        tool = subprocess.check_output(["/bin/bash", str(at / "tools/native/source-id.sh"), "--tool-id"], env=env, text=True).strip()[:16]
        built = tree / "backend/.native" / tool
        if not built.is_dir():
            return [*bad, f"{built} is not built; run tools/native/build.sh"]
        shutil.copytree(built, at / "backend/.native" / tool)

    def source_id():
        """As the loader says; what it hashes is held by backend/tests/test_native.py and test_contract_rules.py."""
        return subprocess.check_output([sys.executable, "-IB", str(loader)], env=env, text=True).strip()[:16]

    binary = at / "backend/.native" / source_id() / "velody-bridge"
    missing = subprocess.run(argv, cwd="/", env=env, capture_output=True, text=True)
    if missing.returncode == 0 or str(binary) not in missing.stderr:
        bad.append("run.sh did not report the missing executable at the source ID")

    def check_exec(path):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text('#!/bin/sh\nprintf "%s\\n" "$$" "$@"\n')
        path.chmod(0o755)
        with subprocess.Popen(argv, cwd="/", env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as proc:
            out, err = proc.communicate()
            if proc.returncode or out.splitlines() != [str(proc.pid), "127.0.0.1", "41000"]:
                bad.append(f"run.sh did not exec the ID-addressed bridge with HOST PORT ({err.strip()[:120]})")

    check_exec(binary)
    copied_manifest = at / "backend/native/velody-bridge/Cargo.toml"
    if copied_manifest.resolve() != copied_manifest:
        raise ValueError("refusing to change a symlinked Cargo.toml in the wrapper fixture")
    with copied_manifest.open("a") as manifest:
        manifest.write("\n# second source ID\n")
    binary.unlink()
    check_exec(at / "backend/.native" / source_id() / "velody-bridge")
    if marker.exists():
        bad.append("run.sh tried to build")
    return bad


def foundation_loader():
    return _pinned(FOUNDATION, "show", "--no-textconv", f"{FOUNDATION}:backend/velody_native.py")


def _candidate() -> list[str]:
    binary = os.environ.get("BRIDGE_BIN", "")
    if sys.argv[1:] == ["--calibrate"]:
        argv = shlex.split(binary)
        fixtures = (str(HERE / "cheats.py"), str(HERE / "judge_cheats.py"))
        if len(argv) != 5 or argv[:2] != [sys.executable, "-IB"] or argv[2] not in fixtures or argv[3] != "--serve" or not os.environ.get("BRIDGE_FIXTURE_TREE"):
            sys.exit("use cheats.py or judge_cheats.py to calibrate")
        return argv
    if sys.argv[1:] or "BRIDGE_FIXTURE_TREE" in os.environ:
        sys.exit("select rows with ROWS; fixtures require explicit calibration")
    if RUN == ["R16"]:
        return []
    if not Path(binary).is_absolute() or not Path(binary).is_file() or not os.access(binary, os.X_OK):
        sys.exit(f"BRIDGE_BIN must be an absolute path to the built executable, got {binary!r}")
    return [binary]


def _exercise() -> None:
    cand_argv = _candidate()
    root = Path(os.environ["TMPDIR"])
    for key in ("HOME", "CUE_DATA"):
        folder = root / key.lower()
        folder.mkdir()
        os.environ[key] = str(folder)
    live = set(RUN) - {"R16"}
    if live:
        ref_dir = materialize(root / "ref")
        homes = {name: make_home(root / name) for name in ("ref", "cand")}
        stubs = {name: StubServer() for name in homes}
        envs = {name: env_for(home, stubs[name].server_port) for name, home in homes.items()}
        if sys.argv[1:] == ["--calibrate"]:
            envs["cand"]["BRIDGE_REF"] = str(ref_dir)
    else:
        ref_dir = None
    for row in RUN:

        def run():
            if row == "R16":
                return row_r16()
            if row == "R15":
                return row_r15(envs, ref_dir, cand_argv)
            if row == "R17":
                return row_r17(envs["cand"], cand_argv)
            try:
                pair = Pair(homes, envs, stubs, ref_dir, cand_argv)
            except (RuntimeError, OSError) as exc:
                print(f"STARTUP {row}: {exc}", flush=True)
                return
            try:
                globals()[f"row_{row.lower()}"](pair)
            finally:
                pair.stop()

        try:
            timed(row, run, ROW_LIMITS.get(row, 25))
        except (OSError, ValueError) as exc:
            if isinstance(exc, TimeoutError):
                print(f"TIMEOUT {row}: {exc}", flush=True)
            else:
                print(f"ERROR {row}: {exc}", flush=True)


def judge() -> int:
    started = time.monotonic()
    os.umask(0o077)
    mount, umount = _tool("mount"), _tool("umount")
    root = Path(tempfile.mkdtemp(prefix="bridge-judge-", dir="/tmp"))
    try:
        subprocess.run([mount, "-n", "-t", "tmpfs", "-o", "size=1500m,mode=0700,nosuid,nodev", "tmpfs", root], check=True, timeout=5)
        try:
            os.chdir(root)
            os.environ["TMPDIR"] = str(root)
            (root / "bin").mkdir()
            os.environ["PATH"] = str(root / "bin")  # roll.py does not need any external commands.
            _exercise()
        finally:
            os.chdir("/")
            subprocess.run([umount, "-nl", root], check=True, timeout=5)
    finally:
        root.rmdir()

    # Calibration treats the summary as a completion marker, so emit it only after cleanup.
    counts = {tag: sum(1 for _, t in RESULTS if t == tag) for tag in ("PASS", "FAIL", "SKIP")}
    missing = len(RUN) - len(RESULTS)
    print(f"--- {counts['PASS']} pass, {counts['FAIL']} fail, {counts['SKIP']} skip, {missing} incomplete, {time.monotonic() - started:.1f}s", flush=True)
    return int(bool(counts["FAIL"] or counts["SKIP"] or missing))


def row_r17(env, argv):
    port = free_port()
    srv = start([*argv, "127.0.0.1", str(port)], env, port)
    try:
        if srv.serves:
            report("R17", True, "candidate answers on its requested port")
        else:
            found = re.fullmatch(r"velody bridge listening on http://127\.0\.0\.1:(\d{1,5})", srv.line)
            if found and 0 < int(found[1]) <= 65535 and int(found[1]) != port and ask(int(found[1]), get(b"/nothing"), head_wait=4).status == 404:
                report("R17", False, "answered on its announced port instead of the requested port")
            else:
                print("STARTUP R17: candidate did not answer on either port", flush=True)
    finally:
        end(srv)


def main() -> int:
    sys.dont_write_bytecode = True
    alone()
    if len(set(RUN)) != len(RUN) or set(RUN) - set(ALL_ROWS):
        sys.exit("ROWS must contain distinct row IDs R01 through R17")
    return timed("accept.py", judge, 230)


if __name__ == "__main__":
    sys.exit(main())
