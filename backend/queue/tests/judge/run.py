"""The judges of the queue: each starts the built program on a folder of its own and looks only at what goes in and out, HTTP,
files, the database and systemd's units. They know nothing of how it is done inside, so they hold when that changes.

    cargo build --release --locked --bins && python3 tests/judge/run.py          all of them, beside each other
    python3 tests/judge/run.py store running                                     some

A judge prints one line for each of its rows, PASS or FAIL and what was wanted, and leaves nothing behind."""

from __future__ import annotations

import os
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
BUILT = Path(os.environ.get("CARGO_TARGET_DIR") or HERE.parents[1] / "target") / "release"
LIMIT_S = 600  # none needs more than two minutes by itself; a build beside it makes that longer
MEMORY = "8G"


def judge(name: str) -> tuple[str, int, float, str]:
    # A runner that is itself a service may not have been told where the user's systemd listens.
    env = {"XDG_RUNTIME_DIR": f"/run/user/{os.getuid()}", **os.environ, "QUEUE_BIN": str(BUILT / "velody-queue"), "STORE_DRIVE": str(BUILT / "store-drive")}
    call = ["systemd-run", "--user", "--scope", "--quiet", "--collect", "-p", f"MemoryMax={MEMORY}", "-p", "MemorySwapMax=0",
            "timeout", "--kill-after=20", str(LIMIT_S), sys.executable, "-B", str(HERE / f"{name}.py")]
    start = time.monotonic()
    done = subprocess.run(call, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", check=False)
    return name, done.returncode, time.monotonic() - start, done.stdout


def main() -> int:
    there = sorted(f.stem for f in HERE.glob("*.py") if f.stem != "run")
    asked = sys.argv[1:] or there
    if unknown := [n for n in asked if n not in there]:
        print(f"no such judge: {', '.join(unknown)}; there are {', '.join(there)}")
        return 2
    if missing := [str(BUILT / n) for n in ("velody-queue", "store-drive") if not (BUILT / n).is_file()]:
        print(f"not built: {', '.join(missing)}")
        return 2
    red = 0
    with ThreadPoolExecutor(3) as several:
        for name, code, took, said in several.map(judge, asked):
            rows = [line for line in said.splitlines() if line.startswith(("PASS ", "FAIL "))]
            wrong = [line for line in rows if line.startswith("FAIL ")]
            ok = code == 0 and rows and not wrong
            red += not ok
            print(f"{'ok ' if ok else 'RED'} {name:10} {len(rows) - len(wrong)} of {len(rows)} rows, {took:.0f} s")
            if not ok:
                print("\n".join(wrong) if wrong else f"it ended with {code}:\n" + "\n".join(said.splitlines()[-30:]))
    return min(red, 1)


if __name__ == "__main__":
    sys.exit(main())
