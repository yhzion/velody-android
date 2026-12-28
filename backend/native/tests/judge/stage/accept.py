#!/usr/bin/python3 -IB
"""Acceptance judge for the HTTP side of the stage as the Rust program velody-stage.

STAGE_BIN is the absolute path of velody-stage built with --features test-hooks. The reference is the Python director in
STAGE_REPO (default: this checkout). Both run on made-up data in private user, network, process and mount namespaces.
Only judge_cheats.py uses --calibrate NAME instead of STAGE_BIN; today's Python has a known R12 descriptor leak.

Compared: status, every header by name, value and order (Date, Connection and Server are free; Transfer-Encoding: chunked may
stand in for Content-Length), the body byte by byte, and that the line closes after the answer. Where today's answer is the
websockets library's (HEAD, other methods, broken or long heads, a slow caller), plan.md says what the Rust program may do
instead and the row accepts both. An upgrade is asked only whether it is let in (101 or the refusal).

  python3 accept.py               every row
  python3 accept.py R03,R07       some rows
"""

from __future__ import annotations

import hashlib
import hmac
import http.server
import os
import random
import re
import shutil
import signal
import socket
import socketserver
import struct
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.parse import quote, unquote, urlencode

HERE = Path(__file__).resolve().parent
REPO = Path(os.environ.get("STAGE_REPO") or HERE.parents[4]).resolve()
BACKEND = REPO / "backend"
TOKEN = "judge-token-3k9q"  # made up: ~/.config/velody/gateway.token of every world
KEY = "judge-key-7d2m"  # made up: the podcast signing key, another file (podcast_media.py:11)
OWN, PHONE = "100.64.1.2", "100.64.7.7"  # the phone he has named / any other of his tailnet
BY_NAME = "100.64.0.1:8122"  # what a phone calls the stage by
LOCAL = "127.0.0.1:8122"
UPSTREAM = "8.8.8.8"  # a made-up stand-in for the tile source, an address of the namespace only
NAS = "/mnt/nas-home"
ROOT = Path("/mnt/stage-judge")  # created exclusively on a fresh tmpfs, never on the host
MOUNTINFO = str(ROOT / "mountinfo")
NO_TOOLS = "/nonexistent"
ALL_ROWS = [f"R{n:02d}" for n in range(1, 18)]
RUN = [r.strip().upper() for r in os.environ.get("ROWS", "").split(",") if r.strip()] or list(ALL_ROWS)
RESULTS: list[tuple[str, str]] = []
TAG = {True: "PASS", False: "FAIL", None: "SKIP"}
FREE = ("date", "connection", "server")  # made alike by leaving them out (plan.md)
ROW_LIMITS = dict(R01=120, R08=120, R11=120, R12=180, R14=120, R15=180, R17=180)  # backstops: a run alone takes about a third
MIB = 1 << 20
STATUS = re.compile(rb"^HTTP/(1)\.([01]) (\d{3})(?: [^\r\n]*)?$")
EPISODE = "velody-pod-" + "a1" * 16


def report(row: str, ok: bool | None, detail: str = "") -> None:
    RESULTS.append((row, TAG[ok]))
    print(f"{TAG[ok]} {row}{': ' + detail if detail else ''}", flush=True)


def timed(row, run, seconds=30):
    def expired(*_):
        os.write(1, f"TIMEOUT {row}: {seconds:g}s wall limit\n".encode())
        os._exit(124)  # PID 1 exits; the servers, the stub and the sockets die with it.

    previous = signal.signal(signal.SIGALRM, expired)
    old = signal.getitimer(signal.ITIMER_REAL)
    seconds = min(seconds, old[0]) if old[0] else seconds
    signal.setitimer(signal.ITIMER_REAL, seconds)
    started = time.monotonic()
    try:
        return run()
    finally:
        signal.setitimer(signal.ITIMER_REAL, 0)
        signal.signal(signal.SIGALRM, previous)
        if old[0]:
            signal.setitimer(signal.ITIMER_REAL, max(0.001, old[0] - (time.monotonic() - started)))


def free_port() -> int:
    """Below the ports from which connections go out: one of those could sit on it before the server that is given it does."""
    while True:
        port = random.randrange(20000, 32000)
        with socket.socket() as s:
            try:
                s.bind(("127.0.0.1", port))
            except OSError:
                continue
            return port


def run(tool, *args):
    subprocess.run([os.environ[f"_STAGE_{tool.upper()}"], *args], capture_output=True, text=True, check=True, timeout=15)


def alone() -> None:
    """Always nest inside the launcher's namespaces. Killing unshare kills PID 1 and all its children."""
    spaces = [str(os.stat(f"/proc/self/ns/{name}").st_ino) for name in ("net", "mnt", "pid", "user")]
    if "_STAGE_OUTER" not in os.environ:
        env = {key: os.environ[key] for key in ("STAGE_BIN", "STAGE_TIMES", "STAGE_DEBUG", "STAGE_ERR", "ROWS") if key in os.environ}
        env.update(PATH=NO_TOOLS, HOME="/nonexistent", LANG="C.UTF-8", STAGE_REPO=str(REPO), _STAGE_OUTER=",".join(spaces))
        # Resolve just these tools from the caller's allowlist, never pass that PATH to a server.
        for tool in ("unshare", "mount", "umount", "ip"):
            path = shutil.which(tool)
            if not path or not os.path.isabs(path):
                sys.exit(f"missing required namespace tool on PATH: {tool}")
            env[f"_STAGE_{tool.upper()}"] = path
        os.execve(env["_STAGE_UNSHARE"], ["unshare", "-rnmpf", "--kill-child", "--mount-proc", sys.executable, "-IB", str(Path(__file__).resolve()), *sys.argv[1:]], env)
    outer = os.environ.pop("_STAGE_OUTER").split(",")
    if os.getpid() != 1 or socket.if_nameindex() != [(1, "lo")] or len(outer) != len(spaces) or any(a == b for a, b in zip(outer, spaces)):
        sys.exit("refusing to run without fresh network, mount, PID and user namespaces")
    os.umask(0o077)
    try:
        run("mount", "--make-rprivate", "/")
        # Cover the real NAS. Keep all scratch here too: /tmp can contain the checkout and binaries.
        run("mount", "-t", "tmpfs", "-o", "mode=0700,size=900m,nosuid,nodev", "tmpfs", "/mnt")
        ROOT.mkdir(mode=0o700)
        (ROOT / "judge").mkdir()
        os.environ.update(HOME=str(ROOT / "judge"), TMPDIR=str(ROOT))
        os.chdir(ROOT)
        run("ip", "link", "set", "lo", "up")
        for address in (OWN, PHONE, UPSTREAM):
            run("ip", "addr", "add", f"{address}/32", "dev", "lo")
    except subprocess.CalledProcessError as exc:
        sys.exit(f"cannot set up private Stage namespace: {exc}: {exc.stderr.strip()}")


# --- what a caller sees ---------------------------------------------------------------


class Answer:
    """One answer as read. ``headers`` is a list: two of one name are two."""

    def __init__(self, method=b"GET"):
        self.status: int | None = None
        self.headers: list[tuple[str, str]] = []
        self.body = b""
        self.closed = False
        self.note = ""
        self.method = method

    def one(self, name: str) -> str | None:
        return next((v for n, v in self.headers if n.lower() == name.lower()), None)

    def __repr__(self):
        return f"{self.status} {self.headers} {len(self.body)} bytes{'' if self.closed else ', line open'} {self.note}"


def ask(
    port: int, data: bytes, *, source: str | None = None, method=b"GET", head_wait: float = 20.0, eof_wait: float = 2.0, half_close: bool = False, send: bool = True, split_head: bool = False
) -> Answer:
    """One request and its answer, read to the end of the body; ``closed`` says whether the line then closed."""
    a = Answer(method)
    try:
        s = socket.create_connection(("127.0.0.1", port), timeout=15, source_address=(source, 0) if source else None)
    except OSError as exc:
        a.note, a.closed = f"connect {exc.__class__.__name__}", True
        return a
    with s:
        s.settimeout(head_wait)
        try:
            if split_head:
                s.sendall(data[:-2])
                time.sleep(0.5)
                s.sendall(data[-2:])
            elif send:
                s.sendall(data)
            if half_close:
                s.shutdown(socket.SHUT_WR)
            buf = bytearray()
            while b"\r\n\r\n" not in buf and b"\n\n" not in buf:
                part = s.recv(65536)
                if not part:
                    a.closed, a.note = True, "invalid partial response" if buf else "closed without an answer"
                    return a
                buf += part
        except TimeoutError:
            a.note = f"no answer within {head_wait:g}s"
            return a
        except (ConnectionResetError, BrokenPipeError) as exc:
            a.closed, a.note = True, f"reset {exc.__class__.__name__}"
            return a
        head, _, rest = bytes(buf).partition(b"\r\n\r\n")
        lines = head.decode("latin-1").split("\r\n")
        found = STATUS.match(lines[0].encode("latin-1"))
        if not found:
            a.note, a.closed = f"not an answer: {lines[0][:60]!r}", True
            return a
        a.status = int(found[3])
        for line in lines[1:]:
            name, _, value = line.partition(":")
            a.headers.append((name, value.strip(" \t")))
        if a.status == 101:
            a.closed, a.note = True, "101: asked no further"
            return a
        try:
            s.settimeout(eof_wait)
            length = None if method == b"HEAD" else a.one("Content-Length")
            chunked = method != b"HEAD" and (a.one("Transfer-Encoding") or "").lower() == "chunked"
            body = bytearray(rest)
            if length is not None:
                if not re.fullmatch("[0-9]+", length):
                    raise ValueError("bad Content-Length")
                while len(body) < int(length):
                    part = s.recv(65536)
                    if not part:
                        raise EOFError("closed in the body")
                    body += part
                a.body, rest = bytes(body[: int(length)]), bytes(body[int(length) :])
            elif chunked:
                decoded = bytearray()
                while True:
                    while b"\r\n" not in body:
                        if not (part := s.recv(65536)):
                            raise EOFError("missing chunk size")
                        body += part
                    line, _, body = body.partition(b"\r\n")
                    size = int(line.split(b";")[0], 16)
                    while len(body) < size + 2:
                        if not (part := s.recv(65536)):
                            raise EOFError("truncated chunk")
                        body += part
                    if size < 0 or body[size : size + 2] != b"\r\n":
                        raise ValueError("bad chunk framing")
                    decoded += body[:size]
                    del body[: size + 2]
                    if not size:
                        a.body, rest = bytes(decoded), bytes(body)
                        break
            else:
                while part := s.recv(65536):
                    body += part
                a.body, a.closed, rest = bytes(body), True, b""
            if not a.closed and (length is not None or chunked):  # the answer said how long it is: the line must still close
                more = s.recv(1 << 20)
                while more:
                    rest += more
                    more = s.recv(1 << 20)
                a.closed = True
        except (ValueError, EOFError) as exc:
            a.note = f"invalid response body: {exc}"
            return a
        except TimeoutError:
            a.note = a.note or "line open after the answer"
        except (ConnectionResetError, BrokenPipeError) as exc:
            a.closed, a.note = True, a.note or f"reset {exc.__class__.__name__}"
        if rest:
            a.note += f" {len(rest)} bytes beyond the body"
        return a


def req(path, *, host=LOCAL, headers=(), method=b"GET", version=b"HTTP/1.1") -> bytes:
    lines = [] if host is None else [f"Host: {host}"] + list(headers)
    return method + b" " + (path.encode() if isinstance(path, str) else path) + b" " + version + b"\r\n" + "".join(h + "\r\n" for h in lines).encode() + b"\r\n"


UPGRADE = ("Connection: Upgrade", "Upgrade: websocket", "Sec-WebSocket-Version: 13", "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==")
GZ = "Accept-Encoding: gzip"

# --- what differs ----------------------------------------------------------------------


def differs(ref: Answer, cand: Answer, *, allow=(), head_ref: Answer | None = None) -> str | None:
    """What a caller sees differently. ``allow``: statuses the candidate may give where Python closes without an answer
    (methods, broken heads). ``head_ref``: a HEAD the candidate answered must be what its own GET (``head_ref``) said."""
    for side, a in (("python", ref), ("candidate", cand)):
        if a.note.startswith(("connect ", "not an answer", "invalid ")) or "beyond" in a.note:
            return f"{side} {a.note}"
    if head_ref is not None and cand.status is not None:
        # Python silently closes HEAD. Compare an answer with the candidate's own GET first.
        headers = lambda a: [(n.lower(), v) for n, v in a.headers if n.lower() not in FREE]
        if not cand.closed or not head_ref.closed or (cand.status, headers(cand)) != (head_ref.status, headers(head_ref)):
            return f"HEAD answered {cand.status} otherwise than its GET"
        return f"HEAD with {len(cand.body)} bytes of body" if cand.body else None
    if ref.status is None:
        if cand.status is None:
            return None if cand.closed or not ref.closed else f"python closed; candidate {cand.note}"
        return None if cand.closed and cand.status in allow else f"python {ref.note}; candidate answered {cand.status}"
    if cand.status is None:
        return f"python {ref.status}; candidate {cand.note}"
    if ref.status != cand.status:
        return f"status {ref.status} vs {cand.status}"
    if ref.status == 101:
        return None
    rh = [(n.lower(), v) for n, v in ref.headers if n.lower() not in FREE]
    ch = [(n.lower(), v) for n, v in cand.headers if n.lower() not in FREE]
    if (
        ref.status in (200, 206)
        and not any(n == "content-length" for n, _ in ch)
        and [v.lower() for n, v in ch if n == "transfer-encoding"] == ["chunked"]
        and [v for n, v in rh if n == "content-length"] == [str(len(ref.body))]
    ):
        rh = [(n, v) for n, v in rh if n != "content-length"]
        ch = [(n, v) for n, v in ch if n != "transfer-encoding"]
    if rh != ch:
        k = next((k for k, (x, y) in enumerate(zip(rh, ch)) if x != y), min(len(rh), len(ch)))
        return f"headers ({len(rh)} vs {len(ch)}) first apart at {k}: {rh[k : k + 1]} vs {ch[k : k + 1]}"
    if ref.body != cand.body:
        k = next((k for k, (x, y) in enumerate(zip(ref.body, cand.body)) if x != y), min(len(ref.body), len(cand.body)))
        return f"body {len(ref.body)} vs {len(cand.body)} bytes, first apart at {k}"
    return None if cand.closed else f"line open after the answer ({cand.note})"


def C(name: str, path, *headers: str, host=LOCAL, **how) -> tuple:
    return name, req(path, host=host, headers=headers, method=how.get("method", b"GET"), version=how.pop("version", b"HTTP/1.1")), how


def RAW(name: str, data: bytes, **how) -> tuple:
    return name, data, how


def HEAD(name: str, path, *headers: str, host=LOCAL, **how) -> tuple:
    how["method"] = b"HEAD"
    return C(name, path, *headers, host=host, **how)


def both(pair, case):
    began = time.monotonic()
    with ThreadPoolExecutor(max_workers=2) as pool:
        requests = [pool.submit(ask, pair.srv[side].port, case[1], **case[2]) for side in ("ref", "cand")]
        ref, cand = (request.result() for request in requests)
    if os.environ.get("STAGE_TIMES") and time.monotonic() - began > 1.5:
        print(f"  slow {case[0]}: {time.monotonic() - began:.1f}s", flush=True)
    return ref, cand


def check(pair, cases, *, allow=(), head=False) -> list[str]:
    """Every case to both, each side asked at the same time; what differs."""
    bad = []
    for case in cases:
        ref, cand = both(pair, case)
        if os.environ.get("STAGE_DEBUG"):
            print(f"  {case[0]}: {ref.status} {[(n, v[:40]) for n, v in ref.headers if n.lower() not in FREE]} {len(ref.body)}B", flush=True)
        why = differs(ref, cand, allow=allow, head_ref=ask(pair.srv["cand"].port, req(case[1].split(b" ")[1], headers=[]), head_wait=5) if head else None)
        if why:
            bad.append(f"{case[0]}: {why}")
    return bad


def silent(port: int, data: bytes, seconds: float, *, source=None) -> str:
    """Sent, then waited: 'answered', 'closed' or 'open'."""
    with socket.create_connection(("127.0.0.1", port), timeout=10, source_address=(source, 0) if source else None) as s:
        s.sendall(data)
        s.settimeout(seconds)
        try:
            return "answered" if s.recv(1) else "closed"
        except TimeoutError:
            return "open"


# --- the made-up world -------------------------------------------------------------------

PLAYLIST = b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1000\nsub/master.m3u8\nchunk?x=1\n   \nplain.ts\n"
TEXT = "".join(f"const line{i} = {i} * 2; // {'x' * 40}{'y' * (i % 7)}\n" for i in range(160)).encode()
PNG = b"\x89PNG\r\n\x1a\n" + bytes(64)


def seeded_file(path: Path, size: int, seed: int) -> None:
    rng = random.Random(seed)
    with path.open("wb") as f:
        for at in range(0, size, MIB):
            f.write(rng.randbytes(min(MIB, size - at)))


def make_world(root: Path) -> dict:
    """A home, a data folder, the page's folder, a cover and the tile source's answers: made up, and the same twice."""
    home, data, web, ofm = root / "home", root / "data", root / "web", root / "ofm"
    cfg = home / ".config/velody"
    cfg.mkdir(parents=True)
    (cfg / "gateway.token").write_text(TOKEN + "\n")
    nets = cfg / "trusted-nets"
    nets.write_text(f"{OWN}  # his fold\n\n# his tablet, one day\n# 100.64.1.3\n")
    nets.chmod(0o600)
    (root / "key").write_text(KEY + "\n")
    share = home / ".local/share/velody"
    (share / "songs/stage/one").mkdir(parents=True)
    (share / "songs/stage/one/song.m4a").write_bytes(b"la la, la la la")
    (share / "podcasts").mkdir(parents=True)
    (share / "podcasts" / f"{EPISODE}.m4a").write_bytes(bytes(range(256)) * 4)
    (share / "podcasts" / f"velody-pod-{'c3' * 16}.m4a.real").write_bytes(b"a link to the episode")
    (share / "podcasts" / f"velody-pod-{'c3' * 16}.m4a").symlink_to(f"velody-pod-{'c3' * 16}.m4a.real")
    (home / "secret.txt").write_text("secret")
    (home / "stage-secret").mkdir()
    (home / "stage-secret/secret.txt").write_text("secret")
    mats = data / "materials"
    mats.mkdir(parents=True)
    (mats / "fox.webp").write_bytes(bytes(range(200)))
    (mats / "pic.js").write_bytes(TEXT)
    (mats / "kept.json").write_bytes(b'{"kept": true, "n": [1, 2, 3]}\n')
    (mats / "여우.webp").write_bytes("한국어 그림".encode())
    (mats / "empty.bin").write_bytes(b"")
    (mats / "door").symlink_to(home)
    (mats / "link.webp").symlink_to("fox.webp")
    seeded_file(mats / "big.bin", 4 * MIB, 7)
    (data / "secret.txt").write_text("secret")
    (data / "papers").mkdir()
    (data / "papers/kept.html").write_text("<p>his paper</p>")
    (data / "papers/kept.css").write_text("p { color: red }\n")
    (data / "papers-x").mkdir()
    (data / "papers-x/open.html").write_text("<p>open</p>")
    (data / "tiles").mkdir()
    for name in ("index.db", "tile-legacy.webp", "tile-shadow.webp", "tile-x.webp.part"):
        (data / "tiles" / name).write_bytes(b"the tile folder: " + name.encode())
    (data / "fonts/files").mkdir(parents=True)
    (data / "fonts/f.woff2").write_bytes(b"wof2")
    (data / "fonts/files/g.woff2").write_bytes(b"wof2, kept for long")
    shutil.copytree(BACKEND / "stage/web", web, symlinks=True)
    if any(p.is_symlink() and not p.resolve().is_relative_to(web) for p in web.rglob("*")):
        raise RuntimeError("stage web fixture links outside its private copy")
    for name, content in {
        "judge.js": TEXT,
        "judge.css": b"p { color: blue }\n" * 60,
        "judge.json": b'{"a": 1, "b": [true, null]}\n',
        "judge.svg": b'<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4"/></svg>\n',
        "judge.mjs": b"export const x = 1;\n",
        "judge.m3u8": PLAYLIST,
        "judge.glb": b"glTF" + bytes(12),
        "judge.ts": bytes(188) * 2,
        "judge.unknownext": b"?",
        "judge.txt": b"plain\n",
        "empty.txt": b"",
    }.items():
        (web / name).write_bytes(content)
    cover = root / "cover/sleeve.webp"
    cover.parent.mkdir()
    cover.write_bytes(b"the cover picture")
    for name, content in {
        "planet": b'{"type": "FeatureCollection"}',
        "styles/bright": b'{"version": 8}',
        "styles/slow": b'SLEEP:9\n{"late": true}',
        "planet/2025-01-01/3/4/5.pbf": bytes(range(256)) * 300,
        "sprites/bright/bright.json": b'{"a": {}}',
        "sprites/bright/bright.png": PNG,
        "fonts/Noto Sans/0-255.pbf": bytes(1000),
        "natural_earth/1/2.png": PNG + b"2",
        "natural_earth/land/110m/3.png": PNG,
    }.items():
        ofm.mkdir(exist_ok=True)
        place = ofm / quote(name, safe="")  # flat: "planet" the file and planet/… the tiles are both there
        place.write_bytes(content)
    for i, path in enumerate(sorted(p for p in root.rglob("*") if p.is_file() and not p.is_symlink())):  # one time per file, the same in both worlds
        os.utime(path, ns=(1_700_000_000_000_000_000 + i * 7_000_000_000,) * 2)
    return dict(root=root, home=home, data=data, web=web, ofm=ofm, cover=cover, nets=nets, token=cfg / "gateway.token", key=root / "key")


def named_pass() -> str:
    return hmac.new(TOKEN.encode(), b"the phone he has named", "sha256").hexdigest()


def signed(episode=EPISODE, *, until=None, play="b" * 32, key=KEY, path=None, **more) -> str:
    path = path or f"/podcasts/{episode}.m4a"
    until = until or str(int(time.time()) + 600)
    return path + "?" + urlencode({"until": until, "play": play, "sig": hmac.digest(key.encode(), f"velody-podcast-v1\n{path}\n{until}\n{play}".encode(), "sha256").hex(), **more})


class Upstream(http.server.BaseHTTPRequestHandler):
    """The tile source, made up: the files of a folder; /broken is a 500; a file beginning SLEEP:<n> comes n seconds late."""

    def do_GET(self):
        name = unquote(self.path)
        self.server.hits.append((name, self.headers.get("User-Agent")))
        path = self.server.folder / quote(name.lstrip("/"), safe="")
        if name.startswith("/broken") or not path.is_file():
            self.send_response(500 if name.startswith("/broken") else 404)
        else:
            body = path.read_bytes()
            if body.startswith(b"SLEEP:"):
                time.sleep(int(body[6 : body.index(b"\n")]))
                body = body[body.index(b"\n") + 1 :]
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        self.send_header("Content-Length", "0")
        self.end_headers()

    def log_message(self, *_):
        pass


class UpstreamServer(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def server_bind(self):
        # HTTPServer normally attempts reverse DNS even for a numeric bind address.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address

    def handle_error(self, *_):
        pass  # a caller that gave up (the slow piece outlives the 8 s) is no news


# --- the two servers ----------------------------------------------------------------------


def env_for(world: dict, port: int, stub_port: int, *, nas: str | None = None, doors=True) -> dict[str, str]:
    tmp = world["root"] / "tmp"
    tmp.mkdir()
    env = {
        "PATH": NO_TOOLS,
        "HOME": str(world["home"]),
        "TMPDIR": str(tmp),
        "CUE_DATA": str(world["data"]),
        "CUE_PORT": str(port),
        "LANG": "C.UTF-8",
        "PYTHONDONTWRITEBYTECODE": "1",
        "STAGE_NS": "1",
        "STAGE_REPO": str(REPO),
        "WEBSOCKETS_SERVER": "velody-stage",
        "STAGE_DEBUG": os.environ.get("STAGE_DEBUG", ""),
        "VELODY_GATEWAY_TOKEN_FILE": str(world["key"]),
        "VELODY_STAGE_WEB": str(world["web"]),
        "VELODY_OFM_SOURCE": f"http://{UPSTREAM}:{stub_port}/",
    }
    if doors:
        env |= {
            "VELODY_TEST_COVER": str(world["cover"]),
            "VELODY_TEST_APPS": "fold",
            "VELODY_TEST_CASTING": "1",
            "VELODY_TEST_PAINTING": "tile-slow.webp,pic-wait.webp",
            "VELODY_TEST_MOUNTINFO": MOUNTINFO,
        }
    if nas:
        env |= {"CUE_TEXTURES": nas, "CUE_ASSET_MOUNT": NAS, "CUE_ASSET_SOURCE": "//nas/textures"}
    return env


class Server:
    def __init__(self, proc: subprocess.Popen, port: int):
        self.proc, self.port, self.pid, self.up = proc, port, proc.pid, False


def start(argv, env, port, *, wait=40.0) -> Server:
    with tempfile.TemporaryFile(dir=env["TMPDIR"]) as log:
        proc = subprocess.Popen(argv, env=env, cwd=env["HOME"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, start_new_session=True, stderr=log)
        srv = Server(proc, port)
        end, began = time.monotonic() + wait, time.monotonic()
        while time.monotonic() < end and proc.poll() is None:
            if ask(port, req("/casting", host="127.0.0.1:1"), head_wait=1).status is not None:
                srv.up = True
                break
            time.sleep(0.1)
        if not srv.up:
            if proc.poll() is None:
                srv.reason = f"still running after {wait:g}s"
            else:
                log.seek(max(0, os.fstat(log.fileno()).st_size - 600))
                detail = log.read().decode(errors="replace").strip().splitlines()
                srv.reason = f"exit {proc.returncode}: {detail[-1] if detail else 'set STAGE_ERR=1 for stderr'}"
                if detail and os.environ.get("STAGE_ERR"):
                    print("\n".join(detail), file=sys.stderr, flush=True)
    if os.environ.get("STAGE_TIMES"):
        print(f"  started {Path(argv[0]).name} {' '.join(argv[-2:])} on {port}: {'up' if srv.up else 'DOWN'} after {time.monotonic() - began:.1f}s", flush=True)
    return srv


def end(srv: Server, wait=3.0) -> bool:
    """Kills what we started, its whole group; True when it is gone."""
    if srv.proc.poll() is None:
        try:
            os.killpg(srv.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
    try:
        srv.proc.wait(wait)
    except subprocess.TimeoutExpired:
        return False
    return True


PYTHON = [sys.executable, "-IB", str(HERE / "cheats.py"), "--serve"]


class CandidateStartup(RuntimeError):
    """Only a failed candidate start with a responding oracle is a row verdict."""


class Pair:
    """The Python director and the candidate, each on a world of its own, asked the same."""

    def __init__(self, cand_argv, *, nas=None, env=None, doors=True, name="pair", ref_variant="today", prepare=None, down=False, unset=()):
        """``down``: both are expected to end at once (a setting the stage cannot read); ``prepare``: a world changed before the start."""
        self.root = Path(tempfile.mkdtemp(prefix=f"{name}-", dir=ROOT))
        self.srv, self.stub, self.world, self.down = {}, {}, {}, down
        try:
            for side in ("ref", "cand"):
                world = self.world[side] = make_world(self.root / side)
                if prepare:
                    prepare(world)
                stub = UpstreamServer((UPSTREAM, 0), Upstream)
                stub.folder, stub.hits = world["ofm"], []
                threading.Thread(target=stub.serve_forever, args=(0.1,), daemon=True).start()
                self.stub[side] = stub
                port = free_port()
                settings = env_for(world, port, stub.server_port, nas=nas, doors=doors) | (env or {})
                for key in unset:
                    settings.pop(key, None)
                argv = [*PYTHON, ref_variant] if side == "ref" else cand_argv
                srv = self.srv[side] = start(argv, settings, port, wait=8 if down else 40)
                if down:
                    try:
                        srv.proc.wait(8)
                    except subprocess.TimeoutExpired:
                        pass
                elif not srv.up:
                    if side == "ref":
                        raise RuntimeError(f"Python director did not answer: {srv.reason}")
                    # Distinguish a service listening on its default port from one that never started.
                    if srv.proc.poll() is None and port != 8122 and ask(8122, req("/casting"), head_wait=1).status == 200:
                        raise CandidateStartup("the candidate answered /casting on 8122 instead of CUE_PORT")
                    raise CandidateStartup(f"the candidate did not answer on its port where the Python director does ({srv.reason})")
        except Exception:
            self.stop()
            raise

    def stop(self) -> list[str]:
        left = []
        for srv in self.srv.values():
            if not end(srv):
                left.append(f"{srv.pid} still running")
            elif not self.down and srv.up and srv.proc.returncode != -signal.SIGKILL:
                left.append(f"{srv.pid} exited unexpectedly ({srv.proc.returncode})")
        for stub in self.stub.values():
            stub.shutdown()
            stub.server_close()
        shutil.rmtree(self.root)
        return left


# --- rows, one function per subject -------------------------------------------------------

FOX = "/media/materials/fox.webp"


def tag(world: dict, relative: str) -> str:
    info = (world["data"] / relative if not relative.startswith(("web/", "home/")) else world["root"] / relative).stat()
    return f'"{info.st_mtime_ns:x}-{info.st_size:x}"'


def web_tag(world: dict, name: str) -> str:
    info = (world["web"] / name).stat()
    return f'"{info.st_mtime_ns:x}-{info.st_size:x}"'


def row(name, bad, detail=""):
    report(name, not bad, "; ".join(bad[:3]) or detail)


def row_r01(pair):  # rules 06, 07, 08, 16, 18, 35, 39, 43: the page, its things, their types and how long they may be kept
    paths = [
        "/",
        "/index.html",
        "/stage.js",
        "/judge.js",
        "/judge.css",
        "/judge.json",
        "/judge.svg",
        "/judge.mjs",
        "/core.wasm",
        "/matter.webp",
        "/judge.glb",
        "/judge.ts",
        "/judge.m3u8",
        "/judge.unknownext",
        "/judge.txt",
        "/empty.txt",
        "/nav.css",
        "/vendor/three.core.js",
        "/?app=1&device=fold",
    ]
    bad = check(pair, [C(p, p) for p in paths] + [C("page-before-gz", "/", GZ)])
    for side in ("ref", "cand"):  # the page changed: another policy by its new time, another squeezed copy (rules 08, 39)
        page = pair.world[side]["web"] / "index.html"
        changed, replacements = re.subn(r'("three"\s*:\s*"[^"]+")', r'\1,"x":"./x.js"', page.read_text(), count=1)
        if not replacements:
            raise RuntimeError("cannot change the page's import map")
        page.write_text(changed)
        os.utime(page, ns=(1_800_000_000_000_000_000,) * 2)
    bad += check(pair, [C("page-changed", "/"), C("page-changed-gz", "/", GZ), C("page-changed-tag", "/index.html", f"If-None-Match: {web_tag(pair.world['ref'], 'index.html')}")])
    row("R01", bad, f"{len(paths) + 4} files: type, keeping, policy, length")


def row_r02(pair):  # rules 09, 12, 13, 15, 24, 26, 27: the gate from this machine
    T = TOKEN
    cases = [
        C("home", "/"),
        C("home-no-host", "/", host=None),
        C("home-localhost", "/", host="localhost:8122"),
        C("home-name", "/", host="velody.example"),
        C("home-tunnel", "/", host="abc.trycloudflare.com"),
        C("home-empty-host", "/", host=""),
        C("home-bracket", "/", host="[evil"),
        C("home-v6", "/", host="[::1]:8122"),
        C("home-127-1", "/", host="127.0.0.1.1:8122"),
        C("home-origin-same", "/", f"Origin: http://{LOCAL}"),
        C("home-origin-port", "/", "Origin: http://127.0.0.1:3000"),
        C("home-origin-null", "/", "Origin: null"),
        C("home-origin-evil-token", f"/?token={T}", "Origin: https://evil.example"),
        C("home-origin-name", "/", "Origin: http://velody.example:8122", host="velody.example:8122"),
        C("home-origin-scheme", "/", f"Origin: https://{LOCAL}"),
        C("home-origin-path", "/", f"Origin: http://{LOCAL}/x"),
        C("control", "/control", *UPGRADE),
        C("control-origin", "/control", *UPGRADE, f"Origin: http://{LOCAL}"),
        C("control-token", f"/control?token={T}", *UPGRADE),
        C("control-name", "/control", *UPGRADE, host="velody.example"),
        C("control-no-host", "/control", *UPGRADE, host=None),
        C("control-localhost", "/control", *UPGRADE, host="localhost:5"),
        C("casting", "/casting"),
        C("casting-origin", "/casting", f"Origin: http://{LOCAL}"),
        C("casting-token", f"/casting?token={T}"),
        C("casting-name", "/casting", host="velody.example"),
        C("casting-post", "/casting", method=b"POST"),
        C("token", f"/?token={T}"),
        C("token-blank", "/?token="),
        C("token-wrong", "/?token=wrong"),
        C("token-tail", f"/?token={T}x"),
        C("token-head", f"/?token={T[:-1]}"),
        C("token-other-key", f"/?other={T}"),
        C("token-space", f"/?token={T}%20"),
        C("token-cookie", "/stage.js", f"Cookie: velody={T}"),
        C("token-cookie-wrong", "/stage.js", "Cookie: velody=wrong"),
        C("token-query-over-cookie", f"/?token={T}", "Cookie: velody=wrong"),
        C("token-cookie-over-query", "/?token=wrong", f"Cookie: velody={T}"),
        C("token-crlf", "/?token=x%0d%0aX-Evil:%201"),
        C("remote-other-key", f"/?other={T}", source=PHONE, host=BY_NAME),
        C("remote-query-first", "/?token=wrong", f"Cookie: velody={T}", source=PHONE, host=BY_NAME),
        C("token-paper", f"/media/papers/kept.html?token={T}"),
        C("token-podcast", f"/podcasts/{EPISODE}.m4a?token={T}"),
        C("ws", "/ws?device=fold", *UPGRADE),
        C("cast", "/cast?device=fold", *UPGRADE),
        C("eyes", "/eyes", *UPGRADE),
        C("watch", "/x?watch=fold", *UPGRADE),
        C("page-ws", "/whatever?device=fold", *UPGRADE),
        C("ws-no-upgrade", "/ws?device=fold"),
        C("ws-origin-same", "/ws?device=fold", *UPGRADE, f"Origin: http://{LOCAL}"),
        C("ws-origin-evil", "/ws?device=fold", *UPGRADE, "Origin: null"),
        C("control-phone-token", f"/control?token={T}", *UPGRADE, source=PHONE, host=BY_NAME),
        C("casting-phone-token", f"/casting?token={T}", source=PHONE, host=BY_NAME),
        C("token-is-key", f"/?token={KEY}"),
        C("control-origin-token", "/control", *UPGRADE, f"Origin: http://{LOCAL}", f"Cookie: velody={T}"),
    ]
    row("R02", check(pair, cases, allow=(400, 405, 426, 501)), f"{len(cases)} callers from loopback")


def row_r03(pair):  # rules 10, 11, 14, 37, 48: the phone he has named, and any other
    T, named = TOKEN, f"velody-named={named_pass()}"
    own = [
        C("home", "/", source=OWN, host=BY_NAME),
        C("home-name", "/", source=OWN, host="velody.example:8122"),
        C("home-empty-host", "/", source=OWN, host=""),
        C("home-localhost", "/", source=OWN, host="localhost:8122"),
        C("home-loopback-host", "/", source=OWN, host=LOCAL),
        C("home-origin-evil", "/", "Origin: https://evil.example", source=OWN, host=BY_NAME),
        C("home-origin-null", "/", "Origin: null", source=OWN, host=BY_NAME),
        C("home-origin-same", "/", f"Origin: http://{BY_NAME}", source=OWN, host=BY_NAME),
        C("home-origin-other", "/", f"Origin: http://{OWN}:8122", source=OWN, host=BY_NAME),
        C("ws", "/ws?app=1&device=fold", *UPGRADE, source=OWN, host=BY_NAME),
        C("cast", "/cast?device=fold", *UPGRADE, source=OWN, host=BY_NAME),
        C("cast-blank", "/cast?device=", *UPGRADE, source=OWN, host=BY_NAME),
        C("cast-name-host", "/cast?device=fold", *UPGRADE, source=OWN, host="velody.example:8122"),
        C("cast-origin-evil", "/cast?device=fold", *UPGRADE, "Origin: https://evil.example", source=OWN, host=BY_NAME),
        C("script", "/stage.js", source=OWN, host=BY_NAME),
        C("script-named", "/stage.js", f"Cookie: {named}", source=OWN, host=BY_NAME),
        C("script-named-wrong", "/stage.js", "Cookie: velody-named=x", source=OWN, host=BY_NAME),
        C("script-named-blank", "/stage.js", "Cookie: velody-named=", source=OWN, host=BY_NAME),
        C("script-token", "/stage.js", "Cookie: velody-named=x", f"Cookie: velody={T}", source=OWN, host=BY_NAME),
        C("picture", "/media/materials/fox.webp", f"Cookie: {named}", source=OWN, host=BY_NAME),
        C("picture-no-pass", "/media/materials/fox.webp", source=OWN, host=BY_NAME),
        C("picture-origin", "/media/materials/fox.webp", f"Cookie: {named}", f"Origin: http://{BY_NAME}", source=OWN, host=BY_NAME),
        C("paper", "/media/papers/kept.html", f"Cookie: {named}", source=OWN, host=BY_NAME),
        C("control", "/control", *UPGRADE, source=OWN, host=BY_NAME),
        C("control-named", "/control", *UPGRADE, f"Cookie: {named}", source=OWN, host=BY_NAME),
        C("casting", "/casting", source=OWN, host=BY_NAME),
        C("casting-named", "/casting", f"Cookie: {named}", source=OWN, host=BY_NAME),
        C("cover", "/cover?title=T&artist=A", source=OWN, host=BY_NAME),
        C("home-gz", "/", GZ, source=OWN, host=BY_NAME),
        C("home-tag", "/", f"If-None-Match: {web_tag(pair.world['ref'], 'index.html')}", source=OWN, host=BY_NAME),
    ]
    phone = [
        C("home", "/", source=PHONE, host=BY_NAME),
        C("ws", "/ws?device=fold", *UPGRADE, source=PHONE, host=BY_NAME),
        C("script", "/stage.js", source=PHONE, host=BY_NAME),
        C("script-named", "/stage.js", f"Cookie: {named}", source=PHONE, host=BY_NAME),
        C("home-token", f"/?token={T}", source=PHONE, host=BY_NAME),
        C("script-token", f"/stage.js?token={T}", source=PHONE, host=BY_NAME),
        C("casting-token", f"/casting?token={T}", source=PHONE, host=BY_NAME),
        C("control-token", f"/control?token={T}", *UPGRADE, source=PHONE, host=BY_NAME),
        C("home-origin-same", "/", f"Origin: http://{BY_NAME}", source=PHONE, host=BY_NAME),
        C("ws-token", f"/ws?device=fold&token={T}", *UPGRADE, source=PHONE, host=BY_NAME),
        C("home-loopback-host-token", f"/?token={T}", source=PHONE, host=LOCAL),
    ]
    bad = check(pair, own + phone, allow=(400, 405, 426, 501))
    row("R03", bad, f"{len(own)} asks of the named phone, {len(phone)} of another")


def row_r04(pair):  # rule 22, 24: a browser beside the phone's app is sent to look on
    cases = [
        C("redirect", "/?device=fold"),
        C("app", "/?device=fold&app=1"),
        C("app-0", "/?device=fold&app=0"),
        C("app-blank", "/?device=fold&app="),
        C("app-bare", "/?device=fold&app"),
        C("other", "/?device=other"),
        C("none", "/"),
        C("first-wins", "/?device=a&device=fold"),
        C("query-kept", "/?device=fold&foo=bar+baz&x=1"),
        C("watch-replaced", "/?device=fold&watch=x"),
        C("blank-dropped", "/?device=fold&foo="),
        C("decoded", "/?device=%66old"),
        C("unicode", "/?device=fold&foo=%EA%B8%80"),
        C("token-too", f"/?device=fold&token={TOKEN}"),
        C("from-phone", "/?device=fold", source=PHONE, host=BY_NAME),
        C("from-own", "/?device=fold", source=OWN, host=BY_NAME),
        C("redirect-gz", "/?device=fold", GZ),
        C("redirect-range", "/?device=fold", "Range: bytes=0-3"),
    ]
    row("R04", check(pair, cases), f"{len(cases)} openings of the page")


def row_r05(pair):  # rules 01-05, 23, 25, 26: what is let in as a socket
    cases = [
        C("control", "/control", *UPGRADE),
        C("control-query", "/control?token=x&device=fold", *UPGRADE),
        C("control-phone", "/control", *UPGRADE, source=PHONE, host=BY_NAME),
        C("cast-device", "/cast?device=fold", *UPGRADE),
        C("cast-watch", "/cast?watch=fold&device=x", *UPGRADE),
        C("cast-neither", "/cast", *UPGRADE),
        C("cast-blank", "/cast?device=&watch=", *UPGRADE),
        C("eyes", "/eyes", *UPGRADE),
        C("eyes-device", "/eyes?device=tool", *UPGRADE),
        C("watch-blank", "/x?watch=", *UPGRADE),
        C("watch-first", "/x?watch=a&watch=b", *UPGRADE),
        C("watch-and-device", "/?watch=x&device=fold", *UPGRADE),
        C("page", "/whatever?device=fold", *UPGRADE),
        C("page-app", "/x?app=1&device=fold", *UPGRADE),
        C("page-app-01", "/x?app=01&device=fold", *UPGRADE),
        C("page-app-twice", "/x?app=1&app=0&device=fold", *UPGRADE),
        C("page-index", "/index.html", *UPGRADE),
        C("casting-upgrade", "/casting", *UPGRADE),
        C("file-with-upgrade", "/stage.js", *UPGRADE),
        C("extensions", "/cast?device=fold", *UPGRADE, "Sec-WebSocket-Extensions: permessage-deflate; client_max_window_bits"),
        C("podcast-upgrade", signed(), *UPGRADE),
        C("podcast-plain", signed()),
        C("post-upgrade", "/ws?device=fold", *UPGRADE, method=b"POST"),
        C("get-10", "/ws?device=fold", *UPGRADE, version=b"HTTP/1.0"),
        C("cast-from-phone", "/cast?device=fold", *UPGRADE, source=PHONE, host=BY_NAME),
        C("eyes-foreign", "/eyes", *UPGRADE, "Origin: null"),
        C("casting-from-own", "/casting", *UPGRADE, source=OWN, host=BY_NAME),
    ]
    row("R05", check(pair, cases, allow=(400, 405, 426, 501)), f"{len(cases)} openings, let in or refused")


def row_r06(pair):  # rules 16, 18, 29, 32, 63: files, folders, escapes, how long they may be kept
    paths = [
        "/../common.py",
        "/web/../../common.py",
        "/media/../secret.txt",
        "/media/../stage-secret/secret.txt",
        "/media//materials/fox.webp",
        "/media/./materials/fox.webp",
        "/media/materials/../materials/fox.webp",
        "/media/materials/../../.config/velody/gateway.token",
        "/media/materials/door/secret.txt",
        "/media/materials/link.webp",
        "/media/%2e%2e/secret.txt",
        "/media/..%2fsecret.txt",
        "/media/materials",
        "/media/",
        "/media",
        "/fonts/../../secret.txt",
        "/fonts/files",
        "/fonts/files/",
        "/fonts/files/g.woff2",
        "/fonts/f.woff2",
        "/songs/../../secret.txt",
        "/songs/one",
        "/songs/one/song.m4a",
        "/songs/one/../one/song.m4a",
        "/media/materials/여우.webp",
        "/media/materials/%EC%97%AC%EC%9A%B0.webp",
        "/media/materials/none.webp",
        "/media/materials/empty.bin",
        "/media/materials/pic.js",
        "/media/materials/kept.json",
        "/media/materials/fox.webp/",
        "/nothing",
        "/web/index.html",
        "/stage/web/index.html",
        "/./index.html",
        "//index.html",
        "/index.html/",
        "/vendor/nope.js",
        "/favicon.ico",
        "/media/secret.txt",
        "/media/papers",
        "/media/papers-x/open.html",
        "/media/materials/big.bin",
        "/%FF",
        "/media/materials/door",
        "/fonts/../materials/fox.webp",
        "/songs/one/song.m4a/",
        "/media/materials/FOX.WEBP",
        "/judge.unknownext",
        "/empty.txt",
    ]
    row("R06", check(pair, [C(p, p) for p in paths]), f"{len(paths)} paths")


def row_r07(pair):  # rules 33, 38, 64: the tag and 304
    w = pair.world["ref"]
    fox, page, script, song = tag(w, "materials/fox.webp"), web_tag(w, "index.html"), web_tag(w, "stage.js"), tag(w, "home/.local/share/velody/songs/stage/one/song.m4a")
    paper, js, podcast = tag(w, "papers/kept.html"), tag(w, "materials/pic.js"), tag(w, "home/.local/share/velody/podcasts/" + EPISODE + ".m4a")
    named = f"velody-named={named_pass()}"
    cases = [
        C("fox", FOX, f"If-None-Match: {fox}"),
        C("fox-weak", FOX, f"If-None-Match: W/{fox}"),
        C("fox-star", FOX, "If-None-Match: *"),
        C("fox-list", FOX, f'If-None-Match: {fox}, "x"'),
        C("fox-list-2", FOX, f'If-None-Match: "x", {fox}'),
        C("fox-other", FOX, 'If-None-Match: "1-1"'),
        C("fox-space", FOX, f"If-None-Match: {fox} "),
        C("fox-unquoted", FOX, "If-None-Match: 1-1"),
        C("page", "/", f"If-None-Match: {page}"),
        C("page-token", f"/?token={TOKEN}", f"If-None-Match: {page}"),
        C("page-own", "/", f"If-None-Match: {page}", source=OWN, host=BY_NAME),
        C("script-gz", "/stage.js", f"If-None-Match: {script}", GZ),
        C("script-range", "/stage.js", f"If-None-Match: {script}", "Range: bytes=0-3"),
        C("song", "/songs/one/song.m4a", f"If-None-Match: {song}"),
        C("paper", f"/media/papers/kept.html?token={TOKEN}", f"If-None-Match: {paper}"),
        C("paper-own", "/media/papers/kept.html", f"If-None-Match: {paper}", f"Cookie: {named}", source=OWN, host=BY_NAME),
        C("pic-gz", "/media/materials/pic.js", f"If-None-Match: {js}", GZ),
        C("podcast", signed(), f"If-None-Match: {podcast}"),
        C("m3u8", f"/judge.m3u8?token={TOKEN}", f"If-None-Match: {web_tag(w, 'judge.m3u8')}"),
        C("empty", "/empty.txt", f"If-None-Match: {web_tag(w, 'empty.txt')}"),
    ]
    row("R07", check(pair, cases), f"{len(cases)} tags asked again")


def row_r08(pair):  # rules 39, 40, 42, 43: gzip and ranges
    gz = [
        C(n, p, h)
        for n, p in [(p, p) for p in ("/judge.js", "/stage.js", "/judge.css", "/judge.json", "/judge.svg", "/judge.mjs", "/", "/media/materials/pic.js", "/media/materials/kept.json")]
        for n, h in (
            (n + "-gz", GZ),
            (n + "-xgzip", "Accept-Encoding: xgzip"),
            (n + "-upper", "Accept-Encoding: GZIP"),
            (n + "-q0", "Accept-Encoding: deflate, gzip;q=0"),
            (n + "-br", "Accept-Encoding: br"),
        )
    ]
    plain = [
        C(n + "-gz", n, GZ) for n in ("/matter.webp", "/judge.m3u8?token=" + TOKEN, "/core.wasm", "/media/tiles/tile-legacy.webp", FOX, "/songs/one/song.m4a", signed(), "/judge.glb", "/judge.ts")
    ]
    ranges = [
        ("all", "bytes=0-199"),
        ("part", "bytes=10-19"),
        ("open", "bytes=150-"),
        ("over", "bytes=190-900"),
        ("one", "bytes=0-0"),
        ("last", "bytes=199-199"),
        ("past", "bytes=200-"),
        ("last-one", "bytes=199-"),
        ("suffix", "bytes=-5"),
        ("backwards", "bytes=5-4"),
        ("multi", "bytes=0-1,3-4"),
        ("empty", "bytes="),
        ("dash", "bytes=-"),
        ("letters", "bytes=abc"),
        ("space", "bytes= 0-1"),
        ("sixteen", "bytes=0000000000000005-10"),
        ("fifteen", "bytes=000000000000005-000000000000010"),
        ("big-end", "bytes=0-999999999999999"),
        ("none", "bytes=0-"),
        ("equals", "bytes=0-1=2"),
    ]
    on = [C(f"{n}-{r}", p, h) for p in (FOX, "/media/materials/empty.bin", "/empty.txt", "/judge.js", "/media/materials/big.bin", "/songs/one/song.m4a") for n, r in ranges for h in [f"Range: {r}"]]
    on = [c for c in on if "big.bin" not in c[1].decode() or c[0].endswith(("-part", "-all", "-open", "-over", "-past"))]
    on += [
        C("big-mid", "/media/materials/big.bin", "Range: bytes=1000000-1000063"),
        C("big-last", "/media/materials/big.bin", f"Range: bytes={4 * MIB - 10}-{4 * MIB - 1}"),
        C("big-after", "/media/materials/big.bin", f"Range: bytes={4 * MIB}-"),
        C("gz-range", "/judge.js", GZ, "Range: bytes=0-9"),
        C("gz-range-past", "/judge.js", GZ, "Range: bytes=10-"),
        C("gz-suffix", "/judge.js", GZ, "Range: bytes=-100"),
        C("gz-backwards", "/judge.js", GZ, "Range: bytes=9-0"),
        C("range-crlf", FOX, "Range: bytes=0-1\r\nX: y"),
        RAW("range-nonascii", req(FOX)[:-2] + b"Range: bytes=0-\xff\r\n\r\n"),
    ]
    row("R08", check(pair, gz + plain + on, allow=(400,)), f"{len(gz) + len(plain)} gzip asks, {len(on)} ranges")


def row_r09(pair):  # rule 41: the list of parts carries the token to its parts
    T = TOKEN
    named = f"velody-named={named_pass()}"
    cases = [
        C("list", f"/judge.m3u8?token={T}"),
        C("list-plain", "/judge.m3u8"),
        C("list-wrong-token", "/judge.m3u8?token=x"),
        C("list-other-key", f"/judge.m3u8?other={T}"),
        C("list-cookie", "/judge.m3u8", f"Cookie: velody={T}"),
        C("list-own", "/judge.m3u8", f"Cookie: {named}", source=OWN, host=BY_NAME),
        C("list-own-token", f"/judge.m3u8?token={T}", source=OWN, host=BY_NAME),
        C("list-range", f"/judge.m3u8?token={T}", "Range: bytes=42-"),
        C("list-range-plain", "/judge.m3u8", "Range: bytes=42-"),
        C("list-gz", f"/judge.m3u8?token={T}", GZ),
        C("list-range-mid", f"/judge.m3u8?token={T}", "Range: bytes=42-59"),
        C("list-range-206", f"/judge.m3u8?token={T}", "Range: bytes=60-"),
        C("list-range-past", f"/judge.m3u8?token={T}", "Range: bytes=1000-"),
        C("parts-plain", "/plain.ts"),
        C("comment", "/judge.m3u8?token="),
    ]
    row("R09", check(pair, cases), f"{len(cases)} lists")


def row_r10(pair):  # rules 23, 49-51, 53: podcasts by their signature only
    other = "velody-pod-" + "c3" * 16
    cases = [
        C("signed", signed()),
        C("signed-range", signed(), "Range: bytes=0-9"),
        C("signed-range-over", signed(), "Range: bytes=1000-"),
        C("signed-gz", signed(), GZ),
        C("signed-from-phone", signed(), source=PHONE, host=BY_NAME),
        C("signed-origin-evil", signed(), "Origin: https://evil.example"),
        C("signed-host-name", signed(), host="velody.example"),
        C("signed-token-key-too", signed() + f"&token={TOKEN}"),
        C("expired", signed(until="1000")),
        C("far", signed(until="999999999999")),
        C("thirteen", signed(until="1000000000000")),
        C("play-short", signed(play="b" * 31)),
        C("play-upper", signed(play="B" * 32)),
        C("sig-upper", signed()[:-63] + signed()[-62:].upper()),
        C("sig-short", signed()[:-1]),
        C("other-path", signed(path=f"/podcasts/{other}.m4a")),
        C("extra-field", signed() + "&x=1"),
        C("twice", signed() + f"&until={int(time.time()) + 600}"),
        C("blank-until", f"/podcasts/{EPISODE}.m4a?until=&play={'b' * 32}&sig={signed()[-64:]}"),
        C("order", f"/podcasts/{EPISODE}.m4a?sig={signed()[-64:]}&until={int(time.time()) + 600}&play={'b' * 32}"),
        C("symlink", signed(other)),
        C("no-query", f"/podcasts/{EPISODE}.m4a"),
        C("token", f"/podcasts/{EPISODE}.m4a?token={TOKEN}"),
        C("slash", f"/podcasts/{EPISODE}.m4a/"),
        C("upper", f"/podcasts/{EPISODE.upper()}?" + signed().split("?")[1]),
        C("short", f"/podcasts/velody-pod-{'a1' * 15}.m4a?" + signed().split("?")[1]),
        C("other-shape", "/podcasts/x.m4a"),
        C("folder", "/podcasts/"),
        C("mp3", f"/podcasts/{EPISODE}.mp3"),
        C("other-shape-signed", signed(path="/podcasts/x.m4a")),
        C("other-shape-signed-slash", signed(path=f"/podcasts/{EPISODE}.m4a/")),
        C("missing-file", signed("velody-pod-" + "d4" * 16)),
        C("query-in-path", f"/podcasts/{EPISODE}.m4a%3F?" + signed().split("?")[1]),
        C("wrong-key", signed(key="another key")),
    ]
    row("R10", check(pair, cases), f"{len(cases)} playback addresses")


def row_r11(pair):  # rules 28, 60-62: the map's pieces
    cases = [
        C("planet", "/ofm/planet"),
        C("planet-gz", "/ofm/planet", GZ),
        C("style", "/ofm/styles/bright"),
        C("style-xgzip", "/ofm/styles/bright", "Accept-Encoding: xgzip"),
        C("tile", "/ofm/planet/2025-01-01/3/4/5.pbf"),
        C("tile-gz", "/ofm/planet/2025-01-01/3/4/5.pbf", GZ),
        C("tile-plain", "/ofm/planet/2025-01-01/3/4/5.pbf", "Accept-Encoding: br"),
        C("sprite-json", "/ofm/sprites/bright/bright.json"),
        C("sprite-png", "/ofm/sprites/bright/bright.png", GZ),
        C("font", "/ofm/fonts/Noto%20Sans/0-255.pbf", GZ),
        C("font-raw-space", "/ofm/fonts/Noto Sans/0-255.pbf"),
        C("earth", "/ofm/natural_earth/1/2.png", GZ),
        C("earth-deep", "/ofm/natural_earth/land/110m/3.png"),
        C("decoded", "/ofm/%73tyles/bright"),
        C("decoded-twice", "/ofm/styles%2Fbright"),
        C("empty", "/ofm/"),
        C("root", "/ofm"),
        C("slash", "/ofm/planet/"),
        C("style-slash", "/ofm/styles/bright/"),
        C("style-extra", "/ofm/styles/bright/extra"),
        C("tile-short", "/ofm/planet/3/4/5.pbf"),
        C("tile-long", "/ofm/planet/2025-01-01/123/4/5.pbf"),
        C("tile-deep", "/ofm/planet/2025-01-01/12345678/4/5.pbf"),
        C("dots", "/ofm/planet/../x"),
        C("up", "/ofm/../planet"),
        C("word-dot", "/ofm/styles/bright.js"),
        C("earth-word-end", "/ofm/natural_earth/land/110m/x.png"),
        C("earth-many", "/ofm/natural_earth/1/2/3.png"),
        C("gone", "/ofm/styles/gone"),
        C("broken", "/ofm/styles/broken"),
        C("slow", "/ofm/styles/slow"),
        C("from-phone", "/ofm/planet", source=PHONE, host=BY_NAME),
        C("token", f"/ofm/planet?token={TOKEN}"),
        C("range", "/ofm/planet", "Range: bytes=0-3"),
        C("tag", "/ofm/planet", 'If-None-Match: "x"'),
        C("upper", "/ofm/Planet"),
        C("plus", "/ofm/planet/2025-01-01/3/4/5.pbf?x=1"),
        C("post", "/ofm/planet", method=b"POST"),
        C("at", "/ofm/fonts/Noto@Sans/0-255.pbf"),
        C("comma", "/ofm/fonts/Noto,Sans/0-255.pbf", GZ),
    ]
    bad = check(pair, cases, allow=(400, 405, 426, 501))
    seen = lambda side: [(p, u) for p, u in pair.stub[side].hits]
    if not any(p == "/planet" for p, _ in seen("ref")):
        raise RuntimeError("the Python director did not fetch /planet from the private source")
    for side in ("ref", "cand"):  # no cache (rule 62): what changed upstream is what is answered
        (pair.world[side]["ofm"] / "planet").write_bytes(b'{"type": "FeatureCollection", "changed": true}')
    bad += check(pair, [C("planet-again", "/ofm/planet")])
    if seen("ref") != seen("cand"):
        bad.append(f"the source was asked differently: {len(seen('ref'))} vs {len(seen('cand'))} fetches, {seen('ref')[:2]} vs {seen('cand')[:2]}")
    row("R11", bad, f"{len(cases)} pieces of the map, {len(seen('ref'))} fetches alike")


def row_r12(pair, held):  # rules 17, 19, 31, 54-57, 59: tiles from the mount
    cases = [
        C("tile", "/media/tiles/tile-nas.webp"),
        C("tile-range", "/media/tiles/tile-nas.webp", "Range: bytes=0-3"),
        C("tile-gz", "/media/tiles/tile-nas.webp", GZ),
        C("shadow", "/media/tiles/tile-shadow.webp"),
        C("none", "/media/tiles/tile-none.webp"),
        C("link", "/media/tiles/tile-link.webp"),
        C("dir", "/media/tiles/tile-dir.webp"),
        C("db", "/media/tiles/index.db"),
        C("slash", "/media/tiles//tile-nas.webp"),
        C("png", "/media/tiles/tile-nas.png"),
        C("sub", "/media/tiles/sub/tile-x.webp"),
        C("legacy", "/media/tiles/tile-legacy.webp"),
        C("part", "/media/tiles/tile-nas.webp.part"),
        C("dot", "/media/tiles/./tile-nas.webp"),
        C("slow", "/media/tiles/tile-slow.webp"),
        C("slow-again", "/media/tiles/tile-slow.webp"),
        C("from-phone", "/media/tiles/tile-nas.webp", source=PHONE, host=BY_NAME),
    ]
    bad = check(pair, cases)
    for name, text in (("ro", "ro"), ("no-row", None), ("other-source", "other")):  # the mount must be writable, there, and the one configured
        write_mountinfo(options=text) if text == "ro" else write_mountinfo(remote="//nas/other") if text else write_mountinfo(row=False)
        bad += [f"{name}: {why}" for why in check(pair, [C("tile", "/media/tiles/tile-nas.webp")])]
    write_mountinfo()
    run("umount", f"{NAS}/tiles/sub")  # propagation is private: a mount under the backing folder is not one under /mnt/nas-home
    run("umount", "-l", NAS)  # lazy: today's Python keeps the descriptor of a folder named like a tile (tile_index.py:57)
    bad += [f"mount gone: {why}" for why in check(pair, [C("tile", "/media/tiles/tile-nas.webp")])]
    run("mount", "--bind", ROOT / "nas", NAS)
    run("mount", "--bind", ROOT / "nas/tiles/sub-real", f"{NAS}/tiles/sub")
    write_mountinfo()
    bad += [f"mount back: {why}" for why in check(pair, [C("tile", "/media/tiles/tile-nas.webp")])]
    for key, how in (("crossed", f"{NAS}/tiles/sub"), ("outside", str(ROOT / "elsewhere/tiles"))):
        other = held(key, nas=how)
        bad += [
            f"{key}: {why}"
            for why in check(other, [C("tile", "/media/tiles/tile-x.webp"), C("tile", "/media/tiles/tile-out.webp"), C("tile", "/media/tiles/tile-nas.webp"), C("tile", "/media/tiles/tile-link.webp")])
        ]
    grew = {side: 0 for side in ("ref", "cand")}
    for side in ("ref", "cand"):  # a folder named like a tile is refused (503) and must not cost a descriptor a time
        first = len(list(Path(f"/proc/{pair.srv[side].pid}/fd").iterdir()))
        for _ in range(5):
            reply = ask(pair.srv[side].port, req("/media/tiles/tile-dir.webp", host=LOCAL))
            if reply.status != 503:
                bad.append(f"{side}: folder named like a tile gave {reply.status}, expected 503")
        grew[side] = len(list(Path(f"/proc/{pair.srv[side].pid}/fd").iterdir())) - first
    if grew["cand"] > 1:
        bad.append(f"candidate keeps {grew['cand']} descriptors after 5 asks of a folder named like a tile")
    row(
        "R12",
        bad,
        f"{len(cases)} tiles, mount ro/absent/other/gone/back, crossed and outside the mount; a folder named like a tile costs today's Python {grew['ref']} descriptors, the candidate {grew['cand']}",
    )


def row_r13(pair):  # rules 18, 20, 32, 34, 36, 64: local tiles, what is being made, his papers
    named, T = f"velody-named={named_pass()}", TOKEN
    paper = "/media/papers/kept.html"
    cases = [
        C("legacy", "/media/tiles/tile-legacy.webp"),
        C("legacy-slash", "/media/tiles//tile-legacy.webp"),
        C("legacy-dot", "/media/tiles/./tile-legacy.webp"),
        C("shadow", "/media/tiles/tile-shadow.webp"),
        C("db", "/media/tiles/index.db"),
        C("part", "/media/tiles/tile-x.webp.part"),
        C("sub", "/media/tiles/sub/tile-x.webp"),
        C("dot-in-name", "/media/tiles/tile-a.b.webp"),
        C("upper", "/media/tiles/tile-LEGACY.webp"),
        C("none", "/media/materials/none.webp"),
        C("folder", "/media/materials"),
        C("folder-slash", "/media/materials/"),
        C("paper", paper),
        C("paper-token", paper + f"?token={T}"),
        C("paper-cookie", paper, f"Cookie: velody={T}"),
        C("paper-css", "/media/papers/kept.css", f"Cookie: velody={T}"),
        C("paper-own", paper, f"Cookie: {named}", source=OWN, host=BY_NAME),
        C("paper-own-token", paper + f"?token={T}", f"Cookie: {named}", source=OWN, host=BY_NAME),
        C("paper-folder", "/media/papers"),
        C("paper-sibling", "/media/papers-x/open.html"),
        C("paper-gz", "/media/papers/kept.css", f"Cookie: velody={T}", GZ),
        C("paper-range", paper + f"?token={T}", "Range: bytes=0-3"),
        C("paper-tag", paper + f"?token={T}", f"If-None-Match: {tag(pair.world['ref'], 'papers/kept.html')}"),
        C("paper-json", "/media/papers/kept.css"),
    ]
    bad = check(pair, cases)
    # Observe /casting while the picture sockets are still open, not after abandoning them.
    waiting = ("/media/materials/pic-wait.webp", f"/media/materials/pic-wait.webp?token={T}")
    for side, srv in pair.srv.items():
        for path in waiting:
            with socket.create_connection(("127.0.0.1", srv.port), timeout=10) as pending:
                pending.sendall(req(path))
                pending.settimeout(1.5)
                try:
                    answer = pending.recv(1)
                except TimeoutError:
                    page = ask(srv.port, req("/casting"), head_wait=3)
                    if page.status != 200 or not page.closed:
                        bad.append(f"{side}: /casting {page.status} while a picture is waited for")
                else:
                    bad.append(f"{side}: picture {'answered' if answer else 'closed'} instead of waiting")
    row("R13", bad, f"{len(cases) + len(waiting)} local files")


def row_r14(pair):  # rule 44 and what the websockets library does: methods, broken heads, slow callers, one answer a line
    big = req("/stage.js", headers=["X: " + "a" * 7900])
    many = b"GET / HTTP/1.1\r\nHost: 127.0.0.1:8122\r\n" + b"".join(f"X{k}: y\r\n".encode() for k in range(126)) + b"\r\n"
    too_many = b"GET / HTTP/1.1\r\nHost: 127.0.0.1:8122\r\n" + b"".join(f"X{k}: y\r\n".encode() for k in range(200)) + b"\r\n"
    long_line = req("/stage.js", headers=["X: " + "a" * 9000])
    cases = [
        RAW(n, d)
        for n, d in [
            ("http10", b"GET / HTTP/1.0\r\nHost: 127.0.0.1:8122\r\n\r\n"),
            ("http11", b"GET / HTTP/1.11\r\nHost: 127.0.0.1:8122\r\n\r\n"),
            ("two-spaces", b"GET  / HTTP/1.1\r\n\r\n"),
            ("no-version", b"GET /\r\n\r\n"),
            ("space-in-target", b"GET /?a=b c HTTP/1.1\r\n\r\n"),
            ("bad-header", b"GET / HTTP/1.1\r\nHost: x\r\nbad\r\n\r\n"),
            ("space-colon", b"GET / HTTP/1.1\r\nHost : x\r\n\r\n"),
            ("folded", b"GET / HTTP/1.1\r\nHost: x\r\n more\r\n\r\n"),
            ("chunked", b"GET / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n"),
            ("length", b"GET / HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nhello"),
            ("star", b"GET * HTTP/1.1\r\nHost: x\r\n\r\n"),
            ("slashes", b"GET // HTTP/1.1\r\nHost: x\r\n\r\n"),
            ("raw-high-byte", b"GET /\xff HTTP/1.1\r\nHost: x\r\n\r\n"),
            ("lf-only", b"GET / HTTP/1.1\nHost: x\n\n"),
            ("no-host", b"GET / HTTP/1.1\r\n\r\n"),
            ("body-after-get", b"GET / HTTP/1.1\r\nHost: x\r\n\r\nbody"),
            ("pipelined", req("/") + req("/casting")),
            ("big-header", big),
            ("many-headers", many),
            ("too-many", too_many),
            ("long-line", long_line),
            ("lowercase-get", b"get / HTTP/1.1\r\nHost: x\r\n\r\n"),
            ("tab-value", b"GET / HTTP/1.1\r\nHost: x\t\r\n\r\n"),
            ("empty-name", b"GET / HTTP/1.1\r\n: x\r\n\r\n"),
        ]
    ]
    cases.append(RAW("bare-cr", b"GET / HTTP/1.1\r\nHost: x\r\r", head_wait=3))
    long_heads = ("too-many", "long-line")  # what the library refuses (8 KiB a line, 128 headers): closed without an answer, or answered (plan §2)
    for method in (b"HEAD", b"POST", b"PUT", b"DELETE", b"OPTIONS", b"PATCH", b"TRACE", b"CONNECT", b"FROB"):
        for path in ("/", "/stage.js", FOX, "/casting"):
            cases.append(C(f"{method.decode()}-{path}", path, method=method))
    bad = []
    for case in cases:
        ref, cand = both(pair, case)
        get = ask(pair.srv["cand"].port, req(case[1].split(b" ")[1].decode("latin-1")), head_wait=5) if case[2].get("method") == b"HEAD" else None
        if case[0] in long_heads and ref.status is None and cand.status is not None and cand.status not in (400, 405, 426, 431, 501):
            # An implementation with a larger head limit may process the request normally.
            ref = ask(pair.srv["ref"].port, req(case[1].split(b" ")[1]))
        if why := differs(ref, cand, allow=(400, 405, 426, 431, 501), head_ref=get):
            bad.append(f"{case[0]}: {why}")
    ref = ask(pair.srv["ref"].port, req(f"http://127.0.0.1:{pair.srv['ref'].port}/ HTTP/1.1", host=None))
    cand = ask(pair.srv["cand"].port, req(f"http://127.0.0.1:{pair.srv['cand'].port}/ HTTP/1.1", host=None))
    if why := differs(ref, cand, allow=(400, 405, 426, 431, 501)):
        bad.append(f"absolute-form: {why}")
    with ThreadPoolExecutor(max_workers=4) as pool:
        waits = [(side, pool.submit(silent, srv.port, data, 10)) for side, srv in pair.srv.items() for data in (b"", b"GET / HTTP/1.1\r\n")]
        for side, waited in waits:
            if waited.result() != "open":
                bad.append(f"{side}: a slow caller cut")
    for side in ("ref", "cand"):  # a head in two parts is answered; one answer a line
        port = pair.srv[side].port
        split = ask(port, req("/casting"), split_head=True, head_wait=5)
        if split.status != 200 or not split.closed:
            bad.append(f"{side}: a head in two parts not answered")
        if "beyond" in ask(port, req("/") + req("/casting")).note:
            bad.append(f"{side}: two answers on one line")
    for side in ("ref", "cand"):  # a half-close may receive either silence or the answer
        half = ask(pair.srv[side].port, req("/casting"), half_close=True)
        if not half.closed or half.status not in (None, 200) or half.note.startswith(("connect ", "not an answer", "invalid ")) or "beyond" in half.note:
            bad.append(f"half-closed line: {side} {half}")
    row("R14", bad, f"{len(cases) + 1} other asks, slow callers, one answer a line")


def write_mountinfo(options="rw", remote="//nas/textures", row=True):
    fd = os.open(NAS, os.O_RDONLY | os.O_DIRECTORY)
    with open(f"/proc/self/fdinfo/{fd}") as info:
        mnt = next(line.split()[1] for line in info if line.startswith("mnt_id:"))
    os.close(fd)
    Path(MOUNTINFO).write_text(f"{mnt} 1 0:60 / {NAS} {options},relatime - cifs {remote} rw,vers=3.1.1\n" if row else "")


def row_r15(cand_argv):  # rules 09, 37, 45-48, 53, 58: what the stage needs to start, and who is trusted then
    bad = []
    for name, extra, prepare in (("writable-nets", {}, lambda w: w["nets"].chmod(0o666)), ("bad-net", {"VELODY_TRUSTED_NETS": "nope"}, None)):
        pair = Pair(cand_argv, env=extra, prepare=prepare, down=True, name=f"r15-{name}")
        try:
            for side, srv in pair.srv.items():
                if srv.up or srv.proc.returncode is None or srv.proc.returncode <= 0:
                    bad.append(f"{name}: {side} {'serves' if srv.up else f'unexpected exit {srv.proc.returncode}'}")
        finally:
            bad += [f"left {p}" for p in pair.stop()]
    fresh = lambda w: shutil.rmtree(w["data"]) or shutil.rmtree(w["home"] / ".local/share/velody/songs")
    empty = Pair(cand_argv, env={"VELODY_TRUSTED_NETS": ""}, prepare=fresh, name="r15-empty")
    try:
        bad += check(
            empty, [C("script", "/stage.js", source=OWN, host=BY_NAME), C("home", "/", source=OWN, host=BY_NAME), C("ws", "/ws?device=fold", *UPGRADE, source=OWN, host=BY_NAME), C("home", "/")]
        )
        for side, world in empty.world.items():  # the four folders are made at start (common.py:28-29)
            for folder in (world["data"] / "materials", world["data"] / "tiles", world["data"] / "recordings", world["home"] / ".local/share/velody/songs/stage"):
                if not folder.is_dir():
                    bad.append(f"{side}: {folder.name} not made")
    finally:
        bad += [f"left {p}" for p in empty.stop()]
    everything = Pair(cand_argv, env={"VELODY_TRUSTED_NETS": "0.0.0.0/0"}, name="r15-all")
    try:  # a network that holds this machine opens no tunnel (access.py:32-40)
        bad += check(
            everything,
            [
                C("script-by-name", "/stage.js", host=BY_NAME),
                C("home-by-name", "/", host=BY_NAME),
                C("home", "/"),
                C("home-own", "/", source=OWN, host=BY_NAME),
                C("control", "/control", *UPGRADE, host=BY_NAME),
            ],
        )
    finally:
        bad += [f"left {p}" for p in everything.stop()]
    gone = lambda w: w["token"].unlink()
    for name, unset, prepare, cases in (
        (
            "no-token",
            (),
            gone,
            [
                C("home", "/", source=OWN, host=BY_NAME),
                C("token", "/?token=x"),
                C("token-own", "/?token=x", source=OWN, host=BY_NAME),
                C("paper", "/media/papers/kept.html?token=x"),
                C("casting", "/casting"),
                C("podcast", signed()),
                C("script-own", "/stage.js", source=OWN, host=BY_NAME),
            ],
        ),
        ("key-file", ("VELODY_GATEWAY_TOKEN_FILE",), None, [C("by-token", signed(key=TOKEN)), C("by-key", signed()), C("page-token", f"/?token={KEY}"), C("page-by-token", f"/?token={TOKEN}")]),
    ):
        pair = Pair(cand_argv, unset=unset, prepare=prepare, name=f"r15-{name}")
        try:
            bad += check(pair, cases)
        finally:
            bad += [f"left {p}" for p in pair.stop()]
    row("R15", bad, "nets writable or unreadable: no start; env in place of the file; folders made; loopback never trusted; token and key files apart")


def row_r16(pair, plain):  # rules 21, 27, 65: what comes from elsewhere: a cast under way, a cover, a page beside the app
    cover = "/cover?title=" + "T" * 200 + "&artist=A"
    bad = check(
        pair,
        [
            C("casting", "/casting"),
            C("casting-gz", "/casting", GZ),
            C("cover", cover),
            C("cover-cut", "/cover?title=" + "T" * 250 + "&artist=A"),
            C("cover-short", "/cover?title=" + "T" * 199 + "&artist=A"),
            C("cover-strip", "/cover?title=%20" + "T" * 200 + "%09&artist=%0aA%20"),
            C("cover-artist-blank", "/cover?title=" + "T" * 200 + "&artist=%20"),
            C("cover-no-artist", "/cover?title=" + "T" * 200),
            C("cover-nothing", "/cover"),
            C("cover-extra", cover + "&x=1"),
            C("cover-range", cover, "Range: bytes=0-3"),
            C("cover-gz", cover, GZ),
            C("cover-from-phone", cover, source=PHONE, host=BY_NAME),
            C("cover-phone-token", cover + f"&token={TOKEN}", source=PHONE, host=BY_NAME),
            C("cover-own", cover, source=OWN, host=BY_NAME),
            C("cover-origin", cover, f"Origin: http://{LOCAL}"),
            C("cover-twice", cover),
            C("cover-lower", "/cover?title=t&artist=A"),
            C("cover-utf8", "/cover?title=%ED%95%9C%EA%B8%80&artist=A"),
        ],
    )
    ref = ask(pair.srv["ref"].port, req(cover), head_wait=5)
    bad += [f"cover-tag: {why}" for why in check(pair, [C("cover-tag", cover, f"If-None-Match: {ref.one('ETag')}")])]
    bad += check(
        plain, [C("casting", "/casting"), C("cover", cover), C("home", "/?device=fold"), C("wait", "/media/materials/pic-wait.webp", head_wait=1.5), C("tile-slow", "/media/tiles/tile-slow.webp")]
    )
    row("R16", bad, "a cast under way and not; a cover that is there, cut, stripped, asked for from elsewhere")


def row_r17(pair):  # rules 19, 40: many at once, and nothing left behind
    cases = {
        "page": req("/"),
        "script": req("/stage.js", headers=[GZ]),
        "fox": req(FOX),
        "range": req(FOX, headers=["Range: bytes=10-19"]),
        "big": req("/media/materials/big.bin", headers=["Range: bytes=1000000-4000000"]),
        "missing": req("/media/materials/none.webp"),
        "casting": req("/casting"),
        "paper": req(f"/media/papers/kept.html?token={TOKEN}"),
        "podcast": req(signed(), headers=["Range: bytes=0-999"]),
        "list": req(f"/judge.m3u8?token={TOKEN}"),
    }
    seen = {side: {} for side in ("ref", "cand")}
    locks = {side: threading.Lock() for side in seen}

    def worker(side, n):
        out, lock = seen[side], locks[side]
        for k in range(15):
            name = list(cases)[(n + k) % len(cases)]
            a = ask(pair.srv[side].port, cases[name], head_wait=30)
            if a.status is None or not a.closed or "beyond" in a.note or a.note.startswith("invalid "):
                raise ValueError(f"{side} {name}: {a}")
            headers = [(key.lower(), value) for key, value in a.headers if key.lower() not in FREE]
            if a.status in (200, 206):
                # Normalize only correctly framed answers; chunked needn't occupy the same slot as the length.
                framing = [(k, v.lower()) for k, v in headers if k in ("content-length", "transfer-encoding")]
                if framing in ([("content-length", str(len(a.body)))], [("transfer-encoding", "chunked")]):
                    headers = [(k, v) for k, v in headers if k not in ("content-length", "transfer-encoding")]
            signature = (a.status, hashlib.sha256(a.body).digest(), tuple(headers))
            with lock:
                out.setdefault(name, set()).add(signature)

    # A worker exception must not look like fewer, but still identical, answers.
    with ThreadPoolExecutor(max_workers=48) as pool:
        futures = [pool.submit(worker, side, n) for n in range(24) for side in seen]
        for future in futures:
            future.result()
    bad = [
        f"{name}: {len(seen['ref'][name])} answers of one kind vs {len(seen['cand'].get(name, set()))}"
        for name in cases
        if seen["ref"][name] != seen["cand"].get(name, set()) or len(seen["ref"][name]) != 1
    ]
    bad += [f"{name}: {sorted(seen['cand'][name] - seen['ref'][name])[:1]}" for name in cases if seen["cand"].get(name, set()) - seen["ref"][name]]
    for side in ("ref", "cand"):  # thirty who leave a big answer half read, rude (RST): the stage goes on
        port = pair.srv[side].port
        for _ in range(30):
            with socket.create_connection(("127.0.0.1", port), timeout=10) as s:
                s.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                s.sendall(req("/media/materials/big.bin"))
                got = b""
                while len(got) < 65536:
                    part = s.recv(65536)
                    if not part:
                        break
                    got += part
        a = ask(port, req("/casting"))
        if a.status != 200:
            bad.append(f"{side}: after break-offs /casting {a.status}")
    row("R17", bad, f"24 callers x 15 asks of {len(cases)} kinds on both, 30 break-offs each, asked again")


def setup_nas():
    nas = ROOT / "nas"
    (nas / "tiles/sub-real").mkdir(parents=True)
    (nas / "tiles/sub").mkdir()
    Path(NAS).mkdir()
    (ROOT / "elsewhere/tiles").mkdir(parents=True)
    (nas / "tiles/tile-nas.webp").write_bytes(b"the tile from the mount")
    (nas / "tiles/tile-link.webp").symlink_to("tile-nas.webp")
    (nas / "tiles/tile-dir.webp").mkdir()
    (nas / "tiles/sub-real/tile-x.webp").write_bytes(b"crossed")
    (ROOT / "elsewhere/tiles/tile-out.webp").write_bytes(b"outside the mount")
    run("mount", "--bind", str(nas), NAS)
    run("mount", "--bind", str(nas / "tiles/sub-real"), f"{NAS}/tiles/sub")  # a mount inside the mount: where a walk must stop
    write_mountinfo()


def judge(cand_argv) -> int:
    started = time.monotonic()
    setup_nas()
    pairs: dict[str, Pair] = {}

    def held(key, **how):
        if key not in pairs:
            pairs[key] = Pair(cand_argv, name=key, **how)
        return pairs[key]

    for name in RUN:

        def run_row():
            if name == "R12":
                row_r12(held("nas", nas=f"{NAS}/tiles"), held)
            elif name == "R15":
                row_r15(cand_argv)
            elif name == "R16":
                row_r16(held("main"), held("plain", doors=False))
            else:
                globals()[f"row_{name.lower()}"](held("main"))

        try:
            timed(name, run_row, ROW_LIMITS.get(name, 120))
        except CandidateStartup as exc:
            report(name, False, str(exc))
        except Exception as exc:  # noqa: BLE001 - a judge error is said, not hidden; the row counts as incomplete
            print(f"ERROR {name}: {exc.__class__.__name__}: {exc} {getattr(exc, 'stderr', '') or ''}".strip(), flush=True)
    left = [pid for pair in pairs.values() for pid in pair.stop()]
    if left:
        print(f"ERROR shutdown: {'; '.join(left)}", flush=True)
    counts = {t: sum(1 for _, tag in RESULTS if tag == t) for t in ("PASS", "FAIL", "SKIP")}
    missing = len(RUN) - len(RESULTS)
    ended = sum(len(pair.srv) + len(pair.stub) for pair in pairs.values())
    print(
        f"--- {counts['PASS']} pass, {counts['FAIL']} fail, {counts['SKIP']} skip, {missing} incomplete, {time.monotonic() - started:.1f}s; "
        f"ended {ended} programs we started (SIGKILL, confirmed gone), {len(left)} left; mounts and addresses end with the namespace",
        flush=True,
    )
    return int(bool(counts["FAIL"] or counts["SKIP"] or missing or left))


def main() -> int:
    sys.dont_write_bytecode = True
    args = sys.argv[1:]
    if args[:1] == ["--calibrate"]:
        if "STAGE_BIN" in os.environ or len(args) < 2 or not re.fullmatch(r"[a-z0-9][a-z0-9-]*", args[1]):
            sys.exit("calibration requires a named cheats.py variant and no STAGE_BIN")
        candidate, args = [*PYTHON, args[1]], args[2:]
    else:
        binary = Path(os.environ.get("STAGE_BIN", ""))
        if not binary.is_absolute() or not binary.is_file() or not os.access(binary, os.X_OK):
            sys.exit("STAGE_BIN must name an absolute executable velody-stage built with --features test-hooks")
        candidate = [str(binary)]
    global RUN
    RUN = [r.strip().upper() for a in args for r in a.split(",") if r.strip()] or RUN
    if len(set(RUN)) != len(RUN) or set(RUN) - set(ALL_ROWS):
        sys.exit("rows must be distinct IDs R01 through R17, by argument or in ROWS")
    alone()
    return timed("accept.py", lambda: judge(candidate), 1800)


if __name__ == "__main__":
    sys.exit(main())
