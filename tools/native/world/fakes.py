#!/usr/bin/python3 -IB
"""Every made-up program of a sealed world: started under the name it stands for (claude, gh, ssh, ...), from a folder that is first on
PATH. It writes down how it was started and how it ended, and answers as ``table.json`` beside it says:

    {"program": "gh", "argv_has": ["pr", "list"], "stdout": "...", "stderr": "...", "exit": 0, "after": 1.0,
     "files": {"relative/to/HOME": "text"}, "how": "silent" | "deaf"}      deaf: silent and SIGTERM does not end it

No ``end`` in its record means it was killed outright. A start no entry takes is unexpected and exits 97.
"""

import json
import os
import signal
import sys
import time
from pathlib import Path

folder = Path(sys.argv[0]).parent
name = Path(sys.argv[0]).name
argv = sys.argv[1:]
log = folder / "log" / f"{time.monotonic_ns():020d}-{os.getpid()}.json"
record = {"program": name, "argv": argv, "env": sorted(os.environ), "cwd": os.getcwd()}


def write():
    part = log.with_suffix(".part")
    part.write_text(json.dumps(record, ensure_ascii=False))
    os.replace(part, log)


def ended(number, _):
    record["end"] = signal.Signals(number).name
    write()
    if not deaf:
        signal.signal(number, signal.SIG_DFL)
        os.kill(os.getpid(), number)


table = json.loads((folder / "table.json").read_text())
entry = next(
    (
        one
        for one in table
        if one["program"] == name
        and all(word in argv for word in one.get("argv_has", []))
    ),
    None,
)
deaf = bool(entry) and entry.get("how") == "deaf"
for number in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
    signal.signal(number, ended)
write()
record["stdin"] = (
    "" if os.isatty(0) else sys.stdin.buffer.read(1 << 20).decode("utf-8", "replace")
)
write()
if entry is None:
    record["unexpected"] = True
    record["end"] = "exit 97"
    write()
    sys.exit(97)
if entry.get("how") in ("silent", "deaf"):
    while True:
        time.sleep(3600)
time.sleep(entry.get("after", 0))
for relative, text in entry.get("files", {}).items():
    at = Path(os.environ["HOME"]) / relative
    at.parent.mkdir(parents=True, exist_ok=True)
    at.write_text(text)
sys.stdout.write(entry.get("stdout", ""))
sys.stderr.write(entry.get("stderr", ""))
record["end"] = f"exit {entry.get('exit', 0)}"
write()
sys.exit(entry.get("exit", 0))
