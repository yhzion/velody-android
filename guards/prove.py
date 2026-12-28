"""Puts what has gone wrong back into the code, one failure at a time in a copy of its own, and sees whether its guards go red.

    python3 guards/prove.py [words ...]     all, or the entries whose place or cause holds one of the words
    python3 guards/prove.py --wide          asks the general guards alone, those that know nothing of the failure: how many they would have stopped by themselves
    python3 guards/prove.py --app           those of the app instead, one after another: Gradle takes its time
    python3 guards/prove.py --rust [words]  the Rust half of each entry, in copies that keep their build: ``cargo --locked --offline``, at most four at once
    python3 guards/prove.py --wide --rust   the general Rust guards alone: every denied lint, ``check:rust``, and tests in ``guard_*`` files or modules

A guard that stays green is no guard, whatever its name says. An entry whose ``old`` words are not in the code any more is stale: the code has moved on, and
somebody has to say how the failure would look today."""

from __future__ import annotations

import ast
import hashlib
import json
import os
import re
import resource
import selectors
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from difflib import SequenceMatcher
from pathlib import Path

import ledger

ROOT = ledger.ROOT
AT_ONCE = int(os.environ.get("VELODY_TESTS_AT_ONCE", "10"))
NEEDED = ("backend", "tools", "deploy", "guards", "app/src", "CHANGELOG.md", "README.md", "gradle.properties", "ruff.toml", "pyrightconfig.json", ".github", "docs", ".basedpyright")


def copy(to: Path, *, native_build: bool = True) -> None:
    listed = subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, text=True, check=True, timeout=60)
    for name in filter(None, listed.stdout.split("\0")):
        if name.startswith(NEEDED) and (ROOT / name).is_file():
            if not native_build and not (ROOT / name).resolve().is_relative_to(ROOT):
                raise ValueError(f"proof input outside the checkout: {name}")
            (to / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name, to / name)
    if native_build and (native := ROOT / "backend/.native").is_dir():
        shutil.copytree(native, to / "backend/.native")


def replants(one: dict) -> list[dict]:
    return ledger.replants(one)


def plant_list(where: Path, items: list[dict]) -> str:
    """Puts the failure back. Says what is wrong when it cannot."""
    for r in items:
        file = where / r["file"]
        if not file.resolve().is_relative_to(where.resolve()):
            return f"replant is outside the copy: {r['file']}"
        text = file.read_text() if file.is_file() else ""
        if text.count(r["old"]) != 1:
            return f"stale: {r['file']} holds {text.count(r['old'])} times {r['old'][:60]!r}"
        text = text.replace(r["old"], r["new"])
        file.write_text(text)
        if file.suffix == ".py":
            try:
                ast.parse(text)
            except SyntaxError as exc:
                return f"what is put back is no Python: {r['file']}:{exc.lineno}"
        elif file.suffix in (".js", ".mjs") and subprocess.run(["node", "--check", str(file)], stdin=subprocess.DEVNULL, capture_output=True, timeout=30).returncode:
            return f"what is put back is no JavaScript: {r['file']}"
    return ""


def plant(where: Path, one: dict) -> str:
    return plant_list(where, replants(one))


def command(guard: str, one: dict) -> list[str]:
    kind, _, name = guard.partition(":")
    files = [r["file"] for r in replants(one)]
    match kind:
        case "test":
            return [sys.executable, "-m", "unittest", name]
        case "ruff":
            return ["ruff", "check", "--no-cache", "--select", name, *files]
        case "rule":
            return [sys.executable, "guards/rules.py"]
        case "types":
            return [sys.executable, "guards/run.py", "types"]
        case "script":
            return [sys.executable, "guards/run.py", "scripts"]
        case "check":
            return [sys.executable, f"guards/{name}.py"]
    raise ValueError(guard)


def red(where: Path, guard: str, one: dict) -> bool:
    """Whether the guard fails, and because of what it looks at: a test that could not even be loaded has not looked."""
    env = {**os.environ, "PYTHONPATH": os.pathsep.join(map(str, (where / "backend/tests", where / "backend"))),
           "PYTHONDONTWRITEBYTECODE": "1", "VELODY_GIT": str(ROOT)}
    try:
        done = subprocess.run(command(guard, one), cwd=where / "backend" if guard.startswith("test:") else where, env=env, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", timeout=240)
        return done.returncode != 0 and "unittest.loader._FailedTest" not in done.stdout
    except subprocess.TimeoutExpired:
        return True  # it hangs: CI would have said so


def prove(one: dict) -> tuple[dict, str, float]:
    """(entry, "" when every guard that can be asked here went red, seconds)"""
    began = time.monotonic()
    with tempfile.TemporaryDirectory(prefix="replant-") as folder:
        where = Path(folder)
        copy(where)
        asked = [g for g in one["guards"] if not g.startswith(("app:", "lint:"))]
        if trouble := plant(where, one):
            return one, trouble, time.monotonic() - began
        green = [g for g in asked if not red(where, g, one)]
        return one, f"stayed green: {', '.join(green)}" if green else "", time.monotonic() - began


def red_already(entries: list[dict]) -> list[str]:
    """Guards that are red with nothing put back: such a one proves nothing."""
    guards = sorted({g for e in entries for g in e["guards"] if not g.startswith(("app:", "lint:", "ruff:"))})
    with tempfile.TemporaryDirectory(prefix="as-it-is-") as folder, ThreadPoolExecutor(AT_ONCE) as pool:
        copy(Path(folder))
        return [g for g, bad in zip(guards, pool.map(lambda g: red(Path(folder), g, {}), guards)) if bad]


def wide(one: dict) -> tuple[dict, str, float]:
    """(entry, the general guards that see it, seconds)"""
    began, files = time.monotonic(), [r["file"] for r in replants(one)]
    python, page = any(f.endswith(".py") for f in files), any("/web/" in f for f in files)
    guards = ["rule:", "types:"] * python + [f"ruff:{','.join(ledger.tomllib.loads((ROOT / 'ruff.toml').read_text())['lint']['select'])}"] * python + ["script:"] * page
    guards += ["check:threads"] * any(f.endswith(".kt") for f in files) + ["check:services"] * any("systemd" in f for f in files)
    guards += [f"test:{f.stem}" for f in sorted((ROOT / "backend/tests").glob("test_guard_*.py"))] if python or page else []
    with tempfile.TemporaryDirectory(prefix="replant-") as folder:
        where = Path(folder)
        copy(where)
        if trouble := plant(where, one):
            return one, trouble, time.monotonic() - began
        return one, ", ".join(g.partition(":")[0] if g.startswith("ruff") else g.removesuffix(":") for g in guards if red(where, g, one)), time.monotonic() - began


RUST_TIMEOUT = int(os.environ.get("VELODY_RUST_TIMEOUT_S", "300"))
RUST_TEST_TIMEOUT = int(os.environ.get("VELODY_RUST_TEST_TIMEOUT_S", "120"))
RUST_WARM_TIMEOUT = int(os.environ.get("VELODY_RUST_WARM_TIMEOUT_S", "1500"))
RUST_AT_ONCE = max(1, min(4, AT_ONCE))
RUST_OUTPUT = 16 * 1024 * 1024


# Carry the installed toolchain and its offline downloads, not the user's HOME, credentials or PATH.
RUST_TOOLS = (
    "bash python3 git cargo cargo-clippy clippy-driver rustc rustup cc gcc clang c++ g++ as ld ar ranlib nm objcopy make cmake pkg-config "
    "sh env ip sed grep awk cut tr sort head tail cat chmod cp mv rm mkdir mktemp readlink realpath dirname basename touch uname true false sleep"
)


def rust_isolated(args: list[str]) -> int:
    if not (unshare := shutil.which("unshare")) or any(not shutil.which(tool) for tool in ("cargo", "ip", "sh")) or not Path("/usr/bin/setpriv").is_file():
        print("Rust proofs need unshare, cargo, ip, sh and setpriv", file=sys.stderr)
        return 1
    with tempfile.TemporaryDirectory(prefix="rust-proofs-") as folder:
        at = Path(folder)
        for name in ("bin", "home", "cargo", "tmp"):
            (at / name).mkdir()
        for tool in RUST_TOOLS.split():
            if path := shutil.which(tool):
                (at / "bin" / tool).symlink_to(Path(path).absolute())
        cargo = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
        (at / "cargo/registry").mkdir()
        for name in ("registry/index", "registry/cache"):
            if (cache := cargo / name).is_dir():
                (at / "cargo" / name).symlink_to(cache.absolute())
        env = {key: os.environ[key] for key in ("CARGO_BUILD_JOBS", "VELODY_TESTS_AT_ONCE", "VELODY_RUST_TIMEOUT_S", "VELODY_RUST_TEST_TIMEOUT_S", "VELODY_RUST_WARM_TIMEOUT_S") if key in os.environ}
        env.update(PATH=str(at / "bin"), HOME=str(at / "home"), CARGO_HOME=str(at / "cargo"), TMPDIR=str(at / "tmp"), RUSTUP_HOME=os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup")))
        env["CARGO_BUILD_JOBS"] = str(max(1, min(4, int(env.get("CARGO_BUILD_JOBS", "4")))))
        env["CARGO_NET_OFFLINE"] = "true"
        env["RUST_PROOF_PARENT_NET"] = os.readlink("/proc/self/ns/net")
        entry = 'import sys; sys.path.insert(0, "guards"); from prove import rust_main; sys.exit(rust_main(sys.argv[1:]))'
        command = [
            str(Path(unshare).absolute()),
            "--net",
            "--map-current-user",
            "--keep-caps",
            "--pid",
            "--fork",
            "--mount-proc",
            "--kill-child",
            "--",
            "sh",
            "-ec",
            'test "$(readlink /proc/self/ns/net)" != "$RUST_PROOF_PARENT_NET"; ip link set lo up; exec /usr/bin/setpriv --bounding-set=-all --inh-caps=-all --ambient-caps=-all --no-new-privs -- "$@"',
            "sh",
            sys.executable,
            "-IB",
            "-c",
            entry,
            *args,
        ]
        try:
            result = subprocess.run(command, cwd=ROOT, env=env, stdin=subprocess.DEVNULL, timeout=1800)
        except subprocess.TimeoutExpired:
            print("Rust proofs exceeded 30 minutes", file=sys.stderr)
            return 1
        return result.returncode


def selected(args: list[str]) -> list[dict]:
    words = [a for a in args if not a.startswith("--")]
    return [e for e in ledger.incidents() if not e.get("no_failure") and (not words or any(w == e.get("id") or w in e["at"] + " " + e["cause"] for w in words))]


def rust_main(args: list[str]) -> int:
    if errors := ledger.history_errors(ledger.rust_history(), ledger.incidents()):
        print(*errors, sep="\n", file=sys.stderr)
        return 1
    entries = [e for e in selected(args) if ledger.is_rust(e)]
    if not entries or any(a.startswith("--") and a not in ("--rust", "--wide") for a in args):
        print("No Rust incidents selected or invalid proof option", file=sys.stderr)
        return 1
    if os.readlink("/proc/self/ns/net") == os.environ.get("RUST_PROOF_PARENT_NET", os.readlink("/proc/self/ns/net")):
        raise RuntimeError("Rust proofs need a private network namespace")
    if not re.search(r"^CapEff:\s+0+$", Path("/proc/self/status").read_text(), re.M) or any(Path.home().iterdir()):
        raise RuntimeError("Rust proofs need an empty HOME and no effective capabilities")
    for limit, maximum in ((resource.RLIMIT_AS, 12 << 30), (resource.RLIMIT_CORE, 0), (resource.RLIMIT_FSIZE, 2 << 30)):
        soft, hard = resource.getrlimit(limit)
        cap = min(n for n in (soft, hard, maximum) if n != resource.RLIM_INFINITY)
        resource.setrlimit(limit, (cap, cap))
    return of_rust(entries, "--wide" in args, filtered=any(not a.startswith("--") for a in args))


def _cargo(tool: str, crate: str, *args: str) -> list[str]:
    return ["cargo", tool, "--locked", "--offline", "-p", crate, *args]


def _run_rust(argv: list[str], cwd: Path, env: dict[str, str], timeout: int) -> tuple[int | None, str]:
    deadline = time.monotonic() + timeout
    out, err = bytearray(), bytearray()
    try:
        child = subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
    except OSError as exc:
        return 127, str(exc)
    assert child.stdout is not None and child.stderr is not None
    with selectors.DefaultSelector() as pipes:
        try:
            pipes.register(child.stdout, selectors.EVENT_READ, out)
            pipes.register(child.stderr, selectors.EVENT_READ, err)
            while pipes.get_map():
                left = deadline - time.monotonic()
                if left <= 0:
                    return None, "timeout"
                for key, _ in pipes.select(left):
                    data = os.read(key.fd, 65536)
                    if not data:
                        pipes.unregister(key.fd)
                    elif len(out) + len(err) + len(data) > RUST_OUTPUT:
                        return None, "output limit exceeded"
                    else:
                        key.data.extend(data)
            code = child.wait(timeout=max(0, deadline - time.monotonic()))
            if err and (argv[0] != "cargo" or not out.endswith(b"\n")):
                return None, f"unexpected stderr (exit {code}): {err[:200].decode(errors='replace')}"
            return code, out.decode(errors="replace") + err.decode(errors="replace")
        except subprocess.TimeoutExpired:
            return None, "timeout"
        finally:
            child.stdout.close()
            child.stderr.close()
            if child.returncode is None:
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                child.wait(timeout=5)


def _cargo_rows(out: str):
    for line in out.splitlines():
        if not line.startswith("{"):
            continue
        try:
            row = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(row, dict):
            yield row


def _messages(out: str):
    for row in _cargo_rows(out):
        if row.get("reason") == "compiler-message":
            yield row["message"], row.get("manifest_path")


def _finished(out: str, success: bool) -> bool:
    finished = [row.get("success") for row in _cargo_rows(out) if row.get("reason") == "build-finished"]
    return (
        len(finished) == 1
        and finished[0] is success
        and not re.search(r"signal: \d+|could not execute process|internal compiler error|memory allocation .* failed|exited with signal|out of memory", out, re.I)
    )


def _error_summary(out: str) -> str:
    for msg, _ in _messages(out):
        if msg["level"] == "error":
            code = (msg.get("code") or {}).get("code")
            return f"{code}: {msg['message']}" if code else msg["message"]
    lines = [line for line in out.splitlines() if not line.startswith("{") and line.strip()]
    return next((line.strip() for line in lines if line.startswith("error")), lines[-1].strip() if lines else "no output")


def _errors(out: str, crate: ledger.Crate, where: Path, sites: dict[Path, set[int]]) -> dict[str, str]:
    """Match primary spans, not other lines of a touched file or a dependent crate."""
    found = {}
    for msg, manifest in _messages(out):
        if msg["level"] != "error":
            continue
        if not (code := (msg.get("code") or {}).get("code")):
            return {}
        package = where / crate.directory.relative_to(ROOT)
        if not manifest or Path(manifest).resolve() != package / "Cargo.toml":
            return {}
        for span in msg.get("spans", []):
            if not span.get("is_primary"):
                continue
            # Cargo reports source paths relative to the workspace. Some tools emit package-relative paths.
            path = Path(span["file_name"])
            source = next((p.resolve() for p in (where / crate.workspace.relative_to(ROOT) / path, package / path) if p.is_file()), None)
            if source is not None and source in sites and any(span["line_start"] <= line <= span["line_end"] for line in sites[source]):
                found[code] = f"{source.relative_to(where)}:{span['line_start']}-{span['line_end']}"
                break
        else:
            return {}
    return found


def _test_result(code: int | None, out: str, exact: str, marker: str) -> tuple[str, str]:
    name = re.escape(exact)
    summary = r"0 ignored; 0 measured; \d+ filtered out; finished in \d+(?:\.\d+)?s"
    head = rf"running 1 test\ntest {name} \.\.\. "
    body = out.strip()
    if code == 0 and re.fullmatch(head + rf"ok\n+test result: ok\. 1 passed; 0 failed; {summary}", body):
        return "green", f"test {exact} passed"
    if code == 101 and marker.strip() and body.count("test result:") == 1 and body.count("panicked at ") == 1:
        match = re.fullmatch(
            head + rf"FAILED\n+failures:\n+---- {name} stdout ----\n+thread '{name}'(?: \(\d+\))? panicked at ([^\n]+:\d+:\d+):\n"
            rf"(assertion (?:`[^`\n]+` failed: |failed: ){re.escape(marker)})\n.*\nfailures:\n +{name}\n+test result: FAILED\. 0 passed; 1 failed; {summary}",
            body,
            re.S,
        )
        if match:
            return "red", f"test {exact} FAILED at {match[1]}: {match[2]}"
    return "error", f"test {exact}: incomplete or unexpected result (exit {code}): {_error_summary(out)[:200]}"


def _digest(path: Path) -> str:
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


@dataclass
class Replant:
    original: dict[Path, bytes]
    changed: dict[Path, bytes]
    sites: dict[Path, set[int]]

    def __enter__(self):
        if any(path.read_bytes() != data for path, data in self.original.items()):
            raise ValueError("stale input after baseline")
        try:
            for path, data in self.changed.items():
                path.write_bytes(data)
        except OSError:
            self.restore()
            raise
        return self

    def restore(self):
        for path, data in self.original.items():
            path.write_bytes(data)

    def __exit__(self, *exc):
        self.restore()


def _rust_plant(where: Path, items: list[dict]) -> Replant:
    if not items:
        raise ValueError("no replant")
    saved, planted, sites = {}, {}, {}
    edits: dict[Path, list[tuple[int, int, bytes]]] = {}
    for item in items:
        rel = Path(item["file"])
        path = where / rel
        if not rel.parts or rel.parts[0] != "backend" or ".." in rel.parts or path.resolve() != path or not path.is_file() or path.stat().st_nlink != 1:
            raise ValueError(f"stale or unsafe replant path: {rel}")
        if path not in saved:
            saved[path] = path.read_bytes()
        old, new = item["old"].encode(), item["new"].encode()
        start = saved[path].find(old)
        if not old or old == new or start < 0 or saved[path].find(old, start + 1) >= 0:
            raise ValueError(f"stale, ambiguous or unchanged replant: {rel}")
        edits.setdefault(path, []).append((start, start + len(old), new))
    for path, parts in edits.items():
        data = bytearray()
        pos = 0
        lines = set()
        for start, end, new in sorted(parts):
            if start < pos:
                raise ValueError(f"overlapping edits: {path.name}")
            data.extend(saved[path][pos:start])
            first = data.count(b"\n") + 1
            old = saved[path][start:end]
            for tag, _, _, lo, hi in SequenceMatcher(None, old.split(b"\n"), new.split(b"\n"), autojunk=False).get_opcodes():
                if tag != "equal":
                    lines.update(range(first + lo, first + max(hi, lo + 1)))
            data.extend(new)
            pos = end
        data.extend(saved[path][pos:])
        if data == saved[path]:
            raise ValueError(f"cancelled edits: {path.name}")
        planted[path] = bytes(data)
        sites[path] = lines
    return Replant(saved, planted, sites)


@dataclass(frozen=True)
class Check:
    state: str
    detail: str
    binary: str = ""


@dataclass
class Replay:
    key: str
    sites: dict[str, list[int]] = field(default_factory=dict)
    baseline: dict[str, Check] = field(default_factory=dict)
    results: dict[str, Check] = field(default_factory=dict)
    commands: dict[str, list[str]] = field(default_factory=dict)
    problem: str = ""

    @property
    def caught(self) -> bool:
        return (
            not self.problem
            and bool(self.sites)
            and bool(self.commands)
            and self.baseline.keys() == self.commands.keys()
            and all(c.state == "green" for c in self.baseline.values())
            and any(c.state == "red" for c in self.results.values())
        )

    @property
    def detail(self) -> str:
        return self.problem or "; ".join(f"{g}: {c.detail}" for g, c in self.results.items() if c.state != "green") or "stayed green"


def _test_artifact(out: str, cwd: Path, target: Path, test: ledger.RustTest, changed: bool) -> Path:
    rows = [
        r
        for r in _cargo_rows(out)
        if r.get("reason") == "compiler-artifact"
        and r.get("executable")
        and r["profile"]["test"]
        and r["target"]["name"] == test.target
        and test.kind in r["target"]["kind"]
        and Path(r["manifest_path"]) == cwd / "Cargo.toml"
    ]
    if len(rows) != 1 or (changed and rows[0].get("fresh") is not False):
        raise ValueError("missing, ambiguous or stale test executable")
    binary = Path(rows[0]["executable"])
    if binary.resolve() != binary or not binary.is_relative_to(target) or not binary.is_file() or not os.access(binary, os.X_OK):
        raise ValueError("missing or foreign test executable")
    return binary


class RustCopy:
    def __init__(self, where: Path):
        self.where = where
        self.env = {**os.environ, "CARGO_TARGET_DIR": str(where / "target"), "CARGO_NET_OFFLINE": "true", "CARGO_TERM_COLOR": "never", "VELODY_SOURCE_ID": "guard-proof"}
        self.warmed: dict[tuple, Check] = {}

    def run(self, argv: list[str], cwd: Path, sites: dict[Path, set[int]], test: ledger.RustTest | None, marker: str, clean: Check | None) -> Check:
        if argv[0] == sys.executable:
            code, out = _run_rust(argv, cwd, self.env, RUST_TIMEOUT)
            if code == 0 and not out.strip():
                return Check("green", "static check passed")
            if code == 1 and clean and marker.strip() and any(out.strip() == f"{p.relative_to(self.where)}: {marker}" for p in sites):
                return Check("red", out.strip())
            if code == 1 and clean and not marker and out.strip().startswith("backend/"):
                return Check("error", "no check:rust diagnostic specified")
            return Check("error", f"unexpected static check (exit {code}): {_error_summary(out)[:200]}")
        code, out = _run_rust(argv, cwd, self.env, RUST_TIMEOUT if clean else RUST_WARM_TIMEOUT)
        if code != 0 or not _finished(out, True):
            if clean and not test and code == 101 and _finished(out, False):
                crate = ledger.crates(ROOT)[argv[argv.index("-p") + 1]]
                errors = _errors(out, crate, self.where, sites)
                if errors:
                    return Check("diagnostics", json.dumps(errors, sort_keys=True))
            return Check("error", f"build failed or incomplete (exit {code}): {_error_summary(out)[:200]}")
        if test is None:
            return Check("green", "build passed")
        try:
            binary = _test_artifact(out, cwd, Path(self.env["CARGO_TARGET_DIR"]), test, clean is not None)
        except ValueError as exc:
            return Check("error", str(exc))
        digest = _digest(binary)
        if clean and clean.binary == digest:
            return Check("error", "unchanged test executable")
        with tempfile.TemporaryDirectory(prefix="test-home-") as home:
            code, out = _run_rust([str(binary), "--exact", "--test-threads=1", test.exact], cwd, {**self.env, "HOME": home}, RUST_TEST_TIMEOUT)
        return Check(*_test_result(code, out, test.exact, marker), digest)

    def replay(self, one: dict, wide: bool) -> Replay:
        proof = Replay(one.get("id") or one["at"])
        items = ledger.rust_replants(one)
        try:
            change = _rust_plant(self.where, items)
        except ValueError as exc:
            proof.problem = str(exc)
            return proof
        proof.sites = {str(p.relative_to(self.where)): sorted(lines) for p, lines in change.sites.items()}
        scope = ledger.replant_crates(ROOT, items)
        crates = ledger.crates(ROOT)
        guards = set(ledger.rust_guards(one))
        marker = one.get("rust", one).get("marker", "")
        if one.get("unproven") or one.get("rust", {}).get("unproven"):
            proof.problem = "declared unproven"
            return proof
        if wide:
            guards = {f"{kind}:{name}" for c in scope.values() for kind, tool in (("clippy", "clippy"), ("rustc", "rust")) for name in c.denied(tool)}
            guards.update(f"cargo:{n}::{name}" for n in crates for name, tests in ledger.rust_tests(ROOT, n).items() if any(t.general for t in tests))
            guards.add("check:rust")
        if not scope or not guards or any(not ledger.rust_guard(g) or not ledger.exists(g, one) for g in guards):
            proof.problem = "missing crate or Rust guard"
            return proof
        jobs: dict[str, tuple[list[str], Path, ledger.RustTest | None]] = {}
        for n, crate in scope.items():
            cwd = self.where / crate.directory.relative_to(ROOT)
            jobs[f"check:{n}"] = (_cargo("check", n, "--all-targets", "--message-format=json"), cwd, None)
            if any(f"clippy:{name}" in guards for name in crate.denied("clippy")):
                jobs[f"clippy:{n}"] = (_cargo("clippy", n, "--all-targets", "--message-format=json"), cwd, None)
        for g in sorted(guards):
            if g.startswith("cargo:"):
                n, _, name = g.removeprefix("cargo:").partition("::")
                (test,) = ledger.rust_tests(ROOT, n)[name]
                flags = ["--lib"] if test.kind == "lib" else [f"--{test.kind}", test.target]
                jobs[g] = (_cargo("test", n, *flags, "--no-run", "--message-format=json"), self.where / crates[n].directory.relative_to(ROOT), test)
            elif g == "check:rust":
                jobs[g] = ([sys.executable, "-IB", "guards/rust.py"], self.where, None)
        for key, (argv, cwd, test) in jobs.items():
            proof.commands[key] = [str(cwd.relative_to(self.where)), *argv, *(["&&", "<test-artifact>", "--exact", "--test-threads=1", test.exact] if test else [])]
            cache_key = (cwd, *argv, test)
            if cache_key not in self.warmed:
                self.warmed[cache_key] = self.run(argv, cwd, {}, test, marker, None)
            base = proof.baseline[key] = self.warmed[cache_key]
            if base.state != "green":
                proof.problem = f"baseline {key}: {base.detail}"
                return proof
        with change:
            for key, (argv, cwd, test) in jobs.items():
                result = self.run(argv, cwd, change.sites, test, marker, proof.baseline[key])
                if result.state in ("green", "red"):
                    proof.results[key] = result
                if result.state == "error":
                    proof.problem = f"{key}: {result.detail}"
                    break
                if result.state == "diagnostics":
                    diagnostics = json.loads(result.detail)
                    for code, location in diagnostics.items():
                        guard = code.replace("clippy::", "clippy:") if code.startswith("clippy::") else f"rustc:{code}"
                        if guard in guards and guard.startswith("clippy:") == key.startswith("clippy:"):
                            proof.results[guard] = Check("red", location)
                    if sum(check.state == "red" for check in proof.results.values()) != len(diagnostics):
                        proof.problem = f"wrong diagnostic: {result.detail}"
                    break
        if not wide and not proof.problem and any(g not in proof.results or proof.results[g].state != "red" for g in guards):
            proof.problem = "not all named guards saw the fault: " + ", ".join(sorted(guards))
        return proof


def _source_id(root: Path) -> str:
    digest = hashlib.sha256()
    for folder, children, files in root.walk():
        if folder == root:
            children[:] = [name for name in children if name != "target"]
        children.sort()
        for name in sorted(files):
            path = folder / name
            if not path.is_file() or path.is_symlink():
                raise ValueError(f"unexpected input: {path.relative_to(root)}")
            digest.update(os.fsencode(path.relative_to(root)) + b"\0")
            digest.update(bytes.fromhex(_digest(path)))
    return digest.hexdigest()


def of_rust(entries: list[dict], wide: bool, *, filtered: bool = False) -> int:
    began = time.monotonic()
    here = [e for e in entries if ledger.rust_replants(e) and (wide or ledger.rust_guards(e))]
    if not here:
        print(f"0 of {len(ledger.RUST_HISTORY)} Rust failures proven: no replayable incidents")
        return 1
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, stdin=subprocess.DEVNULL, text=True, timeout=10).strip()
    print(f"Rust proof base {revision}", flush=True)

    def work(batch: list[dict]) -> list[Replay]:
        with tempfile.TemporaryDirectory(prefix="replant-rust-") as folder:
            where = Path(folder)
            copy(where, native_build=False)
            source = _source_id(where)
            print(f"inputs {source}", flush=True)
            worker = RustCopy(where)
            done = []
            for one in batch:
                start = time.monotonic()
                proof = worker.replay(one, wide)
                if _source_id(where) != source:
                    raise RuntimeError(f"{proof.key}: proof changed its baseline inputs")
                done.append(proof)
                checks = ", ".join(f"{name}={check.state}" for name, check in proof.baseline.items())
                print(f"{proof.key} sites={json.dumps(proof.sites, sort_keys=True)} commands={json.dumps(proof.commands, sort_keys=True)}", flush=True)
                print(f"{'red' if proof.caught else 'UNPROVEN'} {proof.key} {time.monotonic() - start:.1f}s [clean {checks}] {proof.detail}", flush=True)
            return done

    groups: dict[str, list[dict]] = {}
    for entry in here:
        owners = ledger.replant_crates(ROOT, ledger.rust_replants(entry))
        groups.setdefault(min(owners, default=""), []).append(entry)
    with ThreadPoolExecutor(min(RUST_AT_ONCE, len(groups))) as pool:
        proofs = [p for batch in pool.map(work, groups.values()) for p in batch]
    stopped = {p.key for p in proofs if p.caught} & ledger.RUST_HISTORY
    total = len(ledger.RUST_HISTORY)
    mode = "filtered" if filtered else "general only" if wide else "historical"
    print(f"{mode}: {len(stopped)} of {total} Rust failures caught, {total - len(stopped)} unproven, in {time.monotonic() - began:.1f}s")
    if any(not p.caught for p in proofs) and not wide:
        return 1
    if filtered or wide:
        print("Diagnostic run only; not historical certification")
        return 2
    return int(len(stopped) < ledger.RUST_REQUIRED)


def of_app(entries: list[dict]) -> int:
    """In one copy that Gradle keeps warm."""
    bad = 0
    with tempfile.TemporaryDirectory(prefix="replant-app-") as folder:
        where = Path(folder) / "velody"
        subprocess.run(["git", "worktree", "add", "--detach", str(where), "HEAD"], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, check=True, timeout=120)
        try:
            copy(where)
            for name in ("local.properties", "app/build.gradle.kts", "build.gradle.kts", "app/lint.xml"):
                if (ROOT / name).is_file():
                    shutil.copy2(ROOT / name, where / name)
            for one in entries:
                began, kept = time.monotonic(), {r["file"]: (where / r["file"]).read_text() for r in replants(one) if (where / r["file"]).is_file()}
                trouble = plant(where, one)
                if not trouble:
                    tests = [part for g in one["guards"] if g.startswith("app:") for part in ("--tests", f"*{g[4:]}")]
                    lint = any(g.startswith("lint:") for g in one["guards"])
                    done = subprocess.run(["./gradlew", *([":app:testDebugUnitTest", *tests] if tests else []), *([":app:lintDebug"] if lint else []), "--console=plain", "-q"], cwd=where,
                                          stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=600)
                    trouble = "" if done.returncode else "stayed green"
                    if done.returncode and tests and not lint and not re.search(r"\d+ tests? completed, [1-9]\d* failed", done.stdout + done.stderr):
                        trouble = "Gradle failed, and no test did: " + (done.stdout + done.stderr).strip()[:160].replace("\n", " ")
                    if done.returncode and "e: file" in done.stdout + done.stderr and not one.get("breaks_build"):
                        trouble = "it does not compile, which proves nothing of the guard"
                bad += bool(trouble)
                print(f"{'GREEN' if trouble else 'red':6} {one['at']:12} {time.monotonic() - began:5.1f} s  {trouble or one['cause'][:110]}", flush=True)
                for name, text in kept.items():
                    (where / name).write_text(text)
        finally:
            subprocess.run(["git", "worktree", "remove", "--force", str(where)], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, timeout=120)
    return bad


def main(args: list[str]) -> int:
    if "--rust" in args:
        return rust_isolated(args)
    app = "--app" in args
    entries = [e for one in selected(args) if (e := ledger.other_half(one, ROOT))["guards"]]
    here = [e for e in entries if replants(e) and app == all(g.startswith(("app:", "lint:")) for g in e["guards"])]
    backend = ROOT / "backend"
    if (not app or "--wide" in args) and (backend / "velody_native.py").is_file():
        native = subprocess.run([sys.executable, "-E", "-B", "-c", "import velody_native"], cwd=backend, stdin=subprocess.DEVNULL,
                                capture_output=True, text=True, timeout=30)
        if native.returncode:
            print(f"Rust module missing or unusable in {backend}:\n{native.stderr.strip()}", file=sys.stderr)
            return 1
    began = time.monotonic()
    if "--wide" in args:
        with ThreadPoolExecutor(max(1, AT_ONCE // 2)) as pool:
            seen = [(one, by) for one, by, _ in pool.map(wide, [e for e in entries if replants(e)])]
        print(*(f"{one['at']:28} {by or '-'}" for one, by in seen), sep="\n")
        print(f"\n{sum(bool(by) for _, by in seen)} of {len(seen)} failures are seen by a guard that knows nothing of them, in {time.monotonic() - began:.0f} s")
        return 0
    if app:
        bad = of_app(here)
    else:
        already = red_already(here)
        bad = len(already)
        print(*(f"RED ALREADY {g}" for g in already), sep="\n", end="\n" if already else "")
        with ThreadPoolExecutor(AT_ONCE) as pool:
            for one, trouble, took in pool.map(prove, here):
                bad += bool(trouble)
                print(f"{'GREEN' if trouble else 'red':6} {one['at']:12} {took:5.1f} s  {trouble or one['cause'][:110]}", flush=True)
    print(f"\n{len(here) - bad} of {len(here)} failures were put back and stopped, in {time.monotonic() - began:.0f} s; {sum(not replants(e) for e in entries)} of {len(entries)} are not put back at all")
    return bool(bad)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
