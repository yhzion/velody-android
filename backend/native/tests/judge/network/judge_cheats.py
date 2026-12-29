#!/usr/bin/env -S python3 -IB
"""Proof that accept.py sees every defect and accepts honest variants.

Runs:
1. Honest baseline (`honest`) and every honest variant in `cheats.HONEST` against ALL 15 rows of
   `accept.py` (each must PASS every row with nothing left behind).
2. Every wrong copy in `cheats.CHEATS` against its designated row(s) of `accept.py`:
   caught ONLY by a `FAIL` whose text matches the specific assertion pattern for that cheat
   (never by `ERROR`, `TIMEOUT`, door crash `_eof`, `_bad_json`, or unrelated failure).

Usage: `python3 judge_cheats.py [NAME ...]` (default: all honest variants and all cheats).
"""

from __future__ import annotations

import concurrent.futures
import os
import re
import shlex
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.realpath(__file__))
ACCEPT = os.path.join(HERE, "accept.py")
CHEATS_PY = os.path.join(HERE, "cheats.py")
ROW_RE = re.compile(r"^(PASS|FAIL|ERROR|TIMEOUT)\s+(H\d\d)\b(.*)$")
ALL_ROWS = {f"H{i:02d}" for i in range(1, 16)}

sys.path.insert(0, HERE)
import cheats  # noqa: E402


def run_accept(variant: str, rows: list[str] | None = None, timeout_s: int = 120) -> tuple[dict[str, tuple[str, str]], subprocess.CompletedProcess]:
    door = shlex.join([sys.executable, "-IB", CHEATS_PY, "--door", variant])
    env = {k: os.environ[k] for k in ("PATH", "VELODY_ROOT", "OUT_ROW_LIMIT", "OUT_MEM_LIMIT_KB", "OUT_JOBS") if k in os.environ}
    env.update(OUT_DOOR=door, LANG="C.UTF-8")
    env.setdefault("OUT_JOBS", "4")
    cmd = [sys.executable, "-IB", ACCEPT, *(rows or [])]
    with tempfile.TemporaryDirectory(prefix="velody-net-control-", dir="/tmp") as home:
        env.update(HOME=home, TMPDIR=home)
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout_s, env=env, cwd=home)
    parsed = {}
    for line in p.stdout.splitlines():
        m = ROW_RE.match(line)
        if m:
            if m.group(2) in parsed:
                return {}, p
            parsed[m.group(2)] = (m.group(1), m.group(3).strip())
    return parsed, p


def judge_honest(name: str, desc: str) -> tuple[str, str, str]:
    try:
        got, p = run_accept(name)
    except subprocess.TimeoutExpired:
        return name, "FAIL", f"{desc}: timed out in harness"
    bad = [f"{r}={st} {msg[:100]}" for r, (st, msg) in sorted(got.items()) if st != "PASS"]
    clean = p.stdout.rstrip().endswith("0 failed, 15 passed; nothing left behind: no process, no folder")
    if p.returncode == 0 and not bad and set(got) == ALL_ROWS and clean:
        return name, "PASS", f"{desc} ({len(got)}/{len(got)} PASS)"
    return name, "FAIL", f"{desc}: rc={p.returncode} bad={bad} clean={clean} tail={(p.stdout + p.stderr)[-220:]}"


def judge_cheat(name: str, what: str, rows: list[tuple[str, str]]) -> tuple[str, str, str]:
    names = [r for r, _ in rows]
    try:
        got, p = run_accept(name, names, timeout_s=90)
    except subprocess.TimeoutExpired:
        return name, "UNDECIDED", f"{what}: timed out in harness"
    if set(got) != set(names) or not p.stdout.rstrip().endswith("; nothing left behind: no process, no folder"):
        return name, "UNDECIDED", f"{what}: invalid harness result rc={p.returncode} tail={(p.stdout + p.stderr)[-200:]}"
    hits = []
    for r, pat in rows:
        st, msg = got.get(r, ("MISSING", ""))
        if (
            p.returncode == 1
            and st == "FAIL"
            and not any(token in msg for token in ("'_eof'", "'_bad_json'", "'_timeout'", "door broke", "namespace exec failed", "door exited", "left behind:"))
            and re.search(pat, msg, re.I | re.S)
        ):
            hits.append((r, msg))
    if hits:
        r0, m0 = hits[0]
        return name, "caught", f"{what} (FAIL {r0}: {m0[:115]})"
    if p.returncode == 0 and all(got.get(r, ("MISSING", ""))[0] == "PASS" for r in names):
        return name, "missed", f"{what} (PASS {', '.join(names)})"
    detail = "; ".join(f"{r} {got.get(r, ('MISSING', ''))[0]} {got.get(r, ('', ''))[1][:120]}" for r in names)
    return name, "UNDECIDED", f"{what}: {detail}"


def main(argv: list[str]) -> int:
    all_honest = {"honest": "independent plan.md baseline Door", **cheats.HONEST}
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

    jobs = int(os.environ.get("CHEAT_JOBS", "4"))
    h_outcomes: list[tuple[str, str, str]] = []
    c_outcomes: list[tuple[str, str, str]] = []

    if want_h:
        with concurrent.futures.ThreadPoolExecutor(max_workers=min(jobs, len(want_h))) as pool:
            futs = [pool.submit(judge_honest, n, all_honest[n]) for n in want_h]
            h_outcomes = [f.result() for f in futs]
        for n, v, note in h_outcomes:
            print(f"honest-{v} {n} {note}", flush=True)

    if want_c:
        with concurrent.futures.ThreadPoolExecutor(max_workers=min(jobs, len(want_c))) as pool:
            futs = [pool.submit(judge_cheat, n, *all_cheats[n]) for n in want_c]
            c_outcomes = [f.result() for f in futs]
        for n, v, note in sorted(c_outcomes, key=lambda o: (o[1] != "UNDECIDED", o[1] != "missed", o[0])):
            print(v, n, note, flush=True)

    h_ok = sum(1 for _, v, _ in h_outcomes if v == "PASS")
    h_fail = len(h_outcomes) - h_ok
    caught = sum(1 for _, v, _ in c_outcomes if v == "caught")
    missed = sum(1 for _, v, _ in c_outcomes if v == "missed")
    undec = sum(1 for _, v, _ in c_outcomes if v == "UNDECIDED")
    print(f"honest: {h_ok}/{len(h_outcomes)} passed; cheats: {caught} caught, {missed} missed, {undec} undecided of {len(c_outcomes)}")
    return 1 if (h_fail or missed or undec) else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
