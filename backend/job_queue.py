"""The gateway's authenticated loopback client and durable outbox."""

import asyncio
import hashlib
import hmac
import http.client
import json
import logging
import math
import os
import re
import tempfile
import time
from collections.abc import AsyncIterator, Callable
from contextlib import asynccontextmanager
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path
from typing import Any
from urllib.parse import urlencode
from uuid import uuid4

import podcast_media

log = logging.getLogger("velody.job_queue")
ORDER_S = 3600.0
ACTIVE = dict.fromkeys(("queued", "retry_wait"), "wait") | dict.fromkeys(("starting", "running", "cancelling"), "run") | dict.fromkeys(("awaiting_user", "uncertain"), "ask")
JOB_ID = re.compile(r"q-[0-9a-f]{32}")
ORDER_KEY = re.compile(r"g-[0-9a-f]{32}")
FAILURES = (OSError, ValueError, KeyError, TypeError, EOFError, IndexError, asyncio.LimitOverrunError)
Row = dict[str, Any]


class DiskError(OSError):
    """An outbox update did not reach durable storage."""


class Unavailable(OSError):
    """The queue cannot be asked now: whether it has a job is not known."""


def queue_key(token: bytes) -> bytes:
    return hmac.digest(token.strip(), b"velody-queue-key-v1", "sha256")


def sign(key: bytes, method: str, target: str, body: bytes = b"") -> tuple[dict[str, str], str]:
    stamp, nonce = str(int(time.time())), uuid4().hex
    request = "\n".join(("velody-queue-request-v1", method, target, stamp, nonce, hashlib.sha256(body).hexdigest()))
    tag = hmac.digest(key, request.encode(), "sha256").hex()
    proof = hmac.digest(key, f"velody-queue-answer-v1\n{nonce}".encode(), "sha256").hex()
    return {"X-Velody-Time": stamp, "X-Velody-Nonce": nonce, "Authorization": f"Velody-Queue {tag}"}, proof


def _key(token: Path | None) -> bytes:
    raw = (token or podcast_media.TOKEN_FILE).read_bytes().strip()
    if not raw:
        raise OSError("queue token missing")
    return queue_key(raw)


def _port(port: int | None) -> int:
    return port if port is not None else int(os.environ.get("VELODY_QUEUE_PORT", "8123"))


def _prove(received: str, expected: str) -> None:
    if not hmac.compare_digest(received.encode(), expected.encode()):
        raise OSError("queue proof missing or invalid")


def health(port: int | None = None, token: Path | None = None, timeout: float = 2.0) -> tuple[int, Row]:
    conn = http.client.HTTPConnection("127.0.0.1", _port(port), timeout=timeout)
    try:
        headers, proof = sign(_key(token), "GET", "/v1/health")
        conn.request("GET", "/v1/health", headers=headers)
        response = conn.getresponse()
        _prove(response.getheader("X-Velody-Proof", ""), proof)
        return response.status, json.loads(response.read())
    except http.client.HTTPException, ValueError:
        raise OSError("invalid queue health answer") from None
    finally:
        conn.close()


@dataclass(frozen=True)
class Answer:
    code: str = ""
    id: str = ""
    merged: bool = False
    state: str = ""


@dataclass(frozen=True)
class Ended:
    id: str
    device: str
    title: str
    state: str
    kind: str
    strict: bool
    ended_at: float
    order_no: int
    result: Row | None
    text: str
    applied: tuple[int, ...]
    result_state: str = ""


@dataclass(frozen=True)
class Dropped:
    key: str
    device: str
    title: str
    code: str
    at: float


def _encode(row: Row) -> bytes:
    return json.dumps(row, ensure_ascii=False, separators=(",", ":")).encode()


def _counter(value: object) -> bool:
    return type(value) is int and 0 <= value < 2**53


def _epoch(value: object) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value) and value >= 0


def _valid_order(row: Row) -> bool:
    return (
        all(isinstance(row[k], str) for k in ("body", "device", "title"))
        and _epoch(row["at"])
        and isinstance(row.get("sent", False), bool)
        and isinstance(json.loads(row["body"]), dict)
        and ("dropped" not in row or isinstance(row["dropped"], str) and _epoch(row["dropped_at"]))
    )


def _secret(value: Any, detect: Callable[[str], bool]) -> bool:
    if isinstance(value, str):
        return detect(value)
    if isinstance(value, dict):
        return any(_secret(k, detect) or _secret(v, detect) for k, v in value.items())
    return isinstance(value, (list, tuple)) and any(_secret(item, detect) for item in value)


def _load(path: Path) -> Row:
    try:
        data = json.loads(path.read_bytes())
        if not (
            _counter(data["after"])
            and _counter(data["order_no"])
            and all(ORDER_KEY.fullmatch(k) and _valid_order(row) for k, row in data["orders"].items())
            and all(JOB_ID.fullmatch(k) and isinstance(row["state"], str) and isinstance(row["episode"], str) and _counter(row["order_no"]) for k, row in data["told"].items())
        ):
            raise ValueError("invalid outbox")
        return data
    except FileNotFoundError:
        pass
    except ValueError, TypeError, KeyError, AttributeError, OverflowError:
        path.replace(path.with_suffix(".bad"))
    return dict(after=0, order_no=0, orders={}, told={})


def _save(path: Path, data: Row) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, prefix=path.name + ".", delete=False) as file:
        tmp = Path(file.name)
        try:
            file.write(_encode(data))
            file.flush()
            os.fsync(file.fileno())
            tmp.replace(path)
            fd = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(fd)
            finally:
                os.close(fd)
        finally:
            tmp.unlink(missing_ok=True)


class JobQueue:
    def __init__(self, state: Path, *, port: int | None = None, token: Path | None = None):
        self.path, self.port, self.token = state, _port(port), token
        self._lock = asyncio.Lock()
        self._writing = asyncio.Lock()  # apart from the line's: what he takes back is written while the queue hangs
        self._data: Row = {}
        self._cache: dict[str, Row] = {}
        self._last = 0.0
        self._ready = False
        self._handed: dict[str, str] = {}
        self._again: dict[str, tuple[int, ...]] = {}
        self._dropped: set[str] = set()
        self._marks: dict[str, Row] = {}
        self._forgotten: set[str] = set()
        self._back: set[str] = set()  # orders and jobs he has taken back in this run; the file keeps it over a restart
        self._answered: set[str] = set()  # jobs taken back whose cancel the queue has answered
        self._unwritten: set[str] = set()  # orders handed to submit and not yet in the file
        self._job_of_order: dict[str, str] = {}
        self._look_again: set[str] = set()  # jobs whose end the gateway could not deal with
        self._tasks: set[asyncio.Task[None]] = set()
        self._changed: Callable[[set[str]], None] = lambda _: None
        self._ended: Callable[[Ended], None] = lambda _: None
        self._drop: Callable[[Dropped], None] = lambda _: None
        self._episode: Callable[[], tuple[str, int]] = lambda: ("", 0)

    async def _exchange(
        self,
        reader: asyncio.StreamReader,
        writer: asyncio.StreamWriter,
        key: bytes,
        method: str,
        target: str,
        body: bytes = b"",
        headers: dict[str, str] | None = None,
        *,
        stream: bool = False,
        written: Callable[[], None] | None = None,
    ) -> tuple[int, Row]:
        signed, proof = sign(key, method, target, body)
        fields = {"Host": f"127.0.0.1:{self.port}", **signed, **(headers or {})}
        if method == "POST":
            fields.update({"Content-Type": "application/json", "Content-Length": str(len(body))})
        head = "".join(f"{name}: {value}\r\n" for name, value in fields.items())
        async with asyncio.timeout(2):
            writer.write(f"{method} {target} HTTP/1.1\r\n{head}\r\n".encode("ascii") + body)
            if written is not None:
                written()
            await writer.drain()
            lines = (await reader.readuntil(b"\r\n\r\n")).decode("latin-1").split("\r\n")
            reply = {name.lower(): value.strip() for line in lines[1:] if line for name, value in (line.split(":", 1),)}
            _prove(reply.get("x-velody-proof", ""), proof)
            status = int(lines[0].split()[1])
            if stream and status == 200:
                if reply.get("transfer-encoding") != "chunked":
                    raise OSError("queue stream is not chunked")
                return status, {}
            size = int(reply["content-length"])
            if not 0 <= size <= 16 * 1024 * 1024:
                raise OSError("invalid queue response length")
            return status, json.loads(await reader.readexactly(size)) if size else {}

    @asynccontextmanager
    async def _connect(self) -> AsyncIterator[tuple[asyncio.StreamReader, asyncio.StreamWriter, bytes]]:
        key = await asyncio.to_thread(_key, self.token)
        reader, writer = await asyncio.wait_for(asyncio.open_connection("127.0.0.1", self.port), 1)
        try:
            await self._exchange(reader, writer, key, "GET", "/v1/health")
            yield reader, writer, key
        finally:
            writer.close()

    async def _call(self, method: str, target: str, body: bytes = b"") -> tuple[int, Row]:
        async with self._connect() as line:
            return await self._exchange(*line, method, target, body)

    def _noted(self, data: Row) -> Row:
        """What he has taken back, noted in what is written. An order never sent is left out: nothing, not even a version
        before this one, can send it then."""
        if not self._back:
            return data

        def note(rows: dict[str, Row]) -> dict[str, Row]:
            return {k: v | {"back": True} if k in self._back else v for k, v in rows.items()}

        orders = {k: v for k, v in data["orders"].items() if k not in self._back or v.get("sent")}
        return data | dict(orders=note(orders), open=note(data.get("open", {})))

    async def _keep(self, **changes: Any) -> None:
        async with self._writing:
            data = self._noted(self._data | changes)
            write = asyncio.create_task(asyncio.to_thread(_save, self.path, data))
            try:
                await asyncio.shield(write)
            except asyncio.CancelledError:
                await asyncio.gather(write, return_exceptions=True)
                raise
            except OSError as exc:
                raise DiskError from exc
            self._data = data

    async def _map(self, name: str, key: str, row: Row | None = None) -> None:
        rows = dict(self._data[name])
        if row is None:
            rows.pop(key, None)
        else:
            rows[key] = row
        await self._keep(**{name: rows})

    def jobs(self) -> list[Row]:
        return [row for jid, row in self._cache.items() if not self.taken_back(jid)] if time.monotonic() - self._last < 10 else []

    def taken_back(self, id: str) -> bool:
        """Whether he has taken back this order or job: then it is in no view and does not count as being made."""
        return id in self._back or any("back" in self._data.get(name, {}).get(id, ()) for name in ("orders", "open"))

    def pending(self, device: str) -> list[Row]:
        """His orders for this phone that the queue has not admitted, as rows."""
        return [dict(id=key, title=row["title"], device=device, state="waiting to be handed in", s="wait", strict=False, kind=json.loads(row["body"]).get("kind", ""))
                for key, row in self._data.get("orders", {}).items()
                if row["device"] == device and "dropped" not in row and not self.taken_back(key)]

    def waits(self, key: str) -> bool:
        """Whether this order is still to be handed in: not admitted, not refused and not taken back."""
        row = self._data.get("orders", {}).get(key)
        return key in self._unwritten or row is not None and "dropped" not in row and not self.taken_back(key)

    def making(self, device: str, kind: str) -> bool:
        """Whether one of this kind is on its way to this phone: not yet admitted, or admitted and its end not yet heard."""
        return (any(row["kind"] == kind for row in self.pending(device))
                or any(job["device"] == device and job["kind"] == kind and not self.taken_back(jid) for jid, job in self._data.get("open", {}).items()))

    def unseen(self, device: str) -> list[Row]:
        """His jobs on their way that the queue cannot show now, as rows, so that he can still name one and take it back."""
        seen = {job["id"] for job in self.jobs()}
        return [dict(id=jid, title=job["title"], device=device, state="being made", s="running", strict=False, kind=job["kind"])
                for jid, job in self._data.get("open", {}).items() if job["device"] == device and jid not in seen and not self.taken_back(jid)]

    async def stop(self, id: str) -> None:
        """He has taken back this order or job: true at once, and written when this returns. When it cannot be written,
        that is raised, and the next write that succeeds takes it along."""
        job = self._job_of_order.get(id, id)
        self._back |= {id, job}
        if row := self._cache.get(job):
            self._changed({row["device"]})
        await self._keep()

    def look_again(self, id: str) -> None:
        """The gateway could not deal with the end of this job: it is handed to it once more."""
        self._look_again.add(id)

    async def send_stops(self) -> dict[str, Answer]:
        """Tells the queue what he has taken back; returns what it answered for each job."""
        async with self._lock:
            if self._ready:
                try:
                    return await self._send_stops()
                except DiskError:
                    self._ready = False
        return {}

    async def _send_stops(self) -> dict[str, Answer]:
        """The line is held. What he has taken back goes before any order: an order sent without an answer is sent again
        until an answer names its job, and each such job is cancelled."""
        answers: dict[str, Answer] = {}
        for key, row in list(self._data["orders"].items()):
            if row.get("sent") and "dropped" not in row and self.taken_back(key):
                try:
                    await self._send(key, retry=True)
                except DiskError:
                    raise
                except FAILURES:
                    return answers
        for jid in list(self._data.get("open", {})):
            if self.taken_back(jid) and jid not in self._answered:
                answers[jid] = reply = await self._post(jid, "cancel")
                if reply.code in ("unavailable", "unknown"):
                    break
                self._answered.add(jid)  # cancelled, or it had ended before: its end is told as it comes
        return answers

    def _entry(self, jid: str, job: Row, match: str = "") -> Row:
        """What the file keeps of a job on its way to a phone."""
        match = match or self._data.get("open", {}).get(jid, {}).get("match", "")
        return dict(device=job["device"], kind=job["kind"], title=job["title"], match=match) | ({"back": True} if self.taken_back(jid) else {})

    async def _set_open(self, jid: str, entry: Row | None) -> None:
        """The jobs on their way to a phone, kept in the file: through an outage and a restart."""
        if self._data.setdefault("open", {}).get(jid) != entry:
            await self._map("open", jid, entry)

    def pills(self, device: str) -> list[Row]:
        return [dict(id=j["id"], t=j["title"], s=j["s"], p=j["strict"], **({"do": "job_ask"} if j["s"] == "ask" else {})) for j in self.jobs() if j["device"] == device]

    def _install(self, jobs: dict[str, Row]) -> None:
        old = self._cache
        self._cache = jobs
        devices = {row["device"] for key in old.keys() | jobs.keys() if old.get(key) != jobs.get(key) for row in (old.get(key), jobs.get(key)) if row}
        if devices:
            self._changed(devices)

    @staticmethod
    def _summary(job: Row, kind: str) -> Row:
        return {k: job[k] for k in ("id", "title", "device", "state", "strict")} | {"s": kind, "kind": job.get("kind", "")}

    async def _inspect(self, jid: str, applied: tuple[int, ...] = ()) -> Row | None:
        try:
            status, job = await self._call("GET", f"/v1/jobs/{jid}")
        except FAILURES:
            status, job = 0, {}
        if status not in (200, 404):
            self._again.pop(jid, None)  # a failed look goes to the back of the next pass
            self._again[jid] = applied
            return None
        self._again.pop(jid, None)
        row = self._summary(job, kind) if (kind := ACTIVE.get(job.get("state", ""))) else None
        if row:
            self._handed.pop(jid, None)
        if job.get("order_no", 0) > self._data["order_no"]:
            await self._keep(order_no=job["order_no"])
        if status == 200:
            self._heard()
        if status == 404 or job.get("ended_at") and job.get("told_at"):
            await self._set_open(jid, None)
        elif row:
            await self._set_open(jid, self._entry(jid, job))
        self._install(self._cache | {jid: row} if row else {k: j for k, j in self._cache.items() if k != jid})
        due = job.get("ended_at") and not (job.get("told_at") or jid in self._handed or jid in self._data["told"])
        if due and job["kind"] == "podcast" and any(row["device"] == job["device"] and row.get("sent") and "dropped" not in row and self.taken_back(key)
                                                    for key, row in self._data["orders"].items()):
            self._again[jid] = applied  # it may be the one he took back: the answer to that order will say
        elif due:
            end = Ended(
                jid,
                job["device"],
                job["title"],
                job["state"],
                job["kind"],
                job["strict"],
                datetime.fromisoformat(job["ended_at"]).timestamp(),
                job["order_no"],
                job.get("result"),
                job.get("result_text") or "",
                tuple(sorted(set(applied) | {e["n"] for e in job["effects"] if e["state"] == "applied"})),
                job.get("result_state") or "",
            )
            self._handed[jid] = end.state
            self._ended(end)
        return job

    async def inspect(self, id: str) -> Row | None:
        """The job as the queue has it, or None when it has none; Unavailable when it cannot say."""
        async with self._lock:
            if self._ready:
                if not JOB_ID.fullmatch(id):
                    return None
                try:
                    if (job := await self._inspect(id)) is not None:
                        return job if "id" in job else None
                except FAILURES:
                    self._ready = False
        raise Unavailable("queue unavailable")

    def _heard(self) -> None:
        self._last = time.monotonic()

    async def _handshake(self) -> None:
        async with self._lock:
            if not self._data:
                self._data = await asyncio.to_thread(_load, self.path)
            episode, order = self._episode()
            query = urlencode(dict(order_no=max(order, self._data["order_no"]), after=self._data["after"], episode=episode))
            status, body = await self._call("GET", f"/v1/jobs?{query}")
            if status != 200:
                raise OSError("queue snapshot unavailable")
            jobs = body["jobs"]
            await self._keep(after=body["latest_seq"], order_no=max(order, self._data["order_no"], *(j["order_no"] for j in jobs)),
                             open={j["id"]: self._entry(j["id"], j) for j in jobs if j["id"] not in self._data["told"]})
            self._heard()
            active = {j["id"]: self._summary(j, j["s"]) for j in jobs if j["s"]}
            for jid in active:
                self._handed.pop(jid, None)
            self._install(active)
            self._again = {j["id"]: () for j in jobs if not j["s"] and j["id"] not in self._handed}
            self._answered -= {j["id"] for j in jobs if j["s"] and j["state"] != "cancelling"}  # a restore brought it back
            await self._send_stops()  # before an end is handed out: an order sent without an answer names its job first
            self._ready = True

    async def _stream(self) -> None:
        async with self._connect() as line:
            reader = line[0]
            status, _ = await self._exchange(*line, "GET", f"/v1/news?after={self._data['after']}", stream=True)
            if status != 200:
                raise OSError("queue news unavailable")
            buffer = b""
            while True:
                async with asyncio.timeout(max(0, self._last + 10 - time.monotonic())):
                    size = int((await reader.readuntil(b"\r\n")).split(b";", 1)[0], 16)
                    if not 0 < size <= 1024 * 1024:
                        raise OSError("queue stream ended")
                    chunk = await reader.readexactly(size + 2)
                    if not chunk.endswith(b"\r\n"):
                        raise OSError("bad queue chunk")
                buffer += chunk[:-2]
                if len(buffer) > 1024 * 1024:
                    raise OSError("queue frame too large")
                while b"\n\n" in buffer:
                    frame, buffer = buffer.split(b"\n\n", 1)
                    if frame == b": bye":
                        return
                    if frame == b": beat":
                        self._heard()
                    if frame.startswith(b"data: "):
                        row = json.loads(frame[6:])
                        async with asyncio.timeout(10), self._lock:
                            await self._keep(after=max(row["seq"], self._data["after"]))
                            jid = row["id"]
                            if JOB_ID.fullmatch(jid) and await self._inspect(jid, tuple(row.get("applied", ()))) is None:
                                raise OSError("queue frame could not be inspected")

    async def run(self, changed: Callable[[set[str]], None], ended: Callable[[Ended], None], dropped: Callable[[Dropped], None], episode: Callable[[], tuple[str, int]]) -> None:
        self._changed, self._ended, self._drop, self._episode = changed, ended, dropped, episode
        delay, outage = 0.25, False
        while True:
            try:
                async with self._lock:
                    if not self._data:
                        self._data = await asyncio.to_thread(_load, self.path)
                    await self._expire()
                    await self._flush_marks()
                await self._handshake()
                delay, outage = 0.25, False
                async with asyncio.TaskGroup() as group:
                    tick = group.create_task(self._tick())
                    try:
                        await self._stream()
                    finally:
                        tick.cancel()
            except* FAILURES:
                pass
            finally:
                self._ready = False
                if time.monotonic() - self._last >= 10:
                    self._install({})
            if not outage:
                log.info("queue line unavailable")
                outage = True
            await asyncio.sleep(min(delay, max(0, self._last + 10 - time.monotonic())) if self._cache else delay)
            delay = min(5, delay * 2)

    async def _tick(self) -> None:
        resend = 0.0
        while self._ready:
            async with self._lock:
                await self._expire()
                await self._flush_marks()
            now = time.monotonic()
            if now >= resend:
                resend = now + 10
                for jid in list(self._look_again):
                    self._look_again.discard(jid)
                    self._handed.pop(jid, None)
                    self._again[jid] = ()
                async with self._lock:
                    await self._send_orders()
                for jid in list(self._data["told"]):
                    async with self._lock:
                        if jid in self._data["told"] and not await self._ack(jid):
                            break
            for jid in list(self._again):
                async with self._lock:
                    if jid in self._again and await self._inspect(jid, self._again[jid]) is None:
                        break
            await asyncio.sleep(1)
        raise OSError("queue line lost")

    async def _send_orders(self, newest: str = "", caller: asyncio.Future[Answer] | None = None) -> Answer:
        await self._send_stops()
        # What would be merged into a job he has taken back waits until the queue has answered for that one.
        held = {job["match"] for jid, job in self._data.get("open", {}).items() if self.taken_back(jid) and jid not in self._answered}
        held |= {json.loads(row["body"]).get("match_key") for key, row in self._data["orders"].items() if self.taken_back(key)}
        for key, row in list(self._data["orders"].items()):
            if "dropped" not in row and not self.taken_back(key) and json.loads(row["body"]).get("match_key") not in held:
                try:
                    reply = await self._send(key, retry=key != newest, caller=caller if key == newest else None)
                except DiskError:
                    raise
                except FAILURES:
                    break
                if key == newest or reply.code == "unavailable":
                    return reply
        return Answer("unavailable")

    async def _expire(self) -> None:
        now = time.time()
        for key, row in list(self._data.get("orders", {}).items()):
            if self.taken_back(key):
                continue  # one that was sent is kept until an answer names its job; one never sent goes with the note
            if "dropped" not in row and now - row["at"] >= ORDER_S:
                row = row | dict(dropped="unknown" if row.get("sent") else "gave_up", dropped_at=now)
                await self._map("orders", key, row)
            if "dropped" in row and key not in self._dropped:
                self._dropped.add(key)
                self._drop(Dropped(key, row["device"], row["title"], row["dropped"], row["dropped_at"]))

    def submit(self, order: Row) -> asyncio.Future[Answer]:
        from memory import is_secret

        future: asyncio.Future[Answer] = asyncio.get_running_loop().create_future()
        if _secret(order, is_secret):
            future.set_result(Answer("secret"))
        elif len(body := _encode(order)) > 16 * 1024:
            future.set_result(Answer("too_large"))
        else:
            key = "g-" + uuid4().hex
            self._unwritten.add(key)

            def elapsed() -> None:
                if not future.done():
                    future.set_result(Answer("unavailable", key))

            timer = asyncio.get_running_loop().call_later(6, elapsed)
            future.add_done_callback(lambda _: timer.cancel())
            self._start(self._submit(key, order["device"], order["title"], body.decode(), future))
        return future

    async def _submit(self, key: str, device: str, title: str, body: str, future: asyncio.Future[Answer]) -> None:
        async with self._lock:
            try:
                if not self._data:
                    self._data = await asyncio.to_thread(_load, self.path)
                await self._map("orders", key, dict(device=device, title=title, body=body, at=time.time()))
            except OSError:
                self._ready = False
                result = Answer("disk")
                if future.done():  # he was told that it is still being tried
                    self._drop(Dropped(key, device, title, "gave_up", time.time()))
            else:
                result = Answer("unavailable")
                if self._ready:
                    try:
                        await self._expire()
                        result = await self._send_orders(key, future)
                    except DiskError:
                        self._ready = False
                    except FAILURES:
                        pass
            self._unwritten.discard(key)  # in the file, or never to be
            if not future.done():
                future.set_result(Answer("unavailable", key) if result.code == "unavailable" else result)

    async def _send(self, key: str, *, retry: bool, caller: asyncio.Future[Answer] | None = None) -> Answer:
        row = self._data["orders"][key]
        async with self._connect() as line:
            if not self.taken_back(key) and time.time() - row["at"] >= ORDER_S:
                return Answer("unavailable")
            if not row.get("sent"):
                row = row | {"sent": True}
                await self._map("orders", key, row)
                if self.taken_back(key):  # before a byte of it left: there is nothing to send
                    await self._map("orders", key)
                    return Answer()
            if not self.taken_back(key) and time.time() - row["at"] >= ORDER_S:
                return Answer("unavailable")
            status, data = await self._exchange(*line, "POST", "/v1/jobs", row["body"].encode(), {"Idempotency-Key": key})
        if status in (200, 201):
            jid = data["id"]
            self._again[jid] = ()
            self._job_of_order[key] = jid
            if self.taken_back(key):
                self._back.add(jid)
            order = json.loads(row["body"])
            await self._keep(orders={k: v for k, v in self._data["orders"].items() if k != key},
                             open=self._data.get("open", {}) | {jid: self._entry(jid, order, order.get("match_key", ""))})
            return Answer(id=jid, merged=data.get("merged", False))
        if status in (400, 409, 422, 429):
            if self.taken_back(key):
                await self._map("orders", key)
                return Answer()
            code = data["error"]
            dropped = row | dict(dropped=code, dropped_at=time.time())
            keep = retry or (caller is not None and caller.done())
            await self._map("orders", key, dropped if keep else None)
            if not keep and caller is not None and caller.done():
                await self._map("orders", key, dropped)
            return Answer(code)
        return Answer("unavailable")

    def _start(self, work: Any) -> None:
        async def guarded() -> None:
            try:
                await work
            except FAILURES:
                self._ready = False

        task = asyncio.create_task(guarded())
        self._tasks.add(task)
        task.add_done_callback(self._tasks.discard)

    def told(self, id: str, episode: str = "", order_no: int = 0) -> None:
        self._marks[id] = dict(state=self._handed[id], episode=episode, order_no=order_no)
        self._start(self._tell(id))

    async def _flush_marks(self) -> None:
        unnoted = any(id in rows and "back" not in rows[id] for rows in (self._data.get("orders", {}), self._data.get("open", {})) for id in self._back)
        if self._marks or self._forgotten or unnoted:
            marks, forgotten = self._marks.copy(), self._forgotten.copy()
            orders = {k: v for k, v in self._data["orders"].items() if k not in forgotten}
            await self._keep(told=self._data["told"] | marks, orders=orders, open={k: v for k, v in self._data.get("open", {}).items() if k not in marks})
            for jid, mark in marks.items():
                if self._marks.get(jid) is mark:
                    self._marks.pop(jid)
            self._forgotten.difference_update(forgotten)

    async def _tell(self, jid: str) -> None:
        async with self._lock:
            await self._flush_marks()
            if self._ready and jid in self._data["told"]:
                await self._ack(jid)

    async def _ack(self, jid: str) -> bool:
        mark = self._data["told"][jid]
        episode, order = self._episode()
        saved = mark["episode"] and mark["episode"] == episode
        body = mark if saved and mark["order_no"] == order else {"state": mark["state"]}
        try:
            status, _ = await self._call("POST", f"/v1/jobs/{jid}/told", _encode(body))
        except FAILURES:
            return False
        if status in (200, 404, 409, 422):
            if status == 200:  # the queue knows it now; should it come up untold again, an older copy was restored
                self._handed.pop(jid, None)
            if saved and mark["order_no"] != order:
                self._ready = False  # another phone's job has a later number, so a told cannot name what is saved: the next handshake does
            await self._map("told", jid)
            return True
        return False

    def forget(self, key: str) -> None:
        self._forgotten.add(key)


        async def remove() -> None:
            async with self._lock:
                await self._flush_marks()

        self._start(remove())

    async def _act(self, jid: str, path: str, body: bytes = b"") -> Answer:
        async with self._lock:
            if self._ready and JOB_ID.fullmatch(jid):
                return await self._post(jid, path, body)
        return Answer("unavailable")

    async def _post(self, jid: str, path: str, body: bytes = b"") -> Answer:
        """The line is held."""
        sent = False

        def written() -> None:
            nonlocal sent
            sent = True

        try:
            async with self._connect() as line:
                status, data = await self._exchange(*line, "POST", f"/v1/jobs/{jid}/{path}", body, written=written)
            if status < 500:
                self._again[jid] = ()
                return Answer(data.get("error", ""), data.get("id", jid), state=data.get("state", ""))
        except FAILURES:
            if sent:
                self._again[jid] = ()
                return Answer("unknown")
        return Answer("unavailable")

    async def cancel(self, id: str) -> Answer:
        return await self._act(id, "cancel")

    async def approve(self, id: str, n: int, hash: str) -> Answer:
        return await self._act(id, f"effects/{n}/approve", _encode({"payload_hash": hash}))

    async def decline(self, id: str, n: int) -> Answer:
        return await self._act(id, f"effects/{n}/decline")

    async def resolve(self, id: str, n: int, answer: str) -> Answer:
        return await self._act(id, "resolve", _encode({"effect": n, "answer": answer}))
