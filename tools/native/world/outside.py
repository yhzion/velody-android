"""The one outside of a sealed world: every name, every port a case knows, http, https, SSE and WebSocket, and the name server.

Mail is in ``smtp.py``. A case names its answers in a list; a request takes the first entry that matches it and may still be used:

    {"host": "api.open-meteo.com", "method": "GET", "path": "/v1/forecast", "query": {"latitude": "1.0"}, "body_has": "x",
     "times": 1,                      how often; without it as often as asked
     "status": 200, "headers": {},    of the answer
     "json": ... | "text": "..." | "b64": "..." | "size": 100000,
     "how": "at_once"|"late"|"silent"|"pieces"|"cut"|"reset"|"reset_body"|"longer"|"shorter",
     "after": 1.0,                    seconds, for late and between pieces
     "sse": [{"data": ...}, ...], "end": "cut",
     "ws": [{"send": "..."}, {"recv": 1}, {"close": 1000}, {"silent": 1}]}

``host`` is the name as the client says it in ``Host`` (with the port when the address has one). A request no entry takes is
answered 599 and written down as unexpected.

``"away": [8130]``: nothing listens on these ports in this case.

Every name is answered with the one outside address. A case may say otherwise for a name, ``"names": {"rebind.example":
["93.184.215.14", "127.0.0.1"]}``: A queries of it get these addresses in turn, the last one from then on. A request that came to
another address than the outside one says so (``to``).
"""

import base64
import hashlib
import json
import os
import select
import socket
import ssl
import struct
import subprocess
import threading
import time
from pathlib import Path
from urllib.parse import parse_qsl, unquote_plus, urlsplit

import smtp

GIVES_UP_S = 100.0  # longer than any client of ours waits (the longest asks 90 s), or who gives up first is a matter of the moment


def openssl(*words):
    subprocess.run(
        ("/usr/bin/openssl", *words),
        check=True, timeout=60,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


_WHEN = (
    "-not_before",
    "20000101000000Z",
    "-not_after",
    "20991231235959Z",
)  # holds wherever a case moves the clock
_KEY = ("-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes")


def authority(folder: Path) -> Path:
    """A certificate authority of this run; returns its certificate, the only one the programs under test are to trust."""
    folder.mkdir(parents=True, exist_ok=True)
    openssl(
        "req",
        "-x509",
        *_KEY,
        *_WHEN,
        "-keyout",
        str(folder / "ca.key"),
        "-out",
        str(folder / "ca.pem"),
        "-subj",
        "/CN=velody made-up world",
        "-addext",
        "keyUsage=critical,keyCertSign,cRLSign",
    )
    return folder / "ca.pem"


def certificate(folder: Path, name: str) -> tuple[str, str]:
    """The certificate and key of one name, made on the first use."""
    safe = hashlib.sha256(name.encode()).hexdigest()[:24]
    pem, key = folder / f"{safe}.pem", folder / f"{safe}.key"
    if not pem.exists():
        part = f"{pem}.{os.getpid()}.{threading.get_ident()}"
        kind = "IP" if name.replace(".", "").isdigit() or ":" in name else "DNS"
        extensions = Path(part + ".ext")
        extensions.write_text(
            f"subjectAltName={kind}:{name}\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\nauthorityKeyIdentifier=keyid\n"
        )
        openssl(
            "req",
            *_KEY,
            "-keyout",
            part + ".key",
            "-out",
            part + ".csr",
            "-subj",
            "/CN=made-up",
        )
        openssl(
            "x509",
            "-req",
            "-in",
            part + ".csr",
            "-CA",
            str(folder / "ca.pem"),
            "-CAkey",
            str(folder / "ca.key"),
            "-set_serial",
            str(int(safe[:12], 16)),
            *_WHEN,
            "-extfile",
            str(extensions),
            "-out",
            part,
        )
        os.replace(part + ".key", key)
        os.replace(part, pem)
    return str(pem), str(key)


class Gone(Exception):
    """The client closed its side."""


class Outside:
    def __init__(self, certificates: Path, ports, address: str):
        self.certificates, self.address = certificates, address
        self.lock = threading.Condition()
        self.table, self.records, self.open, self.names = [], [], {}, {}
        self.case = 0
        self.contexts = {}
        self.listeners = dict.fromkeys(ports)
        self._away(())
        names = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        names.bind(("127.0.0.1", 53))
        threading.Thread(target=self._names, args=(names,), daemon=True).start()

    def _away(self, ports):
        """Nothing listens on ``ports``, a connection is refused; every other port of the slice is listened on."""
        for port, listener in self.listeners.items():
            if port in ports and listener is not None:
                listener.shutdown(socket.SHUT_RDWR)  # wakes the accepting thread, which close alone does not
                listener.close()
                self.listeners[port] = None
            elif port not in ports and listener is None:
                self.listeners[port] = socket.create_server(("0.0.0.0", port), backlog=64)
                threading.Thread(target=self._accept, args=(self.listeners[port],), daemon=True).start()

    # ---- what the runner asks

    def set(self, answers, names=None, away=()):
        with self.lock:
            self.case += 1
            self.table = [dict(entry, left=entry.get("times")) for entry in answers]
            self.records = []
            self._away(away)
            self.names = {name.lower(): list(turns) for name, turns in (names or {}).items()}

    def settle(self, limit=12.0):
        """Waits until no request is being answered, then ends what is left; returns what was asked, in the order it came."""
        with self.lock:
            self.lock.wait_for(lambda: not self.open, limit)
            for connection in self.open.values():
                try:
                    connection.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
            self.lock.wait_for(lambda: not self.open, 2.0)
            records, self.records, self.table = self.records, [], []
            return records

    # ---- names

    def _names(self, names):
        while True:
            asked, sender = names.recvfrom(512)
            end = asked.find(b"\0", 12)
            if end < 0:
                continue
            question = asked[12:end + 5]
            labels, at = [], 12
            while asked[at]:
                labels.append(asked[at + 1:at + 1 + asked[at]].decode("latin-1").lower())
                at += 1 + asked[at]
            answer = b""
            if question[-4:-2] == b"\0\1":  # A; anything else has no record
                with self.lock:
                    turns = self.names.get(".".join(labels))
                    address = self.address if not turns else turns.pop(0) if len(turns) > 1 else turns[0]
                answer = b"\xc0\x0c\0\1\0\1\0\0\0\0\0\4" + socket.inet_aton(address)
            names.sendto(asked[:2] + b"\x81\x80\0\1" + struct.pack("!H", bool(answer)) + b"\0\0\0\0" + question + answer, sender)

    # ---- connections

    def _accept(self, listener):
        while True:
            try:
                connection, _ = listener.accept()
            except OSError:  # the port is away from now on
                return
            threading.Thread(
                target=self._serve, args=(connection,), daemon=True
            ).start()

    def context(self):
        def choose(tls, name, _):
            name = name or self.address
            if name not in self.contexts:
                context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
                context.load_cert_chain(*certificate(self.certificates, name))
                self.contexts[name] = context
            tls.context = self.contexts[name]
            tls.asked_name = name

        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(*certificate(self.certificates, self.address))
        context.sni_callback = choose
        return context

    def clock(self):
        return time.monotonic()

    def _serve(self, connection):
        key = object()
        with self.lock:
            self.open[key] = connection
        record = None
        try:
            connection.settimeout(GIVES_UP_S)
            if (port := connection.getsockname()[1]) in smtp.PORTS:  # here the server speaks first
                smtp.serve(self, connection, port)
                return
            secure = connection.recv(1, socket.MSG_PEEK) == b"\x16"
            if secure:
                connection = self.context().wrap_socket(connection, server_side=True)
                with self.lock:
                    self.open[key] = connection
            head, rest = self._until(connection, b"", b"\r\n\r\n")
            if head is None:
                return
            lines = head.decode("latin-1").split("\r\n")
            method, target, _ = lines[0].split(" ", 2)
            headers = [
                (name.lower(), value.strip())
                for name, _, value in (
                    line.partition(":") for line in lines[1:] if line
                )
            ]
            length = int(
                next((value for name, value in headers if name == "content-length"), 0)
            )
            while len(rest) < length:
                more = connection.recv(65536)
                if not more:
                    return
                rest += more
            body = rest[:length]
            host = next((value for name, value in headers if name == "host"), "")
            try:
                said = body.decode("utf-8")
            except UnicodeDecodeError:
                said = {"b64": base64.b64encode(body).decode()}
            record = {
                "host": host,
                "tls": secure,
                "method": method,
                "path": target,
                "headers": sorted(headers),
                "body": said,
            }
            if (reached := connection.getsockname()[0]) != self.address:
                record["to"] = reached
            with self.lock:
                number = self.case
                entry = self._take(host, method, target, body)
                if entry is None:
                    record["unexpected"] = True
                self.records.append(record)
            if entry is None:
                connection.sendall(
                    b"HTTP/1.1 599 Not In The Table\r\nContent-Length: 10\r\nConnection: close\r\n\r\nunexpected"
                )
                return
            began = time.monotonic()
            try:
                if "ws" in entry:
                    self._websocket(connection, headers, entry, record, rest[length:])
                else:
                    self._answer(connection, entry)
            except (Gone, OSError, ssl.SSLError):
                if number == self.case:
                    record["gave_up"] = round(time.monotonic() - began, 2)
        except (OSError, ssl.SSLError, ValueError) as error:
            if record is None and not isinstance(error, TimeoutError):
                with self.lock:  # a line that carried no request: a refused certificate is a fault to be seen
                    self.records.append(
                        {
                            "host": "?",
                            "method": "?",
                            "path": "?",
                            "headers": [],
                            "body": type(error).__name__,
                            "unexpected": True,
                        }
                    )
        finally:
            connection.close()
            with self.lock:
                del self.open[key]
                self.lock.notify_all()

    def _until(self, connection, data, mark):
        while mark not in data:
            more = connection.recv(65536)
            if not more:
                return None, b""
            data += more
            if len(data) > 1 << 20:
                return None, b""
        head, _, rest = data.partition(mark)
        return head, rest

    def _take(self, host, method, target, body):
        parts = urlsplit(target)
        query = dict(parse_qsl(parts.query, keep_blank_values=True))
        for entry in self.table:
            if (
                entry["left"] == 0
                or entry.get("host") != host
                or entry.get("method", "GET") != method
            ):
                continue
            if "path" in entry and entry["path"] != parts.path:
                continue
            if any(
                query.get(name) != value
                for name, value in entry.get("query", {}).items()
            ):
                continue
            if "body_has" in entry and entry["body_has"] not in unquote_plus(
                body.decode("utf-8", "replace")
            ):
                continue
            if entry["left"] is not None:
                entry["left"] -= 1
            return entry
        return None

    # ---- answering

    def wait(self, connection, seconds):
        """Sleeps, and raises ``Gone`` when the client leaves meanwhile."""
        end = time.monotonic() + seconds
        while (left := end - time.monotonic()) > 0:
            if (
                not (isinstance(connection, ssl.SSLSocket) and connection.pending())
                and not select.select([connection], [], [], left)[0]  # guard: buffered-select: what TLS holds is asked for first, by pending()
            ):
                return
            connection.settimeout(0.05)
            try:
                if not connection.recv(4096):
                    raise Gone
            except (TimeoutError, ssl.SSLWantReadError):
                pass
            finally:
                connection.settimeout(GIVES_UP_S)

    @staticmethod
    def _body(entry):
        if "json" in entry:
            return json.dumps(
                entry["json"], ensure_ascii=False
            ).encode(), "application/json"
        if "text" in entry:
            return entry["text"].encode(
                "utf-8", "surrogateescape"
            ), "text/plain; charset=utf-8"
        if "parts" in entry:  # [[base64, times], ...]: a long sound by its making
            return b"".join(base64.b64decode(piece) * times for piece, times in entry["parts"]), "application/octet-stream"
        if "b64" in entry:
            return base64.b64decode(entry["b64"]), "application/octet-stream"
        return b"x" * entry.get("size", 0), "application/octet-stream"

    def _answer(self, connection, entry):
        how, after = entry.get("how", "at_once"), entry.get("after", 1.0)
        if how == "silent":
            self.wait(connection, GIVES_UP_S)
            return
        if how == "reset":
            connection.setsockopt(
                socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0)
            )
            connection.close()
            return
        if how == "late":
            self.wait(connection, after)
        body, kind = self._body(entry)
        status = entry.get("status", 200)
        headers = {
            "Content-Type": kind,
            "Connection": "close",
            **entry.get("headers", {}),
        }
        if "sse" in entry:
            headers["Content-Type"] = "text/event-stream"
        chunked = how == "pieces" or "sse" in entry
        if chunked:
            headers["Transfer-Encoding"] = "chunked"
        else:
            headers["Content-Length"] = str(
                len(body) + {"longer": 50, "shorter": -min(3, len(body))}.get(how, 0)
            )
        head = (
            f"HTTP/1.1 {status} Made Up\r\n"
            + "".join(f"{name}: {value}\r\n" for name, value in headers.items())
            + "\r\n"
        )
        connection.sendall(head.encode("latin-1"))
        if "sse" in entry:
            pieces = [
                (
                    "data: "
                    + (
                        e["data"]
                        if isinstance(e["data"], str)
                        else json.dumps(e["data"], ensure_ascii=False)
                    )
                    + "\n\n"
                ).encode()
                for e in entry["sse"]
            ]
        elif how == "pieces":
            step = max(1, len(body) // 3)
            pieces = [body[i : i + step] for i in range(0, len(body), step)]
        else:
            pieces = None
        if pieces is not None:
            for piece in pieces:
                connection.sendall(b"%x\r\n%s\r\n" % (len(piece), piece))
                self.wait(connection, entry.get("after", 0.05))
            if entry.get("end") != "cut":
                connection.sendall(b"0\r\n\r\n")
        elif how in ("cut", "reset_body"):
            connection.sendall(body[: len(body) // 2])
            if how == "reset_body":
                time.sleep(0.05)  # the half is read before the line is torn down
                connection.setsockopt(
                    socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0)
                )
                connection.close()
        else:
            connection.sendall(body)

    # ---- WebSocket

    def _websocket(self, connection, headers, entry, record, early):
        asked = dict(headers)
        accept = base64.b64encode(
            hashlib.sha1(
                (
                    asked.get("sec-websocket-key", "")
                    + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
                ).encode()
            ).digest()
        ).decode()
        connection.sendall(
            f"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n".encode()
        )
        record["frames"] = []
        data = bytearray(early)

        def take(n):
            while len(data) < n:
                more = connection.recv(65536)
                if not more:
                    raise Gone
                data.extend(more)
            out = bytes(data[:n])
            del data[:n]
            return out

        def frame():
            first, second = take(2)
            length = second & 127
            if length >= 126:
                length = int.from_bytes(take(2 if length == 126 else 8), "big")
            mask = take(4) if second & 128 else bytes(4)
            payload = bytes(b ^ mask[i % 4] for i, b in enumerate(take(length)))
            kind = first & 15
            record["frames"].append(
                {
                    "kind": kind,
                    "data": payload.decode("utf-8", "replace")
                    if kind == 1
                    else base64.b64encode(payload).decode(),
                }
            )
            return kind

        def send(kind, payload):
            size = len(payload)
            head = bytes([128 | kind]) + (
                bytes([size])
                if size < 126
                else bytes([126]) + size.to_bytes(2, "big")
                if size < 65536
                else bytes([127]) + size.to_bytes(8, "big")
            )
            connection.sendall(head + payload)

        for step in entry["ws"]:
            if "send" in step:
                said = step["send"]
                send(
                    1,
                    (
                        said
                        if isinstance(said, str)
                        else json.dumps(said, ensure_ascii=False)
                    ).encode(),
                )
            elif "recv" in step:
                for _ in range(step["recv"]):
                    while frame() not in (1, 2, 8):
                        pass
            elif "close" in step:
                send(8, step["close"].to_bytes(2, "big"))
            elif "silent" in step:
                self.wait(connection, GIVES_UP_S)
        while frame() != 8:
            pass
