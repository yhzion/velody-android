"""One side of a comparison, inside its own sealed world: the outside server, the made-up programs, a HOME, a clock and one worker
that makes the calls. Reads a case per line, writes what happened per line.

    python3 -B side.py ROOM SHARD HOME -- worker command ...
"""

import contextlib
import datetime
import hashlib
import json
import os
import select
import shutil
import signal
import sqlite3
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from outside import Outside  # noqa: E402
from world import OUTSIDE  # noqa: E402

HANGS_S = 150.0
CLOCK = "2026-12-29T12:00:00+09:00"  # of a case that names none: what is kept must read the same on any day


class Worker:
    def __init__(self, command, env, log):
        self.command, self.env, self.log = command, env, log
        self.process = None

    def ask(self, line):
        """The worker's answer to one line; None when it died or hangs, and then the next one is a new worker."""
        if self.process is None:
            self.process = subprocess.Popen(self.command, env=self.env, cwd=self.env["VELODY_WORLD_TREE"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log, bufsize=0)
            self.answered = b""
        stdin, stdout = self.process.stdin, self.process.stdout
        if stdin is None or stdout is None:
            raise RuntimeError("a worker without its pipes")
        try:
            stdin.write(line)
            end = time.monotonic() + HANGS_S
            while b"\n" not in self.answered:
                if not select.select([stdout], [], [], max(0, end - time.monotonic()))[0]:  # guard: buffered-select: the pipe is read with os.read, nothing is held before it
                    break
                more = os.read(stdout.fileno(), 1 << 20)
                if not more:
                    break
                self.answered += more
        except BrokenPipeError:
            pass
        answer, found, self.answered = self.answered.partition(b"\n")
        if found:
            return json.loads(answer)
        self.process.kill()
        self.process.wait()
        self.process = None
        return None


def cell(value):
    return {"blob": value.hex()} if isinstance(value, bytes) else value


def rows_of(at):
    """A database as its tables: the columns and the rows, sorted, so that the order of writing does not count."""
    with tempfile.TemporaryDirectory() as room:
        copy = Path(room) / "copy"
        shutil.copy(at, copy)
        if (wal := Path(f"{at}-wal")).exists():  # what was committed and not yet moved into the file
            shutil.copy(wal, f"{copy}-wal")
        with contextlib.closing(sqlite3.connect(copy)) as db:
            db.text_factory = lambda raw: raw.decode("utf-8", "backslashreplace")
            tables = {}
            for (name,) in db.execute("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name"):
                found = db.execute('SELECT * FROM "{}"'.format(name.replace('"', '""')))
                rows = sorted(json.dumps([cell(value) for value in row], ensure_ascii=False) for row in found)
                tables[name] = {"columns": [column[0] for column in found.description], "rows": rows}
            return tables


def left_behind(home):
    """What a case left in HOME: every file with its text, a database with its rows."""
    found = {}
    for folder, _, files in os.walk(home):
        for name in sorted(files):
            at = Path(folder) / name
            said = str(at.relative_to(home))
            if not at.is_file():
                found[said] = "not a file"
                continue
            with at.open("rb") as file:
                head = file.read(4000)
            found[said] = {"sqlite": rows_of(at)} if head.startswith(b"SQLite format 3\0") else head.decode("utf-8", "replace")
    for name in [name for name, value in found.items() if isinstance(value, dict)]:
        for extra in ("-wal", "-shm", "-journal"):  # how a database lies on disk is no part of what it holds
            found.pop(name + extra, None)
    return dict(sorted(found.items()))


def empty(folder):
    for one in os.scandir(folder):
        shutil.rmtree(one.path) if one.is_dir(follow_symlinks=False) else os.unlink(one.path)


def made(value) -> Any:
    """A case writes a large text by its making: {"$made": [[text, times], ...]} is that text."""
    if isinstance(value, dict):
        if list(value) == ["$made"]:
            return "".join(text * times for text, times in value["$made"])
        return {key: made(one) for key, one in value.items()}
    if isinstance(value, list):
        return [made(one) for one in value]
    return value


LONG = 8000


def short(value, places):
    """What came of a case, the same in every run: the run's own folders by their names (``places``), and a long text by its length
    and digest, which is compared as well and keeps a kept case small."""
    if isinstance(value, str):
        for path, name in places:
            value = value.replace(path, name)
        return {"long": len(value), "sha256": hashlib.sha256(value.encode("utf-8", "surrogatepass")).hexdigest()} if len(value) > LONG else value
    if isinstance(value, dict):
        return {short(key, places): short(one, places) for key, one in value.items()}
    if isinstance(value, list):
        return [short(one, places) for one in value]
    return value


def main():
    at = sys.argv.index("--")
    room, shard, home = (Path(word) for word in sys.argv[1:at])
    command = sys.argv[at + 1 :]
    own = shard / f"side-{os.environ['VELODY_WORLD_SIDE']}"
    bin_dir = own / "bin"
    (bin_dir / "log").mkdir(parents=True, exist_ok=True)
    clock = own / "clock"
    clock.write_bytes(bytes(16))
    certificates = room / "ca"
    env = {
        "PATH": f"{bin_dir}:{room / 'tools'}",  # the made-up programs, and the few real ones a slice may start
        "HOME": str(home),
        "LANG": "C.UTF-8",
        "TMPDIR": str(own),
        "XDG_RUNTIME_DIR": str(own),
        "LD_PRELOAD": str(room / "clock.so"),
        "VELODY_WORLD_CLOCK": str(clock),
        "SSL_CERT_FILE": str(certificates / "ca.pem"),
        "SSL_CERT_DIR": str(own / "no-certificates"),
        "PYTHONDONTWRITEBYTECODE": "1",
        "OPENBLAS_NUM_THREADS": "1",
        # the tree, its door, and "python" while today's Python is there as the other side of what one side leaves for the other
        **{name: os.environ[name] for name in ("VELODY_WORLD_TREE", "VELODY_WORLD_DOOR", "VELODY_WORLD_OTHER")},
    }
    log = (own / "worker.log").open("wb")
    worker = Worker(command, env, log)
    outside = None
    for line in sys.stdin.buffer:
        case = made(json.loads(line))
        line = (json.dumps(case) + "\n").encode()
        if outside is None:  # the ports are the slice's, the same for every case of a run
            outside = Outside(certificates, case["ports"], OUTSIDE)
        empty(home)
        for relative, text in case.get("home", {}).items():
            (home / relative).parent.mkdir(parents=True, exist_ok=True)
            (home / relative).write_text(text)
        empty(bin_dir / "log")
        table = case.get("programs", [])
        for link in bin_dir.iterdir():
            if link.is_symlink():
                link.unlink()
        for name in {entry["program"] for entry in table}:  # only what this case names: the next one may not have it
            (bin_dir / name).symlink_to(HERE / "fakes.py")
        (bin_dir / "table.json").write_text(json.dumps(table))
        moved = int(datetime.datetime.fromisoformat(case.get("clock", CLOCK)).timestamp() * 1e9) - time.time_ns()
        with clock.open("r+b") as face:
            face.write(struct.pack("qq", moved, 0))
        outside.set(case.get("answers", []), case.get("names"), case.get("away", ()))
        answer = worker.ask(line)
        requests = outside.settle()
        started = []
        for record in sorted((bin_dir / "log").glob("*.json")):
            one = json.loads(record.read_text())
            pid = int(record.stem.split("-")[1])
            one["running"] = "end" not in one and Path(f"/proc/{pid}").exists()
            if one["running"]:
                os.kill(pid, signal.SIGKILL)  # by its own number, in this process space alone
            started.append(one)
        if answer is None:
            answer = {"results": [{"died": (own / "worker.log").read_bytes()[-1500:].decode("utf-8", "replace")}], "took": [0]}
        answer |= {"requests": requests, "programs": started, "files": left_behind(home)}
        sys.stdout.write(json.dumps(short(answer, ((os.environ["VELODY_WORLD_TREE"], "$TREE"), (str(home), "$HOME"), (str(room), "$ROOM"))), ensure_ascii=False) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
