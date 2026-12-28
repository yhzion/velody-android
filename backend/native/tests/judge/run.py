"""Check built native programs against isolated Python references and local fixtures."""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests"))
from judge_scope import isolated

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
BUILT = Path(os.environ.get("CARGO_TARGET_DIR") or HERE.parents[1] / "target").absolute() / "release"
SUITES = {
    "bridge": ("BRIDGE_BIN", "velody-bridge", "R", 17),
    "stage": ("STAGE_BIN", "velody-stage", "R", 17),
    "programs": ("OUT_DOOR", "velody-out-door", "P", 16),
    "network": ("OUT_DOOR", "velody-net-door", "H", 15),
}
CONTROLS = {
    "bridge": ("R01-health-reorder", "R01"),
    "stage": ("control-origin", "R02"),
    "programs": ("resolve_ignores_env_var", "P01"),
    "network": ("http_drops_user_agent", "H02"),
}


def inventory(name: str) -> set[str]:
    _, _, prefix, total = SUITES[name]
    return {f"{prefix}{i:02d}" for i in range(1, total + 1)}


def check_output(name: str, expected: set[str], text: str) -> None:
    lines = text.removesuffix("\n").split("\n")
    summary = lines.pop()
    remaining = expected.copy()
    http = name in ("bridge", "stage")
    for line in lines:
        row = re.fullmatch(r"PASS (R\d\d)(?:: .+)?" if http else r"PASS ([PH]\d\d) .+", line)
        if not row or row[1] not in remaining:
            raise ValueError(f"failed, invalid or repeated result: {line[:400]}")
        remaining.remove(row[1])
    if remaining:
        raise ValueError(f"missing results: {', '.join(sorted(remaining))}")
    if http:
        pattern = rf"--- {len(expected)} pass, 0 fail, 0 skip, 0 incomplete, \d+\.\d+s"
        if name == "stage":
            pattern += r"; ended \d+ programs we started \(SIGKILL, confirmed gone\), 0 left; mounts and addresses end with the namespace"
        clean = re.fullmatch(pattern, summary) is not None
    else:
        clean = summary == f"0 failed, {len(expected)} passed; nothing left behind: no process, no folder"
    if not clean:
        raise ValueError(f"missing or inconsistent final summary: {summary[:400]}")


def control(name: str, env: dict[str, str]) -> None:
    """One deliberate regression per suite. A broken test program isn't a detection."""
    variant, row = CONTROLS[name]
    http = name in ("bridge", "stage")
    args = ["--run", variant, row] if http else [variant]
    code, text = isolated(HERE / name / "judge_cheats.py", args, env, native=True)
    lines = text.splitlines()
    if http:
        # The bridge control launcher exits zero for a complete verdict. The stage
        # launcher returns the failing judge's status. Startup failures prove neither.
        if name == "bridge":
            signature = r"FAIL R01: health: body of \d+ bytes, today \d+: .+"
            suffix = ""
            status = 0
        else:
            signature = r"FAIL R02: control-origin: status \d+ vs 101.*"
            suffix = r"; ended \d+ programs we started \(SIGKILL, confirmed gone\), 0 left; mounts and addresses end with the namespace"
            status = 1
        summary = r"--- 0 pass, 1 fail, 0 skip, 0 incomplete, \d+\.\d+s" + suffix
        found = code == status and len(lines) == 2 and re.fullmatch(signature, lines[0]) and re.fullmatch(summary, lines[1])
    else:
        found = (
            code == 0
            and len(lines) == 2
            and lines[0].startswith(f"caught {variant} ")
            and f"(FAIL {row}: " in lines[0]
            and lines[1] == "honest: 0/0 passed; cheats: 1 caught, 0 missed, 0 undecided of 1"
        )
    if not found:
        raise ValueError(f"negative control {variant} was not caught at {row} (exit {code}): {text[:360]}")


def judge(name: str, rows: list[str]) -> str:
    began = time.monotonic()
    setting, binary, _, _ = SUITES[name]
    program = BUILT / binary
    if not program.is_file() or not os.access(program, os.X_OK):
        raise FileNotFoundError(f"not built: {program}")
    env = {setting: str(program)}
    if name in ("bridge", "stage"):
        env[f"{name.upper()}_REPO"] = str(ROOT)
        if name == "bridge":
            env["BRIDGE_TREE"] = str(ROOT)
        if rows:
            env["ROWS"] = ",".join(rows)
        args = []
    else:
        env.update(VELODY_ROOT=str(ROOT), OUT_JOBS="3")
        args = rows
    code, said = isolated(HERE / name / "accept.py", args, env, native=True)
    expected = set(rows) if rows else inventory(name)
    check_output(name, expected, said)
    if code:
        raise ChildProcessError(f"judge exited {code} despite its tally")
    if not rows:
        control(name, {k: v for k, v in env.items() if k != setting})
    return f"{len(expected)} of {len(expected)} rows{'' if rows else ' and negative control'}, {time.monotonic() - began:.1f} s"


def parity() -> str:
    code, text = isolated(HERE / "parity.py", [str(BUILT / "velody-door")], {})
    if code or not re.fullmatch(r"1112064 scalars, [1-9]\d* numeric cases, [1-9]\d* sequence pairs\n", text):
        raise ChildProcessError(f"parity judge exited {code}: {text[:400]}")
    return text.strip()


def main() -> int:
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("suites", nargs="*", help="bridge, stage, programs, network or parity (default: all)")
    parser.add_argument("--row", action="append", default=[], help="exact row ID of a single named suite")
    args = parser.parse_args()
    available = [*SUITES, "parity"]
    suites = args.suites or available
    if set(suites) - set(available) or len(suites) != len(set(suites)):
        parser.error("expected distinct native suites: " + ", ".join(available))
    if args.row and (len(suites) != 1 or "parity" in suites or len(set(args.row)) != len(args.row) or set(args.row) - inventory(suites[0])):
        parser.error("select distinct row IDs of a single named suite")
    failed = False
    with ThreadPoolExecutor(3) as workers:
        jobs = {(workers.submit(parity) if name == "parity" else workers.submit(judge, name, args.row)): name for name in suites}
        for job in as_completed(jobs):
            name = jobs[job]
            try:
                print(f"ok  {name}: {job.result()}", flush=True)
            except (OSError, ValueError, subprocess.SubprocessError) as exc:
                print(f"RED {name}: {str(exc)[:600]}", flush=True)
                failed = True
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
