#!/usr/bin/python3 -IB
"""Runs the wrong copies and the honest variants of cheats.py through accept.py, each in a namespace of its own.

  python3 judge_cheats.py --check 6          every wrong copy through the rows that name it: each must FAIL there
  python3 judge_cheats.py --honest 3 1       every honest variant through every row, 3 at a time (today among them): all must PASS
  python3 judge_cheats.py --run NAME [ROWS]  one variant; accept.py's lines are printed as they come

A copy counts as caught only by a completed failing row. Unexpected startup failures, judge errors and timeouts are fatal.
Only the exact known R12 descriptor leak is exempt when checking the Python variants, never when judging Rust.
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
ACCEPT, CHEATS = HERE / "accept.py", HERE / "cheats.py"
ALL_ROWS = [f"R{n:02d}" for n in range(1, 18)]
LEAK = re.compile(r"FAIL R12: candidate keeps \d+ descriptors after 5 asks of a folder named like a tile")


def environment():
    # Neither a release candidate nor an ambient row filter may change calibration coverage.
    env = {k: os.environ[k] for k in ("PATH", "STAGE_REPO", "STAGE_DEBUG", "STAGE_ERR", "STAGE_TIMES") if k in os.environ}
    return dict(env, HOME="/nonexistent", LANG="C.UTF-8")


def command(name, rows):
    return [sys.executable, "-IB", str(ACCEPT), "--calibrate", name, *rows]


def variants() -> dict[str, tuple[str, bool]]:
    listed = subprocess.run([sys.executable, "-IB", str(CHEATS), "--list"], env=environment(), capture_output=True, text=True, check=True, timeout=15).stdout
    table = {}
    for line in listed.splitlines()[1:]:
        name, kind = line.split(None, 1)
        table[name] = ("", True) if kind == "honest" else (kind.strip(), False)
    if not table or any(not rows and not honest for rows, honest in table.values()):
        sys.exit("missing Stage control rows")
    return table


def run(name: str, rows: list[str], timeout: int = 900) -> tuple[int, list[str]]:
    try:
        done = subprocess.run(command(name, rows), env=environment(), capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return 124, ["TIMEOUT"]
    lines = [line for line in done.stdout.splitlines() if line.strip()]
    results = [(m[1], m[2]) for line in lines if (m := re.match(r"^(PASS|FAIL|SKIP) (R\d\d)(?::|$)", line))]
    fails = sum(tag == "FAIL" for tag, _ in results)
    summary = f"--- {len(results) - fails} pass, {fails} fail, 0 skip, 0 incomplete, "
    if [row for _, row in results] != (rows or ALL_ROWS) or done.returncode != int(bool(fails)) or not lines or not lines[-1].startswith(summary) or ", 0 left;" not in lines[-1]:
        reason = done.stderr.strip().splitlines() or lines or ["no output"]
        lines.append(f"STARTUP incomplete verdict (exit {done.returncode}): {reason[-1]}")
    return done.returncode, lines


def streamed(name: str, rows: list[str]) -> int:
    """One variant with accept.py's lines as they come."""
    try:
        return subprocess.run(command(name, rows), env=environment(), timeout=1800).returncode
    except subprocess.TimeoutExpired:
        print("TIMEOUT", flush=True)
        return 124


def caught(name: str, rows: str) -> str:
    """One line: caught by which row, or missed, or not a verdict."""
    code, lines = run(name, rows.split())
    fails = [line for line in lines if line.startswith("FAIL ") and not LEAK.fullmatch(line)]
    errors = [line for line in lines if line.startswith(("ERROR ", "TIMEOUT", "STARTUP"))]
    rejected = {"nets-comment-not-cut": "rejected trusted-net comment", "nets-blank-line-parsed": "rejected blank trusted-net line"}
    for line in fails:
        if "the candidate did not answer on its port" in line and not (name in rejected and line.endswith(f"(exit 1: {rejected[name]})")):
            errors.append(line)
    if errors:
        return f"STARTUP {name}: {errors[0][:120]}"
    if code == 1 and fails:
        return f"caught {name}: " + " | ".join(line[:160] for line in fails[:2])
    return f"MISSED {name} ({code}): " + " | ".join(line[:80] for line in lines if line.startswith(("PASS", "---")))


def honest(name: str) -> str:
    code, lines = run(name, [])
    last = next((line for line in reversed(lines) if line.startswith("---")), "(no end line)")
    bad = [line for line in lines if line.startswith(("FAIL", "ERROR", "TIMEOUT", "STARTUP"))]
    known = [line for line in bad if LEAK.fullmatch(line)]
    bad = [line for line in bad if line not in known]
    return f"{'ok    ' if code in (0, 1) and not bad else 'FAILED'} {name}: {last}" + (f" {' | '.join(b[:120] for b in bad[:3])}" if bad else "") + (" | today's descriptor leak" if known else "")


def main() -> int:
    sys.dont_write_bytecode = True
    args = sys.argv[1:]
    table = variants()
    if args[:1] == ["--run"] and len(args) >= 2:
        if args[1] not in table:
            sys.exit(f"unknown Stage control: {args[1]}")
        return streamed(args[1], args[2:])
    if args[:1] == ["--check"]:
        workers = int(args[1]) if len(args) > 1 else 4
        if workers <= 0:
            sys.exit("workers must be positive")
        names = sorted(n for n, (_, h) in table.items() if not h and (len(args) < 3 or args[2] in n))
        with ThreadPoolExecutor(workers) as pool:
            verdicts = list(pool.map(lambda n: caught(n, table[n][0]), names))
    elif args[:1] == ["--honest"]:
        workers, rounds = (int(args[1]), int(args[2])) if len(args) > 2 else (1, 1)
        names = sorted(n for n, (_, h) in table.items() if h)
        if workers <= 0 or rounds <= 0:
            sys.exit("workers and rounds must be positive")
        with ThreadPoolExecutor(workers) as pool:
            verdicts = [line for _ in range(rounds) for line in pool.map(honest, names)]
    else:
        print(__doc__)
        return 2
    if not verdicts:
        print("ERROR no matching variants or rounds", flush=True)
    print("\n".join(verdicts), flush=True)
    caught_count = sum(v.startswith("caught") for v in verdicts)
    good = sum(v.startswith("ok ") for v in verdicts)
    print(
        f"=== {caught_count} caught, {sum(v.startswith('MISSED') for v in verdicts)} missed, {sum(v.startswith('STARTUP') for v in verdicts)} startup; "
        f"{good} honest passed, {sum(v.startswith('FAILED') for v in verdicts)} failed",
        flush=True,
    )
    return int(not verdicts or caught_count + good != len(verdicts))


if __name__ == "__main__":
    sys.exit(main())
