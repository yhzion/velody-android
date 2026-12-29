"""Fixture queue on the gateway's private loopback. Each connection starts with health.

Unlike world/slices/queue/up.py's fixed conversation per connection, a news step can
change the job while a stream is open. Record every request, including retries.
"""

import asyncio
import hashlib
import hmac
import json
import time
import uuid


class Concurrent:
    """Hold the health replies, then the calls, until every independent line is present."""

    def __init__(self, calls, start):
        self.calls = [tuple(call) for call in calls]
        self.start = start
        self.health = {}
        self.requests = {}
        self.connected = asyncio.Event()
        self.received = asyncio.Event()

    async def arrive(self, request):
        if not request["verified"] or request.get("unexpected"):
            raise ValueError("unverified concurrent request")
        line = request["connection"]
        call = request["method"], request["path"]
        if call == ("GET", "/v1/health"):
            if line in self.health or self.connected.is_set():
                raise ValueError("extra health check")
            self.health[line] = request
            ready, count = self.connected, len(self.health)
        else:
            if not self.connected.is_set() or line not in self.health or call not in self.calls or call in self.requests:
                raise ValueError("missing handshake or wrong concurrent request")
            if any(previous["connection"] == line for previous in self.requests.values()):
                raise ValueError("concurrent calls shared a connection")
            self.requests[call] = request
            ready, count = self.received, len(self.requests)
        if count == len(self.calls):
            ready.set()
        async with asyncio.timeout(1):
            await ready.wait()

    def exchanges(self):
        if not self.received.is_set():
            raise ValueError("concurrent calls did not overlap")
        # These two identifiers were allocated by the fixture in arrival order, not sent by the client.
        for call in self.calls:
            request = self.requests[call]
            for part, row in enumerate((self.health[request["connection"]], request)):
                headers = [[name, [*call, part] if name == "x-velody-nonce" else value] for name, value in row["headers"]]
                yield row | {"connection": list(call), "headers": headers}


class QueuePeer:
    def __init__(self, token, began, rules):
        self.key = hmac.digest(token.encode(), b"velody-queue-key-v1", "sha256")
        self.offset = began - time.time()
        self.rules = list(rules)
        self.stream = None
        self.cursor = 0
        self.log = []
        self.nonces = {}
        self.connections = 0
        self.concurrent: Concurrent | None = None

    async def start(self):
        self.server = await asyncio.start_server(self.serve, "127.0.0.1", 8123)

    async def stop(self):
        self.server.close()
        if self.stream:
            self.stream.close()
        if hasattr(self.server, "close_clients"):
            self.server.close_clients()
        await self.server.wait_closed()

    def transcript(self):
        records = [request for _, request in self.log]
        if pair := self.concurrent:
            stop = pair.start + 2 * len(pair.calls)
            if any(kind != "message" or item.get("unexpected") for kind, item in self.log[pair.start : stop]):
                raise ValueError("unexpected event in concurrent queue exchange")
            records[pair.start : stop] = pair.exchanges()
        return records

    async def news(self, event):
        if self.stream is None:
            raise RuntimeError("queue news needs an open event stream")
        data = f"data: {json.dumps(event)}\n\n".encode()
        self.stream.write(b"%x\r\n%s\r\n" % (len(data), data))
        await self.stream.drain()

    async def serve(self, reader, writer):
        self.connections += 1
        number = self.connections
        try:
            while head := await reader.readline():
                fields = []
                while (line := await reader.readline()) not in (b"\r\n", b""):
                    name, value = line.decode("latin-1").split(":", 1)
                    fields.append((name.lower(), value.strip()))
                size = int(dict(fields).get("content-length", 0))
                if not 0 <= size <= 16 * 1024 * 1024:
                    self.log.append(("invalid", {"unexpected": "queue body length", "size": size}))
                    return
                body = await reader.readexactly(size)
                rule, proof = self.take(number, head.decode("ascii").strip(), fields, body)
                if self.concurrent and not self.concurrent.received.is_set():
                    await self.concurrent.arrive(self.log[-1][1])
                if calls := rule.get("concurrent"):
                    if self.concurrent:
                        raise ValueError("concurrent exchange started twice")
                    self.concurrent = Concurrent(calls, len(self.log))
                if rule.get("silent"):
                    # No reply until the client itself abandons this request.
                    await reader.read(1)
                    return
                status = rule.get("status", 200)
                prefix = f"HTTP/1.1 {status} Fixture\r\nX-Velody-Proof: {proof}\r\n"
                if rule.get("stream"):
                    self.stream = writer
                    writer.write((prefix + "Transfer-Encoding: chunked\r\n\r\n").encode())
                    await writer.drain()
                    await reader.read(1)
                    return
                data = json.dumps(rule.get("json", {}), ensure_ascii=False).encode()
                writer.write((prefix + f"Content-Length: {len(data)}\r\n\r\n").encode() + data)
                await writer.drain()
        except (ValueError, TimeoutError, asyncio.IncompleteReadError) as exc:
            self.log.append(("invalid", {"unexpected": str(exc)}))
        except ConnectionError:
            self.log.append(("closed", {"connection": number, "reset": True}))
        finally:
            if self.stream is writer:
                self.stream = None
            writer.close()

    def take(self, number, line, fields, body):
        method, path, version = line.split()
        headers = dict(fields)
        nonce, stamp = headers.get("x-velody-nonce", ""), headers.get("x-velody-time", "")
        text = "\n".join(("velody-queue-request-v1", method, path, stamp, nonce, hashlib.sha256(body).hexdigest()))
        tag = "Velody-Queue " + hmac.digest(self.key, text.encode(), "sha256").hex()
        proof = hmac.digest(self.key, f"velody-queue-answer-v1\n{nonce}".encode(), "sha256").hex()
        # Check the variable fields before giving each distinct nonce a stable name.
        valid = (
            len(nonce) == 32
            and uuid.UUID(hex=nonce).version == 4
            and nonce not in self.nonces
            and stamp.isdecimal()
            and abs(int(stamp) - time.time() - self.offset) < 30
            and hmac.compare_digest(headers.get("authorization", ""), tag)
        )
        named = {"x-velody-nonce": self.nonces.setdefault(nonce, len(self.nonces) + 1), "x-velody-time": int(stamp), "authorization": "verified"} if valid else {}
        request = {
            "connection": number,
            "method": method,
            "path": path,
            "version": version,
            "verified": valid,
            "headers": [[name, named.get(name, value)] for name, value in fields],
            "body": body.decode(),
        }
        self.log.append(("message", request))
        if valid:
            if method == "GET" and path == "/v1/health":
                return {}, proof
            for rule in self.rules:
                if (method, path) == (rule["method"], rule["path"]):
                    if rule.get("once"):
                        self.rules.remove(rule)
                    if "approve" in rule:
                        digest = hashlib.sha256(rule["approve"].encode()).hexdigest()
                        if json.loads(body) != {"payload_hash": digest}:
                            break
                    return rule, proof
        request["unexpected"] = True
        return {"status": 599}, proof
