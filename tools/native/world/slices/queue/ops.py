"""O12, the old side's doing: job_queue.py and podcast_media.py, asked what `velody-world-door queue` is asked. The judge's adapter
(``slices/queue.py``) calls ``Ops.call``; the Rust side starts this file to have the old code read what it left:

    python3 -B ops.py TREE < one case line
"""

import asyncio
import json
import logging
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from types import SimpleNamespace
from typing import Any
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
logging.disable(logging.CRITICAL)
JOB = re.compile(r"q-[0-9a-f]{32}")
WHEN = re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)?")
INJECT = {"write": "write:signal=KILL:when=1", "fsync": "fsync:signal=KILL:when=1",
          "rename": "rename,renameat,renameat2:signal=KILL:when=1", "folder": "fsync:signal=KILL:when=2"}


def other_side(tree, call):
    """The Rust side's doing of one call, for what the old side left to be read by the new one."""
    line = json.dumps({"calls": [call]}) + "\n"
    done = subprocess.run([os.environ["VELODY_WORLD_DOOR"], "queue"], input=line.encode(),
                          stdout=subprocess.PIPE, timeout=30, check=True)
    return json.loads(done.stdout)["results"][0]


class Ops:
    def __init__(self, tree):
        self.tree = Path(tree)
        sys.path.insert(0, str(self.tree / "backend"))
        import job_queue
        import podcast_media
        self.q, self.media = job_queue, podcast_media
        self.server: Any = None
        self.room: Any = None
        self.port, self.jobs, self.count = 0, [], 0

    def end(self):
        if self.server:
            self.server.stdin.close()
            self.server.wait(20)
            self.server = None
        self.jobs = []

    def token(self):
        return Path.home() / ".config/velody/gateway.token"

    def normal(self, value):
        """The queue's random ids by the order they were seen in, its times as one word."""
        if isinstance(value, str):
            def one(found):
                if found[0] not in self.jobs:
                    self.jobs.append(found[0])
                return f"$q{self.jobs.index(found[0]) + 1}"
            return WHEN.sub("TIME", JOB.sub(one, value))
        if isinstance(value, dict):
            return {self.normal(k): self.normal(v) for k, v in value.items()}
        if isinstance(value, list):
            return [self.normal(v) for v in value]
        return value

    def real_id(self, text):
        return re.sub(r"\$q(\d+)", lambda m: self.jobs[int(m[1]) - 1] if int(m[1]) <= len(self.jobs) else "q-" + "0" * 32, text)

    def queue(self, path=None):
        return self.q.JobQueue(Path(path or "/tmp/unused.json"), port=self.port, token=self.token())

    def call(self, name, args):
        return getattr(self, "op_" + name)(*args)

    # ---- the line

    def op_up(self, kind, scenario=None):
        self.count += 1
        self.port = 18200 + self.count
        self.room = Path(tempfile.mkdtemp(prefix="vq-", dir="/tmp"))
        if kind == "made":
            (self.room / "scenario.json").write_text(json.dumps(scenario))
        words = [str(self.tree), kind, str(self.room), str(self.port)]
        self.server = subprocess.Popen(["/usr/bin/python3", "-B", str(HERE / "up.py"), *words], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        if self.server.stdout.readline() != b"ready\n":
            raise RuntimeError("the other end did not start")
        return None

    def op_seen(self):
        time.sleep(0.3)
        return json.loads((self.room / "seen.json").read_text())

    def op_pause(self, seconds):
        time.sleep(seconds)

    def op_sign(self, token, method, target, body, stamp, nonce):
        """``sign`` with the time and the random part handed in."""
        with patch.object(self.q.time, "time", return_value=stamp), patch.object(self.q, "uuid4", return_value=SimpleNamespace(hex=nonce)):
            return list(self.q.sign(self.q.queue_key(token.encode()), method, target, body.encode()))

    def op_port(self):
        return self.q._port(None)

    def op_health(self):
        status, row = self.q.health(self.port, self.token())
        return {"status": status, "row": self.normal(row)}

    def op_call(self, method, target, body=None):
        async def run():
            status, row = await self.queue()._call(method, self.real_id(target), b"" if body is None else self.real_id(body).encode())
            return {"status": status, "row": self.normal(row)}

        return asyncio.run(run())

    def op_post(self, target, body, key=""):
        """One request whose outcome the caller has to know: whether it left, when no answer came."""
        async def run():
            sent = []
            queue = self.queue()
            try:
                async with queue._connect() as line:
                    status, row = await queue._exchange(*line, "POST", self.real_id(target), self.real_id(body).encode(),
                                                        {"Idempotency-Key": key} if key else None, written=lambda: sent.append(True))
            except self.q.FAILURES:
                return {"lost": True, "sent": bool(sent)}
            return {"status": status, "row": self.normal(row)}

        return asyncio.run(run())

    def op_news(self, after):
        """The news stream up to its first beat, frame by frame, as ``_stream`` reads its chunks."""
        async def run():
            queue = self.queue()
            async with queue._connect() as line:
                reader = line[0]
                status, row = await queue._exchange(*line, "GET", f"/v1/news?after={after}", stream=True)
                if status != 200:
                    return {"status": status, "row": row}
                buffer, frames = b"", []
                async with asyncio.timeout(8):
                    while b": beat" not in frames and b": bye" not in frames:
                        size = int((await reader.readuntil(b"\r\n")).split(b";", 1)[0], 16)
                        if not 0 < size <= 1024 * 1024:
                            raise OSError("queue stream ended")
                        chunk = await reader.readexactly(size + 2)
                        if not chunk.endswith(b"\r\n"):
                            raise OSError("bad queue chunk")
                        buffer += chunk[:-2]
                        while b"\n\n" in buffer:
                            frame, buffer = buffer.split(b"\n\n", 1)
                            frames.append(frame)
                return {"status": status, "frames": [self.normal(f.decode()) for f in frames if f != b": beat"]}

        return asyncio.run(run())

    # ---- the outbox

    def outbox(self, path):
        return Path.home() / path

    def op_load(self, path):
        data = self.q._load(self.outbox(path))
        return {"text": self.normal(self.q._encode(data).decode())}

    def op_keep(self, path, changes, back=()):
        async def run():
            queue = self.queue(self.outbox(path))
            queue._data = self.q._load(queue.path)
            queue._back = {self.real_id(b) for b in back}
            await queue._keep(**json.loads(self.real_id(json.dumps(changes))))
            return {"text": self.normal(queue.path.read_text())}

        return asyncio.run(run())

    def op_map(self, path, name, key, row=None, back=()):
        async def run():
            queue = self.queue(self.outbox(path))
            queue._data = self.q._load(queue.path)
            queue._back = {self.real_id(b) for b in back}
            await queue._map(name, self.real_id(key), row)
            return {"text": self.normal(queue.path.read_text()), "mode": queue.path.stat().st_mode & 0o777}

        return asyncio.run(run())

    def op_other(self, name, args):
        """The other side does this: what one left, the other has to read and write on."""
        return other_side(self.tree, {"call": "queue." + name, "args": args})["got"]

    def op_save(self, path, changes):
        """``_save`` alone, on this thread: what is killed step by step."""
        at = self.outbox(path)
        self.q._save(at, self.q._load(at) | changes)
        return None

    def op_views(self, path, back, unwritten, seen, age, devices, ids, kinds):
        queue = self.queue(self.outbox(path))
        queue._data = self.q._load(queue.path)
        queue._back, queue._unwritten = set(back), set(unwritten)
        queue._cache = {row["id"]: row for row in seen}
        queue._last = time.monotonic() - age if age is not None else 0.0
        return {
            "taken_back": [queue.taken_back(i) for i in ids],
            "waits": [queue.waits(i) for i in ids],
            "jobs": queue.jobs(),
            "pills": [queue.pills(d) for d in devices],
            "pending": [queue.pending(d) for d in devices],
            "unseen": [queue.unseen(d) for d in devices],
            "making": [queue.making(d, k) for d in devices for k in kinds],
        }

    def op_killed_save(self, step, before, changes):
        """A save killed at one step: what lies in the folder then, and what each side reads of it."""
        self.count += 1
        folder = Path.home() / f"killed{self.count}"
        folder.mkdir()
        path = folder / "job-queue.json"
        if before is not None:
            path.write_text(before)
        inner = json.dumps({"calls": [{"call": "queue.save", "args": [str(path), changes]}]}) + "\n"
        words = [sys.executable, "-B", str(HERE / "ops.py"), str(self.tree)]
        trace = ["/usr/bin/strace", "-f", "-qq", "-o", "/dev/null", "-e", "trace=write,fsync,rename,renameat,renameat2",
                 "-e", "inject=" + INJECT[step]] if step else []
        done = subprocess.run([*trace, *words], input=inner.encode(), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=30)
        return self.after_kill(folder, done.returncode)

    def after_kill(self, folder, code):
        left = {("tmp" if f.name.startswith("job-queue.json.") else f.name): f.read_text(errors="replace") for f in sorted(folder.iterdir())}
        relative = str((folder / "job-queue.json").relative_to(Path.home()))
        read = {"killed": code != 0, "left": left, "old_reads": self.op_load(relative), "new_reads": self.op_other("load", [relative])}
        shutil.rmtree(folder)
        return read

    # ---- links

    def op_link(self, origin, episode, check=True):
        try:
            url = self.media.playback_url(origin, episode, self.media.signing_key())
        except ValueError as error:
            return {"refused": "id" if "episode" in str(error) else "key"}
        shape = re.sub(r"(play|sig)=[0-9a-f]+", r"\1=?", url)
        shape = re.sub(r"until=(\d+)", lambda m: f"until=+{round((int(m[1]) - time.time()) / 60)}min", shape)
        file = self.media.authorized_file(url)
        other = other_side(self.tree, {"call": "queue.plays", "args": [url]})["got"] if check else None
        return {"url": shape, "file": str(file), "other_plays": other}

    def op_plays(self, target):
        file = self.media.authorized_file(target)
        return None if file is None else str(file)


def main():
    ops = Ops(sys.argv[1])
    for line in sys.stdin:
        case = json.loads(line)
        results = []
        for call in case["calls"]:
            results.append({"got": ops.call(call["call"].partition(".")[2], call["args"])})
        print(json.dumps({"results": results}), flush=True)
    ops.end()


if __name__ == "__main__":
    main()
