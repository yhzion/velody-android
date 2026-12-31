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
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from difflib import SequenceMatcher
from functools import cached_property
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
    env = {**os.environ, "PYTHONPATH": os.pathsep.join(map(str, (where / "backend/tests", where / "backend"))), "PYTHONDONTWRITEBYTECODE": "1", "VELODY_GIT": str(ROOT)}
    try:
        done = subprocess.run(
            command(guard, one),
            cwd=where / "backend" if guard.startswith("test:") else where,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            errors="replace",
            timeout=240,
        )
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
RUST_RUN_LIMIT = 40 * 60  # below the limit of its job in ci.yml
RUST_LAST_START = 32 * 60  # after this nothing more is put back, and no command runs beyond the end:
RUST_END = 38 * 60  # the report that names what is missing has to be written
RUST_AT_ONCE = max(1, min(4, AT_ONCE))
RUST_OUTPUT = 16 * 1024 * 1024


# Carry the installed toolchain and its offline downloads, not the user's HOME, credentials or PATH.
RUST_TOOLS = (
    "bash python3 git cargo cargo-clippy clippy-driver rustc rustup cc gcc clang c++ g++ as ld ar ranlib nm objcopy make cmake pkg-config "
    "sh env ip sed grep awk cut tr sort head tail cat chmod cp mv rm mkdir mkfifo mktemp readlink realpath dirname basename touch uname true false sleep"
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
            result = subprocess.run(command, cwd=ROOT, env=env, stdin=subprocess.DEVNULL, timeout=RUST_RUN_LIMIT)
        except subprocess.TimeoutExpired:
            print(f"Rust proofs exceeded {RUST_RUN_LIMIT // 60} minutes", file=sys.stderr)
            return 1
        return result.returncode


def selected(args: list[str]) -> list[dict]:
    words = [a for a in args if not a.startswith("--")]
    return [e for e in ledger.incidents() if not e.get("no_failure") and (not words or any(w == e.get("id") or w in e["at"] + " " + e["cause"] for w in words))]


def rust_main(args: list[str]) -> int:
    if errors := ledger.history_errors(ledger.rust_history(), ledger.incidents()):
        print(*errors, sep="\n", file=sys.stderr)
        return 1
    report: Path | None = None
    if "--report" in args:
        at = args.index("--report")
        if at + 1 == len(args) or not args[at + 1] or args[at + 1].startswith("--") or "--report" in args[at + 2 :]:
            print("Usage: prove.py --rust --report FILE [words ...]", file=sys.stderr)
            return 1
        report = Path(args[at + 1])
        args = args[:at] + args[at + 2 :]
    entries = [e for e in selected(args) if ledger.is_rust(e)]
    if (not entries and report is None) or any(a.startswith("--") and a not in ("--rust", "--wide") for a in args):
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
    return of_rust(entries, "--wide" in args, filtered=any(not a.startswith("--") for a in args), report=report)


def _cargo(tool: str, crate: str, *args: str) -> list[str]:
    return ["cargo", tool, "--locked", "--offline", "-p", crate, *args]


RUST_BEGAN = time.monotonic()  # the proof has a process of its own


def _run_rust(argv: list[str], cwd: Path, env: dict[str, str], timeout: int) -> tuple[int | None, str]:
    deadline = min(time.monotonic() + timeout, RUST_BEGAN + RUST_END)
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


def _test_result(code: int | None, out: str, exact: str, marker: str, in_test_code: Callable[[str, int], bool]) -> tuple[str, str]:
    """Red only for the named test's own completed assertion or panic, worded as the marker exactly, at a place ``in_test_code`` trusts."""
    name = re.escape(exact)
    summary = r"0 ignored; 0 measured; \d+ filtered out; finished in \d+(?:\.\d+)?s"
    head = rf"running 1 test\ntest {name} \.\.\. "
    body = out.strip()
    if code == 0 and re.fullmatch(head + rf"ok\n+test result: ok\. 1 passed; 0 failed; {summary}", body):
        return "green", f"test {exact} passed"
    match = (
        re.fullmatch(
            head
            + rf"FAILED\n+failures:\n+---- {name} stdout ----\n+(?:.*\n)?thread '{name}'(?: \(\d+\))? panicked at ([^\n]+:\d+:\d+):\n([^\n]+)\n.*\nfailures:\n +{name}\n+test result: FAILED\. 0 passed; 1 failed; {summary}",
            body,
            re.S,
        )
        if code == 101 and marker.strip() and body.count("test result:") == 1 and body.count("panicked at ") == 1
        else None
    )
    if match:
        place, _, line = match[1].rpartition(":")[0].rpartition(":")
        said = match[2]
        if in_test_code(place, int(line)) and (said == marker or said == f"assertion failed: {marker}" or said.startswith("assertion `") and said.endswith(f"` failed: {marker}")):
            return "red", f"test {exact} FAILED at {match[1]}: {said}"
    return "error", f"test {exact}: incomplete or unexpected result (exit {code}): {_error_summary(out)[:200]}"


def _digest(path: Path) -> str:
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


@dataclass
class Replant:
    original: dict[Path, bytes]
    changed: dict[Path, bytes]
    sites: dict[Path, set[int]]
    tests: dict[Path, frozenset[int]]  # where the test code of each changed file stands after the planting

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


def _rust_plant(where: Path, items: list[dict], test_lines: dict[Path, frozenset[int]]) -> Replant:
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
    tests = {}
    for path, parts in edits.items():
        before = test_lines.get(path, frozenset())
        data = bytearray()
        pos, at = 0, 1
        lines, touched, kept = set(), set(), {}
        for start, end, new in sorted(parts):
            if start < pos:
                raise ValueError(f"overlapping edits: {path.name}")
            data.extend(saved[path][pos:start])
            was, first = saved[path].count(b"\n", 0, start) + 1, data.count(b"\n") + 1
            kept.update((line, line + first - was) for line in range(at, was))
            old = saved[path][start:end]
            for tag, i, j, lo, hi in SequenceMatcher(None, old.split(b"\n"), new.split(b"\n"), autojunk=False).get_opcodes():
                if tag == "equal":
                    kept.update(zip(range(was + i, was + j), range(first + lo, first + hi), strict=True))
                    continue
                lines.update(range(first + lo, first + max(hi, lo + 1)))
                # Lines put between two others are in the test when both of them are.
                changed = set(range(was + i, was + j)) if i < j else {was + i - 1, was + i}
                if i < j or changed <= before:
                    touched |= changed & before
            at = was + old.count(b"\n") + 1
            data.extend(new)
            pos = end
        data.extend(saved[path][pos:])
        if data == saved[path]:
            raise ValueError(f"cancelled edits: {path.name}")
        if touched:
            raise ValueError(f"replant changes test code: {path.relative_to(where)}:{min(touched)}")
        total = saved[path].count(b"\n")
        kept.update((line, line + data.count(b"\n") - total) for line in range(at, total + 2))
        planted[path] = bytes(data)
        sites[path] = lines
        tests[path] = frozenset(kept[line] for line in before if line in kept)
    return Replant(saved, planted, sites, tests)


@dataclass(frozen=True)
class Check:
    state: str
    detail: str
    digests: str = ""  # JSON: every executable the command reported for the package, by path
    harness: str = ""  # the test executable among them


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


_LIB_KINDS = ("lib", "rlib", "dylib", "cdylib", "staticlib")


def _test_artifact(out: str, cwd: Path, target: Path, test: ledger.RustTest, changed: bool) -> tuple[Path, tuple[Path, ...]]:
    """(the test harness, every executable the command reports for the same package: the harness and the binaries a test may start).

    A library test is reported under the crate's library kinds, cdylib and rlib included."""
    package: list[tuple[dict, Path]] = []
    for row in _cargo_rows(out):
        if row.get("reason") != "compiler-artifact" or not row.get("executable") or Path(row.get("manifest_path", "")) != cwd / "Cargo.toml":
            continue
        binary = Path(row["executable"])
        if binary.resolve() != binary or not binary.is_relative_to(target) or not binary.is_file() or not os.access(binary, os.X_OK):
            raise ValueError("missing or foreign test executable")
        if row["profile"]["test"] or "bin" in row["target"]["kind"]:
            package.append((row, binary))
    kinds = _LIB_KINDS if test.kind == "lib" else (test.kind,)
    harness = [binary for row, binary in package if row["profile"]["test"] and row["target"]["name"] == test.target and any(kind in row["target"]["kind"] for kind in kinds)]
    executables = [binary for _, binary in package]
    if len(harness) != 1 or len(set(executables)) != len(executables) or (changed and not any(row.get("fresh") is False for row, _ in package)):
        raise ValueError("missing, ambiguous or stale test executable")
    return harness[0], tuple(executables)


def _token_spans(text: str) -> list[tuple[int, int]]:
    """Where each token of a Rust file is, skipping its comments and literals the way ledger._tokens does."""
    found, i = [], 0
    while match := ledger._TOKEN.search(text, i):
        if match[0] == "/*":
            depth, i = 1, match.end()
            while depth and (end := ledger._BLOCK_COMMENT.search(text, i)):
                depth += 1 if end[0] == "/*" else -1
                i = end.end()
            if depth:
                break
        elif match["comment"]:
            i = match.end()
        elif match["raw"] is not None:
            close = '"' + match["hashes"]
            if (end := text.find(close, match.end())) < 0:
                break
            found.append((match.start(), end + len(close)))
            i = end + len(close)
        else:
            found.append((match.start(), match.end()))
            i = match.end()
    return found


def _root_file(file: Path) -> bool:
    """lib.rs, main.rs and mod.rs keep their modules beside them; any other module file keeps them in a folder of its own name."""
    return file.stem in ("lib", "main", "mod")


def _test_attribute(attr: list[str]) -> bool:
    return (
        attr == ["test"] or (attr[:3] == ["tokio", "::", "test"] and (len(attr) == 3 or attr[3] == "(")) or attr == ["cfg", "(", "test", ")"] or attr[:4] == ["cfg", "(", "all", "("] and "test" in attr
    )


def _scan(spans: list[tuple[int, int]], words: list[str], ends: dict[int, int], lo: int, hi: int, folder: Path, base: Path, test: bool) -> tuple[list[tuple[int, int]], list[tuple[Path, bool]]]:
    """(the spans of test code between two tokens, the file behind each ``mod name;`` among them and whether it is test code).

    ``folder`` holds the modules declared here; a ``#[path]`` is read from ``base``."""
    found: list[tuple[int, int]] = []
    modules: list[tuple[Path, bool]] = []
    attrs: list[list[str]] = []
    path: str | None = None
    at = i = lo
    while i < hi:
        word = words[i]
        if word == "#" and words[i + 1 : i + 2] == ["["] and ends.get(i + 1, hi) < hi:
            at = at if attrs else i
            attrs.append(words[i + 2 : ends[i + 1]])
            path = next((a[2].strip('"') for a in attrs if a[:2] == ["path", "="] and len(a) == 3), path)
            i = ends[i + 1] + 1
            continue
        gated = test or any(_test_attribute(a) for a in attrs)
        if attrs and gated:
            end = next((j for j in range(i, hi) if words[j] in (";", "{", "}")), i)
            found.append((spans[at][0], spans[ends[end] if words[end] == "{" and end in ends else end][1]))
        if word == "mod" and i + 2 < hi and words[i + 2] in ("{", ";"):
            name = words[i + 1].removeprefix("r#")
            if words[i + 2] == "{" and i + 2 in ends:
                inner = base / path if path else folder / name
                deeper, behind = _scan(spans, words, ends, i + 3, ends[i + 2], inner, inner, gated)
                found += deeper
                modules += behind
                i = ends[i + 2] + 1
                attrs, path = [], None
                continue
            if words[i + 2] == ";":
                target = base / path / "mod.rs" if path and path.endswith("/") else base / path if path else folder / f"{name}.rs" if (folder / f"{name}.rs").is_file() else folder / name / "mod.rs"
                modules.append((target.resolve(), gated))
        attrs, path = [], None
        i = ends.get(i, i) + 1
    return found, modules


def _targets(crate: ledger.Crate) -> list[tuple[Path, bool]]:
    """(file, whether it is test code) of each Cargo target of a crate: the library, its binaries, integration tests and the build script."""
    folder, manifest = crate.directory, crate.manifest
    lib = folder / manifest.get("lib", {}).get("path", "src/lib.rs")
    found = [(lib, False)] if lib.is_file() else []
    for kind, auto, directory in (("bin", "autobins", "src/bin"), ("test", "autotests", "tests")):
        files = [folder / target["path"] for target in manifest.get(kind, []) if "path" in target]
        if manifest["package"].get(auto, True) and (folder / directory).is_dir():
            files += [*(folder / directory).glob("*.rs"), *(folder / directory).glob("*/main.rs")]
        if kind == "bin" and (folder / "src/main.rs").is_file():
            files.append(folder / "src/main.rs")
        found += [(file, kind == "test") for file in files]
    return [*found, (folder / "build.rs", False)] if (folder / "build.rs").is_file() else found


def _test_lines(where: Path) -> dict[Path, frozenset[int]]:
    """The lines of test code of each Rust file in the copy: a crate's tests/ folder, items under #[cfg(test)] or #[test], and the files behind such a ``mod``."""
    found: dict[Path, set[int]] = {}
    seen: set[tuple[Path, bool]] = set()

    def scan(file: Path, test: bool) -> list[tuple[Path, bool]]:
        text = file.read_bytes().decode("utf-8", "replace")
        spans = _token_spans(text)
        words = [text[a:b] for a, b in spans]
        ends: dict[int, int] = {}
        stack: list[int] = []
        for i, word in enumerate(words):
            if word in ("(", "[", "{"):
                stack.append(i)
            elif word in (")", "]", "}") and stack:
                ends[stack.pop()] = i
        ranges, modules = _scan(spans, words, ends, 0, len(words), file.parent if _root_file(file) else file.with_suffix(""), file.parent, test)
        found.setdefault(file, set()).update(line for a, b in ranges for line in range(text.count("\n", 0, a) + 1, text.count("\n", 0, b - 1) + 2))
        return modules

    def walk(file: Path, test: bool) -> None:
        if not file.is_file() or (file, test) in seen:
            return
        seen.add((file, test))
        for target, gated in scan(file, test):
            walk(target, gated)

    if (backend := where / "backend").is_dir():
        for crate in ledger.crates(where).values():
            for file, test in _targets(crate):
                walk(file, test)
            for file in sorted((crate.directory / "tests").rglob("*.rs")) if (crate.directory / "tests").is_dir() else []:
                walk(file, True)
        for file in sorted(backend.rglob("*.rs")):
            if (file, False) not in seen and (file, True) not in seen:
                scan(file, False)
    for file in {file for file, test in seen if test} - {file for file, test in seen if not test}:
        found[file] = set(range(1, len(file.read_bytes().splitlines()) + 1))
    return {file: frozenset(lines) for file, lines in found.items() if lines}


def _test_code(test_lines: dict[Path, frozenset[int]], workspace: Path, package: Path, sites: dict[Path, set[int]]) -> Callable[[str, int], bool]:
    """Whether a panic at (file, line) is test code of the replayed copy, off every replanted line.

    Cargo names the file from the workspace; rustc may name it from the package."""

    def found(place: str, line: int) -> bool:
        path = Path(place)
        source = path if path.is_absolute() else next((p for p in (workspace / path, package / path) if p.is_file()), None)
        return source is not None and line in test_lines.get(source, frozenset()) and line not in sites.get(source, ())

    return found


class RustCopy:
    def __init__(self, where: Path):
        self.where = where
        self.env = {**os.environ, "CARGO_TARGET_DIR": str(where / "target"), "CARGO_NET_OFFLINE": "true", "CARGO_TERM_COLOR": "never", "VELODY_SOURCE_ID": "guard-proof"}
        self.warmed: dict[tuple, Check] = {}

    @cached_property
    def test_lines(self) -> dict[Path, frozenset[int]]:
        return _test_lines(self.where)

    def _test_run(self, binary: Path, cwd: Path, test: ledger.RustTest, marker: str, sites: dict[Path, set[int]], moved: dict[Path, frozenset[int]]) -> Check:
        """The harness once, in a HOME of its own. ``moved``: the test code of the planted files, where it stands now."""
        with tempfile.TemporaryDirectory(prefix="test-home-") as home:
            code, out = _run_rust([str(binary), "--exact", "--test-threads=1", test.exact], cwd, {**self.env, "HOME": home}, RUST_TEST_TIMEOUT)
        crate = next((c for c in ledger.crates(self.where).values() if c.directory == cwd), None)
        return Check(*_test_result(code, out, test.exact, marker, _test_code({**self.test_lines, **moved}, crate.workspace if crate else cwd, cwd, sites)))

    def run(self, argv: list[str], cwd: Path, sites: dict[Path, set[int]], test: ledger.RustTest | None, marker: str, clean: Check | None, moved: dict[Path, frozenset[int]] | None = None) -> Check:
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
            binary, executables = _test_artifact(out, cwd, Path(self.env["CARGO_TARGET_DIR"]), test, clean is not None)
        except ValueError as exc:
            return Check("error", str(exc))
        now = {str(path): _digest(path) for path in executables}
        digests = json.dumps(now, sort_keys=True)
        before = json.loads(clean.digests) if clean else {}
        if clean and (before.keys() != now.keys() or all(now[path] == digest for path, digest in before.items())):
            return Check("error", "unchanged test executable")
        result = self._test_run(binary, cwd, test, marker, sites, moved or {})
        if clean is None:
            self._keep(now)
        elif result.state == "red":
            again = self._test_run(binary, cwd, test, marker, sites, moved or {})
            if again.state != "red" or again.detail != result.detail:
                return Check("error", f"test {test.exact}: the red did not repeat in a fresh HOME: {again.detail}", digests)
        return Check(result.state, result.detail, digests, str(binary))

    def _kept(self, digest: str) -> Path:
        return self.where / "target/clean" / digest

    def _keep(self, executables: dict[str, str]) -> None:
        """The clean executables by their content: the next build writes new files in their places."""
        for path, digest in executables.items():
            kept = self._kept(digest)
            if not kept.exists():
                kept.parent.mkdir(parents=True, exist_ok=True)
                os.link(path, kept)

    def clean_again(self, base: Check, cwd: Path, test: ledger.RustTest, marker: str) -> Check:
        """The clean test right after a red: when it fails now too, the machine was slow and the replant earned nothing."""
        for path, digest in json.loads(base.digests).items():
            kept = self._kept(digest)
            if not kept.is_file() or _digest(kept) != digest:
                return Check("error", "the clean executable was not kept")
            Path(path).unlink(missing_ok=True)
            os.link(kept, path)
        return self._test_run(Path(base.harness), cwd, test, marker, {}, {})

    def replay(self, one: dict, wide: bool) -> Replay:
        proof = Replay(one.get("id") or one["at"])
        items = ledger.rust_replants(one)
        try:
            change = _rust_plant(self.where, items, self.test_lines)
        except ValueError as exc:
            proof.problem = str(exc)
            return proof
        proof.sites = {str(p.relative_to(self.where)): sorted(lines) for p, lines in change.sites.items()}
        scope = ledger.replant_crates(ROOT, items)
        crates = ledger.crates(ROOT)
        guards = set(ledger.rust_guards(one))
        marker = one.get("rust", one).get("marker", "")
        half = one.get("rust", one)
        if why := one.get("unproven") or half.get("unproven") or half.get("unguarded"):
            proof.problem = f"declared unproven: {why}"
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
                base = self.run(argv, cwd, {}, test, marker, None)
                if test and base.state != "green":
                    # A slow moment is no broken check, but after a failure the clean test has to pass twice.
                    tries = [self.run(argv, cwd, {}, test, marker, None) for _ in range(2)]
                    if all(check.state == "green" for check in tries):
                        print(f"{key}: clean only at the second and third time; first: {base.detail}", flush=True)
                        base = tries[-1]
                self.warmed[cache_key] = base
            base = proof.baseline[key] = self.warmed[cache_key]
            if base.state != "green":
                proof.problem = f"baseline {key}: {base.detail}"
                return proof
        with change:
            for key, (argv, cwd, test) in jobs.items():
                result = self.run(argv, cwd, change.sites, test, marker, proof.baseline[key], change.tests)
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
        for key, (_, cwd, test) in jobs.items():
            if test and not proof.problem and key in proof.results and proof.results[key].state == "red":
                after = self.clean_again(proof.baseline[key], cwd, test, marker)
                if after.state != "green":
                    proof.problem = f"{key}: the clean test does not pass any more: {after.detail}"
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


def of_rust(entries: list[dict], wide: bool, *, filtered: bool = False, report: Path | None = None) -> int:
    began = time.monotonic()
    here = [e for e in entries if ledger.rust_replants(e) and (wide or ledger.rust_guards(e))]
    mode = "filtered" if filtered else "general only" if wide else "historical"
    if not here:
        print(f"0 of {len(ledger.RUST_HISTORY)} Rust failures proven: no replayable incidents")
        if report is not None:
            _write_rust_report(report, mode, _rust_revision(), _rust_inputs(), entries, [])
        return 1
    revision = _rust_revision()
    print(f"Rust proof base {revision}", flush=True)

    def work(batch: list[dict]) -> tuple[str, list[tuple[Replay, float]]]:
        with tempfile.TemporaryDirectory(prefix="replant-rust-") as folder:
            where = Path(folder) / "backend"  # the gateway does not start outside a folder of this name (sys::backend), and its tests are built here
            where.mkdir()
            copy(where, native_build=False)
            source = _source_id(where)
            print(f"inputs {source}", flush=True)
            worker = RustCopy(where)
            done: list[tuple[Replay, float]] = []
            for one in batch:
                start = time.monotonic()
                proof = worker.replay(one, wide) if start - began < RUST_LAST_START else Replay(one.get("id") or one["at"], problem="not put back within the time limit")
                if _source_id(where) != source:
                    raise RuntimeError(f"{proof.key}: proof changed its baseline inputs")
                checks = ", ".join(f"{name}={check.state}" for name, check in proof.baseline.items())
                print(f"{proof.key} sites={json.dumps(proof.sites, sort_keys=True)} commands={json.dumps(proof.commands, sort_keys=True)}", flush=True)
                took = time.monotonic() - start
                done.append((proof, took))
                print(f"{'red' if proof.caught else 'UNPROVEN'} {proof.key} {took:.1f}s [clean {checks}] {proof.detail}", flush=True)
            return source, done

    groups: dict[str, list[dict]] = {}
    for entry in here:
        owners = ledger.replant_crates(ROOT, ledger.rust_replants(entry))
        groups.setdefault(min(owners, default=""), []).append(entry)
    with ThreadPoolExecutor(min(RUST_AT_ONCE, len(groups))) as pool:
        batches = list(pool.map(work, groups.values()))
    proofs = [result for _, batch in batches for result in batch]
    stopped = {p.key for p, _ in proofs if p.caught} & ledger.RUST_HISTORY
    total = len(ledger.RUST_HISTORY)
    print(f"{mode}: {len(stopped)} of {total} Rust failures caught, {total - len(stopped)} unproven, in {time.monotonic() - began:.1f}s")
    if report is not None:
        sources = {source for source, _ in batches}
        if len(sources) != 1:
            raise RuntimeError("Rust proof copies had different inputs")
        _write_rust_report(report, mode, revision, sources.pop(), entries, proofs)
    missed = [p.key for p, _ in proofs if not p.caught and not p.problem.startswith("declared ")]
    if filtered or wide:
        print("Diagnostic run only; not historical certification")
        return 1 if missed and not wide else 2
    # How many of the fixed cohort are stopped is what --judge says, with those whose rule lives in Python.
    return int(bool(missed))


def _rust_revision() -> str:
    return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, stdin=subprocess.DEVNULL, text=True, timeout=10).strip()


def _rust_inputs() -> str:
    with tempfile.TemporaryDirectory(prefix="rust-proof-inputs-") as folder:
        where = Path(folder)
        copy(where, native_build=False)
        return _source_id(where)


def _rust_gap(entry: dict | None, proof: Replay, *, selected_entry: bool) -> tuple[str, str]:
    if entry is None:
        return "no entry", "no incident registered for this ID"
    if not selected_entry:
        return "not caught", "not selected by the filter"
    rust = entry.get("rust", {})
    if why := rust.get("unproven") or entry.get("unproven"):
        return "declared unproven", str(why)
    if not ledger.rust_guards(entry):
        if why := rust.get("unguarded") or entry.get("unguarded"):
            return "declared unguarded", str(why)
    if proof.problem.startswith(("stale", "overlapping edits:", "cancelled edits:")):
        return "stale", proof.detail
    if any(check.state != "green" for check in proof.baseline.values()):
        return "failed baseline", proof.detail
    if not ledger.rust_replants(entry):
        return "not caught", "no Rust replay recipe"
    if not ledger.rust_guards(entry) and not proof.problem:
        return "not caught", "no Rust guard named"
    return "not caught", proof.detail


def _write_rust_report(path: Path, mode: str, revision: str, source: str, entries: list[dict], proofs: list[tuple[Replay, float]]) -> None:
    inventory = sorted(ledger.RUST_HISTORY)
    known: dict[str, dict] = {e["id"]: e for e in ledger.incidents() if e.get("id") in ledger.RUST_HISTORY}
    chosen = {e.get("id") for e in entries}
    seen = {proof.key: (proof, seconds) for proof, seconds in proofs}
    rows: dict[str, dict[str, object]] = {}
    for key in inventory:
        proof, seconds = seen[key] if key in seen else (Replay(key), 0.0)
        row: dict[str, object] = dict(
            caught=proof.caught,
            commands=proof.commands,
            baseline={name: check.state for name, check in proof.baseline.items()},
            seconds=round(seconds, 3),
        )
        if proof.caught:
            red = [guard for guard, check in proof.results.items() if check.state == "red"]
            # Attribute once, preferring a general guard when one also saw the fault.
            guard = min(red, key=lambda g: (ledger.rust_category(g) not in ledger.RUST_GENERAL, g))
            detail = proof.results[guard].detail
            location = guard.partition("::")[2] if guard.startswith("cargo:") else detail.partition(": ")[0]
            row.update(category=ledger.rust_category(guard), guard=guard, location=location, detail=proof.detail)
        else:
            reason, detail = _rust_gap(known.get(key), proof, selected_entry=key in chosen)
            row.update(category="unproven", reason=reason, detail=detail, guard="", location="")
        rows[key] = row
    toolchain = {tool: subprocess.check_output([tool, "-vV"], cwd=ROOT, stdin=subprocess.DEVNULL, text=True, timeout=30) for tool in ("cargo", "rustc")}
    document = dict(version=1, mode=mode, revision=revision, inputs=source, toolchain=toolchain, inventory=inventory, rows=rows)
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, prefix=".rust-proof-", delete=False) as stream:
        pending = Path(stream.name)
        try:
            json.dump(document, stream, indent=2, allow_nan=False)
            stream.write("\n")
            stream.close()
            pending.replace(path)
        finally:
            pending.unlink(missing_ok=True)


def _unique_rust_fields(pairs: list[tuple[str, object]]) -> dict[str, object]:
    fields: dict[str, object] = {}
    for key, value in pairs:
        if key in fields:
            raise ValueError(f"duplicate JSON key: {key}")
        fields[key] = value
    return fields


def _rust_text(value: object) -> bool:
    return isinstance(value, str) and bool(value.strip())


def _rust_row_category(key: str, row: object, entry: dict | None) -> str:
    if not isinstance(row, dict) or not isinstance(row.get("caught"), bool) or not _rust_text(row.get("detail")):
        raise ValueError(f"{key}: malformed row")
    commands, baseline, seconds = row.get("commands"), row.get("baseline"), row.get("seconds")
    if (
        not isinstance(commands, dict)
        or not isinstance(baseline, dict)
        or baseline.keys() != commands.keys()
        or any(not isinstance(argv, list) or not argv or not all(_rust_text(arg) for arg in argv) for argv in commands.values())
        or any(state not in ("green", "red", "error") for state in baseline.values())
        or isinstance(seconds, bool)
        or not isinstance(seconds, (int, float))
        or not 0 <= seconds < float("inf")
    ):
        raise ValueError(f"{key}: malformed commands, baseline or duration")
    if not row["caught"]:
        if row.get("category") != "unproven" or not _rust_text(row.get("reason")):
            raise ValueError(f"{key}: unproven without a reason")
        return "unproven"
    guard = row.get("guard")
    if not isinstance(guard, str) or not ledger.rust_guard(guard) or not ledger.exists(guard) or not _rust_text(row.get("location")):
        raise ValueError(f"{key}: caught without a Rust guard or location/test")
    half = {} if entry is None else entry.get("rust", entry)
    if entry is None or guard not in ledger.rust_guards(entry) or not ledger.rust_replants(entry) or any(half.get(gap) for gap in ("unproven", "unguarded")):
        raise ValueError(f"{key}: the incident with this ID names no such guard and replant")
    prefix = "clippy:" if guard.startswith("clippy:") else "check:"
    has_command = guard in commands if guard.startswith("cargo:") or guard == "check:rust" else any(job.startswith(prefix) and job != "check:rust" for job in commands)
    if not has_command or any(state != "green" for state in baseline.values()):
        raise ValueError(f"{key}: caught without a command and a green baseline")
    category = ledger.rust_category(guard)
    if row.get("category") != category:
        raise ValueError(f"{key}: guard does not match its category")
    return category


def _rust_report(path: Path, mode: str) -> dict:
    """A report of this tree at this revision, or a ValueError that says why it is not."""
    report = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=_unique_rust_fields)
    if not isinstance(report, dict) or type(report.get("version")) is not int or report["version"] != 1:
        raise ValueError("unknown Rust proof report format")
    if report.get("mode") != mode:
        raise ValueError(f"only an unfiltered run without --wide can certify Rust history ({mode} expected)")
    if report.get("revision") != _rust_revision():
        raise ValueError("report base revision does not match HEAD")
    if report.get("inputs") != _rust_inputs():
        raise ValueError("report input digest does not match this tree")
    if not isinstance(report.get("rows"), dict):
        raise ValueError("unknown or missing historical result row")
    return report


def _moved_history() -> dict[str, dict]:
    """The historical Rust faults whose rule lives in Python now, by ID, with their Python guards and replant."""
    # One that names a Rust guard is proven in Rust or not at all.
    halves = {one["id"]: ledger.other_half(one, ROOT) for one in ledger.incidents() if one.get("id") in ledger.RUST_HISTORY and ledger.is_rust(one) and not ledger.rust_guards(one)}
    return {key: half for key, half in halves.items() if half["guards"] and replants(half)}


def _judge_rust(path: Path, moved: Path | None) -> int:
    try:
        report = _rust_report(path, "historical")
        inventory, rows, toolchain = report.get("inventory"), report["rows"], report.get("toolchain")
        ids = sorted(ledger.RUST_HISTORY)
        if not isinstance(inventory, list) or not all(isinstance(key, str) for key in inventory) or sorted(inventory) != ids:
            raise ValueError("duplicate, unknown or missing historical ID in inventory")
        if rows.keys() != ledger.RUST_HISTORY:
            raise ValueError("unknown or missing historical result row")
        if not isinstance(toolchain, dict) or toolchain.keys() != {"cargo", "rustc"} or not all(map(_rust_text, toolchain.values())):
            raise ValueError("missing toolchain versions")
        known = {entry["id"]: entry for entry in ledger.incidents() if entry.get("id") in ledger.RUST_HISTORY}
        python: dict = {} if moved is None else _rust_report(moved, "python history")["rows"]
        halves = _moved_history()
        if moved is not None and python.keys() != halves.keys():
            raise ValueError("unknown or missing result of a rule that lives in Python")
        for key, row in python.items():
            if not isinstance(row, dict) or not isinstance(row.get("caught"), bool) or not _rust_text(row.get("detail")) or row.get("guards") != halves[key]["guards"]:
                raise ValueError(f"{key}: malformed Python row")
        counts: dict[str, int] = {}
        gaps: list[str] = []
        for key in ids:
            row = rows[key]
            category = _rust_row_category(key, row, known.get(key))
            if category == "unproven" and key in python and python[key]["caught"]:
                category = ledger.RUST_MOVED
            counts[category] = counts.get(category, 0) + 1
            if category == "unproven":
                gaps.append(f"{key}: {row['reason']} — {' '.join(row['detail'].split())}")
    except (OSError, ValueError, subprocess.SubprocessError, RecursionError) as exc:
        print(f"Rust proof report refused: {exc}", file=sys.stderr)
        return 1
    print(ledger.rust_proof_table(counts, gaps))
    return int(len(ids) - len(gaps) < ledger.RUST_REQUIRED)


def _asserts(where: Path, guard: str, one: dict) -> tuple[str, str]:
    """(green, red or error, why): red only for assertions of the named test, never for an exception, a hang or a test that did not load."""
    if not guard.startswith("test:"):
        return "error", f"{guard}: only a named test can prove a fault whose rule moved to Python"
    env = {**os.environ, "PYTHONPATH": os.pathsep.join(map(str, (where / "backend/tests", where / "backend"))), "PYTHONDONTWRITEBYTECODE": "1", "VELODY_GIT": str(ROOT)}
    try:
        done = subprocess.run(command(guard, one), cwd=where / "backend", env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", timeout=240)
    except subprocess.TimeoutExpired:
        return "error", f"{guard}: no end within 240 s"
    last = done.stdout.strip().rpartition("\n")[2]
    if done.returncode == 0 and last == "OK" and re.search(r"^Ran 1 test in ", done.stdout, re.M):
        return "green", f"{guard}: passed"
    if done.returncode == 1 and re.fullmatch(r"FAILED \(failures=[1-9]\d*\)", last) and re.search(r"^Ran 1 test in ", done.stdout, re.M):
        return "red", f"{guard}: {last}"
    return "error", f"{guard}: exit {done.returncode}, {last[:200] or 'no output'}"


def of_moved(report: Path) -> int:
    """Put the historical Rust faults back whose rule lives in Python now, each in a copy of its own."""
    began, halves = time.monotonic(), _moved_history()
    revision, inputs = _rust_revision(), _rust_inputs()

    def one(key: str) -> tuple[str, dict]:
        half = halves[key]
        with tempfile.TemporaryDirectory(prefix="replant-") as folder:
            where = Path(folder)
            copy(where)
            clean = [_asserts(where, guard, half) for guard in half["guards"]]
            trouble = "; ".join(why for state, why in clean if state != "green") or plant(where, half)
            seen = [] if trouble else [_asserts(where, guard, half) for guard in half["guards"]]
            caught = bool(seen) and all(state == "red" for state, _ in seen)
            return key, dict(caught=caught, guards=half["guards"], detail=trouble or "; ".join(why for _, why in seen))

    with ThreadPoolExecutor(AT_ONCE) as pool:
        rows = dict(pool.map(one, sorted(halves)))
    for key, row in rows.items():
        print(f"{'red' if row['caught'] else 'UNPROVEN':8} {key} {row['detail']}", flush=True)
    print(f"{sum(row['caught'] for row in rows.values())} of {len(rows)} Rust faults whose rule lives in Python were put back there and stopped, in {time.monotonic() - began:.0f} s")
    if (_rust_revision(), _rust_inputs()) != (revision, inputs):
        raise RuntimeError("the tree changed while its faults were put back")
    report.write_text(json.dumps(dict(version=1, mode="python history", revision=revision, inputs=inputs, rows=rows), indent=2) + "\n", encoding="utf-8")
    return int(not all(row["caught"] for row in rows.values()))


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
                    done = subprocess.run(
                        ["./gradlew", *([":app:testDebugUnitTest", *tests] if tests else []), *([":app:lintDebug"] if lint else []), "--console=plain", "-q"],
                        cwd=where,
                        stdin=subprocess.DEVNULL,
                        capture_output=True,
                        text=True,
                        timeout=600,
                    )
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
    if args[:1] == ["--judge"]:
        if len(args) not in (2, 3):
            print("Usage: prove.py --judge RUST-REPORT [PYTHON-REPORT]", file=sys.stderr)
            return 2
        return _judge_rust(Path(args[1]), Path(args[2]) if len(args) == 3 else None)
    if args[:1] == ["--moved"]:
        if len(args) != 3 or args[1] != "--report":
            print("Usage: prove.py --moved --report FILE", file=sys.stderr)
            return 2
        return of_moved(Path(args[2]))
    if "--rust" in args:
        return rust_isolated(args)
    app = "--app" in args
    entries = [e for one in selected(args) if (e := ledger.other_half(one, ROOT))["guards"]]
    here = [e for e in entries if replants(e) and app == all(g.startswith(("app:", "lint:")) for g in e["guards"])]
    backend = ROOT / "backend"
    if (not app or "--wide" in args) and (backend / "velody_native.py").is_file():
        native = subprocess.run([sys.executable, "-E", "-B", "-c", "import velody_native"], cwd=backend, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30)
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
    print(
        f"\n{len(here) - bad} of {len(here)} failures were put back and stopped, in {time.monotonic() - began:.0f} s; {sum(not replants(e) for e in entries)} of {len(entries)} are not put back at all"
    )
    return bool(bad)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
