#!/usr/bin/env python3
"""Black-box judge of the queue's HTTP interface.

    QUEUE_BIN=<velody-queue> STORE_DRIVE=<store-drive> python3 interface.py [row name ...]

Each row starts the built service on a free loopback port, speaks signed HTTP to it, and checks the file by a
second connection. States only a run can reach are built by store-drive before the service starts.
Each row uses a fresh folder, token and HOME; `systemctl` and `systemd-run` are refused and noted.
"""

import atexit
import concurrent.futures
import gzip
import hashlib
import hmac
import importlib.util
import json
import os
import re
import secrets
import select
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
from contextlib import ExitStack, closing, nullcontext
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import urlsplit, parse_qs

HERE = Path(__file__).resolve().parent
CONTRACTS = HERE.parents[2] / "contracts"
MATRIX = json.load(open(HERE / "store_matrix.json"))
ACTIVE = tuple(MATRIX["states"]["active"])
TERMINAL = tuple(MATRIX["states"]["terminal"])
SERVICE = shlex.split(os.environ["QUEUE_BIN"]) if os.environ.get("QUEUE_BIN") else []
DRIVE = shlex.split(os.environ["STORE_DRIVE"]) if os.environ.get("STORE_DRIVE") else []
ROW_LIMIT = 150  # seconds a row may take; beyond that it is a failure of the row
CURRENT = threading.local()
_INTERRUPTED = 0
PILL = {"queued": "wait", "retry_wait": "wait", "starting": "run", "running": "run", "cancelling": "run", "awaiting_user": "ask", "uncertain": "ask"}
ID = re.compile(r"^q-[0-9a-f]{32}$")
HASH = hashlib.sha256(b'{"made": "up"}\n').hexdigest()
PAYLOAD2 = b'{"second": "made up"}\n'
HASH2 = hashlib.sha256(PAYLOAD2).hexdigest()
RESULT = {"id": "velody-pod-" + "0" * 32, "title": "Made up", "artist": "made up", "duration_ms": 12345, "topics": ["made up"]}
INSPECT = {
    "id",
    "seq",
    "order_no",
    "kind",
    "state",
    "title",
    "device",
    "strict",
    "revision",
    "gpu",
    "request",
    "attempts",
    "effects",
    "resolve_effect",
    "result",
    "result_text",
    "result_state",
    "last_code",
    "never_ran",
    "admitted_at",
    "ended_at",
    "told_at",
    "retry_of",
    "replaced_by",
}
SUMMARY = {"id", "seq", "order_no", "kind", "state", "title", "device", "strict", "s"}
ROWS = {}
PORTS, PORT_LOCK = set(), threading.Lock()  # do not reuse a reserved port in a concurrent row
LIVE_PORTS = {8100, 8101, 8103, 8120, 8121, 8122, 8130, 8131, 8189}


class Fail(Exception):
    pass


def ok(cond, msg):
    CURRENT.n = getattr(CURRENT, "n", 0) + 1
    if not cond:
        raise Fail(msg)


def free_port():
    while True:
        with PORT_LOCK, socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
            if port not in LIVE_PORTS and port not in PORTS:
                PORTS.add(port)
                return port


class _RowRun:
    """Owned outside the row thread so even an unfinished constructor can be cleaned up."""

    def __init__(self, name):
        self.name = name
        self.lock = threading.Lock()
        self.closed = False
        self.benches = []
        self.room = None
        self.worker = None

    def require_open(self):
        if self.closed or _INTERRUPTED:
            raise Fail("row stopped")

    def cleanup(self):
        # Close the launch gate before taking stock. Kill before joining: the row may be
        # blocked reading a door's pipe or waiting for a checker that never returned.
        with self.lock:
            self.closed = True
        problems = []
        for b in self.benches:
            for proc in b.children:
                try:
                    b.reap(proc)
                except (OSError, subprocess.TimeoutExpired) as e:
                    problems.append(f"{b.row}: cannot reap child {proc.pid}: {e}")
        if self.worker is not None and self.worker.is_alive():
            self.worker.join(5)
            if self.worker.is_alive():
                problems.append(f"{self.name}: row thread still running")
        if not problems:
            for b in self.benches:
                if isinstance(b, Bench) and hasattr(b, "sdlog") and b.systemd_calls():
                    problems.append(f"{b.row}: attempted to call the real manager (refused)")
                for proc in b.children:
                    for pipe in (proc.stdin, proc.stdout):
                        if pipe is not None and not pipe.closed:
                            try:
                                pipe.close()
                            except OSError as e:
                                problems.append(f"{b.row}: closing pipe: {e}")
            self.benches.clear()
        if self.room is not None:
            try:
                shutil.rmtree(self.room)
            except FileNotFoundError:
                self.room = None
            except OSError as e:
                problems.append(f"{self.room}: {e}")
            else:
                self.room = None
        return problems


def wrappers(bin, logpath):
    """PATH of the service: `systemctl` and `systemd-run` refuse (exit 1) and note every call."""
    for name in ("systemctl", "systemd-run"):
        p = os.path.join(bin, name)
        with open(p, "w") as f:
            f.write(f'#!/bin/sh\necho "{name} $*" >> {shlex.quote(logpath)}\necho "{name} is refused in this judge: no job is started here" >&2\nexit 1\n')
        os.chmod(p, 0o755)


class Reader:
    """A second connection reading the file beside the service (WAL lets it)."""

    def __init__(self, home):
        self.con = sqlite3.connect(f"file:{os.path.join(home, 'queue.db')}?mode=ro", uri=True, timeout=10, isolation_level=None, check_same_thread=False)
        self.con.row_factory = sqlite3.Row
        if hasattr(CURRENT, "resources"):
            CURRENT.resources.callback(self.close)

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

    def meta(self, key):
        return self.value("SELECT value FROM meta WHERE key=?", (key,))

    def whole(self):
        """Everything the file holds, table by table; two reads equal when nothing was written."""
        out = {"user_version": self.value("PRAGMA user_version")}
        for t in ("meta", "jobs", "order_keys", "attempts", "effects", "slots", "news", "stray_limits", "sqlite_sequence"):
            out[t] = self.rows(f"SELECT * FROM {t} ORDER BY 1, 2")
        return json.dumps(out, sort_keys=True, default=str)

    def close(self):
        self.con.close()


class Bench:
    def __init__(self, row):
        self.row = row
        self.run = CURRENT.run
        self.children = []
        with self.run.lock:
            self.run.require_open()
            self.dir = os.path.join(self.run.room, row)
            self.run.benches.append(self)
        self.home, self.hm, self.xdg, self.bin = (os.path.join(self.dir, n) for n in ("queue", "home", "run", "bin"))
        for p in (self.home, self.hm, self.xdg, self.bin, os.path.join(self.hm, ".config", "velody")):
            os.makedirs(p, mode=0o700, exist_ok=True)
        self.token = ("made-up-" + secrets.token_hex(16)).encode()
        self.tokf = os.path.join(self.hm, ".config", "velody", "gateway.token")
        with open(self.tokf, "wb") as f:
            f.write(self.token)
        self.prefix = "vqt-" + secrets.token_hex(4)  # short: the runtime path must stay under 108 bytes
        self.port = free_port()
        self.runtime = os.path.join(self.xdg, "velody-queue-test-" + self.prefix)
        self.priv = "zk" + secrets.token_hex(5)  # the private marker of this row
        self.sdlog = os.path.join(self.dir, "systemd.log")
        wrappers(self.bin, self.sdlog)

    def env(self, *, service=False):
        # run.py supplies an allowlist, not the host's tool search path. Never add
        # a fallback (or an empty component, which would put the cwd on PATH).
        path = os.environ.get("PATH", "").split(os.pathsep)
        env = {"HOME": self.hm, "XDG_RUNTIME_DIR": self.xdg, "PATH": os.pathsep.join([self.bin, *filter(None, path)])}
        if service:
            env.update(
                {
                    "VELODY_QUEUE_HOME": self.home,
                    "VELODY_QUEUE_PORT": str(self.port),
                    "VELODY_GATEWAY_TOKEN_FILE": self.tokf,
                    "VELODY_QUEUE_UNIT_PREFIX": self.prefix,
                }
            )
        return env

    def spawn(self, args, *, service=False, cwd=None, **io):
        with self.run.lock:
            self.run.require_open()
            proc = subprocess.Popen(args, cwd=cwd or self.dir, env=self.env(service=service), start_new_session=True, **io)
            self.children.append(proc)
            return proc

    def reap(self, proc):
        # Serialize every poll/wait with every signal. A concurrent wait must not
        # release the child's PID between Popen's liveness check and its signal.
        with self.run.lock:
            if proc.poll() is None:
                proc.kill()
            proc.wait(timeout=5)

    def wait(self, proc, timeout):
        # Do not hold the lock while waiting for a voluntary exit: the watchdog
        # must be able to stop the child even during a long contract check.
        end = time.monotonic() + timeout
        while True:
            with self.run.lock:
                if (rc := proc.poll()) is not None:
                    return rc
            left = end - time.monotonic()
            if left <= 0:
                raise subprocess.TimeoutExpired(proc.args, timeout)
            time.sleep(min(left, 0.01))

    def log(self):
        try:
            return open(os.path.join(self.dir, "service.log"), errors="replace").read()
        except OSError:
            return ""

    def systemd_calls(self):
        try:
            return [l for l in open(self.sdlog, errors="replace").read().splitlines() if l.strip()]
        except OSError:
            return []


class Client:
    """The judge's own signed HTTP/1.1 client; answers end at their framing, not necessarily at EOF."""

    def __init__(self, port, token):
        self.port, self.token = port, token
        self.key = hmac.new(token.strip(), b"velody-queue-key-v1", hashlib.sha256).digest()
        self.home = None
        self.markers = {token.decode()}

    def sign(self, method, target, body, t, nonce):
        text = "\n".join(["velody-queue-request-v1", method, target, t, nonce, hashlib.sha256(body).hexdigest()])
        return hmac.new(self.key, text.encode(), hashlib.sha256).hexdigest()

    def proof(self, nonce):
        return hmac.new(self.key, ("velody-queue-answer-v1\n" + nonce).encode(), hashlib.sha256).hexdigest()

    def head(self, method, target, body, nonce=None, t=None, sign=True, host=None, extra=None, cl=None, omit=(), chunked=False, case=None, close=True):
        nonce = nonce or secrets.token_hex(16)
        send_time = sign or t is not None
        t = t if t is not None else str(int(time.time()))
        names = (lambda k: k.upper()) if case == "upper" else (lambda k: "-".join(p.capitalize() for p in k.split("-"))) if case == "title" else (lambda k: k)
        lines = [f"{method} {target} HTTP/1.1"]
        if "host" not in omit:
            lines.append(f"Host: {host or f'127.0.0.1:{self.port}'}")
        if send_time and "time" not in omit:
            lines.append(f"X-Velody-Time: {t}")
        if "nonce" not in omit:
            lines.append(f"X-Velody-Nonce: {nonce}")
        if "auth" not in omit:
            sig = self.sign(method, target, body, t, nonce) if sign else "0" * 64
            lines.append(f"Authorization: Velody-Queue {sig}")
        if chunked:
            lines.append("Transfer-Encoding: chunked")
        else:
            lines.append(f"Content-Length: {len(body) if cl is None else cl}")
        lines.append("Connection: " + ("close" if close else "keep-alive"))
        for k, v in (extra or {}).items():
            lines.append(f"{k}: {v}")
        return ("\r\n".join((lambda name, rest: name + ": " + rest)(names(l.split(": ", 1)[0]), l.split(": ", 1)[1]) if ": " in l else l for l in lines) + "\r\n\r\n").encode(), nonce

    def raw(self, method, target, body=b"", timeout=10, cut=False, head_only=False, rewrite=None, sock=None, **kw):
        """The answer as (status, headers{lower: [values]}, body, nonce, head bytes); status None: no answer."""
        if cut:
            kw["cl"] = kw.get("cl", len(body)) + 3  # the frame promises three bytes more than come
        chunked = kw.pop("chunked", False)
        kw.setdefault("close", True)
        head, nonce = self.head(method, target, body, chunked=chunked, **kw)
        if rewrite:
            head, body = rewrite(head, body)
        try:
            with nullcontext(sock) if sock is not None else socket.create_connection(("127.0.0.1", self.port), timeout=timeout) as s:
                s.settimeout(timeout)
                try:
                    if chunked:
                        s.sendall(head)
                        for i in range(0, len(body), 7000):
                            piece = body[i : i + 7000]
                            s.sendall(f"{len(piece):x}\r\n".encode() + piece + b"\r\n")
                        s.sendall(b"0\r\n\r\n")
                    else:
                        s.sendall(head + body)
                    if cut:
                        s.shutdown(socket.SHUT_WR)
                except OSError:
                    pass  # an early limit refusal may already be on the wire
                reply = receive_head(s, timeout)
                if reply is None:
                    return None, {}, b"", nonce, b""
                status, headers, rest, raw = reply
                if head_only:
                    self.check_proof(status, headers, nonce, status not in (401, 408, 413))
                    return status, headers, rest, nonce, raw
                data = receive_body(s, headers, rest, timeout)
                self.check_answer(status, headers, data, nonce, target, kw.get("sign", True), raw, body, kw.get("extra"))
                return status, headers, data, nonce, raw
        except ConnectionRefusedError, ConnectionResetError, BrokenPipeError:
            return None, {}, b"", nonce, b""

    def check_proof(self, status, headers, nonce, accepted):
        proofs = headers.get("x-velody-proof", [])
        if accepted:
            ok(len(proofs) == 1 and proofs[0].isascii() and hmac.compare_digest(proofs[0], self.proof(nonce)), f"{status}: missing, duplicate or wrong proof")
        else:
            ok(not proofs, f"{status}: proof on a request refused before authentication")

    def check_answer(self, status, headers, data, nonce, target, signed=True, raw=b"", request=b"", extra=None):
        media_type(headers, "application/json")
        obj = json_object(data)
        code = obj.get("error")
        # An unreadable frame, timeout or size limit precedes authentication. A
        # well-framed bad JSON document, bad Host, Origin and degraded do not.
        accepted = signed and status not in (401, 408, 413) and not (status == 400 and code == "bad_request")
        self.check_proof(status, headers, nonce, accepted)
        if not signed:
            ok(status in (401, 403, 413), f"unsigned request reached the operation: {status}")
        if status < 400:
            ok(status in (200, 201) and "error" not in obj, f"unexpected success status or body: {status}")
            return
        ok(code in ERRORS.get(status, ()), f"{status}: wrong error code {code!r}")
        message = obj.get("message")
        ok(isinstance(message, str) and message.strip() and message.splitlines() == [message], f"{status}: expected a nonempty one-line message")
        fields = {"error", "message"}
        if status == 409 and target.startswith("/v1/jobs/"):
            fields.update(("state", "last_code"))
            if self.home:
                with closing(Reader(self.home)) as r:
                    job = r.job(target.split("/")[3])
                ok(job and all(k in obj and obj[k] == job[k] for k in ("state", "last_code")), f"{code}: state/last_code disagree with the job")
        if status == 410:
            fields.update(("latest_seq", "jobs"))
            check_summaries(obj)
        if code == "degraded" and (target == "/v1/health" or "reason" in obj):
            fields.add("reason")
            ok(obj.get("reason") in ("database_corrupt", "disk_full"), "degraded: invalid reason")
        ok(set(obj) == fields, f"{status} {code}: missing or extra error fields {set(obj) ^ fields}")
        # A 410 legitimately carries job titles in its snapshot, never in its message.
        echoed = message if status == 410 else json.dumps(obj, ensure_ascii=False)
        markers = self.markers | {"Garden podcast", "gardening", "demo-phone", "sk-abcdefgh1234", nonce}
        if target.startswith("/v1/jobs/") and ID.fullmatch(target.split("/")[3]):
            markers.add(target.split("/")[3])
        for episode in parse_qs(urlsplit(target).query).get("episode", []):
            if len(episode) >= 6:
                markers.add(episode)
        if request:
            sent = try_json(request)
            if isinstance(sent, dict):
                for source in (sent, sent.get("request")):
                    if isinstance(source, dict):
                        for key in ("title", "about", "device", "match_key", "payload_hash", "episode", "since", "until"):
                            value = source.get(key)
                            if isinstance(value, str) and len(value) >= 6:
                                markers.add(value)
            elif len(request.strip()) >= 6:
                markers.add(request.strip().decode("utf-8", "replace"))
        for key, value in (extra or {}).items():
            if key.lower() in ("idempotency-key", "origin") and len(value) >= 6:
                markers.add(value)
        for marker in markers:
            ok(marker not in echoed and marker.encode() not in raw and (status == 410 or marker.encode() not in data), f"{status}: private or submitted text in an error")

    def call(self, method, target, body=b"", **kw):
        """A signed call answered with JSON: (status, object, proof_ok)."""
        status, headers, data, nonce, _ = self.raw(method, target, body if isinstance(body, bytes) else json.dumps(body).encode(), **kw)
        if status is None:
            return None, None, None
        obj = json.loads(data)
        proofs = headers.get("x-velody-proof", [])
        self.last_type = headers.get("content-type", [""])[0].split(";")[0].strip().lower() or None
        self.last_headers = headers
        return status, obj, (len(proofs) == 1 and hmac.compare_digest(proofs[0], self.proof(nonce)))


ERRORS = {
    400: ("bad_json", "bad_request"),
    401: ("bad_token",),
    403: ("bad_host", "bad_origin"),
    404: ("not_found",),
    405: ("method_not_allowed",),
    408: ("body_timeout",),
    409: ("idempotency_conflict", "terminal", "uncertain", "not_retryable", "retry_conflict", "not_awaiting", "hash_mismatch", "contradiction", "not_uncertain", "not_terminal", "stale"),
    410: ("gone",),
    413: ("headers_too_large", "body_too_large"),
    422: ("invalid",),
    429: ("queue_full",),
    503: ("snapshot_required", "too_many_streams", "degraded", "stopping", "busy"),
}


def json_object(data):
    def unique(pairs):
        obj = dict(pairs)
        if len(obj) != len(pairs):
            raise Fail("duplicate JSON field")
        return obj

    def invalid(_):
        raise Fail("non-finite JSON number")

    try:
        obj = json.loads(data.decode("utf-8"), object_pairs_hook=unique, parse_constant=invalid)
    except ValueError as e:
        raise Fail("invalid UTF-8 JSON answer") from e
    ok(isinstance(obj, dict), "answer is not a JSON object")
    return obj


def media_type(headers, want):
    values = headers.get("content-type", [])
    ok(len(values) == 1 and values[0].split(";")[0].strip().lower() == want, f"expected one Content-Type {want}, got {values}")


def receive_head(sock, timeout, *, exact=False):
    data, end = bytearray(), time.monotonic() + timeout
    while b"\r\n\r\n" not in data:
        left = end - time.monotonic()
        ok(left > 0 and len(data) <= 65536, "late or unbounded response headers")
        sock.settimeout(left)
        try:
            part = sock.recv(1 if exact else 65536)
        except ConnectionResetError:
            part = b""
        if not part:
            ok(not data, "incomplete response headers")
            return None
        data.extend(part)
    raw, _, rest = bytes(data).partition(b"\r\n\r\n")
    status, headers = response_head(raw)
    return status, headers, rest, raw


def receive_body(sock, headers, rest, timeout):
    end = time.monotonic() + timeout
    dec = Chunked(sock, rest) if "transfer-encoding" in headers else Raw(sock, rest)
    want = int(headers["content-length"][0]) if "content-length" in headers else None
    out = bytearray()
    try:
        while want is None or len(out) < want:
            piece = dec.more(end - time.monotonic())
            if piece is None:
                break
            ok(piece and len(out) + len(piece) <= 2**22, "incomplete or oversized response")
            out.extend(piece)
    except OSError as e:
        raise Fail("connection broke during the response") from e
    ok((want is None or len(out) == want) and not dec.buf, "response length or trailing data")
    return bytes(out)


def response_head(raw):
    lines = raw.split(b"\r\n")
    ok(re.fullmatch(rb"HTTP/1\.[01] [0-9]{3}(?: [^\r\n]*)?", lines[0]), "bad HTTP status line")
    status = int(lines[0].split()[1])
    headers = {}
    for line in lines[1:]:
        k, _, v = line.partition(b":")
        ok(b":" in line and re.fullmatch(rb"[!#$%&'*+.^_`|~0-9A-Za-z-]+", k) and not re.search(rb"[\x00-\x08\x0a-\x1f\x7f]", v), "malformed HTTP header")
        headers.setdefault(k.decode("latin1").strip().lower(), []).append(v.decode("latin1").strip())
    lengths, encodings = headers.get("content-length", []), headers.get("transfer-encoding", [])
    ok(not lengths or (len(lengths) == 1 and re.fullmatch(r"[0-9]+", lengths[0])), "bad Content-Length")
    ok(not encodings or (not lengths and [v.lower() for v in encodings] == ["chunked"]), "ambiguous HTTP framing")
    return status, headers


class Chunked:
    def __init__(self, sock, buf=b""):
        self.sock, self.buf, self.size = sock, buf, None

    def more(self, timeout):
        """b'' at timeout; None only after a complete last chunk and trailer terminator."""
        end = time.monotonic() + timeout
        while True:
            if self.size is None and b"\r\n" in self.buf:
                line, _, self.buf = self.buf.partition(b"\r\n")
                size = line.partition(b";")[0]
                ok(re.fullmatch(rb"[a-fA-F0-9]+", size), "invalid HTTP chunk size")
                self.size = int(size, 16)
                ok(self.size <= 2**22, "oversized HTTP chunk")
            if self.size == 0:
                if self.buf.startswith(b"\r\n"):
                    self.buf = self.buf[2:]
                    return None
                if b"\r\n\r\n" in self.buf:
                    trailer, _, self.buf = self.buf.partition(b"\r\n\r\n")
                    ok(all(b":" in l and not l.lower().startswith(b"x-velody-proof:") for l in trailer.split(b"\r\n")), "bad HTTP trailer")
                    return None
            elif self.size is not None and len(self.buf) >= self.size + 2:
                ok(self.buf[self.size : self.size + 2] == b"\r\n", "missing HTTP chunk terminator")
                piece, self.buf, self.size = self.buf[: self.size], self.buf[self.size + 2 :], None
                return piece
            ok(len(self.buf) <= 2**22 + 2, "oversized HTTP framing")
            left = end - time.monotonic()
            if left <= 0:
                return b""
            self.sock.settimeout(left)
            try:
                c = self.sock.recv(65536)
            except socket.timeout, TimeoutError:
                return b""
            ok(c, "truncated chunked response")
            self.buf += c


class Raw:
    def __init__(self, sock, buf=b""):
        self.sock, self.buf = sock, buf

    def more(self, timeout):
        if self.buf:
            out, self.buf = self.buf, b""
            return out
        if timeout <= 0:
            return b""
        self.sock.settimeout(timeout)
        try:
            c = self.sock.recv(65536)
        except socket.timeout, TimeoutError:
            return b""
        return c if c else None


class Stream:
    """A news stream: frames, beats, bye, end of line. Line ends may be LF, CRLF or CR."""

    def __init__(self, client, after, target=None, rcvbuf=None):
        self.client, self.buf, self.dec = client, b"", None
        self.after_cr = False
        target = target or f"/v1/news?after={after}"
        head, self.nonce = client.head("GET", target, b"")
        self.status, self.headers, self.error, self.body = None, {}, None, b""
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        if hasattr(CURRENT, "resources"):
            CURRENT.resources.callback(self.cut)
        try:
            if rcvbuf is not None:
                self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, rcvbuf)
            self.sock.settimeout(10)
            self.sock.connect(("127.0.0.1", client.port))
            self.sock.sendall(head)
            reply = receive_head(self.sock, 10, exact=rcvbuf is not None)
            ok(reply is not None, "stream ended before its headers")
            self.status, self.headers, rest, raw = reply
            if self.status != 200:
                self.body = receive_body(self.sock, self.headers, rest, 5)
                self.sock.close()
                client.check_answer(self.status, self.headers, self.body, self.nonce, target, raw=raw)
                ok(self.status in (410, 422, 503) and self.proof_ok(), f"unauthenticated or unexpected stream refusal {self.status}")
                return
            client.check_proof(200, self.headers, self.nonce, True)
            media_type(self.headers, "text/event-stream")
            ok("content-length" not in self.headers, "finite length for an open stream")
            self.dec = Chunked(self.sock, rest) if "transfer-encoding" in self.headers else Raw(self.sock, rest)
        except BaseException:
            self.sock.close()
            raise

    def proof_ok(self):
        p = self.headers.get("x-velody-proof", [])
        return len(p) == 1 and hmac.compare_digest(p[0], self.client.proof(self.nonce))

    def event_stream(self):
        return self.headers.get("content-type", [""])[0].split(";")[0].strip().lower() == "text/event-stream"

    def next(self, timeout=5.0):
        """One complete block, never just its first line. Preserve split CRLFs."""
        end = time.monotonic() + timeout
        ok(self.dec is not None, f"no event stream: {self.status}")
        while b"\n\n" not in self.buf:
            left = end - time.monotonic()
            if left <= 0:
                return "timeout", None
            piece = self.dec.more(left)
            if piece is None:
                ok(not self.buf and not self.dec.buf, "truncated event or data after the final chunk")
                return "eof", None
            if not piece:
                return "timeout", None
            if self.after_cr and piece.startswith(b"\n"):
                piece = piece[1:]
            self.after_cr = piece.endswith(b"\r")
            self.buf += piece.replace(b"\r\n", b"\n").replace(b"\r", b"\n")
            ok(len(self.buf) <= 2**22, "oversized event block")
        block, _, self.buf = self.buf.partition(b"\n\n")
        self.block = block
        if block in (b": beat", b": bye"):
            return block[2:].decode(), None
        ok(block.startswith(b"data: ") and b"\n" not in block, "expected one data: line, : beat or : bye per block")
        item = json_object(block[6:])
        ok(
            set(item) == {"seq", "id", "state", "at", "applied"}
            and type(item["seq"]) is int
            and item["seq"] > 0
            and isinstance(item["id"], str)
            and ID.fullmatch(item["id"])
            and item["state"] in ACTIVE + TERMINAL
            and isinstance(item["at"], str)
            and isinstance(item["applied"], list)
            and all(type(n) is int for n in item["applied"]),
            "malformed news event",
        )
        return "data", item

    def frames(self, n=1, timeout=5.0):
        out, end = [], time.monotonic() + timeout
        while len(out) < n:
            kind, item = self.next(end - time.monotonic())
            ok(kind in ("data", "beat") and time.monotonic() <= end, f"got {len(out)}/{n} events within {timeout}s before {kind}")
            if kind == "data":
                out.append(item)
        return out

    def expect(self, r, after, n, timeout=5.0):
        frames = self.frames(n, timeout)
        compare_news(r, after, frames, n)
        ok(not self.available(0.02) and (not self.buf or b": beat\n\n".startswith(self.buf)), f"extra or partial event after {n} events")
        return frames

    def available(self, timeout):
        out, end = [], time.monotonic() + timeout
        while time.monotonic() < end:
            kind, item = self.next(end - time.monotonic())
            if kind == "timeout":
                break
            ok(kind in ("beat", "data"), f"unexpected {kind} on an open stream")
            if kind == "data":
                out.append(item)
        return out

    def cut(self):
        try:
            self.sock.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
        try:
            self.sock.close()
        except OSError:
            pass


class Service:
    """The service under judgement, owned by its bench from launch through reap."""

    def __init__(self, b):
        self.b = b
        with open(os.path.join(b.dir, "service.log"), "ab") as log:
            self.proc = b.spawn(SERVICE, service=True, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
        self.client = Client(b.port, b.token)
        self.client.home = b.home
        if hasattr(b, "priv"):
            self.client.markers.update((b.priv, b.priv[:8]))
        end = time.monotonic() + 10
        while True:
            if not self.alive():
                raise Fail(f"the service ended at start with code {self.proc.returncode}; log: {b.log()[-400:]}")
            status, _, _ = self.client.call("GET", "/v1/health", timeout=2)
            # An auth refusal cannot come from this fixture's ready service. Recheck its process
            # rather than letting another listener's refusal count as startup.
            if status is not None and status != 401 and self.alive():
                break
            if time.monotonic() > end:
                raise Fail(f"no answer to health within 10 s; log: {b.log()[-400:]}")
            time.sleep(0.05)

    def alive(self):
        with self.b.run.lock:
            return self.proc.poll() is None

    def kill(self):
        self.b.reap(self.proc)

    def terminate(self):
        with self.b.run.lock:
            if self.proc.poll() is None:
                self.proc.terminate()

    def sigterm(self, bound=10):
        self.terminate()
        t0 = time.monotonic()
        try:
            rc = self.b.wait(self.proc, bound + 5)
        except subprocess.TimeoutExpired:
            self.kill()
            rc = None
        return rc, time.monotonic() - t0

    def close(self):
        self.kill()


class Door:
    """The storage's door on the home while the service is down (store-drive protocol)."""

    def __init__(self, b):
        self.b = b
        with open(os.path.join(b.dir, "door.log"), "ab") as log:
            self.proc = b.spawn(DRIVE + [b.home], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log)
        self.pending = bytearray()
        self.opened = self.next(30)
        ok(isinstance(self.opened, dict) and self.opened.get("opened") == "ready", f"the door did not open: {self.opened}")

    def next(self, timeout):
        end = time.monotonic() + timeout
        while b"\n" not in self.pending:
            left = end - time.monotonic()
            if left <= 0 or not select.select([self.proc.stdout], [], [], left)[0]:
                raise Fail(f"no whole door reply within {timeout} s")
            block = self.proc.stdout.read1(65536)
            if not block:
                break
            self.pending.extend(block)
        line, _, self.pending = self.pending.partition(b"\n")
        return json.loads(line) if line.strip() else None

    def cmd(self, **obj):
        self.proc.stdin.write((json.dumps(obj) + "\n").encode())
        self.proc.stdin.flush()
        return self.next(30)

    def close(self):
        try:
            self.proc.stdin.close()
            self.b.wait(self.proc, 10)
        finally:
            self.b.reap(self.proc)
            self.proc.stdout.close()


def order(tag, match=None, title="Garden podcast", kind="podcast", about="gardening", **more):
    o = {
        "kind": kind,
        "request": {"since": "2026-12-21", "until": "2026-12-27", "about": about, "label": "this week"},
        "title": title,
        "device": "demo-phone",
        "gpu": 0,
        "match_key": match or f"m-{tag}",
        "replaces": [],
    }
    o.update(more)
    return o


KEYS = [0]


def admit(d, tag, **more):
    KEYS[0] += 1
    a = d.cmd(cmd="admit", key=f"k-{tag}-{KEYS[0]}", order=order(tag, **more))
    ok(a.get("ok"), f"door admit {tag} refused: {a}")
    return a["id"]


def apply(d, jid, event, args=None):
    j = d.cmd(cmd="get", id=jid)["job"]
    a = d.cmd(cmd="apply", id=jid, v=j["version"], event=event, args=args or {})
    ok(a.get("ok"), f"door {event} on {jid} refused: {a}")
    return a


def build(d, state, tag, result=None, **more):
    """A job in a state only a run can reach, through the storage's events, on a GPU that is free."""
    if state == "queued":
        return admit(d, tag, **more)
    taken = [r["resource"] for r in d.cmd(cmd="startup")["slots"]]
    on = 1 if "gpu0" in taken and "gpu1" not in taken else 0
    if state in ("awaiting", "payload_lost", "uncertain", "two", "declined", "unanswered", "unknown"):
        jid = admit(d, tag, kind="file_task", title="File task", gpu=on)
        apply(d, jid, "start", {"resource": f"gpu{on}"})
        rows = [{"n": 1, "payload_hash": HASH, "receiver": "file_task", "keyed": True}]
        if state == "two":
            rows.append({"n": 2, "payload_hash": HASH2, "receiver": "file_task", "keyed": True})
        apply(d, jid, "exit_proposal", {"attempt": 1, "effects": rows})
        if state in ("uncertain", "unknown"):
            apply(d, jid, "approve", {"effect": 1, "payload_hash": HASH, "payload": True})
            apply(d, jid, "start", {"resource": "cpu1"})
            apply(d, jid, "effect_unknown", {"attempt": 2, "effect": 1})
        if state == "unknown":
            apply(d, jid, "resolve_dismiss", {"effect": 1})
        if state == "declined":
            apply(d, jid, "decline", {"effect": 1})
        if state == "unanswered":
            apply(d, jid, "approval_deadline", {})
        return jid
    jid = admit(d, tag, gpu=on, **more)
    if state == "running":
        apply(d, jid, "start", {"resource": f"gpu{on}"})
        apply(d, jid, "launch_ok", {"attempt": 1})
        return jid
    if state == "cancelling":
        apply(d, jid, "start", {"resource": f"gpu{on}"})
        apply(d, jid, "launch_ok", {"attempt": 1})
        apply(d, jid, "cancel", {})
        return jid
    if state == "cancelled":
        apply(d, jid, "cancel", {})
        return jid
    if state == "succeeded":
        apply(d, jid, "start", {"resource": f"gpu{on}"})
        apply(d, jid, "exit_ok", {"attempt": 1, "result": result or RESULT})
        return jid
    if state == "failed":
        apply(d, jid, "start", {"resource": f"gpu{on}"})
        apply(d, jid, "exit_fatal", {"attempt": 1, "exit": {"result": "exit-code", "code": "exited", "status": "7"}})
        return jid
    if state == "expired":
        apply(d, jid, "age_deadline", {})
        return jid
    if state == "told":
        jid = build(d, "succeeded", tag)
        apply(d, jid, "told", {"state": "succeeded"})
        return jid
    raise Fail(f"unknown state {state}")


def write_payload(b, jid, n=1, data=b'{"made": "up"}\n'):
    path = os.path.join(b.runtime, jid, "payload", f"effect-{n}.json")
    os.makedirs(os.path.dirname(path), mode=0o700, exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)
    os.chmod(path, 0o600)
    return path


def write_result(b, jid, text):
    """The strict result of a successful attempt: result.txt on tmpfs (8.1)."""
    path = os.path.join(b.runtime, jid, "result", "result.txt")
    os.makedirs(os.path.dirname(path), mode=0o700, exist_ok=True)
    with open(path, "wb") as f:
        f.write(text.encode())
    os.chmod(path, 0o600)
    return path


def snapshot(b, client, order_no=0, after=0, episode=None):
    q = f"/v1/jobs?order_no={order_no}&after={after}" + (f"&episode={episode}" if episode is not None else "")
    return client.call("GET", q)


def admitted(client, tag, body=None, key=None, **more):
    call_kw = {k: more.pop(k) for k in ("cut", "cl", "t", "chunked", "case") if k in more}
    body = body if body is not None else json.dumps(order(tag, **more)).encode()
    key = key or f"k-{tag}"
    return client.call("POST", "/v1/jobs", body, extra={"Idempotency-Key": key}, **call_kw)


def file_news(r, jid):
    return [row["state"] for row in r.rows("SELECT state FROM news WHERE job=? ORDER BY seq", (jid,))]


def compare_news(r, after, frames, count, *, prefix=False):
    """The cursor may cross holes; only actual SQLite rows count."""
    rows = r.rows("SELECT seq, job AS id, state, at, applied FROM news WHERE seq>? ORDER BY seq", (after,))
    ok(count > 0 and len(rows) == count, f"news after {after}: expected {count} rows, file has {len(rows)}")
    if prefix:
        rows = rows[: len(frames)]
    ok(len(frames) == len(rows), f"news after {after}: received {len(frames)} of {len(rows)} rows")
    for frame, stored in zip(frames, rows):
        stored["applied"] = json.loads(stored["applied"])
        ok(frame == stored, f"news after {after}: expected {stored}, got {frame}")
    return rows


def check_summaries(snap):
    ok(type(snap.get("latest_seq")) is int and snap["latest_seq"] >= 0 and isinstance(snap.get("jobs"), list), "invalid watermark or jobs array")
    got = {}
    for j in snap["jobs"]:
        ok(isinstance(j, dict) and set(j) == SUMMARY and type(j["seq"]) is int and type(j["order_no"]) is int and type(j["strict"]) is bool, f"malformed summary {j}")
        ok(j["id"] not in got, f"duplicate summary {j['id']}")
        got[j["id"]] = j
    return got


def compare_snapshot(r, snap, *, floor=None):
    """Concurrent fixture only adds distinct jobs. Other fixtures are quiescent."""
    got = check_summaries(snap)
    mark = snap["latest_seq"]
    latest = r.value("SELECT seq FROM sqlite_sequence WHERE name='news'")
    ok((latest if floor is None else floor) <= mark <= latest, f"snapshot watermark {mark}, file {latest}, floor {floor}")
    sql = "SELECT id, seq, order_no, kind, state, title, device, strict FROM jobs WHERE (ended_at IS NULL OR told_at IS NULL)"
    args = ()
    if floor is not None:
        # Only the concurrent admission fixture can have newer jobs. None of
        # their summary fields change, and there is no pruning in this row.
        sql += " AND EXISTS (SELECT 1 FROM news WHERE job=jobs.id AND seq<=?)"
        args = (mark,)
    want = {}
    for j in r.rows(sql, args):
        j["strict"] = bool(j["strict"])
        j["s"] = PILL.get(j["state"])
        want[j["id"]] = j
    ok(got.keys() == want.keys(), f"snapshot at {mark}: omitted or unexpected ids {got.keys() ^ want.keys()}")
    for jid, j in want.items():
        ok(got[jid] == j, f"snapshot at {mark}: {got[jid]} != {j}")
        if floor is not None:
            state = r.value("SELECT state FROM news WHERE job=? AND seq<=? ORDER BY seq DESC LIMIT 1", (jid, mark))
            ok(j["state"] == state, f"{jid}: state disagrees with news at {mark}")
    return got


def no_change(r, before, where):
    after = r.whole()
    ok(after == before, f"{where}: the file changed; before {before[:300]} after {after[:300]}")


def begins(field, message):
    """The message of a 422 begins with the field (9.2)."""
    return isinstance(message, str) and re.match(r"\s*" + re.escape(field) + r"(?![A-Za-z0-9_])", message) is not None


def json_type(c, where):
    ok(c.last_type == "application/json", f"{where}: Content-Type is {c.last_type!r}, not application/json")


def wait_file(r, sql, args=(), limit=5.0):
    """As long as it matters: True when the file shows `sql` within `limit` seconds."""
    end = time.monotonic() + limit
    while True:
        if r.value(sql, args):
            return True
        if time.monotonic() > end:
            return False
        time.sleep(0.02)


def row(name):
    def keep(fn):
        ROWS[name] = fn
        return fn

    return keep


def no_systemd(b):
    calls = b.systemd_calls()
    ok(not calls, f"the service called systemd: {calls[:3]} (no job is ever started by these tests)")


# ---- the rows ----


@row("one signed admission end to end")
def one_signed_admission_end_to_end():
    """One signed admission end to end: the answer, the proof, the file by a second connection, a replacement."""
    b = Bench("one-admission")
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    # A second signed request on the very same HTTP/1.1 connection. Neither
    # response may depend on the other end closing the socket for framing.
    with socket.create_connection(("127.0.0.1", b.port), timeout=5) as line:
        st, h, proof = c.call("GET", "/v1/health", close=False, sock=line)
        ok(st == 200 and proof, f"health: {st} proof {proof}")
        json_type(c, "health")
        ok(
            set(h) == {"status", "schema", "latest_seq", "unfinished"}
            and h["status"] == "ok"
            and all(type(h[k]) is int for k in ("schema", "latest_seq", "unfinished"))
            and h["schema"] == 1
            and h["latest_seq"] == 0
            and h["unfinished"] == 0,
            f"health body {h}",
        )
        st, snap, proof = c.call("GET", "/v1/jobs?order_no=0&after=0", sock=line, case="upper")
        ok(st == 200 and proof and snap == {"latest_seq": 1, "jobs": []}, f"keep-alive snapshot {st} {snap}")
        compare_snapshot(r, snap)
    title = b.priv[:8]
    st, old, proof = admitted(c, "old", about="an older week")
    ok(st == 201 and proof, f"admission of the job to be replaced: {st} {old}")
    # header names in another case, the body in chunks: as a gateway may send it
    st, ans, proof = admitted(c, "a", title=title, about=b.priv, replaces=["m-old"], case="upper", chunked=True)
    ok(st == 201 and proof, f"admission: {st} proof {proof} {ans}")
    json_type(c, "admission")
    ok(set(ans) == {"id", "merged", "replaced"} and ID.fullmatch(ans["id"]) and ans["merged"] is False and ans["replaced"] == [old["id"]], f"admission body {ans}")
    jid = ans["id"]
    j, o = r.job(jid), r.job(old["id"])
    ok(o["state"] == "replaced" and o["replaced_by"] == jid and o["told_at"], f"the replaced job in the file: {dict(o) if o else None}")
    ok(j and j["state"] == "queued" and j["order_no"] == 3 and j["seq"] == 2 and j["revision"] == 1 and j["strict"] == 0 and j["result_state"] == "ordinary", f"job row {j}")
    ok(j["title"] == title and json.loads(j["request"])["about"] == b.priv and j["age_deadline"], f"stored order {j}")
    keys = r.rows("SELECT * FROM order_keys WHERE key='k-a'")
    ok(len(keys) == 1 and json.loads(keys[0]["answer"])["id"] == jid, f"order_keys {keys}")
    news = r.rows("SELECT seq, job, state, told FROM news ORDER BY seq")
    ok(
        [(n["seq"], n["state"], n["told"]) for n in news] == [(2, "queued", 0), (3, "queued", 0), (4, "replaced", 1)]
        and news[0]["job"] == old["id"]
        and news[1]["job"] == jid
        and news[2]["job"] == old["id"],
        f"news {news} (the first snapshot raises latest_seq to 1, so the first row is 2)",
    )
    st, h, _ = c.call("GET", "/v1/health")
    ok(st == 200 and h["latest_seq"] == 4 and h["unfinished"] == 1, f"health after {h}")
    st, job, proof = c.call("GET", f"/v1/jobs/{jid}")
    ok(st == 200 and proof and set(job) == INSPECT, f"inspect keys {set(job) ^ INSPECT}")
    ok(
        job["state"] == "queued"
        and job["attempts"] == []
        and job["effects"] == []
        and job["result"] is None
        and job["result_text"] is None
        and job["resolve_effect"] is None
        and job["retry_of"] is None
        and job["replaced_by"] is None
        and job["told_at"] is None
        and job["ended_at"] is None
        and job["never_ran"] == 0
        and job["gpu"] == 0
        and job["strict"] is False
        and all(type(job[k]) is int for k in ("seq", "order_no", "revision", "gpu")),
        f"inspect {job}",
    )
    ok(job["request"] == order("a", title=title, about=b.priv)["request"], f"inspect request {job['request']}")
    st, _, proof = c.call("GET", "/v1/jobs/q-" + "0" * 32)
    ok(st == 404 and proof, f"unknown job: {st}")
    no_systemd(b)
    return "one job, one key, its news rows, a replaced job; every answer with its proof"


def crash_after_commit(s, r, path, body, extra, sql, args, want, where):
    """Withhold the answer from the caller. Count a byte-free socket only
    after reaping; a commit observed before kill alone proves no such thing."""
    head, _ = s.client.head("POST", path, body, extra=extra)
    with socket.create_connection(("127.0.0.1", s.b.port), timeout=5) as line:
        end = time.monotonic() + 5
        with closing(sqlite3.connect(os.path.join(s.b.home, "queue.db"), timeout=2)) as writer:
            writer.execute("BEGIN IMMEDIATE")
            ok(r.value(sql, args) != want, f"{where}: effect already present")
            line.sendall(head + body)
            ok(not select.select([line], [], [], 0.05)[0], f"{where}: answer or disconnect while commit blocked")
            writer.rollback()
            # Don't wait for a response to start polling the durable effect.
            # If the socket becomes readable, sample SQLite again *after*
            # readiness, so a commit between observations isn't misreported.
            while time.monotonic() < end:
                readable = select.select([line], [], [], 0)[0]
                if r.value(sql, args) == want:
                    s.kill()
                    break
                ok(not readable, f"{where}: socket ready before the commit")
            else:
                raise Fail(f"{where}: no commit within 5 seconds")
        ok(s.proc.returncode == -signal.SIGKILL, f"{where}: not killed by SIGKILL")
        try:
            return not line.recv(1, socket.MSG_PEEK)
        except ConnectionResetError:
            return False  # not evidence of a clean byte-free disconnect


def persisted_admission(r, tag):
    jobs = r.rows("SELECT id FROM jobs WHERE match_key=?", (f"m-{tag}",))
    keys = r.rows("SELECT answer FROM order_keys WHERE key=?", (f"k-{tag}",))
    ok(len(jobs) == len(keys) == 1, f"{tag}: expected one committed job and key")
    jid = jobs[0]["id"]
    ok(ID.fullmatch(jid) and json.loads(keys[0]["answer"])["id"] == jid and file_news(r, jid) == ["queued"], f"{tag}: committed job/key/news disagree")
    return jid


@row("the same job handed in twice gives one job")
def the_same_job_handed_in_twice_gives_one_job():
    """Handing in the same job twice with one key gives one job: in turn, at once, after a lost answer, after kill -9."""
    b = Bench("same-job-twice")
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    ok(snapshot(b, c)[0] == 200, "initial handshake")
    body = json.dumps(order("a")).encode()
    st, first, _ = admitted(c, "a", body)
    ok(st == 201 and first["merged"] is False, f"first {st} {first}")
    before = r.whole()
    st, again, _ = admitted(c, "a", body)
    ok(st == 200 and again["id"] == first["id"], f"repeat {st} {again}")
    reordered = json.dumps(order("a"), sort_keys=True, indent=2).encode()
    st, again2, _ = admitted(c, "a", reordered)
    ok(st == 200 and again2["id"] == first["id"], f"repeat with other whitespace {st} {again2}")
    no_change(r, before, "after two repeats")
    st, conflict, _ = admitted(c, "a", json.dumps(order("a", about="other")).encode())
    ok(st == 409 and conflict["error"] == "idempotency_conflict", f"other body under the key {st} {conflict}")
    no_change(r, before, "after the conflict")
    # keys that differ in case only are two keys
    st, up, _ = admitted(c, "case", key="K-Case", title="Upper")
    st2, low, _ = admitted(c, "case2", key="k-case", title="Lower")
    ok(st == 201 and st2 == 201 and up["id"] != low["id"], f"a key is not folded to another case: {st} {up} {st2} {low}")
    # two at once with one key
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        results = list(pool.map(lambda _: admitted(c, "b"), range(2)))
    ids = {x[1]["id"] for x in results if x[1]}
    ok(len(ids) == 1 and sorted(x[0] for x in results) == [200, 201], f"two at once: {results}")
    ok(r.value("SELECT count(*) FROM jobs WHERE match_key='m-b'") == 1, "two jobs for one key at once")
    # eight at once with eight keys: every one is taken or refused as full, never 500
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        results = list(pool.map(lambda k: admitted(c, f"r{k}"), range(8)))
    ok(len(results) == 8 and all(x[0] in (200, 201, 429) for x in results), f"eight admissions at once: {[x[0] for x in results]} (never 500)")
    ok(r.value("SELECT count(*) FROM jobs WHERE match_key LIKE 'm-r%'") == sum(1 for x in results if x[0] == 201), "one job for each taken order")
    # the answer thrown away: the server may finish the request or drop it with the line; the repeat finds one job
    key = "k-lost"
    head, _ = c.head("POST", "/v1/jobs", json.dumps(order("lost")).encode(), extra={"Idempotency-Key": key})
    with socket.create_connection(("127.0.0.1", b.port), timeout=5) as sock:
        sock.sendall(head + json.dumps(order("lost")).encode())
    finished = wait_file(r, "SELECT 1 FROM jobs WHERE match_key='m-lost'", limit=5.0)
    st, lost, _ = admitted(c, "lost", key=key)
    ok(st in (200, 201) and r.value("SELECT count(*) FROM jobs WHERE match_key='m-lost'") == 1, f"after a lost answer (the server {'finished' if finished else 'dropped'} the request): {st} {lost}")
    st, again, _ = admitted(c, "lost", key=key)
    ok(st == 200 and again["id"] == lost["id"] == persisted_admission(r, "lost"), f"the third send names the committed job: {st} {again}")
    s.close()
    r.close()
    no_systemd(b)
    byte_free = 0
    b = Bench("same-job-kills")
    r = None
    for i in range(10):
        s = Service(b)
        if r is None:
            r = Reader(b.home)
        ok(snapshot(b, s.client, after=0)[0] == 200, f"round {i}: handshake")
        tag = f"k{i}"
        body = json.dumps(order(tag)).encode()
        byte_free += crash_after_commit(s, r, "/v1/jobs", body, {"Idempotency-Key": f"k-{tag}"}, "SELECT count(*) FROM jobs WHERE match_key=?", (f"m-{tag}",), 1, f"round {i}")
        committed_id = persisted_admission(r, tag)
        s = Service(b)
        ok(snapshot(b, s.client, after=0)[0] == 200, f"round {i}: restart handshake")
        before = r.whole()
        st, again, _ = admitted(s.client, tag)
        ok(
            st == 200 and again == {"id": committed_id, "merged": False, "replaced": []} and persisted_admission(r, tag) == committed_id,
            f"round {i}: the repeat after kill -9 answered {st} {again}; the file has {r.value('SELECT count(*) FROM jobs WHERE match_key=?', (f'm-{tag}',))} jobs",
        )
        no_change(r, before, f"round {i}: the repeat after kill -9")
        st, third, _ = admitted(s.client, tag)
        ok(st == 200 and third == again, "the third send names the same job")
        no_change(r, before, f"round {i}: third send")
        s.close()
    r.close()
    no_systemd(b)
    return f"10 committed kills, {byte_free} byte-free disconnects, {10 - byte_free} raced or indeterminate; durable repeats, lost reply, two and eight at once"


@row("wrong input is refused and changes nothing")
def wrong_input_is_refused_and_changes_nothing():
    """Wrong input is refused with a reason and changes nothing: every 422 of 9.2 with the field first, 429 queue_full."""
    b = Bench("wrong-input")
    d = Door(b)
    full = [admit(d, f"f{i}") for i in range(31)]
    d.close()
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    ok(snapshot(b, c)[0] == 200, "initial handshake")
    before = r.whole()
    p = b.priv
    cases = [  # (what the order holds besides the marker, the fields the message may begin with, the status)
        ({"kind": "podcats", "title": p}, ("kind",), 422),
        ({"kind": "play", "title": p}, ("kind",), 422),
        ({"gpu": 1, "title": p}, ("gpu",), 422),
        ({"gpu": None, "title": p}, ("gpu",), 422),
        ({"gpu": 0.0, "title": p}, ("gpu",), 422),
        ({"gpu": "0", "title": p}, ("gpu",), 422),
        ({"request": {"since": "2026-12-28", "until": "2026-12-27", "about": p}}, ("period",), 422),
        ({"request": {"since": "2026-13-01", "until": "2026-12-27", "about": p}}, ("period",), 422),
        ({"request": {"since": p, "until": "2026-12-27", "about": p}}, ("period",), 422),
        ({"request": {"since": "2026-12-27", "until": "2026-12-27", "about": p, "found": p}}, ("found", "request"), 422),
        ({"request": []}, ("request",), 422),
        ({"about": p * 8, "title": p}, ("about_long",), 422),
        ({"title": p + "t" * 13}, ("title_long",), 422),
        ({"about": "my " + p + " sk-abcdefgh1234"}, ("secret",), 422),
        ({"about": "api_key=" + p}, ("secret",), 422),
        ({"match_key": ""}, ("match_key",), 422),
        ({"match_key": 5}, ("match_key",), 422),
        ({"replaces": "x"}, ("replaces",), 422),
        ({"replaces": [5]}, ("replaces",), 422),
        ({"found": 3, "title": p}, ("found",), 422),
        ({"title": 5}, ("title",), 422),
        ({"device": 5}, ("device",), 422),
        ({"request": {"since": "2026-12-21", "until": "2026-12-27", "about": 5}}, ("about",), 422),
    ]
    for changes, fields, status in cases:
        kw = {"about": changes.get("about", "gardening"), "title": changes.get("title", "Garden podcast")}
        o = order("t", **kw)
        o.update({k: v for k, v in changes.items() if k not in ("about", "title")})
        st, ans, proof = admitted(c, "t", json.dumps(o).encode())
        ok(
            st == status and proof and isinstance(ans, dict) and ans.get("error") == "invalid" and any(begins(f, ans.get("message")) for f in fields),
            f"{', '.join(sorted(changes))}: expected {status} invalid with the field first, got {st} {ans}",
        )
        ok(isinstance(ans, dict) and p not in json.dumps(ans), f"{sorted(changes)}: the refusal quotes the order: {ans}")
        json_type(c, "a refusal")
        no_change(r, before, f"after {sorted(changes)}")
    for body in (b"[]", b'"podcast"', b"{}", b'{"kind":"podcast","request":{},"match_key":"m"}', json.dumps(order("t", found=1)).encode()):
        st, ans, _ = admitted(c, "t", body)
        ok(st == 422 and ans.get("error") == "invalid" and any(begins(f, ans.get("message")) for f in ("kind", "request", "body", "found", "gpu")), f"body {body}: {st} {ans}")
        no_change(r, before, f"after body {body}")
    for key, headers in (
        (None, {}),
        ("", {"Idempotency-Key": ""}),
        ("a" * 129, {"Idempotency-Key": "a" * 129}),
        ("a/b", {"Idempotency-Key": "a/b"}),
        ("a b", {"Idempotency-Key": "a b"}),
        ("a" * 300, {"Idempotency-Key": "a" * 300}),
    ):
        st, ans, _ = c.call("POST", "/v1/jobs", json.dumps(order("t")).encode(), extra=headers)
        ok(st == 422 and ans.get("error") == "invalid" and begins("key", ans.get("message")), f"key {key!r}: {st} {ans}")
        no_change(r, before, f"after key {key!r}")
    st, ans, proof = admitted(c, "last-slot")
    ok(st == 201 and proof, f"the 32nd unfinished job: {st} {ans}")
    before = r.whole()
    st, ans, _ = admitted(c, "t")
    ok(st == 429 and ans.get("error") == "queue_full", f"queue_full: {st} {ans}")
    json_type(c, "queue_full")
    no_change(r, before, "after queue_full")
    st, ans, _ = admitted(c, "new", match="m-f3")
    ok(st == 200 and ans["merged"] is True and ans["id"] == full[3], f"a merge on a full queue {st} {ans}")
    ok(r.job(full[3])["revision"] == 2 and file_news(r, full[3]) == ["queued", "queued"], "the merge wrote revision and news")
    no_systemd(b)
    return f"{len(cases) + 5 + 6} refusals, each with code, the field first and an unchanged file"


@row("every limit at its last allowed value")
def every_limit_at_its_last_allowed_value():
    """Every limit at its last allowed value and one beyond; chunked and gzip bodies."""
    b = Bench("limits")
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    ok(snapshot(b, c)[0] == 200, "initial handshake")
    base = json.dumps(order("a")).encode()
    body = base + b" " * (16384 - len(base))
    for chunked in (False, True):
        st, ans, proof = admitted(c, f"body-edge-{chunked}", body, chunked=chunked)
        expected = 200 if chunked else 201  # same order, new key: merge rather than idempotency repeat
        ok(st == expected and proof, f"a body of exactly 16384 bytes (chunked={chunked}): {st} {ans}")
    before = r.whole()
    for chunked in (False, True):
        st, ans, _ = admitted(c, "b", body + b" ", chunked=chunked)
        ok(st == 413 and ans.get("error") == "body_too_large", f"a body of 16385 bytes (chunked={chunked}): {st} {ans}")
    no_change(r, before, "after body_too_large")
    st, ans, _ = admitted(c, "b", base[: len(base) // 2])
    ok(st == 400 and ans.get("error") == "bad_json", f"a body cut in the middle: {st} {ans}")
    # a gzip body: taken as JSON or refused, never a wrong signature; one that expands beyond 16 KiB changes nothing
    small = gzip.compress(json.dumps(order("g")).encode())
    st, ans, _ = c.call("POST", "/v1/jobs", small, extra={"Idempotency-Key": "k-g", "Content-Encoding": "gzip"})
    ok(st in (201, 400, 413, 422), f"a gzip body of a valid order: {st} {ans}")
    before = r.whole()
    big = gzip.compress(base + b" " * 20000)
    st, ans, _ = c.call("POST", "/v1/jobs", big, extra={"Idempotency-Key": "k-h", "Content-Encoding": "gzip"})
    ok(st in (400, 413, 422), f"a gzip body that expands beyond 16 KiB: {st} {ans}")
    no_change(r, before, "after the large gzip body")
    # the whole head counts: the request line, the fields as `name: value` and the empty line
    probe = c.head("POST", "/v1/jobs", base, extra={"Idempotency-Key": "k-c"})
    first, *lines = probe[0].split(b"\r\n\r\n")[0].split(b"\r\n")
    total = len(first) + 4 + sum(len(l.split(b":", 1)[0]) + len(l.split(b":", 1)[1].strip()) + 4 for l in lines)
    hbody = json.dumps(order("h2")).encode()
    st, ans, _ = c.call("POST", "/v1/jobs", hbody, extra={"Idempotency-Key": "k-c", "X-Pad": "p" * (8192 - total - 9)})
    ok(st == 201, f"a head of exactly 8192 bytes: {st} {ans}")
    before = r.whole()
    st, ans, _ = c.call("POST", "/v1/jobs", hbody, extra={"Idempotency-Key": "k-d", "X-Pad": "p" * (8193 - total - 9)})
    ok(st == 413 and ans.get("error") == "headers_too_large", f"a head of 8193 bytes: {st} {ans}")
    no_change(r, before, "after headers_too_large")
    # characters, not bytes: 16 Korean characters are a title, 17 are not
    st, ans, _ = admitted(c, "e", title="가" * 16)
    ok(st == 201, f"16 Korean characters as title: {st} {ans}")
    st, ans, _ = admitted(c, "f", title="가" * 17)
    ok(st == 422 and ans.get("error") == "invalid" and begins("title_long", ans.get("message")), f"17 Korean characters as title: {st} {ans}")
    st, ans, _ = admitted(c, "g2", about="z" * 80)
    ok(st == 201, f"about of 80 characters: {st} {ans}")
    st, ans, _ = admitted(c, "h3", about="z" * 81)
    ok(st == 422 and begins("about_long", ans.get("message")), f"about of 81 characters: {st} {ans}")
    st, ans, _ = admitted(c, "i", key="k" * 128)
    ok(st == 201, f"key of 128 characters: {st} {ans}")
    st, ans, _ = admitted(c, "j", key="k" * 129)
    ok(st == 422 and begins("key", ans.get("message")), f"key of 129 characters: {st} {ans}")
    # the time window: 30 s old is taken when sent early in a second, so the second does not turn under way
    while time.time() % 1 > 0.2:
        time.sleep(0.01)
    st, ans, _ = c.call("POST", "/v1/jobs", json.dumps(order("t30")).encode(), extra={"Idempotency-Key": "k-k"}, t=str(int(time.time()) - 30))
    ok(st == 201, f"time 30 s old: {st} {ans}")
    st, ans, _ = c.call("POST", "/v1/jobs", json.dumps(order("t31")).encode(), extra={"Idempotency-Key": "k-l"}, t=str(int(time.time()) - 31))
    ok(st == 401 and ans.get("error") == "bad_token", f"time 31 s old: {st} {ans}")
    st, ans, _ = c.call("POST", "/v1/jobs", json.dumps(order("t32")).encode(), extra={"Idempotency-Key": "k-m"}, t=str(int(time.time()) + 31))
    ok(st == 401, f"time 31 s ahead: {st} {ans}")
    no_systemd(b)
    return "body, headers, title, about, key and time at the edge; chunked and gzip bodies"


@row("the signature comes before anything else")
def the_signature_comes_before_anything_else():
    """The signature before anything else; each refusal without proof; a nonce once, as received."""
    b = Bench("signature-first")
    d = Door(b)
    job = admit(d, "a")
    d.close()
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    ok(snapshot(b, c)[0] == 200, "initial handshake")
    body = json.dumps(order("a")).encode()
    before = r.whole()
    for kw in ({"omit": ("time",)}, {"nonce": "0" * 31}, {"nonce": "zz" * 16}, {"sign": False}, {"omit": ("auth",)}):
        st, ans, proof = c.call("POST", "/v1/jobs", body, extra={"Idempotency-Key": "k-a"}, **kw)
        ok(st == 401 and not proof and ans.get("error") == "bad_token", f"{kw}: {st} {ans} proof {proof}")
    # without a valid signature the answer is 401 whatever the path, method, body or state: nothing is parsed or routed first
    for method, path, bod in (
        ("POST", "/v1/jobs", b"{not json"),
        ("POST", "/v1/jobs", json.dumps(order("x", kind="nope")).encode()),
        ("POST", f"/v1/jobs/{job}/told", b'{"state":5}'),
        ("POST", f"/v1/jobs/{job}/told", b"{"),
        ("POST", f"/v1/jobs/{job}/resolve", b'["x"]'),
        ("POST", f"/v1/jobs/{job}/effects/1/approve", b'{"payload_hash":"zz"}'),
        ("POST", f"/v1/jobs/{job}/cancel", b"{}"),
        ("POST", f"/v1/jobs/{job}/retry", b"{"),
        ("GET", f"/v1/jobs/{job}", b'{"a":1}'),
        ("GET", "/v1/nothing", b""),
        ("GET", "/v1/nothing", b"\xff\xfe{"),
        ("DELETE", "/v1/jobs", b"{"),
        ("POST", "/v1/health", b"{"),
    ):
        st, headers, data, _, _ = c.raw(method, path, bod, sign=False, extra={"Idempotency-Key": "k-x"})
        ans = try_json(data)
        ok(st == 401 and "x-velody-proof" not in headers and isinstance(ans, dict) and ans.get("error") == "bad_token", f"without a signature {method} {path}: {st} {ans}")
        text = data.decode("latin1")
        ok("expected" not in text and "parse" not in text and (len(bod) < 4 or bod.decode("latin1") not in text), f"the 401 tells what was sent: {text[-160:]!r}")
    st, ans, proof = c.call("POST", f"/v1/jobs/{job}/cancel", sign=False)
    ok(st == 401 and not proof, f"cancel without a signature: {st}")
    no_change(r, before, "after the calls without a signature")
    # a nonce once, as received: again, in another case, or burnt by a refused signature
    upper = "AB" + secrets.token_hex(15).upper()
    st, _, proof = c.call("GET", "/v1/health", nonce=upper, host=f"localhost:{b.port}")
    ok(st == 200 and proof, "proof must cover the original uppercase nonce on localhost")
    nonce = "ab" + secrets.token_hex(15)
    st, ans, proof = c.call("GET", "/v1/health", nonce=nonce)
    ok(st == 200 and proof, f"first use of a nonce: {st} {proof}")
    st, ans, proof = c.call("GET", "/v1/health", nonce=nonce)
    ok(st == 401 and not proof, f"nonce used again: {st} {proof}")
    st, ans, proof = c.call("GET", "/v1/health", nonce=nonce.upper())
    ok(st == 401 and not proof, f"nonce used again in another case: {st} {proof}")
    fresh, t = secrets.token_hex(16), str(int(time.time()))
    st, ans, proof = c.call("GET", "/v1/health", nonce=fresh, t=t, sign=False)
    ok(st == 401 and not proof and ans.get("error") == "bad_token", f"a wrong signature: {st} {ans}")
    st, ans, proof = c.call("GET", "/v1/health", nonce=fresh, t=t)
    ok(st == 200 and proof, f"a refused signature used up the nonce: {st} {proof}")
    st, ans, proof = c.call("GET", "/v1/health", host=f"127.0.0.1:{b.port + 1}")
    ok(st == 403 and proof and ans.get("error") == "bad_host", f"other Host: {st} {ans}")
    st, ans, proof = c.call("GET", "/v1/health", host="127.0.0.1")
    ok(st == 403 and proof and ans.get("error") == "bad_host", f"Host without port: {st} {ans}")
    st, ans, proof = c.call("GET", "/v1/health", extra={"Origin": "https://example.invalid"})
    ok(st == 403 and proof and ans.get("error") == "bad_origin", f"Origin: {st} {ans}")
    st, ans, proof = c.call("GET", "/v1/nothing")
    ok(st == 404 and proof and ans.get("error") == "not_found", f"unknown path: {st} {ans}")
    st, ans, proof = c.call("DELETE", "/v1/jobs")
    ok(st == 405 and proof and ans.get("error") == "method_not_allowed", f"DELETE /v1/jobs: {st} {ans}")
    st, ans, proof = c.call("PUT", f"/v1/jobs/{job}/cancel", b"{}")
    ok(st == 405 and proof and ans.get("error") == "method_not_allowed", f"PUT /cancel: {st} {ans}")
    no_change(r, before, "after the refusals")
    # the signature covers method, path and body
    for field, method, target, body, old, new in (
        ("method", "GET", "/v1/health", b"", b"GET /v1/health", b"POST /v1/health"),
        ("path", "GET", "/v1/health", b"", b"/v1/health", b"/v1/jobs"),
        ("query", "GET", "/v1/jobs?order_no=0&after=0", b"", b"after=0", b"after=1"),
        ("body", "POST", "/v1/jobs", json.dumps(order("signed")).encode(), b"gardening", b"gardeninx"),
    ):

        def rewrite(head, body):
            return (head, body.replace(old, new, 1)) if field == "body" else (head.replace(old, new, 1), body)

        st, headers, data, _, _ = c.raw(method, target, body, rewrite=rewrite, extra={"Idempotency-Key": "k-signed"})
        ok(st == 401 and "x-velody-proof" not in headers, f"another {field} with a good signature: {st} {data[:120]!r}")
    no_change(r, before, "after the rewritten requests")
    no_systemd(b)
    return "401 before anything else, no nonce twice, bad_host, bad_origin, not_found, 405; proof on every accepted call"


@row("broken frames and big numbers are refused")
def broken_frames_and_big_numbers_are_refused():
    """Bytes that are no UTF-8, a body cut off, a Content-Length that lies, a header twice, numbers beyond the range, ids of another shape."""
    b = Bench("broken-frames")
    d = Door(b)
    queued = [admit(d, f"q{i}") for i in range(3)]
    d.close()
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    ok(snapshot(b, c)[0] == 200, "initial handshake")
    before = r.whole()
    p = b.priv.encode()
    st, ans, _ = admitted(c, "a", b'{"kind":"podcast","request":{"about":"\xff\xfe' + p + b'"}}')
    ok(st == 400 and ans.get("error") == "bad_json" and b.priv not in json.dumps(ans), f"no UTF-8: {st} {ans}")
    st, ans, _ = admitted(c, "b", b'{"kind":"podcast",')
    ok(st == 400 and ans.get("error") == "bad_json", f"cut JSON: {st} {ans}")
    # Do not half-close: leave the service waiting for the rest of a body.
    partial = json.dumps(order("timeout", about=b.priv)).encode()
    # On a fresh connection headers and body share 1.5 s. A later request on an
    # authenticated connection gets the full five-second body deadline.
    for first, budget in ((True, 1.5), (False, 5.0)):
        with socket.create_connection(("127.0.0.1", c.port), timeout=7) as sock:
            if not first:
                status, _, signed = c.call("GET", "/v1/health", sock=sock, close=False)
                ok(status == 200 and signed, "expected an authenticated keep-alive connection")
            started = time.monotonic()
            st, ans, proof = c.call("POST", "/v1/jobs", partial, sock=sock, cl=len(partial) + 1, timeout=7, extra={"Idempotency-Key": "k-timeout"})
            elapsed = time.monotonic() - started
            ok(st == 408 and not proof and ans.get("error") == "body_timeout" and budget - 0.1 <= elapsed <= budget + 1, f"incomplete body with {budget}s budget: {st} after {elapsed:.2f}s")
    no_change(r, before, "after body_timeout")
    st, ans, _ = admitted(c, "c", json.dumps(order("c")).encode(), cut=True)
    ok(st in (None, 400, 401, 408, 413, 422), f"a body cut off: {st} {ans}")
    st, ans, _ = admitted(c, "d", json.dumps(order("d")).encode(), cl=10)
    ok(st in (None, 400, 401, 413, 422), f"Content-Length below the body: {st} {ans}")
    st, ans, _ = admitted(c, "e", json.dumps(order("e")).encode(), cl=len(json.dumps(order("e"))) + 5, cut=True)
    ok(st in (None, 400, 401, 408, 413, 422), f"Content-Length above the body: {st} {ans}")
    st, headers, data, _, _ = c.raw(
        "POST",
        "/v1/jobs",
        json.dumps(order("f")).encode(),
        extra={"Idempotency-Key": "k-f1"},
        rewrite=lambda head, body: (head.replace(b"Idempotency-Key: k-f1", b"Idempotency-Key: k-f1\r\nIdempotency-Key: k-f2"), body),
    )
    ok(st is not None and 400 <= st < 500, f"Idempotency-Key twice: {st} {data[:80]!r}")
    st, ans, proof = c.call("GET", "/v1/health", extra={"X-Velody-Time": str(int(time.time()))})
    ok(st == 401 and not proof, f"X-Velody-Time twice: {st}")
    no_change(r, before, "after the broken frames")
    big = 2**63
    o = order("g")
    o["gpu"] = big
    st, ans, _ = admitted(c, "g", json.dumps(o).encode())
    ok(st == 422 and ans.get("error") == "invalid" and begins("gpu", ans.get("message")), f"gpu beyond 2^63: {st} {ans}")
    top = 2**53 - 1
    latest0 = r.value("SELECT seq FROM sqlite_sequence WHERE name='news'")
    st, snap, proof = c.call("GET", f"/v1/jobs?order_no={top}&after=0&episode=")
    ok(st == 200 and proof and snap["latest_seq"] == latest0 and r.meta("order_no") == str(top + 1), f"the last order_no taken (2^53 - 1): {st} {snap}")
    st, snap, proof = c.call("GET", f"/v1/jobs?order_no=0&after={top}&episode=")
    ok(
        st == 200 and proof and snap["latest_seq"] == top + 1 and r.value("SELECT seq FROM sqlite_sequence WHERE name='news'") == top + 1,
        f"the last after taken (2^53 - 1), which raises latest_seq to 2^53: {st} {snap}",
    )
    before2 = r.whole()
    for q in (
        f"order_no={top + 1}&after=0&episode=",
        "order_no=-1&after=0&episode=",
        "order_no=1.5&after=0&episode=",
        f"after={top + 1}&order_no=0&episode=",
        "after=0&episode=",
        "order_no=0&after=0&episode=xyz",
        "order_no=0&after=0&after=1&episode=",
        "order_no=+1&after=0&episode=",
        "order_no=0&after=0&episode=&foo=1",
        "order_no=0&after=0&episode=velody-pod-" + "0" * 32 + "&episode=x",
    ):
        st, ans, proof = c.call("GET", f"/v1/jobs?{q}")
        ok(st == 422 and proof and ans.get("error") == "invalid" and begins("snapshot", ans.get("message")), f"snapshot ?{q}: {st} {ans}")
    no_change(r, before2, "after the big numbers")
    mixed = "q-" + queued[0][2:].upper()
    ok(mixed != queued[0], "fixture id has hex letters whose case can change")
    for path in (
        f"/v1/jobs/{mixed}/cancel",
        "/v1/jobs/abc/cancel",
        "/v1/jobs/q-" + "0" * 31 + "/cancel",
        f"/v1/jobs/{queued[0]}/effects/x/approve",
        f"/v1/jobs/{queued[0]}/effects/1/approve/extra",
        f"/v1/jobs/{queued[0]}/nope",
        f"/v1/jobs/{queued[0]}/effects/1/approve",
    ):
        st, ans, proof = c.call("POST", path)
        ok(st in (404, 409, 422) and proof and "error" in ans, f"{path}: {st} {ans}")
    no_change(r, before2, "after cancel with an id in another case or an invalid route")
    st, ans, proof = c.call("POST", f"/v1/jobs/{queued[0]}/resolve", {"effect": 1, "answer": "yes"})
    ok(st == 422 and begins("resolve", ans.get("message")), f"resolve with another word: {st} {ans}")
    st, ans, _ = c.call("POST", f"/v1/jobs/{queued[0]}/told", {"state": 5})
    ok(st == 422 and begins("told", ans.get("message")), f"told with a number: {st} {ans}")
    st, ans, _ = c.call("POST", f"/v1/jobs/{queued[0]}/effects/1/approve", {"payload_hash": "zz"})
    ok(st == 422 and begins("payload_hash", ans.get("message")), f"approve without a hash: {st} {ans}")
    st, ans, _ = c.call("POST", f"/v1/jobs/{queued[0]}/effects/1/approve", {"payload_hash": HASH.upper()})
    ok(st == 422, f"approve with a hash in another case: {st} {ans}")
    # calls that have no body, sent with no body
    st, ans, _ = c.call("POST", f"/v1/jobs/{queued[0]}/cancel")
    ok(st == 200 and ans == {"id": queued[0], "state": "cancelled"}, f"cancel with no body: {st} {ans}")
    st, ans, _ = c.call("POST", f"/v1/jobs/{queued[1]}/cancel", b"{}")
    ok(st in (200, 400, 422), f"a body on a call that has none is taken or refused, not a fault: {st} {ans}")
    no_systemd(b)
    return "broken frames, big numbers and odd ids refused; one honest cancel with no body"


@row("no mutating call before the first snapshot")
def no_mutating_call_before_the_first_snapshot():
    """The gate: no mutating call and no admission before this start's first committed snapshot; the handshake raises the counters."""
    b = Bench("snapshot-gate")
    d = Door(b)
    ids = {k: build(d, k, k) for k in ("queued", "awaiting", "failed", "succeeded", "uncertain")}
    d.close()
    write_payload(b, ids["awaiting"])
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    st, h, proof = c.call("GET", "/v1/health")
    ok(st == 200 and proof, f"health before the snapshot: {st}")
    st, job_view, proof = c.call("GET", f"/v1/jobs/{ids['queued']}")
    ok(st == 200 and job_view["state"] == "queued", f"inspect before the snapshot: {st}")
    before = r.whole()
    calls = [
        ("admission", lambda: admitted(c, "a")),
        ("cancel", lambda: c.call("POST", f"/v1/jobs/{ids['queued']}/cancel")),
        ("retry", lambda: c.call("POST", f"/v1/jobs/{ids['failed']}/retry")),
        ("approve", lambda: c.call("POST", f"/v1/jobs/{ids['awaiting']}/effects/1/approve", {"payload_hash": HASH})),
        ("decline", lambda: c.call("POST", f"/v1/jobs/{ids['awaiting']}/effects/1/decline")),
        ("resolve", lambda: c.call("POST", f"/v1/jobs/{ids['uncertain']}/resolve", {"effect": 1, "answer": "dismiss"})),
        ("told", lambda: c.call("POST", f"/v1/jobs/{ids['succeeded']}/told", {"state": "succeeded"})),
    ]

    def gated(when):
        for name, call in calls:
            st, ans, proof = call()
            ok(st == 503 and proof and ans.get("error") == "snapshot_required", f"{name} {when}: {st} {ans}")
        denied = Stream(c, 0)
        ok(denied.status == 503 and json.loads(denied.body)["error"] == "snapshot_required", f"stream {when}: {denied.status}")
        no_change(r, before, when)

    def bad_handshake():
        st, _, _ = c.call("GET", "/v1/jobs?order_no=1000000&after=1000000", sign=False)
        ok(st == 401, f"unsigned handshake: {st}")
        gated("after an unsigned handshake")
        st, ans, proof = snapshot(b, c, order_no=10**6, after=10**6, episode="not-an-episode")
        ok(st == 422 and proof and begins("snapshot", ans.get("message")), f"failed handshake: {st} {ans}")
        no_change(r, before, "invalid handshake")
        gated("after the failed handshake")

    gated("before the snapshot")
    bad_handshake()
    st, snap, proof = snapshot(b, c, order_no=5, after=3)
    latest0 = r.value("SELECT max(seq) FROM news WHERE job IN (?,?,?,?,?)", tuple(ids.values()))
    ok(st == 200 and proof and snap["latest_seq"] == max(latest0, 4) and set(j["id"] for j in snap["jobs"]) == set(ids.values()), f"the snapshot {st} {snap}")
    compare_snapshot(r, snap)
    ok(
        r.meta("order_no") == "6" and r.value("SELECT seq FROM sqlite_sequence WHERE name='news'") == max(latest0, 4),
        f"the counters were not raised: order_no {r.meta('order_no')} latest {r.value('SELECT seq FROM sqlite_sequence WHERE name=?', ('news',))}",
    )
    st, ans, _ = admitted(c, "a")
    ok(st == 201 and r.job(ans["id"])["order_no"] == 7 and r.rows("SELECT seq FROM news WHERE job=?", (ans["id"],))[0]["seq"] == max(latest0, 4) + 1, f"after the snapshot: {st} {ans}")
    e1 = "velody-pod-" + "1" * 32
    high = 10**6
    st, snap, _ = snapshot(b, c, order_no=high, after=high, episode=e1)
    ok(
        st == 200 and snap["latest_seq"] == high + 1 and r.meta("order_no") == str(high + 1) and r.meta("episode_id") == e1 and r.meta("episode_since"),
        "order_no and latest_seq raised, episode adopted",
    )
    compare_snapshot(r, snap)
    st, ans, _ = admitted(c, "b")
    ok(st == 201 and r.job(ans["id"])["order_no"] == 10**6 + 2, "the next order number is above the gateway's")
    s.kill()
    s = Service(b)
    before = r.whole()
    c = s.client
    gated("after kill -9 before the snapshot")
    bad_handshake()
    last = r.value("SELECT seq FROM sqlite_sequence WHERE name='news'")
    st, snap, _ = snapshot(b, c, after=last)
    ok(st == 200 and snap["latest_seq"] == last + 1, f"the snapshot of the new start: {st}")
    compare_snapshot(r, snap)
    st, ans, _ = admitted(c, "c")
    ok(st == 201, f"after the snapshot of the new start: {st} {ans}")
    no_systemd(b)
    return "every mutating call gated per start; counters raised; the episode adopted"


@row("the snapshot lists every unfinished and untold job")
def the_snapshot_lists_every_unfinished_and_untold_job():
    """The snapshot lists every unfinished job and every untold terminal job with its pill, under one watermark read in the transaction."""
    b = Bench("snapshot-list")
    d = Door(b)
    names = ("queued", "running", "awaiting", "succeeded", "failed", "cancelled", "expired", "declined", "unanswered", "unknown", "told")
    ids = {k: build(d, k, k) for k in names}
    d.close()
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    st, snap, _ = snapshot(b, c, after=0)
    ok(st == 200, f"initial snapshot: {st}")
    got = compare_snapshot(r, snap)
    want = {ids[k] for k in names if k != "told"}
    ok(set(got) == want, f"listed {sorted(set(got) ^ want)} wrongly (the ids of the file: {sorted(ids.values())})")
    stop = threading.Event()
    start = threading.Barrier(7, timeout=10)

    def snapper():
        count = 0
        with closing(Reader(b.home)) as rr:
            start.wait()
            while not stop.is_set() or not count:
                b.run.require_open()
                floor = rr.value("SELECT seq FROM sqlite_sequence WHERE name='news'")
                st, answer, _ = snapshot(b, c)
                ok(st == 200 and set(answer) == {"latest_seq", "jobs"}, f"concurrent snapshot: {st}")
                compare_snapshot(rr, answer, floor=floor)
                count += 1
        return count

    def admitter(k):
        start.wait()
        for i in range(12):
            b.run.require_open()
            st, ans, _ = admitted(c, f"c{k}-{i}")
            ok(st in (200, 201, 429), f"concurrent admission answered {st}")
        return 12

    with concurrent.futures.ThreadPoolExecutor(7) as pool:
        readers = [pool.submit(snapper) for _ in range(3)]
        writers = [pool.submit(admitter, k) for k in range(4)]
        try:
            ok(sum(f.result() for f in writers) == 48, "unfinished admission workers")
        finally:
            stop.set()
        counts = [f.result() for f in readers]
        ok(min(counts) > 0, f"idle snapshot readers: {counts}")
    st, snap, _ = snapshot(b, c, after=0)
    ok(st == 200, f"final snapshot: {st}")
    compare_snapshot(r, snap)
    active = r.value("SELECT count(*) FROM jobs WHERE ended_at IS NULL")
    added = r.value("SELECT count(*) FROM jobs WHERE match_key GLOB 'm-c[0-3]-[0-9]*'")
    ok(active == 32 and added == 29, f"expected 29 new jobs beside three unfinished fixtures, got {added} new and {active} active")
    listed = r.value(f"SELECT count(*) FROM jobs WHERE state IN ({','.join('?' * 7)}) OR (told_at IS NULL AND ended_at IS NOT NULL)", ACTIVE)
    ok(snap["latest_seq"] == r.value("SELECT seq FROM sqlite_sequence WHERE name='news'") and len(snap["jobs"]) == listed, f"final snapshot {snap['latest_seq']} {len(snap['jobs'])} listed {listed}")
    no_systemd(b)
    return "eleven states listed rightly; watermark and list agree beside 48 admissions"


@row("told only once, of its own state")
def told_only_once_of_its_own_state():
    """Told: only of a terminal job, only of its state, once; the news flagged; an episode adopted once, never by an older job."""
    b = Bench("told-once")
    d = Door(b)
    ids = {k: build(d, k, k) for k in ("queued", "failed", "cancelled", "uncertain")}
    ea, eb, ec = ("velody-pod-" + c * 32 for c in "abc")
    ids["A"], ids["B"], ids["C"] = (build(d, "succeeded", k, result=dict(RESULT, id=e)) for k, e in zip("ABC", (ea, eb, ec)))
    ed = "velody-pod-" + "d" * 32
    ids["D"] = build(d, "succeeded", "D", result=dict(RESULT, id=ed))
    # This episode was already adopted before the first acknowledgement of A.
    saved_since = "2026-01-01T00:00:00Z"
    with closing(sqlite3.connect(os.path.join(b.home, "queue.db"))) as db, db:
        oa = db.execute("SELECT order_no FROM jobs WHERE id=?", (ids["A"],)).fetchone()[0]
        db.executemany("INSERT OR REPLACE INTO meta VALUES (?, ?)", [("episode_id", ea), ("episode_order_no", str(oa)), ("episode_since", saved_since)])
    d.close()
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    ok(snapshot(b, c, after=0)[0] == 200, "initial handshake")
    told = lambda jid, body: c.call("POST", f"/v1/jobs/{jid}/told", body)
    before = r.whole()
    st, ans, _ = told(ids["queued"], {"state": "queued"})
    ok(st == 409 and ans["error"] == "not_terminal" and ans.get("state") == "queued", f"told of a queued job: {st} {ans}")
    st, ans, _ = told(ids["uncertain"], {"state": "uncertain"})
    ok(st == 409 and ans["error"] == "not_terminal", f"told of an uncertain job: {st} {ans}")
    st, ans, _ = told(ids["A"], {"state": "failed"})
    ok(st == 409 and ans["error"] == "contradiction" and ans.get("state") == "succeeded", f"another state: {st} {ans}")
    st, ans, _ = told(ids["A"], {"state": "queued"})
    ok(st == 409 and ans["error"] == "contradiction", f"an earlier state of its history: {st} {ans}")
    st, ans, _ = told("q-" + "0" * 32, {"state": "succeeded"})
    ok(st == 404, f"no such job: {st}")
    no_change(r, before, "after told on the wrong job or state")
    before = r.whole()
    for body in (
        {"state": 5},
        {"state": "succeeded", "episode": ea},
        {"state": "succeeded", "order_no": r.job(ids["A"])["order_no"]},
        {"state": "succeeded", "episode": "xyz", "order_no": 1},
        {"state": "succeeded", "episode": ea, "order_no": -1},
        {"state": "succeeded", "episode": ea, "order_no": 2.0},
        {"state": "succeeded", "episode": ea, "order_no": str(r.job(ids["A"])["order_no"])},
        {"state": "succeeded", "episode": ea, "order_no": 2**53},
        {},
    ):
        st, ans, proof = told(ids["A"], body)
        ok(st == 422 and proof and ans.get("error") == "invalid" and begins("told", ans.get("message")), f"told {body}: {st} {ans}")
    no_change(r, before, "after the refused told")
    oa = r.job(ids["A"])["order_no"]
    st, ans, _ = told(ids["A"], {"state": "succeeded", "episode": eb, "order_no": oa})
    ok(st == 409 and ans["error"] == "contradiction", f"another episode: {st} {ans}")
    st, ans, _ = told(ids["A"], {"state": "succeeded", "episode": ea, "order_no": oa + 1})
    ok(st == 409 and ans["error"] == "contradiction", f"another order number: {st} {ans}")
    no_change(r, before, "after the contradictions")
    v = r.job(ids["A"])["version"]
    old_news = r.rows("SELECT * FROM news WHERE job=? ORDER BY seq", (ids["A"],))
    ok(old_news and all(n["told"] == 0 for n in old_news), "expected unflagged news before told")
    st, ans, _ = told(ids["A"], {"state": "succeeded", "episode": ea, "order_no": oa})
    ok(st == 200 and ans == {"id": ids["A"], "told": True, "already": False}, f"told: {st} {ans}")
    j = r.job(ids["A"])
    ok(j["told_at"] and j["version"] == v + 1 and all(n["told"] == 1 for n in r.rows("SELECT told FROM news WHERE job=?", (j["id"],))) and r.meta("episode_id") == ea, f"after told {dict(j)}")
    ok(r.rows("SELECT * FROM news WHERE job=? ORDER BY seq", (j["id"],)) == [dict(n, told=1) for n in old_news], "told must preserve and flag every row")
    since = r.meta("episode_since")
    ok(since == saved_since and r.meta("episode_order_no") == str(oa), f"told of the already adopted episode does not reset episode_since: {since}")
    before = r.whole()
    st, ans, _ = told(ids["A"], {"state": "succeeded"})
    ok(st == 200 and ans["already"] is True, f"told again: {st} {ans}")
    st, ans, _ = told(ids["A"], {"state": "succeeded", "episode": ea, "order_no": oa})
    ok(st == 200 and ans["already"] is True, f"told again with the same episode: {st} {ans}")
    no_change(r, before, "after the repeated told")
    oc = r.job(ids["C"])["order_no"]
    st, ans, _ = told(ids["C"], {"state": "succeeded", "episode": ec, "order_no": oc})
    ok(
        st == 200 and ans["already"] is False and r.meta("episode_id") == ec and r.meta("episode_since") and r.meta("episode_since") != since,
        f"a newer job's episode is adopted and the name's since moves: {r.meta('episode_id')} {r.meta('episode_since')}",
    )
    since_c = r.meta("episode_since")
    st, ans, _ = told(ids["C"], {"state": "succeeded", "episode": ec, "order_no": oc})
    ok(st == 200 and ans["already"] is True and r.meta("episode_since") == since_c, "a repeat does not reset the name's since")
    ob = r.job(ids["B"])["order_no"]
    st, ans, _ = told(ids["B"], {"state": "succeeded", "episode": eb, "order_no": ob})
    ok(st == 200 and ans["already"] is False and r.meta("episode_id") == ec and r.meta("episode_since") == since_c, f"an older job's told never replaces the newer episode: {r.meta('episode_id')}")
    st, ans, _ = told(ids["failed"], {"state": "failed"})
    ok(st == 200 and ans["already"] is False, f"told of failed: {st} {ans}")
    st, ans, _ = told(ids["D"], {"state": "succeeded"})
    ok(st == 200 and ans == {"id": ids["D"], "told": True, "already": False} and r.job(ids["D"])["told_at"] and r.meta("episode_id") == ec, "first told without an episode")
    before = r.whole()
    st, ans, _ = told(ids["D"], {"state": "succeeded", "episode": ed, "order_no": r.job(ids["D"])["order_no"]})
    ok(st == 200 and ans == {"id": ids["D"], "told": True, "already": True}, f"episode first supplied on repeat: {st} {ans}")
    no_change(r, before, "episode first supplied on repeat, even for a newer job")
    st, snap, _ = snapshot(b, c, after=0)
    ok(st == 200, f"snapshot after told: {st}")
    compare_snapshot(r, snap)
    ok(set(j["id"] for j in snap["jobs"]) == {ids["queued"], ids["cancelled"], ids["uncertain"]}, f"told jobs are not listed: {[j['id'] for j in snap['jobs']]}")
    no_systemd(b)
    return "told once, flagged, adopted by the newest job only, kept"


@row("cancel and retry answers and refusals")
def cancel_and_retry_answers_and_refusals():
    """Cancel and retry: each answer, each refusal with state and last_code, no write on a repeat; a retry of a retry."""
    b = Bench("cancel-retry")
    d = Door(b)
    ids = {k: build(d, k, k) for k in ("queued", "running", "failed", "succeeded", "uncertain")}
    x = build(d, "failed", "x")
    y = admit(d, "x2", match="m-x")
    unfinished = d.cmd(cmd="counters")["unfinished"]
    for i in range(32 - unfinished):
        admit(d, f"full{i}")
    d.close()
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    ok(snapshot(b, c, after=0)[0] == 200, "initial handshake")
    call = lambda jid, verb, body=b"": c.call("POST", f"/v1/jobs/{jid}/{verb}", body)
    before = r.whole()
    st, ans, _ = call(ids["failed"], "retry")
    ok(st == 429 and ans["error"] == "queue_full", f"retry on a full queue: {st} {ans}")
    no_change(r, before, "full queue retry")
    st, ans, _ = call(ids["queued"], "cancel")
    ok(st == 200 and ans == {"id": ids["queued"], "state": "cancelled"} and file_news(r, ids["queued"])[-1] == "cancelled", f"cancel queued: {st} {ans}")
    ok(r.job(ids["queued"])["state"] == "cancelled" and r.job(ids["queued"])["ended_at"], "queued cancellation not persisted")
    before = r.whole()
    st, ans, _ = call(ids["queued"], "cancel")
    ok(st == 409 and ans["error"] == "terminal" and ans.get("state") == "cancelled" and "last_code" in ans, f"cancel again: {st} {ans}")
    no_change(r, before, "after the repeated cancel")
    prior = file_news(r, ids["running"])
    st, ans, _ = call(ids["running"], "cancel")
    ok(st == 200 and ans == {"id": ids["running"], "state": "cancelling"}, f"cancel running: {st} {ans}")
    ok(r.job(ids["running"])["state"] == "cancelling" and file_news(r, ids["running"]) == prior + ["cancelling"], "running cancel must commit cancelling and one news row")
    before = r.whole()
    st, ans, _ = call(ids["running"], "cancel")
    ok(st == 200 and ans["state"] == "cancelling", f"cancel in cancelling: {st} {ans}")
    no_change(r, before, "after cancel in cancelling")
    st, ans, _ = call(ids["succeeded"], "cancel")
    ok(st == 409 and ans["error"] == "terminal" and ans.get("state") == "succeeded", f"cancel succeeded: {st} {ans}")
    st, ans, _ = call(ids["uncertain"], "cancel")
    ok(st == 409 and ans["error"] == "uncertain" and ans.get("state") == "uncertain", f"cancel uncertain: {st} {ans}")
    st, ans, _ = call("q-" + "1" * 32, "cancel")
    ok(st == 404 and ans["error"] == "not_found", f"cancel unknown: {st} {ans}")
    for k in ("queued", "succeeded", "running"):
        st, ans, _ = call(ids[k], "retry")
        ok(st == 409 and ans["error"] == "not_retryable" and ans.get("state") == r.job(ids[k])["state"] and ans.get("last_code") == r.job(ids[k])["last_code"], f"retry {k}: {st} {ans}")
    st, ans, _ = call(x, "retry")
    ok(st == 409 and ans["error"] == "retry_conflict" and ans.get("state") == "failed" and ans.get("last_code") == r.job(x)["last_code"], f"retry beside a waiting match: {st} {ans}")
    no_change(r, before, "cancel and retry refusals")
    st, ans, _ = call(y, "cancel")
    ok(st == 200, f"the waiting match is cancelled: {st} {ans}")
    st, ans, _ = call(x, "retry")
    ok(st == 201 and ans["retry_of"] == x and r.value("SELECT count(*) FROM jobs WHERE retry_of=?", (x,)) == 1, f"retry once a place is free: {st} {ans}")
    retry_id = ans["id"]
    ok(r.job(retry_id)["retry_of"] == x, "retry response names the wrong committed job")
    before = r.whole()
    st, ans, _ = call(x, "retry")
    ok(st == 200 and ans["id"] == retry_id and ans["retry_of"] == x, f"retry again: {st} {ans}")
    no_change(r, before, "after the repeated retry")
    s.close()
    # a retry that failed is retried in its turn
    d = Door(b)
    apply(d, retry_id, "start", {"resource": next(x for x in ("gpu0", "gpu1", "cpu1", "cpu2") if x not in {s["resource"] for s in d.cmd(cmd="startup")["slots"]})})
    apply(d, retry_id, "exit_fatal", {"attempt": 1, "exit": {"result": "exit-code", "code": "exited", "status": "9"}})
    d.close()
    s = Service(b)
    ok(snapshot(b, c, after=0)[0] == 200, "restart handshake")
    st, ans, _ = call(retry_id, "retry")
    ok(st == 201 and ans["retry_of"] == retry_id, f"the retry of a retry: {st} {ans}")
    no_systemd(b)
    return "cancel, retry: answers and refusals that say how it ended"


@row("approval covers the payload file bytes")
def approval_covers_the_payload_file_bytes():
    """Approval covers the bytes of the payload file; decline, resolve and their repeats; the strict result text."""
    b = Bench("approval-bytes")
    d = Door(b)
    names = ("awaiting", "awaiting", "awaiting", "awaiting", "two", "uncertain", "queued", "uncertain")
    ids = [build(d, n, f"j{i}") for i, n in enumerate(names)]
    same_length = build(d, "awaiting", "same-length")
    applied = build(d, "uncertain", "applied")
    strict = build(d, "succeeded", "s", kind="file_task", title="File task", result={"location": "tmpfs"})
    d.close()
    a, a_tamper, a_none, a_decl, two, unc, q, unc2 = ids
    write_payload(b, a)
    write_payload(b, a_tamper, data=b'{"made": "up", "by": "somebody else"}\n')
    write_payload(b, same_length, data=b'{"made": "Up"}\n')
    write_payload(b, a_decl)
    write_payload(b, two)
    write_payload(b, two, n=2, data=PAYLOAD2)
    write_result(b, strict, "made up result text\n")
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    ok(snapshot(b, c, after=0)[0] == 200, "initial handshake")
    st, job, _ = c.call("GET", f"/v1/jobs/{a}")
    ok(st == 200 and job["state"] == "awaiting_user" and job["effects"][0]["payload_text"] == '{"made": "up"}\n' and job["resolve_effect"] is None, f"inspect awaiting: {job['effects']}")
    st, job, _ = c.call("GET", f"/v1/jobs/{unc}")
    ok(job["effects"][0]["payload_text"] is None and job["resolve_effect"] == 1, f"inspect uncertain shows no payload and names the question: {job['effects']} {job['resolve_effect']}")
    st, job, _ = c.call("GET", f"/v1/jobs/{strict}")
    ok(
        job["strict"] is True and job["result_text"] == "made up result text\n" and job["result_state"] == "strict" and job["result"] is None,
        f"inspect a strict success before told: {job['result']} {job['result_text']} {job['result_state']}",
    )
    post = lambda jid, rest, body=b"": c.call("POST", f"/v1/jobs/{jid}/{rest}", body)
    before = r.whole()
    st, ans, _ = post(a, "effects/1/approve", {"payload_hash": "ab" * 31 + "cd"})
    ok(st == 409 and ans["error"] == "hash_mismatch" and ans.get("state") == "awaiting_user", f"another hash: {st} {ans}")
    st, ans, _ = post(a, "effects/2/approve", {"payload_hash": HASH})
    ok(st == 409 and ans["error"] == "not_awaiting", f"no such effect: {st} {ans}")
    st, ans, _ = post(q, "effects/1/approve", {"payload_hash": HASH})
    ok(st == 409 and ans["error"] == "not_awaiting", f"approve while queued: {st} {ans}")
    no_change(r, before, "approval refusals")
    before = r.whole()
    st, ans, _ = post(two, "effects/2/approve", {"payload_hash": HASH2})
    ok(st == 409 and ans["error"] == "not_awaiting", f"the second effect while the first is open: {st} {ans}")
    no_change(r, before, "after approve of the second effect")
    st, ans, _ = post(a, "effects/1/approve", {"payload_hash": HASH})
    ok(st == 200 and ans == {"id": a, "state": "queued", "effect": 1, "already": False} and r.rows("SELECT state FROM effects WHERE job=?", (a,))[0]["state"] == "approved", f"approve: {st} {ans}")
    before = r.whole()
    st, ans, _ = post(a, "effects/1/approve", {"payload_hash": HASH})
    ok(st == 200 and ans["already"] is True, f"approve again: {st} {ans}")
    st, ans, _ = post(a, "effects/1/decline")
    ok(st == 409 and ans["error"] == "contradiction", f"decline of an approved effect: {st} {ans}")
    no_change(r, before, "after the repeat and the contradiction")
    st, job, _ = c.call("GET", f"/v1/jobs/{a}")
    ok(job["effects"][0]["payload_text"] is None, "no payload text outside awaiting_user")
    for jid, why in ((a_tamper, "other bytes"), (same_length, "other bytes of the same length"), (a_none, "no file")):
        st, job, _ = c.call("GET", f"/v1/jobs/{jid}")
        ok(st == 200 and job["effects"][0]["payload_text"] is None, f"inspect disclosed {why}")
        st, ans, _ = post(jid, "effects/1/approve", {"payload_hash": HASH})
        ok(
            st == 200
            and r.job(jid)["state"] == "failed"
            and ans["state"] == "failed"
            and r.job(jid)["last_code"] == "payload_lost"
            and r.rows("SELECT state, approved_at FROM effects WHERE job=?", (jid,))[0]["state"] == "proposed"
            and r.rows("SELECT state, approved_at FROM effects WHERE job=?", (jid,))[0]["approved_at"] is None
            and file_news(r, jid)[-1] == "failed"
            and "queued" not in file_news(r, jid)[1:],
            f"approve with {why} in the payload file: {st} {ans} {r.job(jid)['last_code']}",
        )
    st, job, _ = c.call("GET", f"/v1/jobs/{a_tamper}")
    ok(job["effects"][0]["payload_text"] is None, "no payload text after the job left awaiting_user")
    st, ans, _ = post(two, "effects/2/decline")
    ok(st == 409 and ans["error"] == "not_awaiting", f"decline of the second effect: {st} {ans}")
    st, ans, _ = post(a_decl, "effects/1/decline")
    ok(st == 200 and ans == {"id": a_decl, "state": "declined", "already": False}, f"decline: {st} {ans}")
    before = r.whole()
    st, ans, _ = post(a_decl, "effects/1/decline")
    ok(st == 200 and ans["already"] is True, f"decline again: {st} {ans}")
    st, ans, _ = post(a_decl, "effects/1/approve", {"payload_hash": HASH})
    ok(st == 409 and ans["error"] == "contradiction", f"approve after decline: {st} {ans}")
    no_change(r, before, "after the repeated decline")
    st, ans, _ = post(q, "resolve", {"effect": 0, "answer": "dismiss"})
    ok(st == 409 and ans["error"] == "not_uncertain", f"resolve while queued: {st} {ans}")
    st, ans, _ = post(unc, "resolve", {"effect": 2, "answer": "dismiss"})
    ok(st == 409 and ans["error"] == "not_uncertain", f"resolve of no effect: {st} {ans}")
    st, ans, _ = post(unc, "resolve", {"effect": 0, "answer": "dismiss"})
    ok(st == 409 and ans["error"] == "not_uncertain", f"resolve of the whole-job question where none is open: {st} {ans}")
    st, ans, _ = post(unc, "resolve", {"effect": 1, "answer": "dismiss"})
    ok(st == 200 and ans == {"id": unc, "state": "unknown", "already": False}, f"resolve dismiss: {st} {ans}")
    before = r.whole()
    st, ans, _ = post(unc, "resolve", {"effect": 1, "answer": "dismiss"})
    ok(st == 200 and ans["already"] is True, f"resolve again: {st} {ans}")
    st, ans, _ = post(unc, "resolve", {"effect": 1, "answer": "applied"})
    ok(st == 409 and ans["error"] == "contradiction", f"another answer: {st} {ans}")
    no_change(r, before, "after the repeated resolve")
    st, ans, _ = post(unc2, "resolve", {"effect": 1, "answer": "not_applied"})
    ok(st == 200 and ans["state"] == "failed" and r.job(unc2)["last_code"] == "not_applied", f"resolve not_applied: {st} {ans}")
    before = r.whole()
    st, ans, _ = post(unc2, "resolve", {"effect": 1, "answer": "not_applied"})
    ok(st == 200 and ans == {"id": unc2, "state": "failed", "already": True}, f"repeat not_applied: {st} {ans}")
    no_change(r, before, "repeat not_applied")
    prior = file_news(r, applied)
    decision = {"effect": 1, "answer": "applied"}
    st, ans, _ = post(applied, "resolve", decision)
    ok(st == 200 and ans == {"id": applied, "state": "succeeded", "already": False}, f"single effect resolved applied: {st} {ans}")
    effect = r.one("SELECT state FROM effects WHERE job=?", (applied,))
    st, view, _ = c.call("GET", f"/v1/jobs/{applied}")
    ok(effect["state"] == "applied" and r.job(applied)["state"] == "succeeded", "effect decision not persisted")
    ok(
        st == 200 and view["state"] == "succeeded" and view["effects"][0]["state"] == "applied" and view["effects"][0]["resolved"] and view["resolve_effect"] is None,
        "inspect omits the applied decision or still asks the question",
    )
    ok(file_news(r, applied) == prior + ["succeeded"] and json.loads(r.value("SELECT applied FROM news WHERE job=? ORDER BY seq DESC LIMIT 1", (applied,))) == [1], "missing applied news")
    before = r.whole()
    st, ans, _ = post(applied, "resolve", decision)
    ok(st == 200 and ans == {"id": applied, "state": "succeeded", "already": True}, f"repeat applied: {st} {ans}")
    st, ans, _ = post(applied, "resolve", {"effect": 1, "answer": "not_applied"})
    ok(st == 409 and ans["error"] == "contradiction", f"contradict applied: {st} {ans}")
    no_change(r, before, "repeat and contradict applied")
    st, ans, _ = post(strict, "told", {"state": "succeeded"})
    ok(st == 200 and ans["already"] is False, f"told of the strict job: {st} {ans}")
    st, job, _ = c.call("GET", f"/v1/jobs/{strict}")
    ok(job["result_text"] is None, f"no result text after told: {job['result_text']}")
    no_systemd(b)
    return "approve over the file's bytes, decline, resolve; repeats write nothing"


@row("sigterm exits zero and a corrupt file degrades")
def sigterm_exits_zero_and_a_corrupt_file_degrades():
    """SIGTERM: 503 stopping, exit 0 within 10 s. A corrupt file: up, degraded, nothing taken. A request that overtakes the
    signal is still taken; then it is kept, and nothing is taken after the first refusal."""
    b = Bench("sigterm-degraded")
    d = Door(b)
    admit(d, "a")
    d.close()
    s = Service(b)
    st, _, _ = snapshot(b, s.client, after=0)
    ok(st == 200, "shutdown fixture handshake failed")
    with closing(Reader(b.home)) as r:
        before = r.whole()
        with socket.create_connection(("127.0.0.1", b.port), timeout=2) as line:
            sent = time.monotonic()
            s.terminate()
            # The first complete request is sent only after SIGTERM, on an
            # already connected socket. Probe fresh connections as well.
            taken, refused = [], False
            for i, sock in enumerate((line, None, None)):
                st, ans, _ = s.client.call("POST", "/v1/jobs", order(f"stop{i}"), extra={"Idempotency-Key": f"stop{i}"}, sock=sock, timeout=2)
                if st == 201 and not refused:
                    taken.append(ans["id"])
                    time.sleep(0.2)
                    continue
                refused = True
                ok(st is None or (st == 503 and ans["error"] == "stopping"), f"new write during shutdown: {st} {ans}")
            ok(refused, "the service still takes work well after SIGTERM")
        rc = b.wait(s.proc, max(0, sent + 10 - time.monotonic()))
        secs = time.monotonic() - sent
        if taken:
            ok(all((job := r.job(one)) and job["state"] == "queued" for one in taken), f"what was taken beside the signal is lost: {taken}")
        else:
            no_change(r, before, "new requests during shutdown")
    ok(rc == 0 and secs <= 10, f"exit {rc} after {secs:.1f} s")
    st, ans, _ = s.client.call("GET", "/v1/health", timeout=2)
    ok(st is None or (st == 503 and ans["error"] == "stopping"), f"after SIGTERM a call gets {st}")
    # a corrupt database: up, degraded, nothing taken
    for suffix in ("", "-wal", "-shm"):
        p = os.path.join(b.home, "queue.db" + suffix)
        if os.path.exists(p):
            os.unlink(p)
    with open(os.path.join(b.home, "queue.db"), "wb") as f:
        f.write(b"not a database at all" * 100)
    s = Service(b)
    st, h, proof = s.client.call("GET", "/v1/health")
    ok(st == 503 and proof and h.get("error") == "degraded" and h.get("reason") == "database_corrupt" and s.alive(), f"degraded health: {st} {h}")
    for path in ("/v1/health", "/v1/jobs?order_no=0&after=0", "/v1/news?after=0"):
        st, ans, proof = s.client.call("GET", path, sign=False)
        ok(st == 401 and not proof and ans["error"] == "bad_token", f"unsigned during degraded: {st}")
    st, ans, proof = s.client.call("GET", "/v1/health", host="bad.invalid")
    ok(st == 403 and proof and ans["error"] == "bad_host", f"signed bad Host during degraded: {st} {ans}")
    for name, call in (
        ("admission", lambda: admitted(s.client, "z")),
        ("snapshot", lambda: snapshot(b, s.client)),
        ("inspect", lambda: s.client.call("GET", "/v1/jobs/q-" + "0" * 32)),
        ("cancel", lambda: s.client.call("POST", "/v1/jobs/q-" + "0" * 32 + "/cancel")),
    ):
        st, ans, proof = call()
        ok(st == 503 and ans.get("error") == "degraded" and proof, f"{name} while degraded: {st} {ans}")
    no_systemd(b)
    return "exit 0 on SIGTERM in time; degraded takes nothing"


@row("mutating calls killed between commit and answer")
def mutating_calls_killed_between_commit_and_answer():
    """Kill on observation of each durable mutation; replay without consuming the original reply."""
    b = Bench("mutating-kills")
    d = Door(b)
    queued = [build(d, "queued", f"q{i}") for i in range(2)]
    failed = [build(d, "failed", f"f{i}") for i in range(2)]
    awaiting = [build(d, "awaiting", f"a{i}") for i in range(3)]
    succeeded = [build(d, "succeeded", f"s{i}") for i in range(2)]
    uncertain = [build(d, "uncertain", f"u{i}") for i in range(2)]
    d.close()
    for j in awaiting:
        write_payload(b, j)
    r = Reader(b.home)

    def request(name, i):
        if name == "admission":
            return "/v1/jobs", json.dumps(order(f"k{i}")).encode(), {"Idempotency-Key": f"k-k{i}"}
        jid = failed[i] if name == "retry" else target[name](i)
        verb = f"effects/1/{name}" if name in ("approve", "decline") else name
        obj = {"approve": {"payload_hash": HASH}, "resolve": {"effect": 1, "answer": "dismiss"}, "told": {"state": "succeeded"}}.get(name)
        return f"/v1/jobs/{jid}/{verb}", json.dumps(obj).encode() if obj else b"", {}

    target = {"cancel": lambda i: queued[i], "approve": lambda i: awaiting[i], "decline": lambda i: awaiting[i], "told": lambda i: succeeded[i], "resolve": lambda i: uncertain[i]}
    committed = {"admission": ("SELECT count(*) FROM jobs WHERE match_key=?", lambda i: (f"m-k{i}",)), "retry": ("SELECT count(*) FROM jobs WHERE retry_of=?", lambda i: (failed[i],))}

    def once(name, i, v0):
        if name == "admission":
            return r.value("SELECT count(*) FROM jobs WHERE match_key=?", (f"m-k{i}",)) == 1
        if name == "retry":
            return r.value("SELECT count(*) FROM jobs WHERE retry_of=?", (failed[i],)) == 1
        j = r.job(target[name](i))
        if name == "told" and not (j["told_at"] and r.value("SELECT min(told) FROM news WHERE job=?", (j["id"],)) == 1):
            return False
        want = {"cancel": "cancelled", "approve": "queued", "decline": "declined", "resolve": "unknown", "told": "succeeded"}[name]
        return j["version"] == v0 + 1 and j["state"] == want and file_news(r, j["id"]).count(want) == (1 if name != "approve" else 2)

    total, byte_free = 0, 0
    for name in ("admission", "cancel", "retry", "approve", "decline", "resolve", "told"):
        s = Service(b)
        ok(snapshot(b, s.client, after=0)[0] == 200, f"{name}: initial handshake")
        i = {"decline": 1}.get(name, 0)
        v0 = r.job(target[name](i))["version"] if name in target else None
        path, body, extra = request(name, i)
        sql, args = committed.get(name, ("SELECT version FROM jobs WHERE id=?", lambda i: (target[name](i),)))
        byte_free += crash_after_commit(s, r, path, body, extra, sql, args(i), 1 if name in committed else v0 + 1, name)
        ok(once(name, i, v0), f"{name}: missing or duplicated effect before restart")
        if name == "admission":
            committed_id = persisted_admission(r, f"k{i}")
        elif name == "retry":
            committed_id = r.value("SELECT id FROM jobs WHERE retry_of=?", (failed[i],))
            ok(committed_id and file_news(r, committed_id) == ["queued"], "retry missing its queued news")
        s = Service(b)
        ok(snapshot(b, s.client, after=0)[0] == 200, f"{name}: restart handshake")
        before = r.whole()
        st, again, proof = s.client.call("POST", path, body, extra=extra)
        if name == "admission":
            good = st == 200 and again == {"id": committed_id, "merged": False, "replaced": []}
        elif name == "cancel":
            good = st == 409 and again["error"] == "terminal" and again.get("state") == "cancelled" and "last_code" in again
        elif name == "retry":
            good = st == 200 and again == {"id": committed_id, "retry_of": failed[i]}
        else:
            state = {"approve": "queued", "decline": "declined", "resolve": "unknown", "told": None}[name]
            good = st == 200 and again["already"] is True and again["id"] == target[name](i) and (state is None or again["state"] == state)
            if name == "approve":
                good = good and type(again.get("effect")) is int and again["effect"] == 1
            if name == "told":
                good = good and again.get("told") is True
        ok(good and proof, f"{name}: the repeat after kill -9 said {st} {again}; it does not tell how it ended")
        no_change(r, before, f"{name}: first replay")
        ok(
            once(name, i, v0),
            f"{name}: the file shows more than once: {r.job(target[name](i))['version'] if name in target else 'jobs ' + str(r.value('SELECT count(*) FROM jobs WHERE match_key LIKE ?', ('m-k%',)))}",
        )
        st3, third, _ = s.client.call("POST", path, body, extra=extra)
        ok(st3 == st and (third == again if st == 200 else third["error"] == again["error"]), f"{name}: the third send {st3} {third}")
        no_change(r, before, f"{name}: third send")
        s.close()
        total += 1
    no_systemd(b)
    ok(total == 7, f"only {total} committed crash/replay observations")
    return f"{total} committed kills and durable repeats, {byte_free} byte-free disconnects, {total - byte_free} raced or indeterminate"


@row("nothing private stands in the log or an unsigned answer")
def nothing_private_stands_in_the_log_or_an_unsigned_answer():
    """Nothing private and no token stands in the log, in an error answer to a caller without a valid signature, or in an argument."""
    b = Bench("no-private")
    d = Door(b)
    p = b.priv
    j = admit(d, "a", title=p[:8], about=p + " in the garden")
    awaiting = build(d, "awaiting", "w", title=p[:8])
    payload = json.dumps({"private": "payload-" + secrets.token_hex(8)}).encode()
    digest = hashlib.sha256(payload).hexdigest()
    private = admit(d, "private", kind="file_task", title=p[:8])
    apply(d, private, "start", {"resource": "gpu0"})
    apply(d, private, "exit_proposal", {"attempt": 1, "effects": [{"n": 1, "payload_hash": digest, "receiver": "file_task", "keyed": True}]})
    d.close()
    write_payload(b, awaiting, data=("payload " + p).encode())
    write_payload(b, private, data=payload)
    s = Service(b)
    c = s.client
    episode = "velody-pod-" + secrets.token_hex(16)
    markers = {b.token.decode(), p, p[:8], "payload " + p, "about " + p, json.loads(payload)["private"], episode, RESULT["id"]}
    c.markers.update(markers)
    ok(snapshot(b, c, after=0, episode=RESULT["id"])[0] == 200 and snapshot(b, c, episode=episode)[0] == 200, "private episode handshake")
    ok(admitted(c, "z", title=p[:8], about="about " + p)[0] == 201, "private order not admitted")
    ok(c.call("GET", f"/v1/jobs/{j}")[1]["title"] == p[:8], "private title not exercised")
    ok(c.call("GET", f"/v1/jobs/{private}")[1]["effects"][0]["payload_text"] == payload.decode(), "private payload not exercised")
    ok(c.call("POST", f"/v1/jobs/{private}/effects/1/approve", {"payload_hash": digest})[0] == 200, "private payload approval")
    ok(c.call("POST", f"/v1/jobs/{awaiting}/effects/1/approve", {"payload_hash": hashlib.sha256(("payload " + p).encode()).hexdigest()})[0] == 409, "wrong payload hash")
    ok(c.call("POST", f"/v1/jobs/{j}/cancel")[0] == 200 and c.call("POST", f"/v1/jobs/{j}/told", {"state": "cancelled"})[0] == 200, "private cancel and told")
    for path in ("/v1/health", f"/v1/jobs/{j}", f"/v1/jobs/{private}", f"/v1/jobs?order_no=0&after=0&episode={episode}", "/v1/news?after=0"):
        ok(c.call("GET", path, sign=False)[0] == 401, "unsigned private read")
    for bad in ({"about": p + " api_key=x"}, {"title": "t" * 17, "about": p}, {"kind": p, "about": p}, {"gpu": 1, "about": p}, {"request": {"since": p, "until": "2026-12-27", "about": p}}):
        ok(c.call("POST", "/v1/jobs", json.dumps(order("bad", **bad)).encode(), extra={"Idempotency-Key": "k"})[0] == 422, "invalid private order")
    ok(c.call("POST", "/v1/jobs", json.dumps(order("bad", about=p)).encode(), extra={"Idempotency-Key": "k"}, sign=False)[0] == 401, "unsigned order")
    ok(c.call("POST", "/v1/jobs", b"\xff" + p.encode(), extra={"Idempotency-Key": "k"})[0] == 400, "private bad JSON")
    ok(c.call("POST", "/v1/jobs", b"\xff" + p.encode(), extra={"Idempotency-Key": "k"}, sign=False)[0] == 401, "unsigned bad JSON")
    ok(c.call("GET", "/v1/jobs", host=p)[0] == 403, "private Host")
    ok(c.call("GET", f"/v1/jobs/{j}/told", p.encode(), sign=False)[0] == 401, "unsigned wrong method")
    for bod in (json.dumps(order("bad", about=p, title=p[:8])).encode(), b"\xff" + p.encode(), p.encode()):
        st, ans, proof = c.call("POST", "/v1/jobs", bod, extra={"Idempotency-Key": "k"}, sign=False)
        ok(st == 401 and not proof and p not in json.dumps(ans) and p not in b.log(), f"a caller without a signature learns nothing: {st} {ans}")
    cmdline = Path(f"/proc/{s.proc.pid}/cmdline").read_bytes().decode("latin1")
    rc, elapsed = s.sigterm()
    ok(rc == 0 and elapsed <= 10, "service did not stop after private requests")
    text = b.log()
    for marker in markers:
        ok(marker not in text and marker not in cmdline, "private marker in log or process arguments")
    no_systemd(b)
    return "title, request, payload, token: nowhere but the file"


@row("the stream shows every row in order")
def the_stream_shows_every_row_in_order():
    """The stream starts at `after`, shows every row in order (both of one commit), learns of news at once, beats; cursors and 410."""
    b = Bench("stream-order")
    d = Door(b)
    [admit(d, f"a{i}") for i in range(3)]
    old = admit(d, "old")
    d.close()
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    st, stream = None, Stream(c, 0)
    ok(stream.status == 503 and json.loads(stream.body).get("error") == "snapshot_required" and stream.proof_ok(), f"the stream before the snapshot: {stream.status} {stream.body[:80]}")
    ok(snapshot(b, c, after=0)[0] == 200, "initial handshake")
    stream = Stream(c, 0)
    ok(stream.status == 200 and stream.proof_ok() and stream.event_stream(), f"stream {stream.status} {stream.headers}")
    frames = stream.expect(r, 0, 4)
    ok([f["seq"] for f in frames] == [1, 2, 3, 4], "initial sequence")
    for i in range(5):
        ok(admitted(c, f"n{i}")[0] == 201, f"new admission {i}")
    frames = stream.expect(r, 4, 5, timeout=4.0)
    ok([f["seq"] for f in frames] == [5, 6, 7, 8, 9], f"news without asking, within 4 s: {[f.get('seq') for f in frames]}")
    kind, _ = stream.next(5.0)
    ok(kind == "beat", f"a beat within 5 s when nothing changes: {kind}")
    late = Stream(c, 2)
    ok(late.status == 200 and [f["seq"] for f in late.expect(r, 2, 7)] == list(range(3, 10)), "a stream from after=2 starts at row 3")
    late.cut()
    slow = Stream(c, 0)
    for i in range(40):
        ok(admitted(c, f"m{i}", match="m-a0")[0] == 200, f"merge {i}")
    frames = slow.expect(r, 0, 49, timeout=6.0)
    ok([f["seq"] for f in frames] == list(range(1, 50)), f"a reader that waited: {[f.get('seq') for f in frames]}")
    slow.cut()
    # Replay a committed backlog below the per-reader limit, independent of socket speed.
    replay = Stream(c, 5)
    ok(replay.status == 200 and replay.proof_ok(), f"replay headers: {replay.status}")
    frames = replay.expect(r, 5, 44, timeout=6.0)
    ok(not replay.available(0.05), "extra events after backlog")
    replay.cut()
    ok([f["seq"] for f in frames] == list(range(6, 50)), f"replay after a lag lost events: {[f.get('seq') for f in frames]}")
    # two rows of one commit: a replacement ends one job and admits another
    stream.expect(r, 9, 40, timeout=8.0)
    st, both, _ = admitted(c, "new", replaces=["m-old"])
    frames = stream.expect(r, 49, 2, timeout=4.0)
    ok(
        st == 201 and [(f["state"], f["id"]) for f in frames] == [("queued", both["id"]), ("replaced", old)],
        f"both rows of one commit, in order (the new job's row, then the replaced job's): {frames}",
    )
    # a reader that joins learns of a commit made right then, not at the next beat
    latest = r.value("SELECT seq FROM sqlite_sequence WHERE name='news'")
    joiner = Stream(c, latest)
    ok(joiner.status == 200 and joiner.event_stream() and joiner.proof_ok(), f"a stream at the newest row: {joiner.status}")
    st, just, _ = admitted(c, "right-now")
    shown = time.monotonic()
    ok(wait_file(r, "SELECT 1 FROM news WHERE job=(SELECT id FROM jobs WHERE match_key='m-right-now')", limit=5.0), "the commit was not seen in the file")
    frames = joiner.expect(r, latest, 1, timeout=1.0)
    took = time.monotonic() - shown
    ok(st == 201 and frames[0]["id"] == just["id"] and frames[0]["state"] == "queued" and took <= 1.0, f"wrong or late joined event after {took:.2f}s: {frames}")
    ok(stream.expect(r, latest, 1, 4.0) == frames and not joiner.available(0.05), "joined and waiting readers disagree or extra frames")
    joiner.cut()
    stream.cut()
    # cursors: equal to the newest is valid, above it is gone, and a 410 carries the snapshot from one read
    latest = r.value("SELECT seq FROM sqlite_sequence WHERE name='news'")
    same = Stream(c, latest)
    ok(same.status == 200 and same.proof_ok(), f"a cursor equal to the newest: {same.status}")
    ok(not same.available(0.05), "unexpected replay at latest_seq")
    same.cut()
    st, snap, _ = snapshot(b, c, after=0)
    ok(st == 200, f"snapshot for cursor comparison: {st}")
    compare_snapshot(r, snap)
    gone = Stream(c, latest + 1)
    body = json.loads(gone.body)
    ok(
        gone.status == 410 and gone.proof_ok() and body.get("error") == "gone" and body.get("latest_seq") == snap["latest_seq"] and body.get("jobs") == snap["jobs"],
        f"a cursor above the newest: {gone.status} {str(body)[:200]}",
    )
    for target, status in (
        ("/v1/news", 410),
        ("/v1/news?after=abc", 422),
        ("/v1/news?after=1.5", 422),
        ("/v1/news?after=-1", 422),
        ("/v1/news?after=1&foo=2", 422),
        ("/v1/news?after=1&after=2", 410),
        (f"/v1/news?after={2**53}", 422),
    ):
        x = Stream(c, 0, target=target)
        ans = json.loads(x.body) if x.body else {}
        ok(x.status == status and x.proof_ok() and ans.get("error") == ("gone" if status == 410 else "invalid"), f"{target}: {x.status} {x.body[:100]}")
        if status == 410:
            compare_snapshot(r, ans)
        else:
            ok(begins("snapshot", ans["message"]), f"{target}: cursor field first")
    s.kill()
    # gap_seq: below it is gone, equal to it is valid
    with closing(sqlite3.connect(os.path.join(b.home, "queue.db"), isolation_level=None)) as con:
        con.execute("INSERT OR REPLACE INTO meta VALUES ('gap_seq', '5')")
    s = Service(b)
    ok(snapshot(b, c, after=0)[0] == 200, "restart handshake")
    below = Stream(c, 4)
    ok(below.status == 410 and below.proof_ok() and json.loads(below.body).get("error") == "gone" and "jobs" in json.loads(below.body), f"a cursor below gap_seq: {below.status} {below.body[:80]}")
    compare_snapshot(r, json.loads(below.body))
    edge = Stream(c, 5)
    ok(edge.status == 200 and edge.event_stream(), f"a cursor equal to gap_seq: {edge.status}")
    edge.expect(r, 5, 47)
    edge.cut()
    s.close()
    no_systemd(b)
    return "rows from after in order, both of one commit, news at once, a beat; cursors at every edge"


@row("the line cut seventy times misses nothing")
def the_line_cut_seventy_times_misses_nothing():
    """The line cut 70 times at random moments while jobs change: the reader comes back by the handshake and misses nothing."""
    b = Bench("line-cut")
    d = Door(b)
    for i in range(3):
        admit(d, f"a{i}")
    build(d, "failed", "f")
    d.close()
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    cursor, knowledge, collected, covered = 0, {}, set(), set()

    def handshake():
        nonlocal cursor
        st, snap, proof = snapshot(b, c, order_no=0, after=cursor)
        ok(st == 200 and proof and snap["latest_seq"] >= cursor, f"handshake {st} {snap}")
        listed = compare_snapshot(r, snap)
        for event in r.rows("SELECT seq, job FROM news WHERE seq>? AND seq<=?", (cursor, snap["latest_seq"])):
            ok(event["job"] in listed or r.job(event["job"])["told_at"], "handshake missed an untold event")
            covered.add(event["seq"])
        cursor = snap["latest_seq"]
        knowledge.update((jid, j["state"]) for jid, j in listed.items())

    def writer(first, turn, stop):
        # One replay and one live cancellation are mandatory before each cut.
        # More live changes race the cut; the handshake can cover that suffix only.
        jid, pairs = first, 0
        while True:
            b.run.require_open()
            st, answer, _ = c.call("POST", f"/v1/jobs/{jid}/cancel")
            ok(st == 200 and answer == {"id": jid, "state": "cancelled"}, f"writer cancel: {st} {answer}")
            st, told, _ = c.call("POST", f"/v1/jobs/{jid}/told", {"state": "cancelled"})
            ok(st == 200 and told == {"id": jid, "told": True, "already": False}, f"writer told: {st} {told}")
            pairs += 1
            if stop.wait(0.01):
                return pairs
            st, answer, _ = admitted(c, f"w{turn}-{pairs}")
            ok(st == 201, f"writer admission: {st}")
            jid = answer["id"]

    handshake()
    cuts, frames = 0, 0
    with concurrent.futures.ThreadPoolExecutor(1) as pool:
        while cuts < 70:
            st, made, _ = admitted(c, f"w{cuts}-0")
            ok(st == 201, f"admission before reconnect: {st}")
            stream = Stream(c, cursor)
            ok(stream.status == 200, f"stream after a cut: {stream.status}")
            stop = threading.Event()
            writing = pool.submit(writer, made["id"], cuts, stop)
            try:
                seen = stream.frames(2, 4.0)
                seen.extend(stream.available((cuts * 37 % 130 + 20) / 1000.0))
            finally:
                stream.cut()
                stop.set()
                pairs = writing.result()
            compare_news(r, cursor, seen, 2 * pairs, prefix=True)
            for queued_event, cancelled_event in zip(seen[::2], seen[1::2]):
                ok(queued_event["state"] == "queued" and cancelled_event["state"] == "cancelled" and queued_event["id"] == cancelled_event["id"], "cut crossed an out-of-order job history")
            ok([(f["id"], f["state"]) for f in seen[:2]] == [(made["id"], "queued"), (made["id"], "cancelled")], "missing replay or live cancellation")
            for f in seen:
                ok(f["seq"] > cursor, f"duplicate or out-of-order event at {cursor}")
                collected.add(f["seq"])
                knowledge[f["id"]] = f["state"]
                cursor = f["seq"]
                frames += 1
            cuts += 1
            handshake()
    ok(cuts == 70 and frames >= 140 and len(collected) == frames, f"only {frames} frames in {cuts} cuts")
    handshake()
    stream = Stream(c, cursor)
    ok(stream.status == 200 and not stream.available(1.0), "unexpected replay after final handshake")
    stream.cut()
    for seq in r.rows("SELECT seq FROM news"):
        ok(seq["seq"] in collected or seq["seq"] in covered, f"news {seq['seq']} neither collected nor covered by a snapshot")
    for j in r.rows("SELECT id, state FROM jobs WHERE told_at IS NULL"):
        ok(knowledge.get(j["id"]) == j["state"], f"job {j['id']} is {j['state']} in the file, the reader believes {knowledge.get(j['id'])}")
    ok(r.value("SELECT count(*) FROM news JOIN jobs ON jobs.id=news.job WHERE jobs.told_at IS NOT NULL AND news.told<>1") == 0, "told left unflagged news")
    told_job = next(j["id"] for j in r.rows("SELECT id FROM jobs WHERE state='cancelled' AND told_at IS NOT NULL"))
    s.kill()
    s = Service(b)
    st, snap, _ = snapshot(b, c, after=0)
    ok(st == 200, "restart handshake failed")
    compare_snapshot(r, snap)
    ok(told_job not in [j["id"] for j in snap["jobs"]] and r.job(told_job)["told_at"], "told is kept across kill -9")
    s.close()
    no_systemd(b)
    return f"{cuts} cuts, {frames} frames collected; every news collected or covered; every state known"


def tcp_info(service, stream):
    """Send-Q and inode of the owned server endpoint, not the client's buffered EOF."""
    pid = service.proc.pid
    client = f"0100007F:{stream.sock.getsockname()[1]:04X}"
    server = f"0100007F:{service.b.port:04X}"
    with open(f"/proc/{pid}/net/tcp") as table:
        for row in table:
            cols = row.split()
            if cols[1:3] == [server, client]:
                inode = f"socket:[{cols[9]}]"
                for fd in os.listdir(f"/proc/{pid}/fd"):
                    try:
                        if os.readlink(f"/proc/{pid}/fd/{fd}") == inode:
                            return int(cols[4].split(":")[0], 16), cols[3]
                    except FileNotFoundError:
                        pass
                break
    return None


def laggard_closed(s, slow):
    """Do not drain while waiting: it would reopen the TCP receive window and remove backpressure."""
    end = time.monotonic() + 8
    info = None
    while time.monotonic() < end:
        info = tcp_info(s, slow)
        if info is None or info[1] not in ("01", "08"):
            return True, info
        time.sleep(0.05)
    return False, info


@row("four streams, a laggard closed, bye on sigterm")
def four_streams_a_laggard_closed_bye_on_sigterm():
    """Four streams, a fifth refused; a laggard closed; a reader that never came back is forgotten; `: bye` on SIGTERM."""
    b = Bench("four-streams")
    d = Door(b)
    admit(d, "base")
    d.close()
    # More bytes than the host's default/autotuned send buffer, plus plenty of events beyond it.
    # Use actual event rows (rather than sequence gaps), sized for this host, and never pace a writer.
    with open("/proc/sys/net/ipv4/tcp_wmem") as limits:
        auto_max = int(limits.read().split()[-1])
    with open("/proc/sys/net/core/wmem_max") as limits:
        explicit_max = int(limits.read()) * 2  # Linux doubles the explicit SO_SNDBUF value
    backlog = max(60_000, max(auto_max, explicit_max) // 90 + 10_000)
    with closing(sqlite3.connect(os.path.join(b.home, "queue.db"))) as con, con:
        base = con.execute("SELECT id FROM jobs LIMIT 1").fetchone()[0]
        now = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
        con.executemany("INSERT INTO news (job, state, at, applied) VALUES (?, 'queued', ?, '[]')", ((base, now) for _ in range(backlog)))
    s = Service(b)
    r = Reader(b.home)
    c = s.client
    ok(snapshot(b, c, after=0)[0] == 200, "initial handshake")
    latest = r.value("SELECT seq FROM sqlite_sequence WHERE name='news'")
    streams = [Stream(c, latest)]
    ok(streams[0].status == 200 and streams[0].proof_ok(), f"first idle stream: {streams[0].status}")
    kind, _ = streams[0].next(5)
    ok(kind == "beat", f"the idle stream reaches its first beat: {kind}")
    # Force a write transaction, not a health read (which may bypass the writer lock).
    st, snap, proof = c.call("GET", f"/v1/jobs?order_no=0&after={latest}", timeout=3)
    ok(st == 200 and proof and snap.get("latest_seq") == latest + 1, f"snapshot write while an idle stream is open: {st} {snap}")
    latest = snap["latest_seq"]  # the handshake advances the watermark without adding an event
    streams.extend(Stream(c, latest, rcvbuf=buf) for buf in (2048, None))
    ok(all(x.status == 200 and x.proof_ok() for x in streams), f"three idle streams: {[x.status for x in streams]}")
    slow = Stream(c, 0, rcvbuf=2048)  # reads only through the HTTP headers
    ok(slow.status == 200 and slow.proof_ok(), f"laggard stream headers: {slow.status}")
    closed, info = laggard_closed(s, slow)
    ok(closed, f"a reader that never reads was not closed ({backlog} ready events; server Send-Q/state: {info})")
    fourth = Stream(c, latest)
    ok(fourth.status == 200 and fourth.proof_ok(), f"the place of the laggard is free: {fourth.status}")
    # No drain (not even to seek a protocol bye) and no cut until the slot
    # was reused, with the other three streams still occupying their places.
    streams.append(fourth)
    fifth = Stream(c, latest)
    ok(fifth.status == 503 and json.loads(fifth.body).get("error") == "too_many_streams" and fifth.proof_ok(), f"the fifth: {fifth.status} {fifth.body[:80]}")
    for peer in streams:
        info = tcp_info(s, peer)
        ok(info is not None and info[1] == "01", "an idle reader was evicted instead of the laggard")
    slow.cut()
    streams[0].cut()
    fifth = None
    end = time.monotonic() + 5
    while time.monotonic() < end:
        fifth = Stream(c, latest)
        if fifth.status == 200:
            break
        ok(fifth.status == 503 and json.loads(fifth.body)["error"] == "too_many_streams", f"unexpected refusal during slot return: {fifth.status}")
        time.sleep(0.3)
    ok(fifth is not None and fifth.status == 200 and time.monotonic() <= end, "cut did not return a place within 5 s")
    # Beside a reader that never reads, the other reader drains concurrently with the writer.
    never, reader = streams[1:3]
    fourth.cut()
    fifth.cut()
    start = latest
    with concurrent.futures.ThreadPoolExecutor(1) as pool:
        reading = pool.submit(reader.frames, 300, 25)
        try:
            for i in range(300):
                st, ans, _ = admitted(c, "flood", match="m-base", key=f"k-{i}")
                ok(st == 200, f"merge {i}: {st} {ans}")
                if i % 100 == 50:
                    st, _, proof = c.call("GET", "/v1/health")
                    ok(st == 200 and proof, f"health during the flood: {st}")
            frames = reading.result()
            compare_news(r, start, frames, 300)
            ok(not reader.available(0.05), "extra events after 300 merges")
        finally:
            reader.cut()
            never.cut()
    wanted = [n["seq"] for n in r.rows("SELECT seq FROM news WHERE seq>? ORDER BY seq", (start,))]
    ok(len(wanted) == 300 and [f["seq"] for f in frames] == wanted, f"the reading stream got {len(frames)} of 300 ordered frames")
    latest = wanted[-1]
    for _ in range(100):
        end = time.monotonic() + 5
        while True:
            x = Stream(c, latest)
            if x.status != 503 or time.monotonic() >= end:
                break
            ok(json.loads(x.body)["error"] == "too_many_streams", "wrong refusal during churn")
            time.sleep(0.05)
        ok(x.status == 200 and x.proof_ok(), f"reader did not get a place before cutting: {x.status}")
        x.cut()
    four, end = [], time.monotonic() + 10
    while time.monotonic() < end and len(four) < 4:
        x = Stream(c, latest)
        if x.status == 200:
            four.append(x)
        else:
            ok(x.status == 503 and json.loads(x.body)["error"] == "too_many_streams", f"unexpected stream refusal: {x.status}")
            time.sleep(0.2)
    ok(len(four) == 4 and time.monotonic() <= end, f"after 100 readers that never came back: {len(four)} of 4 places in 10 s")
    last = Stream(c, latest)
    ok(last.status == 503 and json.loads(last.body).get("error") == "too_many_streams", f"a fifth after that: {last.status}")
    # SIGTERM: every stream gets `: bye`, then the end of the line, and the exit is in time
    sent = time.monotonic()
    s.terminate()

    def ending(x):
        end = sent + 3.5
        try:
            while True:
                kind, _ = x.next(end - time.monotonic())
                if kind != "beat":
                    break
            ok(kind == "bye", f"expected literal : bye on shutdown, got {kind}")
            kind, _ = x.next(end - time.monotonic())
            ok(kind == "eof", f"expected clean EOF immediately after : bye, got {kind}")
            if isinstance(x.dec, Chunked):
                x.sock.settimeout(max(0.001, end - time.monotonic()))
                ok(x.sock.recv(1) == b"", "trailing bytes after terminal HTTP chunk")
            ok(time.monotonic() <= end, "late stream shutdown")
            return True
        finally:
            x.cut()

    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        byes = list(pool.map(ending, four))
    ok(len(byes) == 4 and all(byes), "not every stream closed with bye then EOF within 3.5 seconds")
    try:
        rc = b.wait(s.proc, max(0, sent + 10 - time.monotonic()))
    except subprocess.TimeoutExpired:
        rc = None
    secs = time.monotonic() - sent
    ok(rc == 0 and secs <= 10, f"exit {rc} after {secs:.1f} s")
    st, ans, _ = c.call("GET", "/v1/health", timeout=2)
    ok(st is None or (st == 503 and ans["error"] == "stopping"), f"after SIGTERM a call gets {st}")
    no_systemd(b)
    return "cap 4, laggard closed, nobody held up, bye on SIGTERM"


@row("two gateways see each other")
def two_gateways_see_each_other():
    """Two gateways at once: each with its own stream; what one does the other sees."""
    b = Bench("two-gateways")
    d = Door(b)
    done = build(d, "succeeded", "done")
    d.close()
    s = Service(b)
    r = Reader(b.home)
    ga, gb = s.client, Client(b.port, b.token)
    gb.home = b.home
    ok(snapshot(b, ga, after=0)[0] == 200, "gateway A handshake")
    made = []
    for i in range(5):
        st, ans, _ = admitted(gb, f"b{i}")
        ok(st == 201 and ans["id"] == persisted_admission(r, f"b{i}"), f"gateway B admission {i} without a handshake")
        made.append(ans["id"])
    ok(len(set(made)) == 5 and all(ID.fullmatch(j) for j in made), "gateway B mutates without a snapshot of its own")
    ok(snapshot(b, gb, after=0)[0] == 200, "gateway B handshake")
    sa, sb = Stream(ga, 0), Stream(gb, 0)
    ok(sa.status == 200 and sb.status == 200 and sa.proof_ok() and sb.proof_ok(), "two streams")
    fa, fb = sa.expect(r, 0, 8), sb.expect(r, 0, 8)
    ok(fa == fb, "the two streams differ")
    ok([f["seq"] for f in fa] == [f["seq"] for f in fb] == list(range(1, 9)), f"both streams show the same rows {[f['seq'] for f in fa]} {[f['seq'] for f in fb]}")
    st, cl, _ = gb.call("POST", f"/v1/jobs/{made[0]}/cancel")
    ok(st == 200 and cl["state"] == "cancelled", f"B cancels: {st} {cl}")
    fa, fb = sa.expect(r, 8, 1, 4.0), sb.expect(r, 8, 1, 4.0)
    ok(fa == fb and fa[0]["id"] == made[0] and fa[0]["state"] == "cancelled", f"both hear of the same cancel: {fa} {fb}")
    st, t, _ = ga.call("POST", f"/v1/jobs/{done}/told", {"state": "succeeded"})
    ok(st == 200 and t["already"] is False, f"A tells: {st} {t}")
    st, snap, _ = snapshot(b, gb, after=0)
    ok(st == 200 and set(compare_snapshot(r, snap)) == set(made), "gateway B snapshot after A told")
    ok(not sa.available(0.05) and not sb.available(0.05), "extra frames after the cancellation")
    ok(done not in [j["id"] for j in snap["jobs"]], "B's snapshot no longer lists the told job")
    sa.cut()
    sb.cut()
    no_systemd(b)
    return "two gateways, one file, no stream favoured"


# ---- contracts and conversations ----


def runner():
    """The runner of play/, loaded from the repository's contracts."""
    spec = importlib.util.spec_from_file_location("play", CONTRACTS / "play" / "__main__.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def headers_of(h):
    return {"-".join(p.capitalize() for p in k.split("-")): v[0] for k, v in h.items()}


def try_json(data):
    try:
        return json.loads(data) if data else None
    except ValueError:
        return data[:200].decode("latin1")


def run_conversation(play, doc, service, restart, known):
    """Use play.queue's actual schema checks, including its per-line check.
    Adapt only its restart channel and add the missing proof check on refusals.
    This module instance is private to the conversation, not global sys.stdin.
    """
    client = service.client
    opened, statuses = [], []

    def resume():
        restart()
        return "ready\n"

    class CheckedStream(play.QueueStream):
        def __init__(self, address, request, check=None):
            try:
                super().__init__(address, request, check=check)
            except BaseException:
                for field in ("lines", "sock", "conn"):
                    resource = getattr(self, field, None)
                    if resource is not None:
                        resource.close()
                raise
            statuses.append((True, self.status))
            if self.status == 200:
                opened.append(self)
            headers = {}
            for k, v in self.lines.getheaders():
                headers.setdefault(k.lower(), []).append(v)
            nonce = request["headers"]["X-Velody-Nonce"]
            if self.status == 200:
                client.check_proof(200, headers, nonce, True)
                media_type(headers, "text/event-stream")
            else:
                client.check_answer(self.status, headers, json.dumps(self.body).encode(), nonce, request["path"], request.get("signed", True))
                ok(self.status in (410, 422, 503) and request.get("signed", True), f"unexpected stream refusal {self.status}")
                if service.b.row == "conversation-gate":
                    ok(self.status == 503 and self.body.get("error") == "snapshot_required", "gate stream refused for another reason")

    original = play.answered

    def checked(address, request, timeout):
        got = original(address, request, timeout)
        if isinstance(got, dict):
            statuses.append((False, got["status"]))
            headers = {k.lower(): [v] for k, v in got["headers"].items()}
            client.check_answer(got["status"], headers, json.dumps(got["body"]).encode(), request["headers"]["X-Velody-Nonce"], request["path"], request.get("signed", True))
        return got

    play.answered = checked
    play.QueueStream = CheckedStream
    play.sys = SimpleNamespace(stdin=SimpleNamespace(readline=resume))
    try:
        with open(os.path.join(service.b.dir, "play.log"), "w") as log:
            play.print = lambda *args, **kwargs: print(*args, file=log, **kwargs)
            play.queue(doc, known["address"], known, service.b.token.decode())
            ok(len(statuses) == sum("send" in step for step in doc["steps"]), "play.queue did not answer every request")
            if service.b.row == "conversation-gate":
                ok((True, 503) in statuses, "gate conversation did not receive its signed stream 503")
    finally:
        for stream in opened:
            stream.cut()


def conversations():
    return sorted(p.name for p in (CONTRACTS / "play" / "conversations" / "queue").iterdir() if p.suffix == ".json")


@row("the queue conversations pass against the service")
def the_queue_conversations_pass_against_the_service():
    """The conversations of the line `queue` pass against the service, in the form of play/."""
    names = conversations()
    expected = {"approve.json", "cancel.json", "follow.json", "gate.json", "hand-in-again.json", "hand-in.json", "lose-the-line.json", "refuse.json", "restart.json"}
    ok(set(names) == expected, f"missing or unexpected queue conversations: {expected ^ set(names)}")
    for name in names:
        path = CONTRACTS / "play" / "conversations" / "queue" / name
        play = runner()
        doc, links = play.load(path)
        ok(doc["line"] == "queue" and set(doc) <= play.TOP and any("send" in s for s in doc["steps"]) and any("expect" in s for s in doc["steps"]), f"{name}: form or empty conversation")
        b = Bench("conversation-" + name[:-5])
        d = Door(b)
        ask = None
        if name == "approve.json":
            ask = build(d, "awaiting", "ask")
            write_payload(b, ask)
        d.close()
        s = Service(b)

        def restart():
            nonlocal s
            s.kill()
            s = Service(b)

        known = {"run": secrets.token_hex(5), "address": f"127.0.0.1:{b.port}", "hash": HASH}
        known["ask"] = ask or "q-" + "0" * 32
        try:
            run_conversation(play, doc, s, restart, known)
        except Fail:
            raise
        except Exception as e:
            raise Fail(f"conversation {name}: {type(e).__name__}: {e} at {known.get('at')}") from e
        s.close()
        no_systemd(b)
    return f"{len(names)} conversations PASS"


NORM = [(re.compile(r"q-[0-9a-f]{32}"), "q-X"), (re.compile(r"velody-pod-[0-9a-f]{32}"), "pod-X"), (re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ"), "T"), (re.compile(r"[0-9a-f]{64}"), "H")]


def norm(x):
    """Ids, times and hashes as placeholders, and no message text: what an example and a live answer must agree on."""
    if isinstance(x, dict):
        return {k: norm(v) for k, v in x.items() if k != "message"}
    if isinstance(x, list):
        return "<list>"  # counts differ: the live answer has as many as the file holds
    if isinstance(x, bool):
        return x
    if isinstance(x, int):
        return 0  # every number of the live answer is a number
    if isinstance(x, str):
        for pat, to in NORM:
            x = pat.sub(to, x)
    return x


def check_contracts(b, copy, mode):
    # Use the judge's isolated interpreter, not a PATH lookup or imports from the
    # copy. File capture keeps the wait cancellable without a second pipe reader.
    args = [sys.executable, "-I", "-B", str(Path(copy) / "check.py"), mode]
    with tempfile.TemporaryFile("w+", encoding="utf-8", dir=b.dir) as out, tempfile.TemporaryFile("w+", encoding="utf-8", dir=b.dir) as err:
        proc = b.spawn(args, cwd=copy, stdin=subprocess.DEVNULL, stdout=out, stderr=err)
        try:
            status = b.wait(proc, 240)
        finally:
            b.reap(proc)
        out.seek(0)
        err.seek(0)
        return subprocess.CompletedProcess(args, status, out.read(), err.read())


EXCHANGE = {
    "get-health-200",
    "get-health-503",
    "get-job-200",
    "get-jobs-200",
    "get-news-200",
    "get-news-410",
    "post-approve-200",
    "post-cancel-200",
    "post-decline-200",
    "post-jobs-200",
    "post-jobs-201",
    "post-resolve-200",
    "post-retry-200",
    "post-retry-201",
    "post-told-200",
    *(f"error-{n}" for n in (400, 401, 403, 404, 405, 408, 409, 413, 422, 429, 500, 503)),
}


def differences(a, b):
    """Count distinct JSON paths, including array indices and type changes."""
    if type(a) is not type(b):
        return 1
    if isinstance(a, dict):
        return len(a.keys() ^ b.keys()) + sum(differences(a[k], b[k]) for k in a.keys() & b.keys())
    if isinstance(a, list):
        return abs(len(a) - len(b)) + sum(differences(x, y) for x, y in zip(a, b))
    return int(a != b)


def contract_examples(line, direction, expected):
    import jsonschema

    root = CONTRACTS / line
    schema = json_object((root / f"{direction}.schema.json").read_bytes())
    defs = schema["$defs"]
    ok(set(defs) == expected, f"{line}/{direction}: missing or unexpected definitions {set(defs) ^ expected}")
    whole = jsonschema.Draft202012Validator(schema)
    exdir = root / "examples" / direction
    examples = {}
    for name in sorted(expected):
        one = jsonschema.Draft202012Validator({"$defs": defs, "$ref": f"#/$defs/{name}"})
        valids = sorted(exdir.glob(f"{name}-valid*.json"))
        invalids = sorted(exdir.glob(f"{name}-invalid-*.json"))
        ok(valids and invalids, f"{name}: missing valid or refusal example")
        good = []
        for path in valids:
            obj = json_object(path.read_bytes())
            ok(one.is_valid(obj) and whole.is_valid(obj), f"{path.name}: invalid for its own definition or the line")
            if name == "post-jobs-201" and not obj["request"]["body"]["replaces"]:
                ok(obj["response"]["body"]["replaced"] == [], f"{path.name}: unrequested replacement")
            good.append(obj)
            if name not in examples or path.name == f"{name}-valid.json":
                examples[name] = obj
        for path in invalids:
            obj = json_object(path.read_bytes())
            ok(not one.is_valid(obj) and not whole.is_valid(obj), f"{path.name}: refusal accepted by its definition or by the line")
            ok(any(differences(v, obj) == 1 for v in good), f"{path.name}: not one JSON path from a valid {name}")
    return schema, examples


@row("the contract fits the live answers")
def the_contract_fits_the_live_answers():
    """The contract: queue/exchange and the worker's files pass the repo's check.py (lint, examples) on a copy;
    a kind that cannot come to be is refused; every `$def` has its examples; the service's live answers fit
    their `$def` and what the examples show."""
    play = runner()
    import jsonschema

    b = Bench("contract")
    with tempfile.TemporaryDirectory(prefix="contracts-", dir=b.dir) as copy:
        shutil.copytree(CONTRACTS, copy, dirs_exist_ok=True, ignore=shutil.ignore_patterns("__pycache__", "target"))
        lines = json.load(open(Path(copy) / "lines.json"))
        ok(
            lines["queue"]["directions"]["exchange"]["kind"] == "exchange"
            and lines["queue-worker"]["directions"]["order"]["kind"] == "files"
            and lines["queue-worker"]["directions"]["records"]["kind"] == "files",
            f"lines.json: {lines.get('queue')} {lines.get('queue-worker')}",
        )
        for mode in ("lint", "examples"):
            p = check_contracts(b, copy, mode)
            bad = [l for l in p.stdout.splitlines() if l.startswith("FAIL")]
            ok(p.returncode == 0 and not bad, f"check.py {mode}: {bad[:3]} {p.stderr[-300:]}")
            good = [l for l in p.stdout.splitlines() if l.startswith("ok ")]
            refused = [l for l in p.stdout.splitlines() if l.startswith("refused ")]
            tally = f"{len(good)} ok, {len(refused)} refused, 0 failed"
            ok(good and (mode != "examples" or refused) and p.stdout.splitlines()[-1] == tally, f"check.py {mode}: missing decisions or inconsistent tally: {p.stdout[-300:]}")
            CURRENT.n += len(good) + len(refused)
            print(f"check.py {mode}: {len(good)} ok, {len(refused)} refused, 0 FAIL", flush=True)
        lines["impossible-line"] = {"older": "gateway", "directions": {"never": {"kind": "cannot-come-to-be", "from": "gateway", "to": "queue"}}}
        with open(Path(copy) / "lines.json", "w") as altered:
            json.dump(lines, altered, indent=1)
        p = check_contracts(b, copy, "lint")
        ok(p.returncode == 1 and "impossible-line/never kind must be" in p.stdout, f"check.py lint accepted a kind that cannot come to be: {p.stdout[:300]} {p.stderr[-300:]}")
    schema, examples = contract_examples("queue", "exchange", EXCHANGE)
    contract_examples("queue-worker", "order", {"order"})
    contract_examples("queue-worker", "records", {"exit", "failure", "proposal", "receipt", "result", "result-strict"})
    d = Door(b)
    # the example of get-job-200 is a job whose order says when he asked (#335)
    jid = admit(d, "a", request=order("a")["request"] | {"asked": 1798340400})
    awaiting = [build(d, "awaiting", f"w{i}") for i in range(2)]
    failed = build(d, "failed", "f")
    uncertain = build(d, "uncertain", "u")
    d.close()
    for j in awaiting:
        write_payload(b, j)
    s = Service(b)
    c = s.client
    live = 0

    def fits(name, method, target, body=b"", **kw):
        nonlocal live
        parts = urlsplit(target)
        query = {k: v[0] for k, v in parse_qs(parts.query, keep_blank_values=True).items()}
        status, headers, data, nonce, _ = c.raw(method, target, body, **kw)
        obj = try_json(data)
        got = {
            "request": {"method": method, "path": parts.path, "query": query, "headers": kw.get("extra", {}), "body": try_json(body) or {}},
            "response": {"status": status, "headers": headers_of(headers), "body": obj},
        }
        defs = [n for n in schema["$defs"] if not list(jsonschema.Draft202012Validator({**schema, "$ref": f"#/$defs/{n}"}).iter_errors(got))]
        ok(name in defs, f"the answer to {method} {target} ({status}) fits {defs}, not {name}: {obj}")
        ex = examples[name]
        exb, ob = norm(ex["response"]["body"]), norm(obj)
        if (
            isinstance(exb.get("error"), str)
            and exb["error"] != ob.get("error")
            and isinstance(schema["$defs"][name]["properties"]["response"]["properties"]["body"]["properties"].get("error"), dict)
            and "enum" in schema["$defs"][name]["properties"]["response"]["properties"]["body"]["properties"]["error"]
        ):
            exb.pop("error")  # the $def names several codes: which one the live call gives is the call's
            ob.pop("error", None)
        ok(play.matches(exb, ob), f"the example of {name} shows what the service never answers: {play.said(ex['response']['body'])} against {play.said(obj)}")
        if name == "post-jobs-201" and not ex["request"]["body"]["replaces"]:
            ok(ex["response"]["body"]["replaced"] == obj["replaced"] == [], f"the example of {name} shows replacements the service never answers without a target")
        ok(
            play.matches(norm(ex["response"]["headers"]), norm(got["response"]["headers"])),
            f"the example of {name} names headers the service never sends: {ex['response']['headers']} against {got['response']['headers']}",
        )
        live += 1

    fits("get-health-200", "GET", "/v1/health")
    fits("error-503", "POST", "/v1/jobs", json.dumps(order("x")).encode(), extra={"Idempotency-Key": "k-x"})
    denied = Stream(c, 0)
    ok(denied.status == 503 and denied.proof_ok() and json.loads(denied.body)["error"] == "snapshot_required", "contract gate stream lacks a signed snapshot_required denial")
    fits("get-jobs-200", "GET", "/v1/jobs?order_no=0&after=0&episode=")
    body = json.dumps(order("x")).encode()
    fits("post-jobs-201", "POST", "/v1/jobs", body, extra={"Idempotency-Key": "k-x"})
    fits("post-jobs-200", "POST", "/v1/jobs", body, extra={"Idempotency-Key": "k-x"})
    fits("error-409", "POST", "/v1/jobs", json.dumps(order("x", about="z")).encode(), extra={"Idempotency-Key": "k-x"})
    fits("error-422", "POST", "/v1/jobs", json.dumps(order("y", kind="nope")).encode(), extra={"Idempotency-Key": "k-y"})
    fits("error-413", "POST", "/v1/jobs", b" " * 16385, extra={"Idempotency-Key": "k-y"})
    fits("error-400", "POST", "/v1/jobs", b"{nope", extra={"Idempotency-Key": "k-y"})
    fits("get-job-200", "GET", f"/v1/jobs/{jid}")
    fits("error-404", "GET", "/v1/jobs/q-" + "0" * 32)
    fits("error-405", "GET", f"/v1/jobs/{jid}/cancel")
    fits("post-cancel-200", "POST", f"/v1/jobs/{jid}/cancel")
    fits("post-told-200", "POST", f"/v1/jobs/{jid}/told", b'{"state":"cancelled"}')
    fits("error-409", "POST", f"/v1/jobs/{jid}/retry")
    fits("post-approve-200", "POST", f"/v1/jobs/{awaiting[0]}/effects/1/approve", json.dumps({"payload_hash": HASH}).encode())
    fits("post-decline-200", "POST", f"/v1/jobs/{awaiting[1]}/effects/1/decline")
    fits("post-resolve-200", "POST", f"/v1/jobs/{uncertain}/resolve", b'{"effect":1,"answer":"dismiss"}')
    fits("post-retry-201", "POST", f"/v1/jobs/{failed}/retry")
    fits("post-retry-200", "POST", f"/v1/jobs/{failed}/retry")
    stream = Stream(c, 0)
    ok(stream.status == 200 and stream.proof_ok() and stream.event_stream(), f"a stream for the contract: {stream.status} {stream.headers}")
    kind, item = stream.next(5.0)
    got = {
        "request": {"method": "GET", "path": "/v1/news", "query": {"after": "0"}, "headers": {}, "body": {}},
        "response": {"status": 200, "headers": headers_of(stream.headers), "body": stream.block.decode("utf-8")},
    }
    ok(
        kind == "data" and not list(jsonschema.Draft202012Validator({**schema, "$ref": "#/$defs/get-news-200"}).iter_errors(got)),
        f"the stream's answer does not fit get-news-200: {kind} {got['response']['headers']}",
    )
    with closing(Reader(b.home)) as r:
        ok(item["seq"] == r.value("SELECT min(seq) FROM news"), "contract stream skipped the first news row")
    stream.cut()
    latest = r_latest(b)
    gone = Stream(c, latest + 1)
    ok(
        gone.status == 410
        and not list(
            jsonschema.Draft202012Validator({**schema, "$ref": "#/$defs/get-news-410"}).iter_errors(
                {
                    "request": {"method": "GET", "path": "/v1/news", "query": {"after": str(latest + 1)}, "headers": {}, "body": {}},
                    "response": {"status": 410, "headers": headers_of(gone.headers), "body": try_json(gone.body)},
                }
            )
        ),
        f"a 410 does not fit get-news-410: {gone.body[:100]}",
    )
    fits("error-401", "GET", "/v1/health", sign=False)
    fits("error-403", "GET", "/v1/health", extra={"Origin": "https://example.invalid"})
    s.close()
    no_systemd(b)
    ok(live + 2 == 24, f"expected 24 live exchanges, got {live + 2}")
    return f"27 exchange and 7 worker definitions with paired examples, lint and examples ok, {live + 2} live answers fit their $def"


def r_latest(b):
    r = Reader(b.home)
    v = r.value("SELECT seq FROM sqlite_sequence WHERE name='news'")
    r.close()
    return v


# ---- running ----


def run_row(run):
    t0 = time.monotonic()
    box = {}

    def go():
        CURRENT.n = 0
        CURRENT.run = run
        try:
            with ExitStack() as CURRENT.resources:
                box["note"] = ROWS[run.name]()
        except Fail as e:
            box["fail"] = str(e)
        except Exception as e:  # a crash of a row is a failure of the row, never of the run
            box["error"] = f"{type(e).__name__}: {e} @ {traceback.format_exc().splitlines()[-3][:160]}"
        box["n"] = CURRENT.n

    try:
        run.room = tempfile.mkdtemp(prefix="interface-run-")
        run.worker = threading.Thread(target=go, daemon=True)
        run.worker.start()
        while run.worker.is_alive() and not _INTERRUPTED:
            left = t0 + ROW_LIMIT - time.monotonic()
            if left <= 0:
                break
            run.worker.join(min(left, 0.2))
        timed_out = run.worker.is_alive()
    finally:
        problems = run.cleanup()
    if _INTERRUPTED:
        status, note = "FAIL", f"interrupted by signal {_INTERRUPTED}"
    elif timed_out:
        status, note = "FAIL", f"the row did not end within {ROW_LIMIT} s"
    elif "fail" in box:
        status, note = "FAIL", box["fail"]
    elif "error" in box:
        status, note = "FAIL", box["error"]
    else:
        status, note = "PASS", box["note"]
    n = box.get("n", 0)
    if n == 0 and status == "PASS":
        status, note = "FAIL", "nothing was checked"
    if problems:
        status, note = "FAIL", f"cleanup: {'; '.join(problems)}; {note}"
    note = "".join(c if c.isprintable() else " " for c in note)
    return status, f"{note} ({n} checks, {time.monotonic() - t0:.1f} s)"


def main(argv):
    if not os.environ.get("QUEUE_BIN") or not os.environ.get("STORE_DRIVE"):
        print("QUEUE_BIN and STORE_DRIVE are required", file=sys.stderr)
        return 2
    wanted = argv or sorted(ROWS)
    unknown = [w for w in wanted if w not in ROWS]
    if unknown:
        print(f"unknown rows: {unknown}; rows: {sorted(ROWS)}")
        return 2
    runs = [_RowRun(name) for name in wanted]

    def cleanup():
        return [problem for run in runs for problem in run.cleanup()]

    atexit.register(cleanup)
    try:
        with concurrent.futures.ThreadPoolExecutor(min(8, len(wanted))) as pool:
            lines = list(pool.map(run_row, runs))
    finally:
        problems = cleanup()
        if not problems:
            atexit.unregister(cleanup)
    for name, (status, note) in zip(wanted, lines):
        print(f"{status} {name}: {note}")
    failed = sum(1 for s, _ in lines if s != "PASS")
    print(f"{failed} failed, {len(lines) - failed} passed" + ("; LEFT BEHIND: " + ", ".join(problems) if problems else "; nothing left behind"))
    return 128 + _INTERRUPTED if _INTERRUPTED else int(bool(failed or problems))


def _interrupt(signum, _frame):
    # Keep the signal handler out of locks. Each row's watchdog performs teardown.
    global _INTERRUPTED
    _INTERRUPTED = signum


if __name__ == "__main__":
    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, _interrupt)
    sys.exit(main(sys.argv[1:]))
