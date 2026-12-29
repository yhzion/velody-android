"""The judges of the queue: each starts the built program on a folder of its own and looks only at what goes in and out, HTTP,
files, the database and systemd's units. They know nothing of how it is done inside, so they hold when that changes.

    cargo build --release --locked --bins && python3 tests/judge/run.py          all of them, beside each other
    python3 tests/judge/run.py store running                                     some
    python3 tests/judge/run.py interface --row 'the contract fits the live answers'

A judge prints one result per literal @row name, then a final tally. Only a complete, clean run passes."""

from __future__ import annotations

import argparse
import ast
import os
import re
import shlex
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "tests"))
from judge_scope import isolated

HERE = Path(__file__).resolve().parent
BUILT = Path(os.environ.get("CARGO_TARGET_DIR") or HERE.parents[1] / "target").absolute() / "release"

# Floors catch a lost judge or a shortened inventory. New rows and new judges are discovered from source.
REQUIRED = {
    "interface": (20, "; nothing left behind"),
    "store": (22, ", 0 skipped"),
    "running": (24, "; nothing left behind: no unit, no process, no folder"),
    "startup": (28, ""),
    "restore": (17, ", 0 skipped"),
}
CONTRACT_ROW = "the contract fits the live answers"


def _brief(text: str) -> str:
    return "".join(c if c.isprintable() else " " for c in text[:500]) + ("..." if len(text) > 500 else "")


def _expected_rows(path: Path) -> set[str]:
    # Importing the judges would create scratch folders and install cleanup handlers in this process.
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"{path.name}: expected a regular judge script")
    tree = ast.parse(path.read_bytes(), filename=str(path))
    names = set()
    for node in tree.body:
        if not isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            continue
        for decorator in node.decorator_list:
            target = decorator.func if isinstance(decorator, ast.Call) else decorator
            if not isinstance(target, ast.Name) or target.id != "row":
                continue
            arg = decorator.args[0] if isinstance(decorator, ast.Call) and decorator.args else None
            name = arg.value if isinstance(arg, ast.Constant) else None
            where = f"{path.name}:{decorator.lineno}"
            if not isinstance(name, str) or not name or name != name.strip() or not name.isprintable() or ": " in name:
                raise ValueError(f"{where}: expected a nonempty literal @row name")
            if name in names:
                raise ValueError(f"{where}: duplicate @row name {name!r}")
            names.add(name)
    minimum = REQUIRED.get(path.stem, (1, ""))[0]
    if len(names) < minimum:
        raise ValueError(f"{path.name}: found {len(names)} @row declarations, expected at least {minimum}")
    if path.stem == "store" and (missing := {"T01", "T03", "T10", "T21", "T22"} - names):
        raise ValueError(f"{path.name}: missing {', '.join(sorted(missing))}")
    if prefix := {"startup": "S", "restore": "K"}.get(path.stem):
        missing = {f"{prefix}{i:02d}" for i in range(1, minimum + 1)} - names
        if missing:
            raise ValueError(f"{path.name}: missing {', '.join(sorted(missing))}")
    if path.stem == "interface" and CONTRACT_ROW not in names:
        raise ValueError(f"{path.name}: missing @row {CONTRACT_ROW!r}")
    return names


def _check_output(name: str, expected: set[str], said: str) -> tuple[int, list[str]]:
    lines = said.removesuffix("\n").split("\n") if said else []
    problems = []
    tally = f"0 failed, {len(expected)} passed"
    endings = (REQUIRED[name][1],) if name in REQUIRED else ("", *(tail for _, tail in REQUIRED.values()))
    if not lines or not re.match(r"[0-9]+ failed,", lines[-1]):
        problems.append(f"missing final summary: expected {tally}{endings[0]}")
    else:
        final = lines.pop()
        if final not in (tally + tail for tail in endings):
            problems.append(f"inconsistent final summary: expected {tally}{endings[0]}, got {_brief(final)}")

    # The contract row prints these in order, before any row results. Lint checks
    # schemas; examples must exercise both accepted and deliberately invalid inputs.
    first_row = 1
    if name == "interface" and CONTRACT_ROW in expected:
        for mode, refused in (("lint", "0"), ("examples", "[1-9][0-9]*")):
            report = rf"check\.py {mode}: [1-9][0-9]* ok, {refused} refused, 0 FAIL"
            if not lines or not re.fullmatch(report, lines[0]):
                problems.append(f"missing or invalid check.py {mode} report before rows")
            else:
                lines.pop(0)
                first_row += 1

    seen = set()
    passed = 0
    for number, line in enumerate(lines, first_row):
        if len(problems) >= 30:
            problems.append("further diagnostics omitted")
            return passed, problems
        if re.match(r"[0-9]+ failed,", line):
            problems.append(f"line {number}: duplicate or misplaced summary: {_brief(line)}")
            continue
        status, _, result = line.partition(" ")
        row, _, detail = result.partition(": ")  # keep all spaces inside the name, and colons in the note
        if status not in ("PASS", "FAIL", "SKIP") or not row or row != row.strip() or not detail.strip() or not line.isprintable():
            problems.append(f"line {number}: malformed judge row: {_brief(line)}")
        elif row not in expected:
            problems.append(f"line {number}: unexpected row: {_brief(row)}")
        elif row in seen:
            problems.append(f"line {number}: duplicate row: {_brief(row)}")
        else:
            seen.add(row)
            if status == "PASS":
                passed += 1
            else:
                problems.append(_brief(line))
    if missing := expected - seen:
        problems.append(_brief(f"missing {len(missing)} rows: " + "; ".join(sorted(missing))))
    return passed, problems


def judge(name: str, *rows: str) -> tuple[str, int, float, str]:
    start = time.monotonic()
    env = {"QUEUE_BIN": shlex.quote(str(BUILT / "velody-queue")), "STORE_DRIVE": shlex.quote(str(BUILT / "store-drive"))}
    code, said = isolated(HERE / f"{name}.py", rows, env, manager=name in ("running", "restore"), build=HERE.parents[1] if name == "startup" else None)
    return name, code, time.monotonic() - start, said


def main() -> int:
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("suites", nargs="*", help="judges to run (default: all)")
    parser.add_argument("--row", action="append", default=[], metavar="NAME", help="exact row of one named judge; repeat for more rows")
    args = parser.parse_args()
    # Every top-level script except this runner is a judge. Utilities belong in subdirectories.
    there = sorted(f.stem for f in HERE.glob("*.py") if f.name != "run.py" and not f.is_dir())
    if not there:
        print("no judges found")
        return 2
    if args.row and len(args.suites) != 1:
        print("--row requires one explicitly named judge")
        return 2
    asked = args.suites or sorted(set(there) | REQUIRED.keys())
    if unknown := [n for n in asked if n not in there]:
        print(_brief(f"no such judge: {', '.join(unknown)}; there are {', '.join(there)}"))
        return 2
    if len(set(asked)) != len(asked):
        print(_brief(f"duplicate judge requested: {', '.join(asked)}"))
        return 2
    try:
        expected = {name: _expected_rows(HERE / f"{name}.py") for name in asked}
    except (OSError, SyntaxError, ValueError) as error:
        print(_brief(f"invalid judge: {error}"))
        return 2
    if args.row:
        name = asked[0]
        selected = set(args.row)
        if len(selected) != len(args.row):
            print(f"duplicate row requested for {name}")
            return 2
        if unknown := selected - expected[name]:
            print(_brief(f"no such row in {name}: {'; '.join(sorted(unknown))}"))
            return 2
        expected[name] = selected
    if missing := [str(BUILT / n) for n in ("velody-queue", "store-drive") if not (BUILT / n).is_file()]:
        print(_brief(f"not built: {', '.join(missing)}"))
        return 2
    red = False
    with ThreadPoolExecutor(3) as several:
        jobs = {name: several.submit(judge, name, *args.row) for name in asked}
        for name, job in jobs.items():
            try:
                _, code, took, said = job.result()
            except subprocess.TimeoutExpired as error:
                print(f"RED {name}: timed out after {error.timeout:g} s")
                red = True
                continue
            except (OSError, subprocess.SubprocessError, ValueError) as error:
                print(_brief(f"RED {name}: {type(error).__name__}: {error}"))
                red = True
                continue
            passed, problems = _check_output(name, expected[name], said)
            if code:
                problems.insert(0, f"child exited with {code}" + (" (SIGKILL or timeout)" if code in (-9, 137) else ""))
            print(f"{'RED' if problems else 'ok '} {name:10} {passed} of {len(expected[name])} rows, {took:.0f} s")
            for problem in problems:
                print(f"  {problem}")
            red |= bool(problems)
    return int(red)


if __name__ == "__main__":
    sys.exit(main())
