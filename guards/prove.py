"""Puts what has gone wrong back into the code, one failure at a time in a copy of its own, and sees whether its guards go red.

    python3 guards/prove.py [words ...]     all, or the entries whose place or cause holds one of the words
    python3 guards/prove.py --wide          asks the general guards alone, those that know nothing of the failure: how many they would have stopped by themselves
    python3 guards/prove.py --app           those of the app instead, one after another: Gradle takes its time

A guard that stays green is no guard, whatever its name says. An entry whose ``old`` words are not in the code any more is stale: the code has moved on, and
somebody has to say how the failure would look today."""

from __future__ import annotations

import ast
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import ledger

ROOT = ledger.ROOT
AT_ONCE = int(os.environ.get("VELODY_TESTS_AT_ONCE", "10"))
NEEDED = ("backend", "tools", "deploy", "guards", "app/src", "CHANGELOG.md", "README.md", "gradle.properties", "ruff.toml", "pyrightconfig.json", ".github", "docs", ".basedpyright")


def copy(to: Path) -> None:
    listed = subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, text=True, check=True, timeout=60)
    for name in filter(None, listed.stdout.split("\0")):
        if name.startswith(NEEDED) and (ROOT / name).is_file():
            (to / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name, to / name)
    if (native := ROOT / "backend/.native").is_dir():
        shutil.copytree(native, to / "backend/.native")


def replants(one: dict) -> list[dict]:
    found = one.get("replant") or []
    return found if isinstance(found, list) else [found]


def plant(where: Path, one: dict) -> str:
    """Puts the failure back. Says what is wrong when it cannot."""
    for r in replants(one):
        file = where / r["file"]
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
    app = "--app" in args
    words = [a for a in args if not a.startswith("--")]
    entries = [e for e in ledger.incidents() if e.get("guards") and (not words or any(w in e["at"] + " " + e["cause"] for w in words))]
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
