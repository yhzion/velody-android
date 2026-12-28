"""Play one conversation against an address and hold the other side to the contract; the form is described in README.md.

    python3 backend/contracts/play ADDRESS LINE CONVERSATION.json [--token T]

On the cast line a link also sends and takes binary frames (README.md, `Cast`).

Exit 0: PASS. Exit 1: one FAIL line. Exit 2: the conversation or the call is wrong. A step `restart` prints the line
`restart` and goes on when a line comes in on stdin: the caller has then restarted the server at the address.
"""
import argparse
import asyncio
import hashlib
import hmac
import http.client
import json
import os
import re
import runpy
import signal
import socket
import sys
import threading
import time
import uuid
from pathlib import Path
from urllib.parse import parse_qs, quote, urlencode, urlsplit

import websockets
from jsonschema import Draft202012Validator

CONTRACTS = Path(__file__).resolve().parent.parent
PATHS = {"phone": "/v1/voice", "stage-control": "/control", "stage-page": "/ws", "cast": "/cast"}
FILES = {"phone": ("phone/phone-to-gateway", "phone/gateway-to-phone"),
         "stage-control": ("stage-control/gateway-to-stage", "stage-control/stage-to-gateway"),
         "stage-page": ("stage-page/page-to-stage", "stage-page/stage-to-page"),
         "cast/sender": ("cast/sender-to-stage", "cast/stage-to-sender"),
         "cast/receiver": ("cast/receiver-to-stage", "cast/stage-to-receiver")}
SERVER_OF = {"phone": "gateway", "stage-control": "stage", "stage-page": "stage", "cast": "stage", "bridge": "bridge", "queue": "queue"}
ENDS = ("sender", "receiver")  # of a link of the cast line, which has three ends: the stage is the server
# the verb of a step -> what may stand beside it, besides `on`
VERBS = {"send": {"with", "times", "seen"}, "raw": set(), "stall": set(), "resume": set(), "expect": {"with", "within", "may", "save", "times"},
         "all": {"with", "within", "may", "save", "is", "some", "standing"}, "drop": {"may"}, "return": set(), "restart": set()}
TOP = {"guards", "line", "links", "messages", "alone", "steps"}
LINK = {"line", "end", "query", "token", "origin", "host", "path", "status", "closed"}
WITHIN, QUIET, TAIL = 3000, 0.6, 0.4
LIMIT, PATIENCE = 2**22, 60  # bytes of an answer or of all that comes on a line; seconds of a conversation
PICTURES = 2**26  # bytes of all that comes on a line of the cast, which carries pictures
VARIABLE = re.compile(r"\$\{(\w+)(\.max)?\}")
THING = re.compile(r"""<cue\b[^>]*?\sid=(["'])(.*?)\1""")


class Failed(Exception):
    pass


class Broken(Exception):
    pass


def validator(name):
    return Draft202012Validator(json.loads((CONTRACTS / f"{name}.schema.json").read_text()))


def load(file):
    """The conversation with every named message written out, and its links."""
    document = json.loads(file.read_text())
    if set(document) - TOP or document.get("line") not in SERVER_OF or not document.get("guards"):
        raise Broken(f"conversation: keys are {sorted(TOP)}")

    def shared(line):
        path = file.parent.parent / f"{line}.messages.json"
        return json.loads(path.read_text()) if path.is_file() else {}
    messages = {**shared(file.parent.name), **document.get("messages", {})}
    links = document.get("links") or {document["line"]: {"line": document["line"]}}
    for name, link in links.items():
        if set(link) - LINK or SERVER_OF.get(link.get("line")) != SERVER_OF[document["line"]]:
            raise Broken(f"link {name}: unknown key, or a line of another server")
        if link.get("end") not in (ENDS if link["line"] == "cast" else (None,)):
            raise Broken(f"link {name}: a link of the cast says its `end`, {ENDS}, and no other does")
    links = {name: {**link, "may": shared(link["line"]).get("may", [])} for name, link in links.items()}

    def written(ref, changes):
        if isinstance(ref, str):
            if ref not in messages:
                raise Broken(f"no message is named {ref}")
            ref = messages[ref]
        return {**ref, **changes} if changes else ref

    order = []
    for n, step in enumerate(document["steps"], 1):
        verbs = [v for v in VERBS if v in step]
        if len(verbs) != 1 or set(step) - VERBS[verbs[0]] - {verbs[0], "on"} or step.get("on", next(iter(links))) not in links:
            raise Broken(f"step {n}: one of {list(VERBS)}, with nothing unknown beside it")
        verb, changes = verbs[0], step.get("with")
        order.append(verb)
        if step.get("within", WITHIN) > 5000:
            raise Broken(f"step {n}: within above 5000")
        if step.get("times", 1) < 1:
            raise Broken(f"step {n}: times below 1")
        if "seen" in step and step["seen"] not in links:
            raise Broken(f"step {n}: `seen` names a link")
        if verb in ("send", "expect") and isinstance(step[verb], list):
            if changes or "save" in step:
                raise Broken(f"step {n}: `with` and `save` name one message")
            step[verb] = [written(ref, None) for ref in step[verb]]
        elif verb in ("send", "expect", "all"):
            step[verb] = written(step[verb], changes)
        if verb in ("expect", "all") and not step[verb]:
            raise Broken(f"step {n}: an empty `{verb}` asks nothing")
    if document["line"] == "bridge":
        if not order or order != ["send", "expect"] * (len(order) // 2) or any(isinstance(step.get("send"), list) for step in document["steps"]):
            raise Broken("the bridge takes each `send` and then its `expect`")
    elif not {"expect", "all"} & set(order) and not any("status" in link for link in links.values()):
        raise Broken("no step of it checks anything")
    return document, links


def fill(value, known):
    if isinstance(value, dict):
        return {fill(k, known): fill(v, known) for k, v in value.items()}
    if isinstance(value, list):
        return [fill(v, known) for v in value]
    if isinstance(value, str) and "${" in value:
        def of(found):
            return max(known[found[1]]) if found[2] else known[found[1]]
        if whole := VARIABLE.fullmatch(value):
            return of(whole)
        return VARIABLE.sub(lambda found: str(of(found)), value)
    return value


def number(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool)


def matches(want, got):
    """Whether ``got`` has all that ``want`` names. Numbers go by value."""
    if isinstance(want, dict):
        if "$gt" in want:
            return number(got) and got > want["$gt"]
        if "$lt" in want:
            return number(got) and got < want["$lt"]
        if "$ne" in want:
            return got != want["$ne"]
        if "$has" in want:
            return isinstance(got, str) and want["$has"] in got
        return isinstance(got, dict) and all(k in got and matches(v, got[k]) for k, v in want.items())
    if isinstance(want, list):
        return isinstance(got, list) and len(got) == len(want) and all(map(matches, want, got))
    if number(want):
        return number(got) and want == got
    return type(want) is type(got) and want == got


def said(value, limit=300):
    return json.dumps(value, ensure_ascii=False)[:limit]


class Link:
    def __init__(self, name, spec, address, token):
        self.name, self.line, self.spec, self.address = name, spec["line"], spec, address
        self.ws, self.queue, self.reader, self.held = None, asyncio.Queue(), None, None  # guard: no-bound: it lives as long as one conversation of a file, and size and LIMIT end that
        self.sent, self.got = {}, {}  # the last message of each type on the present connection
        self.flowing = asyncio.Event()  # cleared while it takes nothing (`stall`)
        if self.line == "cast":
            self.frames = runpy.run_path(str(CONTRACTS / "cast" / "frames.py"))
        self.query = dict(spec.get("query", {}))
        if spec.get("token") is not False and (given := spec.get("token", token)):
            self.query["token"] = given
        self.end = spec.get("end")
        out, back = FILES[f"{self.line}/{self.end}" if self.end else self.line]
        self.out, self.back = validator(out), validator(back)

    async def open(self, known):
        query = fill(self.query, known)  # a space is %20, as the app and a browser write it
        path = self.spec.get("path", PATHS[self.line]) + (f"?{urlencode(query, quote_via=quote)}" if query else "")
        url, to = f"ws://{self.address}{path}", {}
        if name := self.spec.get("host"):  # the server is called by another name than the one it is reached at
            host, port = self.address.rsplit(":", 1)
            url, to = f"ws://{name}:{port}{path}", {"host": host, "port": int(port)}
        if self.end:  # a receiver that stalls is to be felt by the server, not piled up here
            to["max_queue"] = 4
        self.ws = await websockets.connect(url, origin=fill(self.spec.get("origin"), known), proxy=None,
                                           max_size=LIMIT, open_timeout=5, **to)
        self.flowing.set()
        self.queue, self.held, self.sent, self.got = asyncio.Queue(), None, {}, {}  # guard: no-bound: it lives as long as one conversation of a file, and size and LIMIT end that
        self.reader = asyncio.create_task(self.read(self.ws, self.queue))

    async def read(self, ws, queue):
        clock, size = asyncio.get_running_loop().time, 0
        try:
            async for raw in ws:
                await self.flowing.wait()
                await asyncio.sleep(0)  # a server that floods keeps no step waiting: each message is taken as it comes
                size += len(raw)
                if size > (limit := PICTURES if self.end else LIMIT):
                    queue.put_nowait((None, f"more than {limit} bytes on one line", clock()))
                    return
                if isinstance(raw, bytes) and self.end == "receiver":
                    why = self.frames["whole"](raw)
                    frame = {"kind": raw[0] if raw else 0, "at": int.from_bytes(raw[1:9]), "size": len(raw) - 9, "body": raw[9:73].hex()}
                    queue.put_nowait((frame, f"not a frame of the cast: {why}: {said(frame, 200)}" if why else "", clock()))
                    continue
                if isinstance(raw, bytes):
                    queue.put_nowait((None, "a binary frame" + (" of odd length" if len(raw) % 2 else ""), clock()))
                    continue
                try:
                    message = json.loads(raw)
                    wrong = next(iter(self.back.iter_errors(message)), None)
                except ValueError:
                    message, wrong = None, True
                queue.put_nowait((message, f"not a message of {self.line}: {raw[:200]}" if wrong else "", clock()))
        except websockets.ConnectionClosed:
            pass
        queue.put_nowait((None, "the line closed", clock()))

    async def send(self, messages):
        data = []
        for message in messages:
            if self.end == "sender" and "kind" in message:  # a binary frame: `body` in hex, then so many `zeros`
                frame = bytes([message["kind"]]) + message["at"].to_bytes(8, "big") + bytes.fromhex(message.get("body", "")) + bytes(message.get("zeros", 0))
                if why := self.frames["whole"](frame):
                    raise Broken(f"not a frame of the cast: {why}: {said(message)}")
                data.append(frame)
                continue
            if next(iter(self.out.iter_errors(message)), None):
                raise Broken(f"not a message of {self.line}: {said(message)}")
            self.sent[message["type"]] = message
            data.append(json.dumps(message, ensure_ascii=False))
        assert self.ws is not None, "a step on a line that is not open was refused before"
        if len(data) == 1:
            await self.ws.send(data[0])
        else:  # in one write, so that the server finds them all there at once
            for one in data:
                if isinstance(one, str):
                    self.ws.protocol.send_text(one.encode())
                else:
                    self.ws.protocol.send_binary(one)
            self.ws.transport.write(b"".join(self.ws.protocol.data_to_send()))

    def stall(self):
        """Its reader takes nothing more and its socket holds little: what the server sends waits at the server."""
        assert self.ws is not None, "a step on a line that is not open was refused before"
        self.ws.transport.get_extra_info("socket").setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 2**16)
        self.flowing.clear()

    def idle(self, message):
        """Whether it changes nothing for the client, by a rule under ``may`` in the messages file of the line."""
        for rule in self.spec["may"]:
            if not matches(rule["like"], message) or rule.get("before") in self.got:
                continue
            if "sent" in rule and not matches(rule["sent"], self.sent.get(rule["sent"]["type"])):
                continue
            if "same" not in rule:
                return True
            last = self.got.get(message.get("type"), rule.get("unsaid", {}))  # what the client has now
            if all(field in last and last[field] == message.get(field) for field in rule["same"]):
                return True
        return False

    def take(self, item):
        message, error, came = item
        idle = not error and self.idle(message)
        if not error:
            self.got[message.get("type")] = message
        return message, error, came, idle

    async def next(self, seconds):
        """The next message, what is wrong with it, when it came and whether it changes nothing; or None."""
        if self.held:
            item, self.held = self.held, None
            return item
        try:
            return self.take(await asyncio.wait_for(self.queue.get(), max(0.001, seconds)))
        except TimeoutError:
            return None

    def left(self, may=()):
        items = [self.held] if self.held else []
        while not self.queue.empty():
            items.append(self.take(self.queue.get_nowait()))
        return [error or said(message, 200) for message, error, _, idle in items if error or not idle and not any(matches(m, message) for m in may)]

    def cut(self):
        self.ws.transport.abort()
        self.reader.cancel()
        self.ws = None


async def expect(link, step, known, at):
    """The messages of the step, in any order."""
    want = fill(step["expect"], known)
    wanted = list(want) if isinstance(want, list) else [want]
    may = fill(step.get("may", []), known)
    within = step.get("within", WITHIN)
    clock = asyncio.get_running_loop().time
    end = clock() + within / 1000
    while wanted:
        expected = f"{at}: expected {said(wanted if len(wanted) > 1 else wanted[0])}"
        item = await link.next(end - clock())
        if item is None or item[2] > end:  # also when others keep coming
            raise Failed(f"{expected}; got nothing of it within {within} ms")
        message, error, _, idle = item
        if error:
            raise Failed(f"{expected}; got {error}")
        if (hit := next((w for w in wanted if matches(w, message)), None)) is not None:
            wanted.remove(hit)
            for name, field in step.get("save", {}).items():
                if field not in message:
                    raise Failed(f"{expected} with {field}; got {said(message, 200)}")
                known[name] = message[field]
        elif not idle and not any(matches(m, message) for m in may):
            raise Failed(f"{expected}; got {said(message, 200)}")


async def gather(link, step, known, at):
    """Every message like the one of the step, at least one, until another comes or none for a while."""
    want, may = fill(step["all"], known), fill(step.get("may", []), known)
    expected = f"{at}: expected all of {said(want)}"
    within = step.get("within", WITHIN)
    clock = asyncio.get_running_loop().time
    end = clock() + within / 1000
    got = []
    while True:
        item = await link.next(QUIET if got else end - clock())
        if item is None:
            break
        message, error, came, idle = item
        if error:
            raise Failed(f"{expected}; got {error}")
        wanted = matches(want, message)
        if wanted or idle or any(matches(m, message) for m in may):
            if came > end:
                raise Failed(f"{expected}; got no end of them within {within} ms")
            if wanted:
                if message in got:
                    raise Failed(f"{expected} once; got twice {said(message, 200)}")
                got.append(message)
        elif got:
            link.held = item
            break
        else:
            raise Failed(f"{expected}; got {said(message, 200)}")
    if not got:
        raise Failed(f"{expected}; got nothing within {within} ms")
    if some := fill(step.get("some"), known):
        if not any(matches(some, m) for m in got):
            raise Failed(f"{expected}, one of them with {said(some)}; got none such")
    if step.get("standing"):  # a later cue of a stream for the same thing takes the place of the earlier one
        last = {}
        for i, m in enumerate(got):
            thing = THING.match(m.get("xml", ""))
            last[(m.get("stream"), thing[2]) if thing else i] = m
        got = list(last.values())
    for name, field in step.get("save", {}).items():
        known[name] = [m[field] for m in got]
    for field, saved in step.get("is", {}).items():
        have, want_values = sorted(m[field] for m in got), sorted(fill(saved, known))
        if have != want_values:
            raise Failed(f"{expected} with {field} {want_values}; got {have}")


def exchange(address, request, seconds):
    host, port = address.rsplit(":", 1)
    conn = http.client.HTTPConnection(host, int(port), timeout=seconds)
    try:
        conn.request(request["method"], request["path"], body=request.get("body"), headers=request["headers"])
        answer = conn.getresponse()
        headers = {"-".join(p.capitalize() for p in k.split("-")): v for k, v in answer.getheaders()}
        raw = answer.read(LIMIT + 1)
        if len(raw) > LIMIT:
            raise ValueError(f"more than {LIMIT} bytes")
        if answer.length:  # a read with a limit says nothing of a body that ends too early
            raise http.client.IncompleteRead(raw, answer.length)
        is_json = headers.get("Content-Type", "").lower().startswith("application/json")
        return {"status": answer.status, "headers": headers, "body": json.loads(raw) if is_json else raw.decode("latin-1")}
    finally:
        conn.close()


def answered(address, request, seconds):
    """The answer, or what went wrong. A server that trickles one is left to a thread that ends with the process."""
    result = []

    def ask():
        try:
            result.append(exchange(address, request, seconds))
        except (OSError, http.client.HTTPException, ValueError) as error:
            result.append(f"{type(error).__name__}: {error}"[:200])
    thread = threading.Thread(target=ask, daemon=True)
    thread.start()
    thread.join(seconds)
    return result[0] if result else f"no whole answer within {seconds} s"


def bridge(document, address, known):
    schema, pending = validator("bridge/exchange"), None
    for n, step in enumerate(document["steps"], 1):
        known["at"] = f"step {n}"
        if "send" in step:
            pending = {"headers": {}, **fill(step["send"], known)}
            continue
        want = fill(step["expect"], known)
        what = f"expected {said(want)} to {pending['method']} {pending['path']}"
        got = answered(address, pending, step.get("within", WITHIN) / 1000)
        if isinstance(got, str):
            raise Failed(f"step {n}: {what}; got {got}")
        if next(iter(schema.iter_errors({"request": pending, "response": got})), None):
            raise Failed(f"step {n}: {what}; got an answer outside the contract: {said(got)}")
        if not matches(want, got):
            raise Failed(f"step {n}: {what}; got {said(got)}")


def queue(document, address, known, token):
    """A conversation of the signed line `queue` (docs/job-queue.md 9.1): every `send` carries the time, a fresh
    nonce and the signature over method, path with query, time, nonce and body hash; every answer to a signed
    call its `X-Velody-Proof`, and every answer is held to `queue/exchange.schema.json` as a bridge's is (of an
    open stream: its head with its first frame, then each line of it). `stream: true` keeps the answer open and `frames` asks
    for its `data:` frames in order; `drop` cuts the stream; `restart` goes on when a line comes in on stdin."""
    key = hmac.new(token.strip().encode(), b"velody-queue-key-v1", hashlib.sha256).digest()
    schema = validator("queue/exchange")

    def proof(nonce):
        return hmac.new(key, ("velody-queue-answer-v1\n" + nonce).encode(), hashlib.sha256).hexdigest()

    def hold(request, got, at):
        """The exchange of one answer against the contract; `got` is what a `$def` sees of the answer."""
        if next(iter(schema.iter_errors({"request": request, "response": got})), None):
            raise Failed(f"{at}: expected an answer of the contract; got {said(got)}")

    stream, send, got = None, None, None
    for n, step in enumerate(document["steps"], 1):
        known["at"] = f"step {n}"
        if "restart" in step:
            if stream:
                stream.cut()
                stream = None
            print("restart", flush=True)
            if not sys.stdin.readline():
                raise Failed(f"step {n}: expected the server restarted; got no word of it on stdin")
            continue
        if "drop" in step:
            if stream is None:
                raise Broken(f"step {n}: no stream is open")
            stream.cut()
            stream = None
            continue
        if "send" in step:
            filled = fill(step["send"], known)
            if not isinstance(filled, dict):
                raise Broken(f"step {n}: the send is no object")
            send = {"headers": {}, **filled}
            body = send.get("body")
            data = b"" if body is None else body.encode() if isinstance(body, str) else json.dumps(body).encode()
            nonce, t = uuid.uuid4().hex, str(int(time.time()))
            text = "\n".join(["velody-queue-request-v1", send["method"], send["path"], t, nonce, hashlib.sha256(data).hexdigest()])
            signed = send.get("signed", True)
            sign = {"X-Velody-Nonce": nonce, "Content-Length": str(len(data)),
                    "Authorization": "Velody-Queue " + (hmac.new(key, text.encode(), hashlib.sha256).hexdigest() if signed else "0" * 64)}
            if signed:
                sign["X-Velody-Time"] = t
            send["headers"] = {**send["headers"], **sign}
            send["body"] = data
            parts = urlsplit(send["path"])
            request = {"method": send["method"], "path": parts.path, "headers": send["headers"], "body": body if body is not None else {},
                       "query": {k: v[0] for k, v in parse_qs(parts.query, keep_blank_values=True).items()}}
            at = f"step {n}"
            if send.get("stream"):
                stream = QueueStream(address, send, check=lambda answer, text, request=request, at=at: hold(
                    request, {"status": answer.status, "headers": answer.head, "body": text}, at))
                got = {"status": stream.status, "headers": stream.headers, "body": stream.body}
                if stream.status == 200 and stream.headers.get("x-velody-proof") != proof(nonce):
                    raise Failed(f"step {n}: the stream's headers carry no proof")
            else:
                got = answered(address, send, step.get("within", WITHIN) / 1000)
                if isinstance(got, str):
                    raise Failed(f"step {n}: got {got}")
                if signed and got["headers"].get("X-Velody-Proof") != proof(nonce):
                    raise Failed(f"step {n}: no proof on {got['status']} to {send['method']} {send['path']}")
                hold(request, got, at)
            continue
        if not isinstance(send, dict):
            raise Broken(f"step {n}: nothing was sent before it")
        want = fill(step["expect"], known)
        if not isinstance(want, dict):
            raise Broken(f"step {n}: the expect is no object")
        frames = want.get("frames")
        if frames is not None:
            if stream is None or stream.status != 200:
                raise Failed(f"step {n}: expected frames; got no open stream")
            left, end, kind = list(frames), time.monotonic() + step.get("within", WITHIN) / 1000, "eof"
            while left and time.monotonic() < end:
                kind, item = stream.next(max(0.01, end - time.monotonic()))
                if kind == "data" and matches(fill(left[0], known), item):
                    left.pop(0)
                elif kind in ("eof", "bad", "timeout"):
                    break
            if left:
                raise Failed(f"step {n}: expected frames {said(left)}; got {kind}")
            continue
        what = f"expected {said(want)} to {send['method']} {send['path']}"
        if got is None:
            raise Broken(f"step {n}: nothing was sent before it")
        for name, field in step.get("save", {}).items():
            if field.startswith("body.") and isinstance(got["body"], dict) and field[5:] in got["body"]:
                known[name] = got["body"][field[5:]]
            elif field in got:
                known[name] = got[field]
            else:
                raise Failed(f"step {n}: save {field}; got {said(got)}")
        want = {k: v for k, v in want.items() if k not in ("save", "frames", "within", "may")}
        if not matches(want, got):
            raise Failed(f"step {n}: {what}; got {said(got)}")
    if stream:
        stream.cut()


class QueueStream:
    """The answer to a signed `stream: true` send. `getresponse()` returns when the head is there, the
    socket's timeout bounds every read and `readline()` gives the lines of the chunked body as they come.
    Kept here is only the reading of `data:`, `: beat` and `: bye` lines. `check(answer, text)`, if given,
    holds to the contract a refused stream's whole body, and an open one's head with its first frame as
    that is read here, then every line of it: a stream dropped unread has been held too."""

    def __init__(self, address, request, check=None):
        host, port = address.rsplit(":", 1)
        self.conn = http.client.HTTPConnection(host, int(port), timeout=10)
        self.conn.connect()  # the socket is taken before the request: http.client lets go of it the moment the answer says `Connection: close`
        assert self.conn.sock is not None
        self.sock = self.conn.sock
        self.conn.request(request["method"], request["path"], body=request["body"], headers=request["headers"])
        response = self.conn.getresponse()
        self.status = response.status
        self.lines = response
        self.headers = {k.lower(): v.lower() for k, v in response.getheaders()}
        self.head = {"-".join(p.capitalize() for p in k.split("-")): v for k, v in response.getheaders()}
        self.check = check
        self.first = None
        if self.status == 200:
            # The head is held with the first frame: a beat comes within 3 s (9.4), and the socket's own patience
            # bounds the wait. `next()` gives that frame back first.
            self.first = self.read(self.conn.timeout)
            if self.first[0] in ("eof", "timeout"):
                self.cut()
                raise Failed(f"the open stream gave no frame in {self.conn.timeout:g} s: {self.first[0]}")
            self.body = b""
        else:  # a refused stream is an ordinary answer: read it whole, give the line back
            raw = response.read()
            try:
                self.body = json.loads(raw) if self.headers.get("content-type", "").startswith("application/json") else raw.decode("latin-1")
            except ValueError:
                self.body = raw.decode("latin-1", "replace")
            self.cut()
            if self.check:
                self.check(self, self.body)

    def read(self, timeout):
        """('data', obj) | ('beat', None) | ('bye', None) | ('eof' | 'timeout' | 'bad', None): the next frame. Every line
        that says something is held to the contract first; a line of another kind is passed over."""
        end = time.monotonic() + timeout
        while True:
            self.sock.settimeout(max(0.01, end - time.monotonic()))
            try:
                line = self.lines.readline()
            except (socket.timeout, TimeoutError):
                return "timeout", None
            except OSError:
                return "eof", None
            if not line:
                return "eof", None
            if not line.strip():
                continue
            if self.check:
                self.check(self, line.decode("latin-1").rstrip("\r\n"))
            if line.startswith(b"data:"):
                try:
                    return "data", json.loads(line[5:].strip())
                except ValueError:
                    return "bad", line[:100]
            if line.startswith(b":"):
                return ("bye" if b"bye" in line else "beat"), None

    def next(self, timeout):
        """The next frame (`read` says the kinds), the one read with the head first."""
        if self.first is not None:
            first, self.first = self.first, None
            return first
        return self.read(timeout)

    def cut(self):
        """The end of the line as the other side sees it: the response goes, and under it the socket.
        The answer said `Connection: close`, so `conn.close()` alone lets go of nothing: the response's
        file still holds the socket, and the beats of the stream would keep coming."""
        self.lines.close()
        self.sock.close()


def witnessed(message) -> object:
    """What another link expects of a message that was sent: a frame is known by its kind and time."""
    if "kind" not in message:
        return message
    return {name: value for name, value in message.items() if name in ("kind", "at")}


async def play(document, links, address, token, known):
    lines = {name: Link(name, spec, address, token) for name, spec in links.items()}
    for link in lines.values():
        if status := link.spec.get("status"):
            try:
                await link.open(known)
                got = "an open line"
            except websockets.InvalidStatus as error:
                got = error.response.status_code
            if not matches(status, got):
                raise Failed(f"step 0 [{link.name}]: expected status {said(status)} to the opening; got {got}")
        elif not link.spec.get("closed"):
            await link.open(known)
    for n, step in enumerate(document["steps"], 1):
        link = lines[step.get("on", next(iter(lines)))]
        at = known["at"] = f"step {n} [{link.name}]"
        times = range(1, step.get("times", 1) + 1)
        if "restart" in step:
            if any(one.ws is not None for one in lines.values()):
                raise Broken(f"step {n}: every line is dropped before a restart")
            print("restart", flush=True)
            if not sys.stdin.readline():
                raise Failed(f"step {n}: expected the server restarted; got no word of it on stdin")
            continue
        if "return" in step:
            await link.open(known)
            continue
        if link.ws is None:
            raise Broken(f"{at}: the line is not open")
        if "send" in step:
            each = step["send"] if isinstance(step["send"], list) else [step["send"]]
            messages = [fill(message, {**known, "n": i}) for i in times for message in each]
            if "seen" not in step:
                await link.send(messages)
                continue
            for message in messages:  # one at a time: the next when the other link has this one, so that it never falls behind
                await link.send([message])
                await expect(lines[step["seen"]], {"expect": witnessed(message)}, known, at)
        elif "stall" in step:
            link.stall()
        elif "resume" in step:
            link.flowing.set()
        elif "raw" in step:  # sent as is: a text, or so many bytes of silence
            raw = step["raw"]
            await link.ws.send(bytes(raw) if number(raw) else fill(raw, known))
        elif "expect" in step:
            for known["n"] in times:
                await expect(link, step, known, at)
        elif "all" in step:
            await gather(link, step, known, at)
        else:
            await asyncio.sleep(TAIL)
            if left := link.left(fill(step.get("may", []), known)):
                raise Failed(f"{at}: expected nothing more before the drop; got {left[0]}")
            link.cut()
            await asyncio.sleep(TAIL)
    await asyncio.sleep(TAIL)
    for link in lines.values():
        if link.ws is not None:
            if left := link.left():
                raise Failed(f"step end [{link.name}]: expected nothing more; got {left[0]}")
            link.cut()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("address")
    parser.add_argument("line")
    parser.add_argument("conversation", type=Path)
    parser.add_argument("--token", default="")
    parser.add_argument("--known", action="append", default=[], metavar="NAME=VALUE",
                        help="a fact of the run beside run and address, as a job id or a payload hash")
    args = parser.parse_args()
    name = args.conversation.stem
    try:
        document, links = load(args.conversation)
        if document["line"] != args.line:
            raise Broken(f"{name} is a conversation of {document['line']}")
        known = {"run": uuid.uuid4().hex[:10], "address": args.address,
                 **{k: v for k, _, v in (item.partition("=") for item in args.known)}}

        def late(*_):  # whatever hangs, a blocked write or a server without end: the conversation is over
            print(f"FAIL {name} {known.get('at', 'step 0')}: expected the conversation over within {PATIENCE} s; got no end of it", flush=True)
            os._exit(1)
        signal.signal(signal.SIGALRM, late)
        signal.alarm(PATIENCE)
        if args.line == "bridge":
            bridge(document, args.address, known)
        elif args.line == "queue":
            queue(document, args.address, known, args.token)
        else:
            asyncio.run(play(document, links, args.address, args.token, known))
    except Failed as failed:
        print(f"FAIL {name} {failed}")
        return 1
    except (Broken, KeyError, ValueError) as broken:
        print(f"BROKEN {name} {broken}")
        return 2
    except (OSError, TimeoutError, websockets.WebSocketException) as error:
        print(f"FAIL {name} step 0: expected an open line; got {type(error).__name__}: {error}")
        return 1
    print(f"PASS {name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
