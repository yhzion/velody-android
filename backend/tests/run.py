"""All tests of the backend, every file in a process of its own, several at a time.

    python3 backend/tests/run.py [name ...]     all of them, or test_music and the like

They wait far more than they reckon: one after another they take 19 minutes, on the same machine. What a file that failed has said
is shown whole. Ends with 1 when one failed, was killed, took too long or had no test."""

import os
import re
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

HERE = Path(__file__).resolve().parent
AT_ONCE = int(os.environ.get("VELODY_TESTS_AT_ONCE", 10))
PATIENCE_S = 900.0


def run(file: Path) -> tuple[Path, float, int, str]:
    """(file, seconds, tests, what is wrong with it: empty when nothing is)"""
    began = time.monotonic()
    try:
        done = subprocess.run([sys.executable, str(HERE / "_run_one.py"), file.stem], cwd=HERE.parent,
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", timeout=PATIENCE_S)
        said, code = done.stdout, done.returncode
    except subprocess.TimeoutExpired as exc:
        said, code = (exc.stdout or b"").decode(errors="replace"), "none: it took too long"
    ran = re.findall(r"^Ran (\d+) tests? in", said, re.MULTILINE)
    count = int(ran[-1]) if ran else 0
    hints = "\n".join(line for line in said.splitlines() if line.startswith("contract excuse hint"))
    return file, time.monotonic() - began, count, ("" if code == 0 and count else f"{said}\nexit code {code}, {count} tests"), hints


def main(names: list[str]) -> int:
    files = [HERE / f"{name.removesuffix('.py')}.py" for name in names] or list(HERE.glob("test_*.py"))
    files.sort(key=lambda f: -f.stat().st_size)  # the long ones first, so that nobody waits for one of them at the end
    began, tests, failed = time.monotonic(), 0, []
    with ThreadPoolExecutor(AT_ONCE) as pool:
        for file, took, count, wrong, hints in (job.result() for job in as_completed([pool.submit(run, f) for f in files])):
            tests += count
            if wrong:
                failed.append(file.stem)
            print(f"{'FAILED' if wrong else 'ok':6} {file.stem:34} {count:4} tests {took:6.1f} s" + (f"\n{wrong}" if wrong else "") + (f"\n{hints}" if hints else ""), flush=True)
    print(f"\nRan {tests} tests of {len(files)} files in {time.monotonic() - began:.0f} s: " + (f"FAILED in {', '.join(sorted(failed))}" if failed else "OK"))
    return bool(failed)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
