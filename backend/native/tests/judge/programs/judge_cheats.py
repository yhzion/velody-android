#!/usr/bin/env -S python3 -IB
"""Proof that accept.py sees every defect and accepts honest variants.

Runs:
1. Honest baseline (`honest`) and every honest variant in `cheats.HONEST` against ALL rows of `accept.py`
   (each must PASS every row with nothing left behind).
2. Every wrong copy in `cheats.CHEATS` against its designated row(s) of `accept.py`:
   caught ONLY by a `FAIL` whose text matches the specific assertion pattern for that cheat
   (never by `ERROR`, `TIMEOUT`, door crash `_eof`, or unrelated failure).

Usage: `python3 -IB judge_cheats.py [NAME ...]` (default: all honest variants and all cheats).
Use the Python environment containing the backend oracle's dependencies, including Pillow.
"""

from __future__ import annotations

import concurrent.futures
import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.realpath(__file__))
ACCEPT = os.path.join(HERE, "accept.py")
ALL_ROWS = [f"P{i:02d}" for i in range(1, 17)]
ROW_RE = re.compile(r"^(PASS|FAIL|ERROR|TIMEOUT)\s+(P\d\d)\b(.*)$")

sys.path.insert(0, HERE)
import cheats  # noqa: E402


def run_accept(variant: str, rows: list[str] | None = None, timeout_s: int = 180) -> tuple[dict[str, tuple[str, str]], subprocess.CompletedProcess]:
    cmd = [sys.executable, "-IB", ACCEPT, "--calibrate", variant, *(rows or [])]
    with tempfile.TemporaryDirectory(prefix="velody-programs-control-", dir="/tmp") as home:
        env = {"HOME": home, "PATH": "", "LANG": "C.UTF-8", "OUT_JOBS": os.environ.get("OUT_JOBS", "4")}
        if os.environ.get("VELODY_ROOT"):
            env["VELODY_ROOT"] = os.path.abspath(os.environ["VELODY_ROOT"])
        for key in ("OUT_ROW_LIMIT", "OUT_DUMP_AFTER"):
            if key in os.environ:
                env[key] = os.environ[key]
        p = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=timeout_s, env=env, cwd=home, start_new_session=True)
    parsed = {}
    for line in p.stdout.splitlines():
        m = ROW_RE.match(line)
        if m:
            parsed[m.group(2)] = (m.group(1), m.group(3).strip())
    return parsed, p


def valid_report(got: dict[str, tuple[str, str]], p: subprocess.CompletedProcess, rows: list[str]) -> bool:
    """A matching substring alone cannot excuse a crash, missing row or dirty exit."""
    lines = p.stdout.splitlines()
    if list(got) != rows or len(lines) != len(rows) + 1:
        return False
    failed = sum(st == "FAIL" for st, _ in got.values())
    passed = sum(st == "PASS" for st, _ in got.values())
    return failed + passed == len(rows) and p.returncode == int(bool(failed)) and lines[-1] == f"{failed} failed, {passed} passed; nothing left behind: no process, no folder"


def judge_honest(name: str, desc: str) -> tuple[str, str, str]:
    try:
        got, p = run_accept(name)
    except subprocess.TimeoutExpired:
        return name, "FAIL", f"{desc}: timed out in harness"
    bad = [f"{r}={st} {msg[:100]}" for r, (st, msg) in sorted(got.items()) if st != "PASS"]
    clean = valid_report(got, p, ALL_ROWS)
    if p.returncode == 0 and not bad and clean:
        return name, "PASS", f"{desc} ({len(got)}/{len(got)} PASS)"
    return name, "FAIL", f"{desc}: rc={p.returncode} bad={bad} clean={clean} tail={(p.stdout + p.stderr)[-220:]}"


def judge_cheat(name: str, what: str, rows: list[tuple[str, str]]) -> tuple[str, str, str]:
    names = [r for r, _ in rows]
    try:
        got, p = run_accept(name, names, timeout_s=120)
    except subprocess.TimeoutExpired:
        return name, "UNDECIDED", f"{what}: timed out in harness"
    hits = []
    for r, pat in rows:
        st, msg = got.get(r, ("MISSING", ""))
        if st == "FAIL" and "door broke" not in msg and "namespace exec failed" not in msg and re.search(pat, msg, re.I):
            hits.append((r, msg))
    clean = valid_report(got, p, names)
    if clean and len(hits) == len(rows):
        r0, m0 = hits[0]
        return name, "caught", f"{what} (FAIL {r0}: {m0[:115]})"
    if clean and p.returncode == 0:
        return name, "missed", f"{what} (PASS {', '.join(names)})"
    detail = "; ".join(f"{r} {got.get(r, ('MISSING', ''))[0]} {got.get(r, ('', ''))[1][:120]}" for r in names)
    return name, "UNDECIDED", f"{what}: rc={p.returncode} clean={clean} {detail}"


def main(argv: list[str]) -> int:
    all_honest = {"honest": "baseline reference Door", **cheats.HONEST}
    all_cheats = cheats.CHEATS
    if argv:
        bad = [a for a in argv if a not in all_honest and a not in all_cheats]
        if bad:
            print(f"unknown targets: {bad}")
            return 2
        want_h = [a for a in argv if a in all_honest]
        want_c = [a for a in argv if a in all_cheats]
    else:
        want_h = list(all_honest)
        want_c = sorted(all_cheats)

    jobs = max(1, int(os.environ.get("CHEAT_JOBS", "4")))
    h_outcomes: list[tuple[str, str, str]] = []
    c_outcomes: list[tuple[str, str, str]] = []

    if want_h:
        with concurrent.futures.ThreadPoolExecutor(max_workers=min(jobs, len(want_h))) as pool:
            futs = [pool.submit(judge_honest, n, all_honest[n]) for n in want_h]
            h_outcomes = [f.result() for f in futs]
        for n, v, note in h_outcomes:
            print(f"honest-{v} {n} {note}")

    if want_c:
        with concurrent.futures.ThreadPoolExecutor(max_workers=min(jobs, len(want_c))) as pool:
            futs = [pool.submit(judge_cheat, n, *all_cheats[n]) for n in want_c]
            c_outcomes = [f.result() for f in futs]
        for n, v, note in sorted(c_outcomes, key=lambda o: (o[1] != "UNDECIDED", o[1] != "missed", o[0])):
            print(v, n, note)

    h_ok = sum(1 for _, v, _ in h_outcomes if v == "PASS")
    h_fail = len(h_outcomes) - h_ok
    caught = sum(1 for _, v, _ in c_outcomes if v == "caught")
    missed = sum(1 for _, v, _ in c_outcomes if v == "missed")
    undec = sum(1 for _, v, _ in c_outcomes if v == "UNDECIDED")
    print(f"honest: {h_ok}/{len(h_outcomes)} passed; cheats: {caught} caught, {missed} missed, {undec} undecided of {len(c_outcomes)}")
    return 1 if (h_fail or missed or undec) else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
