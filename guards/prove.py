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
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

import ledger

ROOT = ledger.ROOT
AT_ONCE = int(os.environ.get("VELODY_TESTS_AT_ONCE", "10"))
NEEDED = ("backend", "tools", "deploy", "guards", "app/src", "CHANGELOG.md", "README.md", "gradle.properties", "ruff.toml", "pyrightconfig.json", ".github", "docs", ".basedpyright")


def copy(to: Path, *, native_build: bool = True) -> None:
    listed = subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, text=True, check=True, timeout=60)
    for name in filter(None, listed.stdout.split("\0")):
        if name.startswith(NEEDED) and (ROOT / name).is_file():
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


# Carry the installed toolchain and its offline downloads, not the user's HOME, credentials or PATH.
RUST_TOOLS = ("bash python3 git cargo cargo-clippy clippy-driver rustc rustup cc gcc clang c++ g++ as ld ar ranlib nm objcopy make cmake pkg-config "
              "sh env ip sed grep awk cut tr sort head tail cat chmod cp mv rm mkdir mktemp readlink realpath dirname basename touch uname true false sleep")


def rust_isolated(args: list[str]) -> int:
    if not (unshare := shutil.which("unshare")) or any(not shutil.which(tool) for tool in ("cargo", "ip", "sh")):
        print("Rust proofs need unshare, cargo, ip and sh for an offline network namespace", file=sys.stderr)
        return 1
    with tempfile.TemporaryDirectory(prefix="rust-proofs-") as folder:
        at = Path(folder)
        for name in ("bin", "home", "cargo", "tmp"):
            (at / name).mkdir()
        for tool in RUST_TOOLS.split():
            if path := shutil.which(tool):
                (at / "bin" / tool).symlink_to(Path(path).absolute())
        cargo = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
        for name in ("registry", "git"):
            if (cache := cargo / name).is_dir():
                (at / "cargo" / name).symlink_to(cache.absolute())
        env = {key: os.environ[key] for key in ("CARGO_BUILD_JOBS", "VELODY_TESTS_AT_ONCE", "VELODY_RUST_TIMEOUT_S", "VELODY_RUST_TEST_TIMEOUT_S", "VELODY_RUST_WARM_TIMEOUT_S")
               if key in os.environ}
        env.update(PATH=str(at / "bin"), HOME=str(at / "home"), CARGO_HOME=str(at / "cargo"), TMPDIR=str(at / "tmp"),
                   RUSTUP_HOME=os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup")))
        # Bring up only this namespace's loopback. The PID namespace reaps descendants even if they start another process group.
        entry = 'import sys; sys.path.insert(0, "guards"); from prove import rust_main; sys.exit(rust_main(sys.argv[1:]))'
        command = [str(Path(unshare).absolute()), "-rn", "--map-current-user", "--keep-caps", "--pid", "--kill-child", "--",
                   "sh", "-ec", 'ip link set lo up; exec "$@"', "sh", sys.executable, "-B", "-c", entry, *args]
        try:
            result = subprocess.run(command, cwd=ROOT, env=env, stdin=subprocess.DEVNULL, timeout=1800)
        except subprocess.TimeoutExpired:
            print("Rust proofs exceeded 30 minutes", file=sys.stderr)
            return 1
        return result.returncode


def selected(args: list[str]) -> list[dict]:
    words = [a for a in args if not a.startswith("--")]
    return [e for e in ledger.incidents() if not e.get("no_failure") and (not words or any(w in e["at"] + " " + e["cause"] for w in words))]


def rust_main(args: list[str]) -> int:
    return of_rust([e for e in selected(args) if ledger.is_rust(e)], "--wide" in args)


def _cargo(tool: str, crate: str, *args: str) -> list[str]:
    return ["cargo", tool, "--locked", "--offline", "-p", crate, *args]


def _run_rust(argv: list[str], cwd: Path, env: dict[str, str], timeout: int) -> tuple[int | None, str]:
    # Bound the whole invocation, not just Cargo: rustc, the harness and its children belong to this group.
    with tempfile.TemporaryFile() as log:
        try:
            with subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT, start_new_session=True) as child:
                try:
                    code = child.wait(timeout=timeout)
                except subprocess.TimeoutExpired:
                    try:
                        os.killpg(child.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    child.wait()
                    code = None
        except OSError as exc:
            return 127, str(exc)
        log.seek(0)
        return code, log.read().decode(errors="replace")


def _messages(out: str):
    for line in out.splitlines():
        if not line.startswith("{"):
            continue
        try:
            row = json.loads(line)
        except json.JSONDecodeError:
            continue
        if row.get("reason") == "compiler-message":
            yield row["message"], row.get("manifest_path")


def _error_summary(out: str) -> str:
    for msg, _ in _messages(out):
        if msg["level"] == "error":
            code = (msg.get("code") or {}).get("code")
            return f"{code}: {msg['message']}" if code else msg["message"]
    lines = [line for line in out.splitlines() if not line.startswith("{") and line.strip()]
    return next((line.strip() for line in lines if line.startswith("error")), lines[-1].strip() if lines else "no output")


def _errors(out: str, crate: ledger.Crate, where: Path, files: set[Path]) -> dict[str, str]:
    """The code and primary location of each error in a file that was put back."""
    found = {}
    for msg, manifest in _messages(out):
        if msg["level"] != "error" or not (code := (msg.get("code") or {}).get("code")):
            continue
        package = Path(manifest).parent if manifest else where / crate.directory.relative_to(ROOT)
        for span in msg.get("spans", []):
            if not span.get("is_primary"):
                continue
            # Cargo reports source paths relative to the workspace. Some tools emit package-relative paths.
            path = Path(span["file_name"])
            source = next((p.resolve() for p in (where / crate.workspace.relative_to(ROOT) / path, package / path) if p.is_file()), None)
            if source in files:
                found[code] = f"{source.relative_to(where)}:{span['line_start']}"
    return found


def _named_test(argv: list[str], exact: str, cwd: Path, env: dict[str, str]) -> tuple[str, str]:
    code, out = _run_rust([*argv, "--", "--exact", "--test-threads=1", exact], cwd, env, RUST_TEST_TIMEOUT)
    row = rf"^test {re.escape(exact)} \.\.\. "
    if code is None:
        if re.search(row + r"$", out, re.M):
            return "red", f"hang: {exact} timed out after {RUST_TEST_TIMEOUT} s"
        return "error", f"the test did not start or finish cleanly within {RUST_TEST_TIMEOUT} s"
    if code and re.search(row + r"FAILED$", out, re.M):
        return "red", f"test {exact} FAILED"
    if code == 0 and re.search(row + r"ok$", out, re.M):
        return "green", f"test {exact} passed"
    if code == 0:
        return "error", f"test {exact} did not run (absent or ignored)"
    return "error", f"test {exact} did not report a result: {_error_summary(out)}"


def _rust_plant(where: Path, items: list[dict]) -> tuple[dict[Path, bytes], dict[Path, str], str]:
    saved, planted = {}, {}
    for r in items:
        path = (where / r["file"]).resolve()
        if not path.is_relative_to(where):
            return {}, {}, f"replant is outside the copy: {r['file']}"
        if path not in saved:
            if not path.is_file():
                return {}, {}, f"stale: {r['file']} is not there"
            saved[path] = path.read_bytes()
            planted[path] = saved[path].decode()
        text = planted[path]
        if (count := text.count(r["old"])) != 1:
            return {}, {}, f"stale: {r['file']} holds {count} times {r['old'][:60]!r}"
        planted[path] = text.replace(r["old"], r["new"])
    return saved, planted, ""


class RustCopy:
    def __init__(self, where: Path):
        self.where = where
        self.env = {**os.environ, "CARGO_TARGET_DIR": str(where / "target"), "CARGO_NET_OFFLINE": "true", "CARGO_TERM_COLOR": "never",
                    "VELODY_SOURCE_ID": "guard-proof"}
        self.warmed: dict[tuple, str] = {}

    def build(self, argv: list[str], cwd: Path, *, warm: bool = False) -> tuple[int | None, str]:
        return _run_rust([*argv, "--message-format=json"], cwd, self.env, RUST_WARM_TIMEOUT if warm else RUST_TIMEOUT)

    def warm(self, argv: list[str], cwd: Path, exact: str = "") -> str:
        key = (cwd, *argv, exact)
        if key not in self.warmed:
            began = time.monotonic()
            if argv[0] == sys.executable:
                code, out = _run_rust(argv, cwd, self.env, RUST_TIMEOUT)
            else:
                code, out = self.build([*argv, "--no-run"] if exact else argv, cwd, warm=True)
            if code is None:
                trouble = "baseline timed out"
            elif code:
                trouble = f"baseline failed: {_error_summary(out)}"
            elif exact:
                state, detail = _named_test(argv, exact, cwd, self.env)
                trouble = "" if state == "green" else f"baseline not green: {detail}"
            else:
                trouble = ""
            self.warmed[key] = trouble
            print(f"warm   {cwd.relative_to(self.where)}: {' '.join(argv[1:])}{' ' + exact if exact else ''}  {time.monotonic() - began:.1f} s", flush=True)
        return self.warmed[key]

    def check(self, argv: list[str]) -> tuple[str, str]:
        code, out = _run_rust(argv, self.where, self.env, RUST_TIMEOUT)
        if code == 1 and "Traceback (most recent call last):" not in out:
            return "red", _error_summary(out)
        if code == 0:
            return "green", "stayed green"
        return "error", "check timed out" if code is None else f"check could not run: {_error_summary(out)}"

    def replay(self, one: dict, wide: bool) -> tuple[dict, bool, str, float]:
        began = time.monotonic()
        items = ledger.rust_replants(one)
        saved, planted, stale = _rust_plant(self.where, items)
        if stale:
            return one, False, stale, time.monotonic() - began

        scope = ledger.replant_crates(ROOT, items)
        all_crates = ledger.crates(ROOT)
        guards = set(ledger.rust_guards(one))
        if wide:
            guards = {f"{kind}:{name}" for c in scope.values() for kind, tool in (("clippy", "clippy"), ("rustc", "rust")) for name in c.denied(tool)}
            guards.update(f"cargo:{n}::{name}" for n in all_crates for name, tests in ledger.rust_tests(ROOT, n).items() if any(t.general for t in tests))
            if ledger.exists("check:rust"):
                guards.add("check:rust")

        results: dict[str, tuple[str, str]] = {}
        tests = {}
        check = [sys.executable, "guards/rust.py"]
        for g in sorted(guards):
            if not ledger.rust_guard(g) or not ledger.exists(g, one):
                results[g] = ("error", "there is no such Rust guard")
                continue
            if g.startswith("cargo:"):
                crate, _, test = g.removeprefix("cargo:").partition("::")
                target, = ledger.rust_tests(ROOT, crate)[test]
                flags = ["--lib"] if target.kind == "lib" else [f"--{target.kind}", target.target]
                tests[g] = (crate, _cargo("test", crate, *flags), target.exact)
        compile_scope = {**scope, **{name: all_crates[name] for name, _, _ in tests.values()}}
        checks = {n: (_cargo("check", n, "--all-targets"), self.where / c.directory.relative_to(ROOT)) for n, c in compile_scope.items()}
        clippies = {n: (_cargo("clippy", n, "--all-targets"), checks[n][1]) for n, c in scope.items()
                    if any(g.removeprefix("clippy:") in c.denied("clippy") for g in guards - results.keys() if g.startswith("clippy:"))}
        if not scope:
            return one, False, "no Cargo crate owns the replant", time.monotonic() - began
        if trouble := next((why for argv, cwd in checks.values() if (why := self.warm(argv, cwd))), ""):
            return one, False, trouble, time.monotonic() - began
        clippy_baseline = {n: self.warm(argv, cwd) for n, (argv, cwd) in clippies.items()}
        for g, (name, argv, exact) in tests.items():
            if trouble := self.warm(argv, checks[name][1], exact):
                results[g] = ("error", trouble)
        if "check:rust" in guards - results.keys() and (trouble := self.warm(check, self.where)):
            results["check:rust"] = ("error", trouble)

        try:
            for path, text in planted.items():
                path.write_bytes(text.encode())
            files = set(saved)
            builds = {n: self.build(argv, cwd) for n, (argv, cwd) in checks.items()}
            errors = {n: _errors(out, compile_scope[n], self.where, files) for n, (_, out) in builds.items()}
            broken = next((f"does not compile: {_error_summary(out)}" if code else "compile timed out"
                           for code, out in builds.values() if code != 0), "")
            linted = {n: self.build(argv, cwd) for n, (argv, cwd) in clippies.items() if not broken and not clippy_baseline[n]}
            lint_errors = {n: _errors(out, scope[n], self.where, files) for n, (_, out) in linted.items()}
            for g in sorted(guards - results.keys()):
                kind, _, name = g.partition(":")
                if kind == "rustc":
                    eligible = scope.keys() if re.fullmatch(r"E\d{4}", name) else [n for n, c in scope.items() if name in c.denied("rust")]
                    loc = next((errors[n][name] for n in eligible if name in errors[n]), "")
                    results[g] = ("red", loc) if loc else ("error", broken) if broken else ("green", "not reported in a replanted file")
                elif broken:
                    results[g] = ("error", broken)
                elif kind == "clippy":
                    eligible = [n for n in clippies if name in scope[n].denied("clippy")]
                    wanted = f"clippy::{name}"
                    loc = next((lint_errors[n][wanted] for n in eligible if wanted in lint_errors.get(n, {})), "")
                    trouble = next((clippy_baseline[n] or ("Clippy timed out" if linted[n][0] is None else _error_summary(linted[n][1]))
                                    for n in eligible if clippy_baseline[n] or (linted[n][0] != 0 and not lint_errors[n])), "")
                    results[g] = ("red", loc) if loc else ("error", trouble) if trouble else ("green", "not reported in a replanted file")
                elif kind == "cargo":
                    name, argv, exact = tests[g]
                    cwd = checks[name][1]
                    code, out = self.build([*argv, "--no-run"], cwd)
                    if code is None:
                        results[g] = ("error", "test build timed out")
                    elif code:
                        results[g] = ("error", f"does not compile: {_error_summary(out)}")
                    else:
                        results[g] = _named_test(argv, exact, cwd, self.env)
                else:
                    results[g] = self.check(check)
        finally:
            for path, data in saved.items():
                path.write_bytes(data)

        red = [f"{g} ({detail})" for g, (state, detail) in results.items() if state == "red"]
        other = [f"{g}: {detail}" for g, (state, detail) in results.items() if state != "red" and (not wide or state == "error" and detail != broken)]
        if wide and broken:
            other.append(broken)
        stopped = bool(red) if wide else bool(red) and not other
        detail = "; ".join([*red, *other]) or "no general guard saw it"
        return one, stopped, detail, time.monotonic() - began


def of_rust(entries: list[dict], wide: bool) -> int:
    began = time.monotonic()
    here = [e for e in entries if ledger.rust_replants(e) and (wide or ledger.rust_guards(e))]
    count = min(RUST_AT_ONCE, len(here))
    if not count:
        print(f"0 Rust failures to put back; {len(entries)} not put back here")
        return 0

    def work(batch: list[dict]) -> int:
        with tempfile.TemporaryDirectory(prefix="replant-rust-") as folder:
            where = Path(folder)
            copy(where, native_build=False)
            worker = RustCopy(where)
            stopped = 0
            for one in batch:
                one, red, detail, took = worker.replay(one, wide)
                stopped += red
                print(f"{'red' if red else 'GREEN' if not wide else '-':6} {one['at']:12} {took:5.1f} s  {detail}", flush=True)
            return stopped

    with ThreadPoolExecutor(count) as pool:
        stopped = sum(job.result() for job in as_completed([pool.submit(work, here[i::count]) for i in range(count)]))
    by = " by a general Rust guard" if wide else ""
    print(f"\n{stopped} of {len(here)} Rust failures were put back and stopped{by}, in {time.monotonic() - began:.0f} s; {len(entries) - len(here)} not put back here")
    return int(not wide and stopped != len(here))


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
