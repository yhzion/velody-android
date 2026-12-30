"""All tests of the backend, several processes at a time: every file in one of its own, a file of many tests in several.

    python3 backend/tests/run.py [name ...]     all of them, or test_music and the like

They wait far more than they reckon: one after another they take 19 minutes, on the same machine. What a part that failed has said
is shown whole. Ends with 1 when one failed, was killed, took too long, had no test, or left one out that belongs to this machine:
a test that is skipped tells nothing, and the browser's path had only to change for every test of the page to be skipped in green.
One left out for want of what is not on this machine is named in the summary, its module and what it lacked."""

import os
import re
import subprocess
import sys
import time
import unittest
from collections import Counter
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

HERE = Path(__file__).resolve().parent
AT_ONCE = int(os.environ.get("VELODY_TESTS_AT_ONCE", "10"))
PATIENCE_S = 900.0
A_PART = 20  # tests of one file that share a process
NOT_BUILT = "the queue is not built: backend/queue/target/debug/velody-queue (cargo build --locked --bins in backend/queue)"


def may_be_left_out() -> re.Pattern:
    """The rows of LEFT OUT that tell why: a skip tells nothing, but these are no failure of this machine -- the queue's
    conversations where its two programs are not built. ci.yml builds them first and says CONTRACT_PLAY_NO_SKIP=1:
    there a skip is a failure, here too."""
    return re.compile(r"(?!x)x") if os.environ.get("CONTRACT_PLAY_NO_SKIP") == "1" else re.compile(re.escape(NOT_BUILT))


MAY_BE_LEFT_OUT = may_be_left_out()


def of_file(name: str) -> list[list[unittest.TestCase]]:
    """The tests of a file, class by class: those of one class may share what it sets up."""
    classes: dict[type, list[unittest.TestCase]] = {}
    waiting = [unittest.defaultTestLoader.loadTestsFromName(name)]
    while waiting:
        for one in waiting.pop(0):
            if isinstance(one, unittest.TestSuite):
                waiting.append(one)
            else:
                classes.setdefault(type(one), []).append(one)
    return sorted(classes.values(), key=len, reverse=True)


def part(name: str, nth: int, parts: int) -> int:
    """In a process of its own: every ``parts``-th class of the file, from the ``nth``. Together the parts are the whole file."""
    sys.path[:0] = [str(HERE), str(HERE.parent)]
    import apart  # before any test is loaded: from here on the live server's data and services are out of reach

    mine = [test for tests in of_file(name)[nth::parts] for test in tests]
    import contract_watch  # it is put on by its import, and only now: the tests set their environment while they load

    contract_watch.TEST = name
    result = unittest.TextTestRunner().run(unittest.TestSuite(mine))
    for direction, kind, path, place in contract_watch.REFUSALS:
        if direction == "watch/error":
            print(f"CONTRACT {direction} {kind} at {place}: the watch itself broke; the server went on", file=sys.stderr)
        else:
            print(
                f"CONTRACT {direction} {kind} at {place}: refused at {path} -- {contract_watch.see(direction)}, or fix the code at {place}; if a test made it up, "
                "complete it or add a line to backend/tests/contract_excused.json (test, direction, type, path, reason)",
                file=sys.stderr,
            )
    for nth_excuse, entry in enumerate(contract_watch.EXCUSES):
        if entry.get("test") == name and nth_excuse not in contract_watch.USED_EXCUSES:
            print(f"UNUSED EXCUSE {entry}", file=sys.stderr)
    for row in dict.fromkeys(apart.REACHED):
        print(f"REACHED THE LIVE SERVER: {row}. Give the test a home and a service of its own (test_stage_sandbox)", file=sys.stderr)
        apart.SAID.append(row)
    for test, why in result.skipped:
        print(f"LEFT OUT {test.id()}: {why}", file=sys.stderr)
    return not contract_watch.INSTALLED or bool(contract_watch.REFUSALS or apart.REACHED) or not result.wasSuccessful()


def parts_of(file: Path) -> int:
    """How many processes a file is given: by its tests, and never more than it has classes."""
    text = file.read_text()
    return max(1, min(len(re.findall(r"^class \w+\(.*Test", text, re.MULTILINE)), len(re.findall(r"^    (?:async )?def test_", text, re.MULTILINE)) // A_PART))


def run(file: Path, nth: int, parts: int) -> tuple[str, float, int, str, list[str], list[str]]:
    """(name, seconds, tests, what is wrong with it: empty when nothing is, excuses of the contracts that this part had no use for,
    the LEFT OUT rows that tell why: what this machine lacks)"""
    began = time.monotonic()
    try:
        done = subprocess.run(
            [sys.executable, str(HERE / "run.py"), "--part", file.stem, str(nth), str(parts)],
            cwd=HERE.parent,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            errors="replace",
            timeout=PATIENCE_S,
        )
        said, code = done.stdout, done.returncode
    except subprocess.TimeoutExpired as exc:
        said, code = (exc.stdout or b"").decode(errors="replace"), "none: it took too long"
    ran = re.findall(r"^Ran (\d+) tests? in", said, re.MULTILINE)
    count = int(ran[-1]) if ran else 0
    rows = re.findall(r"^LEFT OUT .*", said, re.MULTILINE)
    lacked = [row for row in rows if MAY_BE_LEFT_OUT.search(row)]
    left_out = len(rows) - len(lacked)
    fine = code == 0 and count and not left_out
    return (
        file.stem + (f" {nth + 1}/{parts}" if parts > 1 else ""),
        time.monotonic() - began,
        count,
        "" if fine else f"{said}\nexit code {code}, {count} tests, {left_out} left out",
        re.findall(r"^UNUSED EXCUSE (.*)", said, re.MULTILINE),
        lacked,
    )


def main(names: list[str]) -> int:
    files = [HERE / f"{name.removesuffix('.py')}.py" for name in names] or list(HERE.glob("test_*.py"))
    files.sort(key=lambda f: -f.stat().st_size)  # the long ones first, so that nobody waits for one of them at the end
    began, tests, failed, unused, missing = time.monotonic(), 0, [], Counter(), Counter()
    with ThreadPoolExecutor(AT_ONCE) as pool:
        jobs = [pool.submit(run, f, nth, parts) for f in files for parts in [parts_of(f)] for nth in range(parts)]
        for name, took, count, wrong, excuses, lacked in (job.result() for job in as_completed(jobs)):
            tests += count
            unused.update((name.split()[0], excuse) for excuse in excuses)
            missing.update((name.split()[0], row.split(": ", 1)[1]) for row in lacked)
            if wrong:
                failed.append(name)
            print(f"{'FAILED' if wrong else 'ok':6} {name:38} {count:4} tests {took:6.1f} s" + (f"\n{wrong}" if wrong else ""), flush=True)
    for (name, excuse), times in unused.items():
        if times == parts_of(HERE / f"{name}.py"):
            print(f"contract excuse hint: {excuse} matched nothing in {name} -- it may be stale or too wide")
    for (name, why), times in sorted(missing.items()):
        print(f"left out {name}: {times} test{'s' if times > 1 else ''} -- {why}")
    print(f"\nRan {tests} tests of {len(files)} files in {time.monotonic() - began:.0f} s: " + (f"FAILED in {', '.join(sorted(failed))}" if failed else "OK"))
    return bool(failed)


if __name__ == "__main__":
    if sys.argv[1:2] == ["--part"]:
        sys.exit(part(sys.argv[2], int(sys.argv[3]), int(sys.argv[4])))
    sys.exit(main(sys.argv[1:]))
