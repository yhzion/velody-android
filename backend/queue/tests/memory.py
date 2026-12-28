"""Measure a release queue at rest and after a snapshot of 1,000 waiting jobs."""

import contextlib
import http.client
import json
import os
import secrets
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
from collections.abc import Iterator
from datetime import UTC, datetime, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
import job_queue


def memory(pid: int, field: str) -> float:
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith(f"{field}:"):
            return int(line.split()[1]) / 1024
    raise RuntimeError(f"{field} unavailable")


def seed(path: Path) -> None:
    now = datetime.now(UTC)
    stamp = now.strftime("%Y-%m-%dT%H:%M:%SZ")
    expires = (now + timedelta(hours=1)).strftime("%Y-%m-%dT%H:%M:%SZ")
    with contextlib.closing(sqlite3.connect(path, timeout=2)) as db, db:
        db.executemany(
            "INSERT INTO jobs(id,seq,order_no,kind,strict,request,title,device,gpu,match_key,replaces,state,version,revision,admitted_at,age_deadline,result_state) "
            "VALUES(?,?,?,'podcast',0,'{}','sample','test',0,?,'[]','queued',1,1,?,?,'ordinary')",
            ((f"q-{n:032x}", n, n, str(n), stamp, expires) for n in range(1, 1001)),
        )
        db.execute("UPDATE meta SET value='1000' WHERE key='order_no'")


def measure(binary: Path, home: Path) -> tuple[float, float]:
    tools = home / "bin"
    tools.mkdir(mode=0o700)
    for name in ("systemctl", "systemd-run"):
        tool = tools / name
        tool.write_text("#!/bin/sh\nexit 1\n")
        tool.chmod(0o700)
    token = home / "token"
    token.touch(mode=0o600)
    token.write_bytes(secrets.token_hex(32).encode())
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        port: int = listener.getsockname()[1]
    data = home / "q"
    env = {
        "HOME": str(home),
        "PATH": str(tools) + os.pathsep + os.defpath,
        "XDG_RUNTIME_DIR": str(home),
        "VELODY_QUEUE_HOME": str(data),
        "VELODY_QUEUE_PORT": str(port),
        "VELODY_QUEUE_UNIT_PREFIX": "memory-" + secrets.token_hex(3),
        "VELODY_GATEWAY_TOKEN_FILE": str(token),
    }

    @contextlib.contextmanager
    def service(unfinished: int) -> Iterator[int]:
        with subprocess.Popen([str(binary)], env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as child:
            try:
                deadline = time.monotonic() + 18
                while child.poll() is None and time.monotonic() < deadline:
                    with contextlib.suppress(OSError):
                        status, row = job_queue.health(port, token, timeout=1)
                        if status == 200 and row.get("unfinished") == unfinished:
                            break
                    time.sleep(0.05)
                else:
                    raise RuntimeError(f"queue did not start with {unfinished} unfinished jobs")
                yield child.pid
            finally:
                child.kill()
                child.wait(timeout=2)

    with service(0) as pid:
        rest = memory(pid, "VmRSS")
    seed(data / "queue.db")
    with service(1000) as pid:
        target = "/v1/jobs?order_no=0&after=0"
        headers, proof = job_queue.sign(job_queue.queue_key(token.read_bytes()), "GET", target)
        with contextlib.closing(http.client.HTTPConnection("127.0.0.1", port, timeout=2)) as conn:
            conn.request("GET", target, headers=headers)
            reply = conn.getresponse()
            if reply.status != 200 or not secrets.compare_digest(reply.getheader("X-Velody-Proof", ""), proof) or len(json.loads(reply.read())["jobs"]) != 1000:
                raise RuntimeError("the snapshot did not contain 1,000 jobs")
        return rest, memory(pid, "VmHWM")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: memory.py QUEUE_BINARY")
    with tempfile.TemporaryDirectory(prefix="qm-") as folder:
        rest, waiting = measure(Path(sys.argv[1]).resolve(strict=True), Path(folder))
        print(f"rest_mib={rest:.1f} waiting_mib={waiting:.1f}")
