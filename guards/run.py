"""Everything that can be seen without running Velody, at once. CI does just this.

    python3 guards/run.py            all of it, in about 15 seconds
    python3 guards/run.py types      one of: rules, ruff, types, scripts, ledger, release, services, threads
    python3 guards/run.py --settle   what the type checker has said for long is written down anew, after something of it was repaired

It needs uv and node; the versions of what is fetched are fixed here."""

from __future__ import annotations

import re
import shutil
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RUFF, PYRIGHT, TYPESCRIPT = "ruff@0.15.12", "basedpyright@1.39.9", "typescript@5.9.3"
PATIENCE_S = 240

# What TypeScript says of plain JavaScript is half guesswork. These are not: a name, an import or a thing that is not there, or something that can never be.
CERTAIN = {
    2304, 2552,  # no such name
    2305, 2614, 2724,  # no such thing in that file
    2300, 2451,  # the same name twice
    2448, 2454, 2588,  # used before it is there, or a constant that is written to
    2367, 2801, 2774,  # a comparison or a condition that always comes out the same
    7027, 7029,  # words that are never reached, a case that runs into the next
}
# The tools drive a page from outside: a function that they hand over to it names what is in there, and TypeScript looks for it out here.
IN_THE_PAGE = {2304, 2552, 2307}


def _run(command: list[str], where: Path = ROOT) -> tuple[int, str]:
    done = subprocess.run(command, cwd=where, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", timeout=PATIENCE_S)
    return done.returncode, done.stdout


def rules() -> tuple[int, str]:
    return _run([sys.executable, "guards/rules.py"])


def ruff() -> tuple[int, str]:
    return _run(["uvx", RUFF, "check", "--no-cache", "--output-format", "concise", "backend", "tools", "deploy", "guards"])


def types(settle: bool = False) -> tuple[int, str]:
    """Against a Python without a single package, so that an update of one on this machine changes nothing of what is said."""
    with tempfile.TemporaryDirectory(prefix="bare-") as bare:
        subprocess.run([sys.executable, "-m", "venv", "--without-pip", bare], stdin=subprocess.DEVNULL, check=True, timeout=60)
        code, said = _run(["uvx", PYRIGHT, "--pythonpath", f"{bare}/bin/python", *(["--writebaseline"] if settle else ["--baselinemode=discard"])])
    if code not in (0, 1):
        return code, said
    return code, "\n".join(line for line in said.splitlines() if " - error" in line or line.startswith("    ")) if code else ""


def scripts() -> tuple[int, str]:
    code, said = _run(["npx", "--yes", "-p", TYPESCRIPT, "tsc", "-p", "guards/tsconfig.json", "--pretty", "false"])
    rows = re.findall(r"^(\S+?\(\d+,\d+\)): error TS(\d+): (.*)$", said, re.MULTILINE)
    if code and not rows:
        return code, said  # it did not even begin
    found = [f"{at}: TS{n}: {why}" for at, n, why in rows if "/vendor/" not in at and (int(n) in CERTAIN or 1000 <= int(n) < 2000 or n == "2307" and re.search(r"module '\.", why))
             and not (at.startswith("tools/") and int(n) in IN_THE_PAGE)]
    return bool(found), "\n".join(found)


def ledger() -> tuple[int, str]:
    return _run([sys.executable, "guards/ledger.py"])


def release() -> tuple[int, str]:
    return _run([sys.executable, "guards/release.py"])


def services() -> tuple[int, str]:
    return _run([sys.executable, "guards/services.py"])


def threads() -> tuple[int, str]:
    return _run([sys.executable, "guards/threads.py"])


def rust() -> tuple[int, str]:
    return _run([sys.executable, "guards/rust.py"])


CHECKS = {f.__name__: f for f in (rules, ruff, types, scripts, ledger, release, services, threads, rust)}


def timed(name: str) -> tuple[str, float, int, str]:
    began = time.monotonic()
    try:
        code, said = CHECKS[name]()
    except (OSError, subprocess.SubprocessError) as exc:
        code, said = 1, f"it could not be asked: {exc}"
    return name, time.monotonic() - began, code, said


def main(args: list[str]) -> int:
    if "--settle" in args:
        code, said = types(settle=True)
        print(said)
        return code
    if missing := [tool for tool in ("uvx", "npx") if not shutil.which(tool)]:
        print(f"{', '.join(missing)} is not on the path")
        return 1
    bad = 0
    with ThreadPoolExecutor() as pool:
        for name, took, code, said in pool.map(timed, args or CHECKS):
            bad += bool(code)
            print(f"{'FAILED' if code else 'ok':6} {name:8} {took:5.1f} s" + (f"\n{said.strip()}\n" if code else ""), flush=True)
    return bool(bad)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
