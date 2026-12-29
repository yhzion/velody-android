#!/usr/bin/env python3
"""Queue startup, authentication and storage (Q2). Run via tests/judge/run.py.

The runner supplies the two built programs, loopback namespace, tool allowlist
and private Cargo registry. Arguments, if present, are exact row names.
"""

import contextlib
import errno
import functools
import hashlib
import hmac
import http.client
import json
import os
import re
import secrets
import shlex
import shutil
import signal
import socket
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path

QDIR = Path(__file__).resolve().parents[2]
ROOT = QDIR.parents[1]
TOKEN = b"made-up-example-token-0123456789"
KEY = hmac.new(TOKEN, b"velody-queue-key-v1", hashlib.sha256).digest()

# Version, default features, required features, whether the feature set is exact.
WANT = {
    "tokio": ("=1.55.0", False, {"macros", "rt-multi-thread", "net", "signal", "time", "sync", "io-util", "process"}, True),
    "axum": ("=0.8.9", False, {"http1", "json", "tokio"}, True),
    "rusqlite": ("=0.44.0", False, {"bundled", "backup"}, True),
    "serde": ("=1.0.230", True, {"derive"}, False),
    "serde_json": ("=1.0.157", True, set(), False),
    "tracing": ("=0.1.45", True, set(), False),
    "tracing-subscriber": ("=0.3.24", True, {"env-filter", "fmt"}, False),
    "thiserror": ("=2.0.24", True, set(), False),
    "hyper": ("=1.13.1", False, {"http1", "server"}, True),
    "hyper-util": ("=0.1.22", False, {"service", "tokio"}, True),
    "hmac": ("=0.13.0", True, set(), False),
    "sha2": ("=0.11.3", True, set(), False),
}

ROWS = {}


def row(name):
    def register(fn):
        ROWS[name] = fn
        return fn

    return register


class Fail(Exception):
    pass


def ok(cond, msg):
    if not cond:
        raise Fail(msg)


def sign(method, target, t, n, body=b""):
    msg = "\n".join(["velody-queue-request-v1", method, target, t, n, hashlib.sha256(body).hexdigest()])
    return hmac.new(KEY, msg.encode(), hashlib.sha256).hexdigest()


def proof(n):
    return hmac.new(KEY, ("velody-queue-answer-v1\n" + n).encode(), hashlib.sha256).hexdigest()


def do(port, method, target, headers, body, timeout=6.0):
    try:
        with contextlib.closing(http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)) as conn:
            conn.request(method, target, body=body or None, headers=headers)
            resp = conn.getresponse()
            hs = {k.lower(): v.strip() for k, v in resp.getheaders()}
            ok(len(resp.headers.get_all("X-Velody-Proof", [])) <= 1, "duplicate X-Velody-Proof")
            return resp.status, hs, resp.read()
    except (OSError, http.client.HTTPException) as exc:
        return None, {}, str(exc).encode()


def signed_req(svc, method="GET", target="/v1/health", body=b"", t=None, n=None, sig=None, extra=None, timeout=6.0):
    t, n = t or str(int(time.time())), n or secrets.token_hex(16)
    sig = sig if sig is not None else sign(method, target, t, n, body)
    headers = {"X-Velody-Time": t, "X-Velody-Nonce": n, "Authorization": "Velody-Queue " + sig}
    if extra:
        headers.update(extra)
    code, hs, got = do(svc.port, method, target, headers, body, timeout)
    return code, hs, got, t, n, sig


def error(res, status, code, where=""):
    got = f"{res[0]} {res[2][:160]!r}"
    ok(res[0] == status, f"expected {status} {code} {where}, got {got}")
    data = json.loads(res[2])
    ok(isinstance(data, dict) and data.get("error") == code, f"expected {code} {where}, got {got}")
    message = data.get("message")
    ok(isinstance(message, str) and message.strip() and len(message.splitlines()) == 1 and "\n" not in message and "\r" not in message, f"expected a one-line message, got {got}")
    return data


def want_proof(res, n):
    got = res[1].get("x-velody-proof", "")
    ok(got == proof(n), f"expected a valid X-Velody-Proof over the nonce as received, got {got or 'none'}")


def no_proof(res):
    ok("x-velody-proof" not in res[1], "unexpected X-Velody-Proof on an unsigned refusal")


def bad_401(where, res):
    error(res, 401, "bad_token", where)
    no_proof(res)


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def expect_closed(port):
    with socket.socket() as sock:
        sock.settimeout(2)
        reason = sock.connect_ex(("127.0.0.1", port))
        ok(reason == errno.ECONNREFUSED, f"expected connection refused on {port}, got {reason}")


def capture(args, cwd, env, timeout):
    # A timed-out Cargo invocation may still have a compiler or test running.
    proc = subprocess.Popen(args, cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, errors="replace", start_new_session=True)
    try:
        out, err = proc.communicate(timeout=timeout)
    finally:
        if proc.returncode is None:
            with contextlib.suppress(ProcessLookupError):
                os.killpg(proc.pid, signal.SIGKILL)
            proc.wait(timeout=5)
    return subprocess.CompletedProcess(args, proc.returncode, out, err)


class Case:
    """Only restarts and competing instances within the same row share this home."""

    def __init__(self, root, queue):
        self.root = Path(root)
        self.queue = queue
        self.prefix = "vqt-" + secrets.token_hex(4)
        self.data = self.root / "data"
        self.bin = self.root / "bin"
        for folder in (self.data, self.bin, self.root / "home", self.root / "run", self.root / "tmp"):
            folder.mkdir(mode=0o700)
        (self.bin / "python3").symlink_to(sys.executable)
        # Only the judge's tools see the runner's PATH. The service sees no manager.
        self.env = {"PATH": str(self.bin), "HOME": str(self.root / "home"), "XDG_RUNTIME_DIR": str(self.root / "run"), "TMPDIR": str(self.root / "tmp"), "LC_ALL": "C.UTF-8"}

    def tools(self):
        # judge_scope hands us one absolute tool directory. Don't search the
        # invoking user's PATH if someone launches the script outside run.py.
        path = os.environ["PATH"]
        ok(os.path.isabs(path) and os.pathsep not in path, "expected the runner's isolated tool directory")
        return {**self.env, "PATH": path}

    def listeners(self):
        # run.py gives this judge an empty network namespace. Count *all* TCP
        # listeners, including wildcard, IPv6 and any extra port on a child.
        out = capture(["ss", "-Hltn"], self.root, self.tools(), 10)
        ok(out.returncode == 0, f"ss failed: {out.stderr}")
        return [line.split()[3] for line in out.stdout.splitlines() if line.strip()]

    def cargo(self, cwd, command, *args, timeout=60):
        registry = os.environ.get("CARGO_HOME")
        ok(registry and Path(registry).is_absolute(), "expected the runner's private CARGO_HOME")
        env = {
            **self.tools(),
            "CARGO_HOME": registry,
            "CARGO_NET_OFFLINE": "true",
            "CARGO_TARGET_DIR": str(self.root / "target"),
            "CARGO_BUILD_JOBS": os.environ.get("CARGO_BUILD_JOBS", "3"),
            "CARGO_PROFILE_TEST_DEBUG": "0",
        }
        return capture(["cargo", command, "--locked", "--offline", *args], cwd, env, timeout)


class Svc:
    def __init__(self, case, tag="server", port=None, token=TOKEN):
        self.case = case
        self.data = case.data
        self.db = self.data / "queue.db"
        self.port = port or free_port()
        self.token_file = case.root / f"{tag}.token"
        if token is not None:
            self.token_file.write_bytes(token + b"\n" if token else b"")
            self.token_file.chmod(0o600)
        self.log_path = case.root / f"{tag}.log"
        self.waited = False

    def __enter__(self):
        env = {
            **self.case.env,
            "RUST_LOG": "info",
            "VELODY_QUEUE_HOME": str(self.data),
            "VELODY_QUEUE_PORT": str(self.port),
            "VELODY_QUEUE_UNIT_PREFIX": self.case.prefix,
            "VELODY_GATEWAY_TOKEN_FILE": str(self.token_file),
        }
        with self.log_path.open("wb") as log:
            self.proc = subprocess.Popen(self.case.queue, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT, env=env, cwd=self.case.root)
        return self

    def __exit__(self, kind, exc, tb):
        try:
            if kind is None and not self.waited:
                self.stop()
        finally:
            if self.proc.poll() is None:
                self.proc.kill()
                self.proc.wait(timeout=5)

    def last_log(self):
        return self.log_path.read_text(errors="replace").strip()[-500:] or "(empty log)"

    def wait_ready(self, status=200, timeout=15):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            if self.proc.poll() is not None:
                raise Fail(f"exit {self.proc.returncode} during start: {self.last_log()}")
            res = signed_req(self, timeout=2)
            if res[0] is not None:
                ok(res[0] == status, f"expected signed health {status}, got {res[0]} {res[2][:120]!r}")
                want_proof(res, res[4])
                return res
            time.sleep(0.05)
        raise Fail(f"signed health did not answer within {timeout}s: {self.last_log()}")

    def expect_exit(self, code, timeout=15):
        try:
            rc = self.proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            raise Fail(f"expected exit {code} within {timeout:.1f}s, still running: {self.last_log()}") from None
        self.waited = True
        ok(rc == code, f"expected exit {code}, got {rc}: {self.last_log()}")

    def stop(self, sig=signal.SIGTERM, timeout=10):
        ok(self.proc.poll() is None, f"unexpected exit {self.proc.returncode}: {self.last_log()}")
        self.proc.send_signal(sig)
        self.expect_exit(-sig if sig == signal.SIGKILL else 0, timeout)


def served(fn):
    @functools.wraps(fn)
    def wrap(case):
        with Svc(case) as svc:
            svc.wait_ready()
            return fn(svc)

    return wrap


def read_db(path):
    return contextlib.closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True))


def quick_check(path):
    with read_db(path) as db:
        results = db.execute("PRAGMA quick_check").fetchall()
        ok(results == [("ok",)], f"expected quick_check ok, got {results[:3]}")


def manifest(name):
    with (QDIR / name).open("rb") as src:
        return tomllib.load(src)


@row("S01")
def S01(case):
    """Pinned 1.100.1, velody-queue edition 2024 and lockfile."""
    channel = manifest("rust-toolchain.toml")["toolchain"]["channel"]
    ok(channel == "1.100.1", f"expected toolchain channel 1.100.1, got {channel!r}")
    pkg = manifest("Cargo.toml")["package"]
    ok((pkg.get("name"), pkg.get("edition")) == ("velody-queue", "2024"), f"expected velody-queue edition 2024, got {pkg.get('name')!r} {pkg.get('edition')!r}")
    ok(any(p["name"] == pkg["name"] and p["version"] == pkg["version"] for p in manifest("Cargo.lock")["package"]), "expected the queue package in Cargo.lock")


@row("S02")
def S02(case):
    """Pinned direct crates, feature flags and third-party notices."""
    man = manifest("Cargo.toml")
    ok("build-dependencies" not in man, "expected no [build-dependencies] section")
    # The tests trace the SQL of the store: the same pinned crate with one more feature, and nothing that ships.
    dev = {"rusqlite": {"version": WANT["rusqlite"][0], "default-features": False, "features": ["trace"]}}
    ok(man.get("dev-dependencies") == dev, f"expected only the test dependency {dev}, got {man.get('dev-dependencies')}")
    ok(not any(k == "target" or k.startswith("target.") for k in man), "expected no [target.*] sections")
    deps = man.get("dependencies", {})
    ok(set(deps) == set(WANT), f"expected direct deps {sorted(WANT)}, got {sorted(deps)}")
    for name, (ver, dfl, feats, exact) in WANT.items():
        d = deps[name]
        d = d if isinstance(d, dict) else {"version": d}
        ok(not d.get("optional") and not {"git", "path", "package", "registry"}.intersection(d), f"expected a direct registry dependency on {name}, got {d}")
        got = set(d.get("features", []))
        ok(d.get("version") == ver, f"expected {name} {ver!r}, got {d.get('version')!r}")
        ok(d.get("default-features", True) is dfl, f"expected {name} default-features {dfl}, got {d.get('default-features', True)}")
        ok(got == feats if exact else feats <= got, f"expected {name} features {'exactly' if exact else 'at least'} {sorted(feats)}, got {sorted(got)}")
    notices = (ROOT / "THIRD_PARTY_NOTICES.md").read_text()
    lines = re.sub(r"<!--.*?-->", "", notices, flags=re.S).splitlines()
    for name, (ver, *_r) in WANT.items():
        crate = re.compile(rf"(?<![\w-]){re.escape(name)}(?![\w-])")
        version = re.compile(rf"(?<![\w.+-]){re.escape(ver[1:])}(?![\w.+-])")
        ok(any(crate.search(line) and version.search(line) for line in lines), f"expected a notices line naming {name} {ver[1:]}")


@row("S03")
@served
def S03(svc):
    """Only the loopback listener; signed empty health schema 1."""
    addrs = svc.case.listeners()
    ok(addrs == [f"127.0.0.1:{svc.port}"], f"expected only 127.0.0.1:{svc.port}, got {addrs}")
    res = signed_req(svc)
    ok(res[0] == 200, f"expected signed health 200, got {res[0]} {res[2][:120]!r}")
    got = json.loads(res[2])
    ok(
        got == {"status": "ok", "schema": 1, "latest_seq": 0, "unfinished": 0} and all(type(got[key]) is int for key in ("schema", "latest_seq", "unfinished")),
        f"expected the 9.2 health body, got {res[2][:200]!r}",
    )
    want_proof(res, res[4])


@row("S04")
@served
def S04(svc):
    """Exact replay and reuse with different nonce case refused."""
    code, hs, body, t, n, s = signed_req(svc)
    ok(code == 200, f"expected the first signed request to answer 200, got {code}")
    bad_401("on replay of the same time, nonce and signature", signed_req(svc, t=t, n=n, sig=s))
    t2 = str(int(time.time()))
    ok(signed_req(svc, t=t2, n="ab" * 16)[0] == 200, "expected the first use of a lowercase nonce to answer 200")
    bad_401("on reuse of the same decoded nonce in upper case", signed_req(svc, t=t2, n="AB" * 16))


@row("S05")
@served
def S05(svc):
    """Stale and future timestamps refused."""
    now = int(time.time())
    bad_401("at time now-31", signed_req(svc, t=str(now - 31)))
    bad_401("at time now+32", signed_req(svc, t=str(int(time.time()) + 32)))


@row("S06")
@served
def S06(svc):
    """Signature binds method, path, query and body."""
    t, n = str(int(time.time())), secrets.token_hex(16)
    sig = sign("GET", "/v1/health", t, n, b"")
    for meth, tgt, body in (("GET", "/v1/unknown", b""), ("POST", "/v1/health", b""), ("GET", "/v1/health?x=1", b""), ("GET", "/v1/health", b"x")):
        bad_401(f"for {meth} {tgt} with the signature of GET /v1/health", signed_req(svc, method=meth, target=tgt, body=body, t=t, n=n, sig=sig))


@row("S07")
@served
def S07(svc):
    """Missing credentials, missing nonce and wrong signature: unsigned 401."""
    bad_401("with no authentication headers at all", do(svc.port, "GET", "/v1/health", {}, b""))
    t = str(int(time.time()))
    sig = sign("GET", "/v1/health", t, "0123456789abcdef0123456789abcdef", b"")
    bare = do(svc.port, "GET", "/v1/health", {"X-Velody-Time": t, "Authorization": "Velody-Queue " + sig}, b"")
    bad_401("with the nonce header missing", bare)
    bad_401("with an all-zero signature", signed_req(svc, sig="0" * 64))


@row("S08")
@served
def S08(svc):
    """Only accepted requests get proofs and consume nonces."""
    bad_401("with a caller-chosen nonce and a zero signature", signed_req(svc, n="0123456789abcdef0123456789abcdef", sig="0" * 64))
    bad_401("with a second caller-chosen nonce", signed_req(svc, n="a" * 32, sig="1" * 64))
    res = signed_req(svc, target="/v1/unknown", n="aB" * 16)
    error(res, 404, "not_found")
    want_proof(res, res[4])
    res = signed_req(svc, n="0123456789abcdef0123456789abcdef")
    ok(res[0] == 200, f"expected the nonce of a refused call (never cached) accepted with a valid signature, got {res[0]}")
    want_proof(res, res[4])


@row("S09")
@served
def S09(svc):
    """Both local Host values accepted and foreign Host refused with proof."""
    res = signed_req(svc, extra={"Host": "evil.example"})
    error(res, 403, "bad_host")
    want_proof(res, res[4])
    for host in (f"localhost:{svc.port}", f"127.0.0.1:{svc.port}"):
        res = signed_req(svc, extra={"Host": host})
        ok(res[0] == 200, f"expected Host {host} to answer 200, got {res[0]}")
        want_proof(res, res[4])


@row("S10")
@served
def S10(svc):
    """Origin refused with a signed 403."""
    res = signed_req(svc, extra={"Origin": "https://example.invalid"})
    error(res, 403, "bad_origin")
    want_proof(res, res[4])


@row("S11")
@served
def S11(svc):
    """Signed routing failures including queryless jobs: 422 invalid snapshot."""
    for meth, tgt, status, code in (("GET", "/v1/unknown", 404, "not_found"), ("POST", "/v1/health", 405, "method_not_allowed"), ("GET", "/v1/jobs", 422, "invalid")):
        res = signed_req(svc, method=meth, target=tgt)
        data = error(res, status, code, f"for {meth} {tgt}")
        ok(set(data) == {"error", "message"}, f"unexpected error body for {tgt}: {data}")
        if status == 422:
            ok(data["message"].startswith("snapshot"), f"expected the missing snapshot counters, got {data}")
        want_proof(res, res[4])


@row("S12")
@served
def S12(svc):
    """Header and body limits enforced before authentication."""
    res = signed_req(svc, extra={"X-Pad": "a" * 9000})
    error(res, 413, "headers_too_large", "for a 9 KB header block")
    no_proof(res)
    res = signed_req(svc, method="POST", body=b"x" * (16384 + 1024))
    error(res, 413, "body_too_large", "for a 17 KiB body")
    no_proof(res)
    ok(signed_req(svc)[0] == 200, "expected a normal signed health request to still answer 200")


def prepare_db(svc, version):
    with contextlib.closing(sqlite3.connect(svc.db)) as db:
        db.execute(f"PRAGMA user_version = {version}")
        db.commit()
    ok(svc.db.stat().st_size > 0, "expected a pre-existing SQLite file")


def backups(svc):
    return sorted((svc.data / "backups").glob("pre-migration-*.db"))


@row("S13")
def S13(case):
    """Existing v0 migrated through v2 in WAL mode, with one untouched v0 backup."""
    svc = Svc(case)
    prepare_db(svc, 0)
    with svc:
        svc.wait_ready()
        with read_db(svc.db) as db:
            tables = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
            expected = {"meta", "jobs", "order_keys", "attempts", "effects", "slots", "news", "stray_limits", "sqlite_sequence"}
            ok(tables == expected, f"unexpected or missing v2 tables: {sorted(tables ^ expected)}")
            cols = [(r[1], r[2], r[3], r[5]) for r in db.execute("PRAGMA table_info(meta)")]
            ok(cols == [("key", "TEXT", 0, 1), ("value", "TEXT", 1, 0)], f"unexpected meta columns: {cols}")
            version = db.execute("PRAGMA user_version").fetchone()[0]
            ok(version == 2, f"expected user_version 2 after both migrations, got {version}")
            boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
            meta = dict(db.execute("SELECT key, value FROM meta"))
            ok(meta == {"boot_id": boot, "order_no": "0", "gap_seq": "0"}, f"unexpected initial meta rows: {meta}")
            mode = db.execute("PRAGMA journal_mode").fetchone()[0]
            ok(mode == "wal", f"expected journal_mode wal, got {mode!r}")
        saved = backups(svc)
        ok(len(saved) == 1, f"expected exactly one pre-migration backup, got {saved}")
        with saved[0].open("rb") as backup:
            ok(backup.read(16) == b"SQLite format 3\0", "expected a SQLite backup, not an empty file")
        with read_db(saved[0]) as db:
            ok(
                db.execute("PRAGMA user_version").fetchone() == (0,) and not db.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall(),
                "expected the backup at user_version 0 with no tables",
            )
        original = saved[0].stat()
    with Svc(case, "restart") as again:
        again.wait_ready()
        ok(backups(again) == saved and saved[0].stat().st_ino == original.st_ino and saved[0].stat().st_mtime_ns == original.st_mtime_ns, "backup added or replaced on restart")


# The mutation and the two values the live assertion must compare. Distinct
# timeouts and checkpoint counts also distinguish stale builds of these mutants.
PRAGMAS = {
    "journal_mode": ("WAL", "DELETE", '"delete"', '"wal"'),
    "synchronous": ("FULL", "NORMAL", "1", "2"),
    "foreign_keys": ("ON", "OFF", "0", "1"),
    "busy_timeout": ("1000", "1001", "1001", "1000"),
    "wal_autocheckpoint": ("1000", "1002", "1002", "1000"),
    "journal_size_limit": ("67108864", "67108863", "67108863", "67108864"),
}


def uncomment(text):
    # Keep offsets into the unmodified source for the single-value edits.
    return re.sub(r"//[^\n]*|/\*.*?\*/", lambda m: " " * len(m[0]), text, flags=re.S)


@row("S14")
def S14(case):
    """Live crate pragma test passed, then caught all six individual mutations."""
    # Copy only the build inputs and the restored integration test. Never copy
    # target, CI scripts, local Cargo configuration or a writable source link.
    crate = case.root / "crate"
    (crate / "tests").mkdir(parents=True)
    for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "tests/pragmas.rs"):
        shutil.copyfile(QDIR / name, crate / name)
    for name in ("src", "tests/support"):
        shutil.copytree(QDIR / name, crate / name, copy_function=shutil.copyfile)
    test = uncomment((crate / "tests/pragmas.rs").read_text())
    ok(not re.search(r"include_(?:str|bytes)\s*!|read_to_string|fs\s*::\s*read\b", test), "the pragmas test must query a live connection, not read the source")
    ok(re.search(r"\bvelody_queue::(?:db::)?open\b", test) and re.search(r"\bopen\s*\(", test), "expected the pragmas test to call the crate's open entry")
    ok(not re.search(r"Connection\s*::\s*open|rusqlite\s*::\s*connection", test, re.I), "the test must not build its own connection")
    source = crate / "src/db.rs"
    original = source.read_text()
    live = uncomment(original)
    args = (crate, "test", "--test", "pragmas")
    out = case.cargo(*args, timeout=240)
    ok(out.returncode == 0 and re.search(r"test result: ok\. [1-9]\d* passed", out.stdout), f"expected the unmodified pragmas test to run and pass: {(out.stdout + out.stderr)[-500:]}")
    for name, (old, new, observed, expected) in PRAGMAS.items():
        ok(re.search(rf"\bPRAGMA\s+{name}\b", test, re.I), f"missing live query of {name}")
        pattern = rf"\bPRAGMA\s+{name}\s*=\s*({old})\b"
        if name == "busy_timeout" and re.search(r"\.busy_timeout\(BUSY_TIMEOUT\)", live):
            pattern = r"\bBUSY_TIMEOUT\s*:\s*Duration\s*=\s*Duration::(from_secs\(1\))"
            new = "from_millis(1001)"
        match = re.search(pattern, live)
        ok(match, f"expected a live setting for {name} = {old} in src/db.rs")
        # Always start from the original, not the preceding mutant. The target
        # is shared by these seven invocations only and is outside the copy.
        source.write_text(original[: match.start(1)] + new + original[match.end(1) :])
        out = case.cargo(*args)
        comparison = rf"left:\s*{re.escape(observed)}\s+right:\s*{re.escape(expected)}(?=\s|$)"
        ok(
            out.returncode != 0 and "test result: FAILED" in out.stdout and "tests/pragmas.rs:" in out.stdout and re.search(comparison, out.stdout),
            f"expected the live assertion to catch {name} = {new}, exit {out.returncode}: {(out.stdout or out.stderr)[-500:]}",
        )


def check_modes(svc):
    saved = backups(svc)
    ok(len(saved) == 1, f"expected one pre-migration backup, got {saved}")
    dirs = [svc.data, svc.data / "backups", svc.data / "work"]
    files = [svc.db, svc.data / "queue.lock", svc.data / "queue.db-wal", svc.data / "queue.db-shm", *saved]
    for path in dirs + files:
        mode = path.lstat().st_mode
        expected = stat.S_IFDIR | 0o700 if path in dirs else stat.S_IFREG | 0o600
        ok(mode == expected, f"expected {path.name} mode {expected:o}, got {mode:o}")


@row("S15")
def S15(case):
    """Private directories and files, including WAL and backup; broader modes corrected."""
    svc = Svc(case)
    prepare_db(svc, 0)
    with svc:
        svc.wait_ready()
        check_modes(svc)
    for name in ("", "backups", "work"):
        (svc.data / name).chmod(0o755)
    for name in ("queue.db", "queue.lock"):
        (svc.data / name).chmod(0o644)
    with Svc(case, "restart") as again:
        again.wait_ready()
        check_modes(again)


@row("S16")
@served
def S16(svc):
    """Second writer exited 5 with one lock line; only the first served."""
    with Svc(svc.case, "second") as second:
        second.expect_exit(5)
        lines = [ln for ln in second.log_path.read_text(errors="replace").splitlines() if ln.strip()]
        ok(len(lines) == 1 and "lock" in lines[0].lower(), f"expected exactly one lock log line, got {lines!r}")
        svc.wait_ready()
        expect_closed(second.port)


@row("S17")
def S17(case):
    """Taken bind port caused exit 4 without a fallback listener."""
    with socket.socket() as holder:
        holder.bind(("127.0.0.1", 0))
        holder.listen(1)
        port = holder.getsockname()[1]
        before = case.listeners()
        ok(before == [f"127.0.0.1:{port}"], f"expected the holder alone, got {before}")
        with Svc(case, port=port) as svc:
            svc.expect_exit(4)
            after = case.listeners()
            ok(after == before, f"expected only the holder after bind refusal, got {after}")


@row("S18")
def S18(case):
    """Schema 99 refused with exit 3, both versions logged and database untouched."""
    svc = Svc(case)
    prepare_db(svc, 99)
    before = svc.db.read_bytes()
    with svc:
        svc.expect_exit(3)
        log = svc.last_log()
        ok(svc.db.read_bytes() == before, "the future-schema database file was modified")
        ok(re.search(r"\b99\b.*\b2\b", log), f"expected the log to name versions 99 and 2, got {log}")
        extras = list(svc.data.glob("queue.db-*")) + list((svc.data / "backups").glob("*"))
        ok(not extras, f"expected no sidecar or backup files, found {extras}")


@row("S19")
def S19(case):
    """Missing and empty token files caused exit 2 without service."""
    for label, token in (("missing", None), ("empty", b"")):
        with Svc(case, label, token=token) as svc:
            svc.expect_exit(2, timeout=10)
            expect_closed(svc.port)


@row("S20")
@served
def S20(svc):
    """Clean SIGTERM within ten seconds, quick_check and signed restart."""
    svc.stop()
    quick_check(svc.db)
    with Svc(svc.case, "restart") as again:
        again.wait_ready()


@contextlib.contextmanager
def partial_request(svc):
    with socket.create_connection(("127.0.0.1", svc.port), timeout=5) as hang:
        hang.sendall(f"GET /v1/health HTTP/1.1\r\nHost: 127.0.0.1:{svc.port}\r\n".encode())
        # The next connection has been accepted, so the first isn't merely
        # waiting in the listener backlog when the signal arrives.
        svc.wait_ready()
        yield


@row("S21")
@served
def S21(svc):
    """Authenticated calls during shutdown got 503 stopping with proof."""
    with partial_request(svc):
        end = time.monotonic() + 10
        svc.proc.terminate()
        time.sleep(0.05)
        seen = 0
        while svc.proc.poll() is None and time.monotonic() < end:
            res = signed_req(svc, method="POST", target="/v1/jobs", timeout=2)
            if res[0] is None:
                break
            error(res, 503, "stopping", "after SIGTERM")
            want_proof(res, res[4])
            seen += 1
            if seen == 2:
                break
            time.sleep(0.05)
        ok(seen, f"never saw 503 stopping after SIGTERM: {svc.last_log()}")
    svc.expect_exit(0, timeout=max(0, end - time.monotonic()))


@row("S22")
def S22(case):
    """Simultaneous starts produced one serving winner and one exit 5."""
    with socket.socket() as reserved:
        reserved.bind(("127.0.0.1", 0))
        a = Svc(case, "a", port=reserved.getsockname()[1])
        b = Svc(case, "b")
    with a, b:
        end = time.monotonic() + 15
        while a.proc.poll() is None and b.proc.poll() is None and time.monotonic() < end:
            time.sleep(0.05)
        alive = [s for s in (a, b) if s.proc.poll() is None]
        ok(len(alive) == 1, f"expected exactly one survivor, a={a.proc.returncode} b={b.proc.returncode}")
        winner = alive[0]
        loser = b if winner is a else a
        loser.expect_exit(5)
        winner.wait_ready()
        expect_closed(loser.port)


def boot_id(svc):
    with read_db(svc.db) as db:
        result = db.execute("SELECT value FROM meta WHERE key='boot_id'").fetchone()
        ok(result, "expected a boot_id row in meta")
        return result[0]


@row("S23")
@served
def S23(svc):
    """SIGKILL recovery passed quick_check and retained boot_id."""
    before = boot_id(svc)
    svc.stop(signal.SIGKILL)
    quick_check(svc.db)
    with Svc(svc.case, "restart") as again:
        again.wait_ready()
        after = boot_id(again)
        ok(after == before, f"expected boot_id kept across restart, got {before} -> {after}")


@row("S24")
@served
def S24(svc):
    """Bounded clean SIGTERM even with a request left hanging."""
    with partial_request(svc):
        time.sleep(0.3)
        svc.stop(timeout=11)


# This is the entire tool surface of the queue steps. There is deliberately
# no real cargo, interpreter, judge script or queue checkout in the CI fixture.
CI_TOOL = r"""
set -eu
[[ "$PWD" == "$CRATE" ]] || exit 90
tool=${0##*/}
{ printf '%s' "$tool"; printf '\t%s' "$@"; printf '\n'; } >> "$TRACE"
if [[ $tool == date ]]; then
    if [[ -e "$CLOCK" ]]; then echo 107; else : > "$CLOCK"; echo 100; fi
elif [[ $tool == cargo && $1 == test && $FAIL_AT == test ]]; then
    echo 'test zz_accept_broken ... FAILED'
    exit 101
elif [[ $tool == python3 && $FAIL_AT == judge ]]; then
    echo 'RED queue judge'
    exit 1
fi
"""


# Accept only these complete, single-line shell forms. In particular a '#'
# inside quotes is not a comment and must not hide an unchecked substitution.
# Allow '|| true' on tool calls so the failing double tests that path too.
CI_FORMS = (
    r"set -[eu]+o pipefail",
    r'echo "\$HOME/\.cargo/bin" >> "\$GITHUB_PATH"',
    r'export PATH="\$HOME/\.cargo/bin:\$PATH"',
    r"start=\$\(date \+%s\)",
    r'echo "Queue service took \$\(\(\$\(date \+%s\) - start\)\)s"',
    r"(?:cargo [\w .\-]+|python3 tests/judge/run\.py)(?:\s*\|\| (?:true|exit \d+))?",
)


def ci_step(case, step, *, setup=False, fail_at=""):
    script = step.get("run")
    ok(isinstance(script, str) and script.strip(), f"missing run block for {step['name']}")
    ok(step.get("shell", "bash") == "bash" and not step.get("continue-on-error") and "if" not in step, f"expected unconditional, failure-propagating bash step: {step['name']}")
    # Don't execute new shell programs, absolute paths or arbitrary command
    # substitutions on a workflow change. The doubles, not this safety check,
    # decide which commands ran, with which arguments and what exit status.
    for raw in script.split("\n"):
        line = raw.strip(" \t")
        if line and not line.startswith("#"):
            ok(any(re.fullmatch(form, line) for form in CI_FORMS), f"unexpected shell in {step['name']}: {raw}")
    box = Path(tempfile.mkdtemp(dir=case.root))
    crate = box / "backend/queue"
    home = box / "home"
    tools = box / "bin"
    cargo_bin = home / ".cargo/bin"
    for folder in (crate, tools, cargo_bin):
        folder.mkdir(parents=True)
    bash = shutil.which("bash", path=case.tools()["PATH"])
    ok(bash, "missing runner bash")
    for tool in (cargo_bin / "cargo", tools / "python3", tools / "date"):
        tool.write_text(f"#!{bash}\n" + CI_TOOL)
        tool.chmod(0o700)
    trace = box / "calls"
    trace.touch()
    pathfile = box / "github_path"
    pathfile.write_text("existing\n")
    env = {**case.env, "HOME": str(home), "PATH": str(tools), "GITHUB_PATH": str(pathfile), "CRATE": str(crate), "TRACE": str(trace), "CLOCK": str(box / "clock"), "FAIL_AT": fail_at}
    if not setup:
        ok(step.get("working-directory") == "backend/queue", f"expected backend/queue for {step['name']}")
    result = capture([bash, "--noprofile", "--norc", "-eo", "pipefail", "-c", script], box if setup else crate, env, 10)
    calls = [line.split("\t") for line in trace.read_text().splitlines()]
    if setup:
        ok(pathfile.read_text().splitlines() == ["existing", str(cargo_bin)], "Cargo path not appended to GITHUB_PATH")
    output = result.stdout + result.stderr
    if not fail_at:
        ok(result.returncode == 0, f"{step['name']} exited {result.returncode}: {output[-300:]}")
    else:
        marker = "test zz_accept_broken ... FAILED" if fail_at == "test" else "RED queue judge"
        ok(result.returncode > 0 and marker in output, f"expected {fail_at} failure to propagate, exit {result.returncode}: {output[-300:]}")
    return calls, output


@row("S25")
def S25(case):
    """CI ran both builds, fmt, clippy, tests and judges; failures propagated."""
    import yaml

    workflow = yaml.safe_load((ROOT / ".github/workflows/ci.yml").read_text())
    job = workflow["jobs"]["test"]
    ok(not job.get("continue-on-error") and "if" not in job, "expected an unconditional test job")
    steps = job["steps"]
    names = [step.get("name") for step in steps]
    required = ["Add Cargo to PATH", "Queue service, the two programs", "Backend unit tests", "Queue service"]
    for name in required:
        ok(names.count(name) == 1, f"expected one {name!r} step, got {names.count(name)}")
    indexes = [names.index(name) for name in required]
    ok(indexes == sorted(indexes), f"expected step order {required}, got indexes {indexes}")
    setup, build, backend, queue = (steps[i] for i in indexes)
    ok(backend.get("env", {}).get("CONTRACT_PLAY_NO_SKIP") == "1", "queue conversations may be skipped")
    ci_step(case, setup, setup=True)
    calls, _ = ci_step(case, build)
    ok(calls == [["cargo", "build", "--locked", "--bins"]], f"unexpected pre-backend build: {calls}")
    expected = [
        ["date", "+%s"],
        ["cargo", "fmt", "--check"],
        ["cargo", "clippy", "--locked", "--all-targets", "--", "-D", "warnings"],
        ["cargo", "test", "--locked"],
        ["cargo", "build", "--release", "--locked", "--bins"],
        ["python3", "tests/judge/run.py"],
        ["date", "+%s"],
    ]
    calls, output = ci_step(case, queue)
    ok(calls == expected, f"unexpected effective Queue service commands: {calls}")
    ok("Queue service took 7s" in output.splitlines(), f"expected elapsed time from date, got {output[-200:]}")
    for failure, count in (("test", 4), ("judge", 6)):
        calls, _ = ci_step(case, queue, fail_at=failure)
        ok(calls == expected[:count], f"expected CI to stop at failed {failure}, got {calls}")


@row("S26")
def S26(case):
    """Corrupt database stayed unchanged and served signed degraded replies until clean exit."""
    svc = Svc(case)
    corrupt = b"not-sqlite-at-all " + b"x" * 512
    svc.db.write_bytes(corrupt)
    with svc:
        res = svc.wait_ready(status=503, timeout=6)
        data = error(res, 503, "degraded")
        ok(data.get("reason") == "database_corrupt", f"expected database_corrupt, got {data}")
        res = signed_req(svc, target="/v1/unknown")
        error(res, 503, "degraded", "on an unknown path")
        want_proof(res, res[4])
        ok(svc.db.read_bytes() == corrupt, "the corrupt database was modified while degraded")
        svc.stop()
    ok(svc.db.read_bytes() == corrupt, "the corrupt database was modified on shutdown")


@row("S27")
@served
def S27(svc):
    """Good and refused credentials, proof, key and header labels absent from logs."""
    code, hs, body, t, n, sig = signed_req(svc)
    ok(code == 200, f"expected a well-signed health request to answer 200, got {code}")
    prf = hs.get("x-velody-proof", "")
    ok(prf == proof(n), "expected a valid proof on the good answer")
    bad = signed_req(svc, sig="deadbeef" * 8)
    bad_401("for the log check", bad)
    svc.stop()
    text = svc.log_path.read_bytes().lower()
    for needle, what in (
        (TOKEN, "token"),
        (KEY, "raw key"),
        (KEY.hex().encode(), "derived key"),
        (sig.encode(), "request signature"),
        (prf.encode(), "response proof"),
        (n.encode(), "request nonce"),
        (bad[4].encode(), "refused nonce"),
        (bad[5].encode(), "bad signature"),
    ):
        ok(needle.lower() not in text, f"the {what} appears in the service log")
    for label in ("authorization", "x-velody-time", "x-velody-nonce", "x-velody-proof", "velody-queue-request", "velody-queue-answer", "velody-queue-key"):
        ok(label.encode() not in text, f"the service log contains the text {label!r}")


PERMISSIVE = {"MIT", "Apache-2.0", "ISC", "Unlicense", "BSD-2-Clause", "BSD-3-Clause", "Unicode-3.0", "Zlib", "CC0-1.0"}


def permissive(expression):
    # Every operand must be permitted, even an alternative. Older registry
    # entries use slash for OR. An exception is never a licence on its own.
    if not isinstance(expression, str):
        return False
    tokens = iter(re.findall(r"[^\s()/]+|[()/]", expression))
    depth = 0
    need_license = True
    previous = None
    for token in tokens:
        if need_license:
            if token == "(":
                depth += 1
            elif token in PERMISSIVE:
                need_license = False
            else:
                return False
        elif token == ")" and depth:
            depth -= 1
        elif token in ("AND", "OR", "/"):
            need_license = True
        elif token == "WITH" and previous in PERMISSIVE:
            if next(tokens, None) != "LLVM-exception":
                return False
        else:
            return False
        previous = token
    return not need_license and depth == 0


@row("S28")
def S28(case):
    """Every third-party lockfile entry has a cached permissive SPDX expression."""

    def identity(pkg):
        return pkg["name"], pkg["version"], pkg.get("source")

    package = manifest("Cargo.toml")["package"]
    locked = {identity(p) for p in manifest("Cargo.lock")["package"]} - {identity(package)}
    ok(locked, "Cargo.lock has no third-party packages")
    # Ask Cargo for the full graph, including non-host dependencies. Its
    # package.license comes from the cached manifest, not a remote API.
    out = case.cargo(QDIR, "metadata", "--format-version", "1", "--all-features")
    ok(out.returncode == 0, f"locked offline cargo metadata failed: {out.stderr[-500:]}")
    licenses = {identity(pkg): pkg.get("license") for pkg in json.loads(out.stdout)["packages"]}
    offenders = []
    for key in locked:
        license_id = licenses.get(key)
        if not permissive(license_id):
            offenders.append(f"{key[0]} {key[1]}: {license_id or 'unknown'}")
    ok(not offenders, "unknown or non-permissive licences: " + "; ".join(sorted(offenders)))
    return f"Permissive SPDX licences for all {len(locked)} locked third-party packages."


def main(argv):
    try:
        queue, drive = (shlex.split(os.environ.get(key, "")) for key in ("QUEUE_BIN", "STORE_DRIVE"))
    except ValueError as exc:
        print(f"invalid QUEUE_BIN or STORE_DRIVE: {exc}", file=sys.stderr)
        return 2
    if not queue or not drive:
        print("QUEUE_BIN and STORE_DRIVE are required", file=sys.stderr)
        return 2
    selected = argv or list(ROWS)
    if len(selected) != len(set(selected)) or any(name not in ROWS for name in selected):
        print(f"unknown or duplicate row in {selected!r}; rows: {list(ROWS)}", file=sys.stderr)
        return 2
    failed = 0
    for name in selected:
        fn = ROWS[name]
        try:
            with tempfile.TemporaryDirectory(prefix=name + "-", dir=os.environ.get("TMPDIR") or os.environ["HOME"]) as root:
                detail = fn(Case(root, queue)) or fn.__doc__
        except Exception as exc:
            failed += 1
            reason = str(exc) if isinstance(exc, Fail) else f"{type(exc).__name__}: {exc}"
            detail = "".join(c if c.isprintable() else " " for c in reason[:1000]).strip()
            print(f"FAIL {name}: {detail or type(exc).__name__}", flush=True)
        else:
            print(f"PASS {name}: {detail}", flush=True)
    print(f"{failed} failed, {len(selected) - failed} passed")
    return int(bool(failed))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
