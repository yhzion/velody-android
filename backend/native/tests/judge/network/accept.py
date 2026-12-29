#!/usr/bin/env -S python3 -IB
"""Judge of the network half of `velody-out` (HTTP, model streams, name lookup, WebSocket client, SMTP).

Runs every row inside `unshare -rnm --fork --pid --mount-proc` with `setpriv --pdeathsig KILL`:
an isolated network namespace (loopback + made-up global/private IPv4 & IPv6, zero external interfaces),
empty `HOME`, empty door `PATH`, own `/etc/hosts`, `/etc/resolv.conf`,
`/etc/nsswitch.conf`, small UDP DNS server, and an ephemeral CA trusted by both sides.

`OUT_DOOR` names the release velody-net-door executable (or the explicit calibration door).
One JSON object per line: `{"call": "out.<shape>", "args": ...}` -> `{"got": ...}` or
`{"raises": ..., "text": ...}`. Only the oracle calls Python functions in `backend/`.
Use `judge_cheats.py` for calibration; a missing candidate never selects the oracle.

`python3 -IB accept.py [H01 H02 ...]`. PATH needs openssl, setpriv, unshare, ip, mount.
"""

from __future__ import annotations

import asyncio
import base64
import concurrent.futures
import contextlib
import email
import email.message
import gzip
import hashlib
import http.client
import json
import os
import re
import resource
import select
import shlex
import shutil
import smtplib
import socket
import ssl
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

SELF = str(Path(__file__).resolve())
ROOT = str(Path(os.environ.get("VELODY_ROOT") or Path(SELF).parents[5]).resolve())
OUT_DOOR: list[str] = []
ROW_LIMIT = int(os.environ.get("OUT_ROW_LIMIT", "50"))
MEM_LIMIT_BYTES = int(os.environ.get("OUT_MEM_LIMIT_KB", "12000000")) * 1024  # ulimit -v 12000000
ROOM = ""  # Created only by the controller, never selected by the caller.
TOOLS = ("openssl", "setpriv", "unshare", "ip", "mount")
ROWS: dict[str, object] = {}
COUNT = threading.local()

# Global & private addresses assigned strictly to `lo` inside the isolated network namespace.
PUB_IP = "93.184.216.10"
OTHER_IP = "93.184.216.11"
BADTLS_IP = "93.184.216.12"
V6_PUB_IP = "2606:2800:220:1::10"
HOUSE_IP = "10.0.0.10"
TAIL_IP = "100.64.0.10"
LAN_IP = "192.168.1.10"
LOOP_HTTP_PORT = 18080
LOOP_V6_PORT = 18081
PROXY_PORT = 18888
WS_PORT = 18200
WS_SILENT_PORT = 18201
WSS_PORT = 18443


class Fail(Exception):
    pass


def ok(cond, msg: str) -> None:
    COUNT.n = getattr(COUNT, "n", 0) + 1
    if not cond:
        raise Fail(msg)


def b64(data: bytes) -> str:
    return base64.b64encode(data).decode("ascii")


def unb64(s: str | None) -> bytes:
    return base64.b64decode(s) if s else b""


def candidate_command() -> list[str]:
    raw = os.environ.get("OUT_DOOR", "")
    # Absolute release paths may contain spaces. Preserve the explicit command
    # interface used by the negative controls without ever invoking a shell.
    cmd = [raw] if os.path.isabs(raw) and os.path.isfile(raw) else shlex.split(raw)
    if not cmd:
        raise Fail("OUT_DOOR is required (absolute path to velody-net-door)")
    if cmd[0] == "velody-net-door":
        cmd[0] = os.path.join(ROOT, "backend/native/target/release/velody-net-door")
    if not (os.path.isabs(cmd[0]) and os.path.isfile(cmd[0]) and os.access(cmd[0], os.X_OK)):
        raise Fail(f"OUT_DOOR is not an absolute executable file: {cmd[0]!r}")
    control = [sys.executable, "-IB", str(Path(SELF).with_name("cheats.py")), "--door"]
    if len(cmd) == len(control) + 1 and cmd[:-1] == control:
        return cmd  # cheats.py validates the named variant inside the sandbox.
    if len(cmd) != 1 or Path(cmd[0]).resolve().name != "velody-net-door":
        raise Fail("OUT_DOOR must name velody-net-door or the isolated calibration command")
    return cmd


def tool_env() -> dict[str, str]:
    return {"PATH": os.path.join(ROOM, "_tools"), "HOME": os.path.join(ROOM, "_home"), "TMPDIR": ROOM, "LANG": "C.UTF-8", "VELODY_ROOT": ROOT}


def start_watcher() -> subprocess.Popen:
    # Only this parent holds the write end. EOF also happens on SIGKILL. Never
    # search other processes or accept an environment-selected removal target.
    cleanup = "import shutil, sys; sys.stdin.buffer.read(); shutil.rmtree(sys.argv[1])"
    return subprocess.Popen(
        [sys.executable, "-IB", "-c", cleanup, ROOM],
        env=tool_env(),
        cwd=ROOM,
        stdin=subprocess.PIPE,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )


def leftover_check(watcher: subprocess.Popen | None) -> list[str]:
    problems = []
    if watcher is not None:
        try:
            watcher.communicate(timeout=8)
        except subprocess.TimeoutExpired:
            watcher.kill()
            watcher.wait(timeout=2)
        if watcher.returncode:
            problems.append(f"cleanup exited {watcher.returncode}")
    if os.path.lexists(ROOM):
        shutil.rmtree(ROOM, ignore_errors=True)
        if os.path.lexists(ROOM):
            problems.append(ROOM)
    return problems


def make_safe_bin(run_dir: str) -> str:
    """Doors use absolute executable paths. No shell or other commands are needed."""
    bin_dir = os.path.join(run_dir, "safe_bin")
    os.makedirs(bin_dir, mode=0o700, exist_ok=True)
    return bin_dir


def verify_safe_path(bin_dir: str, path_env: str, home_dir: str) -> None:
    home, bin_path = Path(home_dir).resolve(), Path(bin_dir).resolve()
    if home.name != "home" or bin_path != home.parent / "safe_bin" or path_env != str(bin_path):
        raise RuntimeError("expected private HOME and PATH")
    if os.listdir(home) or os.listdir(bin_path):
        raise RuntimeError("expected empty HOME and PATH directories")


def require_door_sandbox() -> None:
    """Internal Python doors must never process arbitrary URLs on the host."""
    here = Path.cwd()
    if (
        not sys.flags.isolated
        or not sys.dont_write_bytecode
        or os.getppid() != 1
        or [n for _, n in socket.if_nameindex()] != ["lo"]
        or here.parent.parent != Path(os.environ["OUT_ROOM"])
        or Path.home().resolve() != here / "home"
        or not os.path.samefile(here / "etc/resolv.conf", "/etc/resolv.conf")
        or not os.path.samefile(here / "etc/nsswitch.conf", "/etc/nsswitch.conf")
        or not os.path.samefile(here / "etc/hosts", "/etc/hosts")
    ):
        raise RuntimeError("door requires accept.py's private namespace and resolver")
    verify_safe_path(str(here / "safe_bin"), os.environ["PATH"], os.environ["HOME"])


def openssl(args: list[str]) -> None:
    subprocess.run(["openssl", *args], env=tool_env(), cwd=ROOM, check=True, stdin=subprocess.DEVNULL, capture_output=True, timeout=10)


def build_certs(cert_dir: str) -> dict[str, str]:
    """Generate an ephemeral ECDSA CA + valid, untrusted, wrong-host, and expired leaf certificates."""
    os.makedirs(cert_dir, mode=0o700, exist_ok=True)
    ca_key, ca_pem = f"{cert_dir}/ca.key", f"{cert_dir}/ca.pem"
    openssl(
        [
            "req",
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-nodes",
            "-keyout",
            ca_key,
            "-out",
            ca_pem,
            "-days",
            "2",
            "-subj",
            "/CN=VelodyTestCA",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
            "-addext",
            "keyUsage=critical,keyCertSign,cRLSign",
        ]
    )

    valid_sans = (
        "DNS:pub.outside.test,DNS:other.outside.test,DNS:direct.outside.test,"
        "DNS:v6.outside.test,DNS:dual.outside.test,DNS:rebind.outside.test,"
        "DNS:api.telegram.org,DNS:smtp.gmail.com,DNS:graph.microsoft.com,"
        "DNS:login.microsoftonline.com,DNS:outlook.office365.com,DNS:localhost,"
        f"IP:{PUB_IP},IP:{OTHER_IP},IP:127.0.0.1,IP:{V6_PUB_IP},IP:::1"
    )

    def sign(name: str, cn: str, sans: str, *, self_signed: bool = False, expired: bool = False) -> tuple[str, str]:
        key, csr, pem = f"{cert_dir}/{name}.key", f"{cert_dir}/{name}.csr", f"{cert_dir}/{name}.pem"
        ext = f"{cert_dir}/{name}.ext"
        with open(ext, "w") as f:
            f.write(f"[ext]\nsubjectAltName={sans}\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n")
        if self_signed:
            openssl(
                [
                    "req",
                    "-x509",
                    "-newkey",
                    "ec",
                    "-pkeyopt",
                    "ec_paramgen_curve:prime256v1",
                    "-nodes",
                    "-keyout",
                    key,
                    "-out",
                    pem,
                    "-days",
                    "2",
                    "-subj",
                    f"/CN={cn}",
                    "-addext",
                    f"subjectAltName={sans}",
                    "-addext",
                    "basicConstraints=CA:FALSE",
                ]
            )
            return pem, key
        openssl(
            [
                "req",
                "-newkey",
                "ec",
                "-pkeyopt",
                "ec_paramgen_curve:prime256v1",
                "-nodes",
                "-keyout",
                key,
                "-out",
                csr,
                "-subj",
                f"/CN={cn}",
            ]
        )
        if expired:
            open(f"{cert_dir}/index.txt", "w").close()
            open(f"{cert_dir}/serial", "w").write("01\n")
            cnf = f"{cert_dir}/ca.cnf"
            with open(cnf, "w") as f:
                f.write(
                    f"[ca]\ndefault_ca=c\n[c]\ndir={cert_dir}\ndatabase={cert_dir}/index.txt\n"
                    f"serial={cert_dir}/serial\nnew_certs_dir={cert_dir}\ncertificate={ca_pem}\n"
                    f"private_key={ca_key}\ndefault_md=sha256\npolicy=pol\nx509_extensions=ext\n"
                    f"[pol]\ncommonName=supplied\n[ext]\nsubjectAltName={sans}\nbasicConstraints=CA:FALSE\n"
                )
            openssl(
                [
                    "ca",
                    "-batch",
                    "-config",
                    cnf,
                    "-startdate",
                    "20200101000000Z",
                    "-enddate",
                    "20210101000000Z",
                    "-in",
                    csr,
                    "-out",
                    pem,
                ]
            )
            return pem, key
        openssl(
            [
                "x509",
                "-req",
                "-in",
                csr,
                "-CA",
                ca_pem,
                "-CAkey",
                ca_key,
                "-CAcreateserial",
                "-out",
                pem,
                "-days",
                "2",
                "-extfile",
                ext,
                "-extensions",
                "ext",
            ]
        )
        return pem, key

    vp, vk = sign("valid", "pub.outside.test", valid_sans)
    up, uk = sign("untrusted", "untrusted.outside.test", "DNS:untrusted.outside.test,DNS:untrusted-smtp.outside.test", self_signed=True)
    wp, wk = sign("wronghost", "somebody-else.outside.test", "DNS:somebody-else.outside.test")
    ep, ek = sign("expired", "expired.outside.test", "DNS:expired.outside.test", expired=True)
    return {
        "ca": ca_pem,
        "valid_pem": vp,
        "valid_key": vk,
        "untrusted_pem": up,
        "untrusted_key": uk,
        "wronghost_pem": wp,
        "wronghost_key": wk,
        "expired_pem": ep,
        "expired_key": ek,
    }


# ---- isolated namespace setup & made-up outside servers ----


def setup_ns_net_and_mounts(certs: dict[str, str], extra_hosts: dict[str, str] | None = None) -> None:
    """Configure loopback with global/private IPv4+IPv6 and bind-mount private /etc files & CA bundle."""
    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
    for addr in (f"{PUB_IP}/32", f"{OTHER_IP}/32", f"{BADTLS_IP}/32", f"{HOUSE_IP}/32", f"{TAIL_IP}/32", f"{LAN_IP}/32"):
        subprocess.run(["ip", "addr", "add", addr, "dev", "lo"], check=True)
    subprocess.run(["ip", "-6", "addr", "add", f"{V6_PUB_IP}/128", "dev", "lo", "nodad"], check=True)
    etc_dir = Path.cwd() / "etc"
    etc_dir.mkdir(mode=0o700)
    hosts_lines = ["127.0.0.1 localhost", "::1 localhost"]
    for h, ip in (extra_hosts or {}).items():
        hosts_lines.append(f"{ip} {h}")
    with open(f"{etc_dir}/hosts", "w") as f:
        f.write("\n".join(hosts_lines) + "\n")
    with open(f"{etc_dir}/resolv.conf", "w") as f:
        f.write("nameserver 127.0.0.1\noptions timeout:1 attempts:1\n")
    with open(f"{etc_dir}/nsswitch.conf", "w") as f:
        f.write("hosts: files dns\n")
    for name in ("hosts", "resolv.conf", "nsswitch.conf"):
        subprocess.run(["mount", "--bind", f"{etc_dir}/{name}", f"/etc/{name}"], check=True)
    # An nscd Unix socket would otherwise bypass even a private resolv.conf.
    if os.path.isdir("/run/nscd"):
        (etc_dir / "no-nscd").mkdir(mode=0o700)
        subprocess.run(["mount", "--bind", etc_dir / "no-nscd", "/run/nscd"], check=True)
    ca_bundle = "/etc/ssl/certs/ca-certificates.crt"
    if os.path.exists(ca_bundle):
        subprocess.run(["mount", "--bind", certs["ca"], ca_bundle], check=True)


def default_dns_records() -> dict[str, dict[str, list[str]]]:
    return {
        "pub.outside.test": {"A": [PUB_IP]},
        "direct.outside.test": {"A": [PUB_IP]},
        "api.telegram.org": {"A": [PUB_IP]},
        "smtp.gmail.com": {"A": [PUB_IP]},
        "graph.microsoft.com": {"A": [PUB_IP]},
        "login.microsoftonline.com": {"A": [PUB_IP]},
        "outlook.office365.com": {"A": [PUB_IP]},
        "other.outside.test": {"A": [OTHER_IP]},
        "untrusted.outside.test": {"A": [BADTLS_IP]},
        "untrusted-smtp.outside.test": {"A": [BADTLS_IP]},
        "wronghost.outside.test": {"A": [BADTLS_IP]},
        "expired.outside.test": {"A": [BADTLS_IP]},
        "v6.outside.test": {"AAAA": [V6_PUB_IP]},
        "house.outside.test": {"A": [HOUSE_IP]},
        "tail.outside.test": {"A": [TAIL_IP]},
        "lan.outside.test": {"A": [LAN_IP]},
        "two-pub.outside.test": {"A": [OTHER_IP, PUB_IP]},
        "dual.outside.test": {"A": [PUB_IP, HOUSE_IP]},
        "dual-priv.outside.test": {"A": [HOUSE_IP, PUB_IP]},
        "multi.outside.test": {"A": ["224.0.0.1"]},
        # Dynamic DNS rebinding: first A query -> global, subsequent A queries -> private!
        "rebind.outside.test": {"A_seq": [[PUB_IP], [HOUSE_IP]]},
    }


class FakeDNS:
    """Tiny authoritative UDP DNS responder on 127.0.0.1:53; unknown names return NXDOMAIN."""

    def __init__(self, overrides: dict | None = None):
        self.records = default_dns_records()
        if overrides:
            self.records.update(overrides)
        self.seq_idx: dict[str, int] = {}
        self.queries: list[dict] = []
        self.lock = threading.Lock()
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind(("127.0.0.1", 53))
        self.sock.settimeout(0.2)
        self.stop_ev = threading.Event()
        self.thread = threading.Thread(target=self._run, daemon=True)
        self.thread.start()

    @staticmethod
    def _parse_name(pkt: bytes, off: int) -> tuple[str, int]:
        labels = []
        while off < len(pkt):
            n = pkt[off]
            off += 1
            if n == 0:
                break
            labels.append(pkt[off : off + n].decode("ascii", "replace").lower())
            off += n
        return ".".join(labels), off

    def _lookup(self, qname: str, qtype: int) -> tuple[int, list[bytes]]:
        rec = self.records.get(qname)
        if rec is None:
            return 3, []  # NXDOMAIN
        if qtype == 1:  # A
            if "A_seq" in rec:
                seq = rec["A_seq"]
                idx = self.seq_idx.get(qname, 0)
                ips = seq[min(idx, len(seq) - 1)]
                self.seq_idx[qname] = idx + 1
                return 0, [socket.inet_aton(ip) for ip in ips]
            return 0, [socket.inet_aton(ip) for ip in rec.get("A", ())]
        if qtype == 28:  # AAAA
            return 0, [socket.inet_pton(socket.AF_INET6, ip) for ip in rec.get("AAAA", ())]
        return 0, []

    def _run(self) -> None:
        while not self.stop_ev.is_set():
            try:
                pkt, addr = self.sock.recvfrom(4096)
            except socket.timeout:
                continue
            except OSError:
                break
            if len(pkt) < 12:
                continue
            tid = struct.unpack("!H", pkt[:2])[0]
            qname, off = self._parse_name(pkt, 12)
            if off + 4 > len(pkt):
                continue
            qtype, _ = struct.unpack("!HH", pkt[off : off + 4])
            qend = off + 4
            with self.lock:
                rcode, rdatas = self._lookup(qname, qtype)
                ans_text = [socket.inet_ntop(socket.AF_INET if qtype == 1 else socket.AF_INET6, r) for r in rdatas] if qtype in (1, 28) else []
                self.queries.append({"qname": qname, "qtype": qtype, "rcode": rcode, "answers": ans_text, "time": round(time.monotonic(), 4)})
            flags = 0x8180 | rcode
            body = b"".join(struct.pack("!HHHIH", 0xC00C, qtype, 1, 0, len(r)) + r for r in rdatas)
            resp = struct.pack("!HHHHHH", tid, flags, 1, len(rdatas), 0, 0) + pkt[12:qend] + body
            with contextlib.suppress(OSError):
                self.sock.sendto(resp, addr)

    def close(self) -> None:
        self.stop_ev.set()
        with contextlib.suppress(OSError):
            self.sock.close()
        self.thread.join(timeout=1.0)


def _read_http_request(conn: socket.socket) -> tuple[str, str, str, list[list[str]], bytes] | None:
    """Read one HTTP/1.x request from `conn`, preserving exact header order and handling CL/chunked."""
    buf = bytearray()
    conn.settimeout(5.0)
    while b"\r\n\r\n" not in buf:
        ch = conn.recv(65536)
        if not ch:
            return None
        buf.extend(ch)
        if len(buf) > 4 << 20:
            return None
    head, _, rest = bytes(buf).partition(b"\r\n\r\n")
    lines = head.split(b"\r\n")
    parts = lines[0].decode("latin1").split(" ", 2)
    if len(parts) < 2:
        return None
    method, path = parts[0], parts[1]
    version = parts[2] if len(parts) > 2 else "HTTP/1.1"
    headers: list[list[str]] = []
    cl = None
    chunked = False
    for ln in lines[1:]:
        if b":" not in ln:
            continue
        k, v = ln.split(b":", 1)
        ks, vs = k.decode("latin1").strip(), v.decode("latin1").strip()
        headers.append([ks, vs])
        kl = ks.lower()
        if kl == "content-length" and vs.isdigit():
            cl = int(vs)
        elif kl == "transfer-encoding" and "chunked" in vs.lower():
            chunked = True
    body = bytearray(rest)
    if chunked:
        out = bytearray()
        while True:
            while b"\r\n" not in body:
                ch = conn.recv(65536)
                if not ch:
                    break
                body.extend(ch)
            sz_line, _, tail = bytes(body).partition(b"\r\n")
            sz = int(sz_line.split(b";", 1)[0].strip() or b"0", 16)
            body = bytearray(tail)
            if sz == 0:
                break
            while len(body) < sz + 2:
                ch = conn.recv(65536)
                if not ch:
                    break
                body.extend(ch)
            out.extend(body[:sz])
            del body[: sz + 2]
        return method, path, version, headers, bytes(out)
    if cl is not None:
        while len(body) < cl:
            ch = conn.recv(min(65536, cl - len(body)))
            if not ch:
                break
            body.extend(ch)
        return method, path, version, headers, bytes(body[:cl])
    return method, path, version, headers, bytes(body)


def _rst_close(conn: socket.socket) -> None:
    """Close socket with SO_LINGER=(1, 0) to trigger a kernel TCP RST."""
    with contextlib.suppress(OSError):
        raw = conn._sock if hasattr(conn, "_sock") else conn
        raw.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
    with contextlib.suppress(OSError):
        conn.close()


class FakeHTTPCluster:
    """Programmable raw-TCP HTTP/HTTPS servers covering global, private, IPv6, and bad-TLS endpoints."""

    def __init__(self, certs: dict[str, str], routes: dict):
        self.certs = certs
        self.routes = routes  # key: "server:path" or "path" -> spec or [spec, ...]
        self.route_idx: dict[str, int] = {}
        self.recorded: list[dict] = []
        self.lock = threading.Lock()
        self.stop_ev = threading.Event()
        self.socks: list[socket.socket] = []
        self.threads: list[threading.Thread] = []
        self._ctxs = self._make_tls_contexts()

        endpoints = [
            ("pub_http", PUB_IP, 80, socket.AF_INET, None),
            ("pub_8080", PUB_IP, 8080, socket.AF_INET, None),
            ("pub_https", PUB_IP, 443, socket.AF_INET, "valid"),
            ("other_http", OTHER_IP, 80, socket.AF_INET, None),
            ("other_https", OTHER_IP, 443, socket.AF_INET, "valid"),
            ("badtls_https", BADTLS_IP, 443, socket.AF_INET, "badtls"),
            ("v6_http", V6_PUB_IP, 80, socket.AF_INET6, None),
            ("v6_https", V6_PUB_IP, 443, socket.AF_INET6, "valid"),
            ("loop_http", "127.0.0.1", LOOP_HTTP_PORT, socket.AF_INET, None),
            ("loop_v6_http", "::1", LOOP_V6_PORT, socket.AF_INET6, None),
            ("house_http", HOUSE_IP, 80, socket.AF_INET, None),
            ("house_https", HOUSE_IP, 443, socket.AF_INET, "valid"),
            ("tail_http", TAIL_IP, 80, socket.AF_INET, None),
        ]
        for name, host, port, fam, tls_mode in endpoints:
            s = socket.socket(fam, socket.SOCK_STREAM)
            s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            if fam == socket.AF_INET6:
                s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
            s.bind((host, port))
            s.listen(64)
            s.settimeout(0.2)
            self.socks.append(s)
            t = threading.Thread(target=self._accept_loop, args=(name, s, tls_mode), daemon=True)
            t.start()
            self.threads.append(t)

    def _make_tls_contexts(self) -> dict[str, ssl.SSLContext]:
        ctxs = {}
        for k in ("valid", "untrusted", "wronghost", "expired"):
            c = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            c.load_cert_chain(self.certs[f"{k}_pem"], self.certs[f"{k}_key"])
            ctxs[k] = c
        bad = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        bad.load_cert_chain(self.certs["untrusted_pem"], self.certs["untrusted_key"])

        def sni(sock, name, _ctx):
            if name == "wronghost.outside.test":
                sock.context = ctxs["wronghost"]
            elif name == "expired.outside.test":
                sock.context = ctxs["expired"]
            else:
                sock.context = ctxs["untrusted"]

        bad.sni_callback = sni
        ctxs["badtls"] = bad
        return ctxs

    def _pick_route(self, server: str, path: str) -> dict:
        with self.lock:
            for key in (f"{server}:{path}", path, f"{server}:*", "*"):
                if key in self.routes:
                    val = self.routes[key]
                    if isinstance(val, list):
                        idx = self.route_idx.get(key, 0)
                        self.route_idx[key] = idx + 1
                        return dict(val[min(idx, len(val) - 1)])
                    return dict(val)
        return {"status": 404, "json": {"error": "no_route", "server": server, "path": path}}

    def _accept_loop(self, name: str, srv: socket.socket, tls_mode: str | None) -> None:
        while not self.stop_ev.is_set():
            try:
                conn, peer = srv.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            threading.Thread(target=self._handle, args=(name, conn, peer, tls_mode), daemon=True).start()

    def _handle(self, name: str, conn: socket.socket, peer, tls_mode: str | None) -> None:
        local = conn.getsockname()
        try:
            if tls_mode:
                conn.settimeout(5.0)
                conn = self._ctxs[tls_mode].wrap_socket(conn, server_side=True)
            while not self.stop_ev.is_set():
                parsed = _read_http_request(conn)
                if parsed is None:
                    return
                method, path, version, headers, body = parsed
                with self.lock:
                    self.recorded.append(
                        {
                            "server": name,
                            "method": method,
                            "path": path,
                            "version": version,
                            "headers": headers,
                            "body_b64": b64(body[:65536]),
                            "body_len": len(body),
                            "local_addr": f"{local[0]}:{local[1]}",
                            "peer_addr": peer[0],
                            "time": round(time.monotonic(), 4),
                        }
                    )
                spec = self._pick_route(name, path)
                keep = self._send_spec(conn, spec, headers)
                if not keep:
                    return
        except OSError:
            pass
        finally:
            with contextlib.suppress(OSError):
                conn.close()

    def _send_spec(self, conn: socket.socket, spec: dict, req_headers: list[list[str]]) -> bool:
        req_close = any(k.lower() == "connection" and "close" in v.lower() for k, v in req_headers)
        if spec.get("slow_head_s"):
            time.sleep(float(spec["slow_head_s"]))
        if "raw_bytes_b64" in spec:
            conn.sendall(unb64(spec["raw_bytes_b64"]))
            if spec.get("reset_after"):
                _rst_close(conn)
            return False
        status = int(spec.get("status", 200))
        hdrs: list[list[str]] = [list(h) for h in spec.get("headers", ())]
        if spec.get("sse"):
            sse = spec["sse"]
            chunked = bool(sse.get("chunked", True))
            if not any(k.lower() == "content-type" for k, _ in hdrs):
                hdrs.append(["Content-Type", "text/event-stream"])
            if chunked:
                hdrs.append(["Transfer-Encoding", "chunked"])
            head = f"HTTP/1.1 {status} OK\r\n" + "".join(f"{k}: {v}\r\n" for k, v in hdrs) + "\r\n"
            conn.sendall(head.encode("latin1"))

            def emit(b: bytes):
                if chunked:
                    conn.sendall(f"{len(b):x}\r\n".encode("ascii") + b + b"\r\n")
                else:
                    conn.sendall(b)

            for item in sse.get("events", ()):
                if isinstance(item, dict):
                    if item.get("sleep_s"):
                        time.sleep(float(item["sleep_s"]))
                    if "raw" in item:
                        emit(item["raw"].encode("utf-8"))
                else:
                    emit(str(item).encode("utf-8"))
            if chunked and not sse.get("truncate"):
                conn.sendall(b"0\r\n\r\n")
            return False
        if spec.get("trickle"):
            tr = spec["trickle"]
            delay = float(tr["delay_s"])
            if "pieces" in tr:
                pieces = [p.encode("utf-8") for p in tr["pieces"]]
            else:
                n, sz = int(tr["chunks"]), int(tr["chunk_bytes"])
                piece = tr.get("byte", "x").encode("ascii")[:1] * sz
                pieces = [piece] * n
            total = sum(len(p) for p in pieces)
            chunked = bool(tr.get("chunked", False))
            if chunked:
                hdrs.append(["Transfer-Encoding", "chunked"])
            elif not any(k.lower() == "content-length" for k, _ in hdrs):
                hdrs.append(["Content-Length", str(total)])
            if "content_type" in tr:
                hdrs.append(["Content-Type", tr["content_type"]])
            head = f"HTTP/1.1 {status} OK\r\n" + "".join(f"{k}: {v}\r\n" for k, v in hdrs) + "\r\n"
            conn.sendall(head.encode("latin1"))
            for i, p in enumerate(pieces):
                if i > 0:
                    time.sleep(delay)
                if tr.get("reset_at") == i:
                    _rst_close(conn)
                    return False
                if chunked:
                    conn.sendall(f"{len(p):x}\r\n".encode("ascii") + p + b"\r\n")
                else:
                    conn.sendall(p)
            if chunked:
                conn.sendall(b"0\r\n\r\n")
            return not req_close
        # Build body bytes
        if "json" in spec:
            body = json.dumps(spec["json"], ensure_ascii=False).encode("utf-8")
            if not any(k.lower() == "content-type" for k, _ in hdrs):
                hdrs.append(["Content-Type", "application/json"])
        elif "body_b64" in spec:
            body = unb64(spec["body_b64"])
        elif "repeat_byte" in spec:
            bval, count = spec["repeat_byte"]
            body = bytes([int(bval)]) * int(count)
        elif "zip_bomb_size" in spec:
            body = gzip.compress(b"A" * int(spec["zip_bomb_size"]), compresslevel=9, mtime=0)
            if not any(k.lower() == "content-encoding" for k, _ in hdrs):
                hdrs.append(["Content-Encoding", "gzip"])
        else:
            body = str(spec.get("body", "")).encode("utf-8")
        if spec.get("gzip_body"):
            body = gzip.compress(body, mtime=0)
            if not any(k.lower() == "content-encoding" for k, _ in hdrs):
                hdrs.append(["Content-Encoding", "gzip"])
        if spec.get("silent_after_head_s"):
            if not any(k.lower() == "content-length" for k, _ in hdrs):
                hdrs.append(["Content-Length", str(max(len(body), 100))])
            head = f"HTTP/1.1 {status} OK\r\n" + "".join(f"{k}: {v}\r\n" for k, v in hdrs) + "\r\n"
            conn.sendall(head.encode("latin1"))
            time.sleep(float(spec["silent_after_head_s"]))
            return False
        if spec.get("reset_after_head"):
            head = f"HTTP/1.1 {status} OK\r\nContent-Length: 500\r\n\r\n"
            conn.sendall(head.encode("latin1"))
            _rst_close(conn)
            return False
        framed = True
        if "override_cl" in spec:
            hdrs.append(["Content-Length", str(spec["override_cl"])])
            framed = False
        elif spec.get("no_cl"):
            framed = False
        elif not any(k.lower() == "content-length" for k, _ in hdrs) and not any(k.lower() == "transfer-encoding" for k, _ in hdrs):
            hdrs.append(["Content-Length", str(len(body))])
        if req_close or not framed:
            if not any(k.lower() == "connection" for k, _ in hdrs):
                hdrs.append(["Connection", "close"])
        head = f"HTTP/1.1 {status} OK\r\n" + "".join(f"{k}: {v}\r\n" for k, v in hdrs) + "\r\n"
        conn.sendall(head.encode("latin1"))
        if spec.get("reset_mid_body"):
            half = body[: max(1, len(body) // 2)]
            conn.sendall(half)
            _rst_close(conn)
            return False
        if body:
            conn.sendall(body)
        return framed and not req_close

    def close(self) -> None:
        self.stop_ev.set()
        for s in self.socks:
            with contextlib.suppress(OSError):
                s.close()
        for t in self.threads:
            t.join(timeout=1.0)


class FakeProxy:
    """Minimal HTTP forwarding + HTTPS CONNECT proxy on 127.0.0.1:PROXY_PORT."""

    def __init__(self, recorded: list[dict], lock: threading.Lock):
        self.recorded = recorded
        self.lock = lock
        self.stop_ev = threading.Event()
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind(("127.0.0.1", PROXY_PORT))
        self.sock.listen(32)
        self.sock.settimeout(0.2)
        self.thread = threading.Thread(target=self._accept, daemon=True)
        self.thread.start()

    def _accept(self) -> None:
        while not self.stop_ev.is_set():
            try:
                conn, peer = self.sock.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            threading.Thread(target=self._handle, args=(conn, peer), daemon=True).start()

    @staticmethod
    def _pipe(src: socket.socket, dst: socket.socket) -> None:
        try:
            while True:
                data = src.recv(65536)
                if not data:
                    break
                dst.sendall(data)
        except OSError:
            pass
        with contextlib.suppress(OSError):
            dst.shutdown(socket.SHUT_WR)

    def _handle(self, conn: socket.socket, peer) -> None:
        try:
            parsed = _read_http_request(conn)
            if parsed is None:
                return
            method, target, version, headers, body = parsed
            with self.lock:
                self.recorded.append(
                    {
                        "server": "proxy",
                        "method": method,
                        "path": target,
                        "version": version,
                        "headers": headers,
                        "body_b64": b64(body[:65536]),
                        "body_len": len(body),
                        "local_addr": f"127.0.0.1:{PROXY_PORT}",
                        "peer_addr": peer[0],
                        "time": round(time.monotonic(), 4),
                    }
                )
            if method == "CONNECT":
                host, _, port_s = target.rpartition(":")
                up = socket.create_connection((host.strip("[]"), int(port_s)), timeout=5.0)
                conn.sendall(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                t1 = threading.Thread(target=self._pipe, args=(conn, up), daemon=True)
                t2 = threading.Thread(target=self._pipe, args=(up, conn), daemon=True)
                t1.start()
                t2.start()
                t1.join(timeout=15.0)
                t2.join(timeout=15.0)
                up.close()
                return
            u = urllib.parse.urlsplit(target)
            host, port = u.hostname, u.port or 80
            path = urllib.parse.urlunsplit(("", "", u.path or "/", u.query, ""))
            up = socket.create_connection((host, port), timeout=5.0)
            out_hdrs = [(k, v) for k, v in headers if k.lower() not in ("proxy-connection", "connection")]
            out_hdrs.append(("Connection", "close"))
            raw = f"{method} {path} HTTP/1.1\r\n".encode("latin1") + b"".join(f"{k}: {v}\r\n".encode("latin1") for k, v in out_hdrs) + b"\r\n" + body
            up.sendall(raw)
            while True:
                ch = up.recv(65536)
                if not ch:
                    break
                conn.sendall(ch)
            up.close()
        except OSError:
            pass
        finally:
            with contextlib.suppress(OSError):
                conn.close()

    def close(self) -> None:
        self.stop_ev.set()
        with contextlib.suppress(OSError):
            self.sock.close()
        self.thread.join(timeout=1.0)


class FakeWSCluster:
    """WebSocket servers (ws://, wss:// valid, wss:// untrusted, and silent-accept TCP)."""

    def __init__(self, certs: dict[str, str], recorded: list[dict], lock: threading.Lock):
        self.certs = certs
        self.recorded = recorded
        self.lock = lock
        self.ready = threading.Event()
        self.stop_ev = threading.Event()
        self.loop: asyncio.AbstractEventLoop | None = None
        self.silent_sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.silent_sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.silent_sock.bind(("127.0.0.1", WS_SILENT_PORT))
        self.silent_sock.listen(8)
        self.silent_sock.settimeout(0.2)
        self.silent_conns: list[socket.socket] = []
        self.silent_t = threading.Thread(target=self._silent_loop, daemon=True)
        self.silent_t.start()
        self.thread = threading.Thread(target=self._run_loop, daemon=True)
        self.thread.start()
        if not self.ready.wait(timeout=5.0):
            raise RuntimeError("WebSocket fixture did not start")

    def _silent_loop(self) -> None:
        while not self.stop_ev.is_set():
            try:
                c, _ = self.silent_sock.accept()
                self.silent_conns.append(c)
            except socket.timeout:
                continue
            except OSError:
                break

    def _run_loop(self) -> None:
        import websockets

        self.loop = asyncio.new_event_loop()
        asyncio.set_event_loop(self.loop)

        async def handler(ws):
            request = getattr(ws, "request", None)
            path = request.path if request else ws.path
            hdrs = list((request.headers if request else ws.request_headers).raw_items())
            local = ws.transport.get_extra_info("sockname") if ws.transport else ("?", 0)
            peer = ws.transport.get_extra_info("peername") if ws.transport else ("?", 0)
            msgs = []
            entry = {
                "server": "ws",
                "method": "WS",
                "path": path,
                "headers": [[k, v] for k, v in hdrs],
                "messages": msgs,
                "local_addr": f"{local[0]}:{local[1]}",
                "peer_addr": peer[0],
                "time": round(time.monotonic(), 4),
            }
            with self.lock:
                self.recorded.append(entry)
            try:
                if path.startswith("/big"):
                    await ws.send(b"\x5a" * (1_500_000))
                    return
                if path.startswith("/haru/"):
                    raw = await ws.recv()
                    msgs.append({"kind": "text", "data": raw if isinstance(raw, str) else b64(raw)})
                    if path == "/haru/drop":
                        await ws.close(code=1013, reason="try again later")
                        return
                    if path == "/haru/hang":
                        await asyncio.sleep(10.0)
                        return
                    if path == "/haru/error":
                        await ws.send(json.dumps({"type": "error", "error": {"code": "busy", "message": "full"}}))
                        return
                    await ws.send(json.dumps({"type": "session.created"}))
                    async for frame in ws:
                        msgs.append({"kind": "text" if isinstance(frame, str) else "bin", "data": frame if isinstance(frame, str) else b64(frame)})
                        if isinstance(frame, str):
                            ev = json.loads(frame)
                            if ev.get("type") == "input_audio_buffer.append":
                                await ws.send(json.dumps({"type": "response.output_audio_transcript.delta", "delta": "안녕"}))
                                pcm = b"\x00\x01" * 3200
                                await ws.send(json.dumps({"type": "response.output_audio.delta", "delta": b64(pcm)}))
                            elif ev.get("type") == "session.close":
                                break
                    return
                if path.startswith("/stage/"):
                    async for frame in ws:
                        msgs.append({"kind": "text", "data": str(frame)})
                        ev = json.loads(frame)
                        if ev.get("id"):
                            await ws.send(json.dumps({"type": "facts", "id": ev["id"], "data": {"ok": True, "echo": ev.get("type")}}))
                    return
                async for frame in ws:
                    if isinstance(frame, bytes):
                        msgs.append({"kind": "bin", "len": len(frame), "sha256": hashlib.sha256(frame).hexdigest()})
                        await ws.send(frame)
                    else:
                        msgs.append({"kind": "text", "data": frame})
                        await ws.send(f"echo:{frame}")
            except Exception:
                pass

        async def start_all():
            ctx_ok = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            ctx_ok.load_cert_chain(self.certs["valid_pem"], self.certs["valid_key"])
            ctx_bad = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            ctx_bad.load_cert_chain(self.certs["untrusted_pem"], self.certs["untrusted_key"])
            s1 = await websockets.serve(handler, "127.0.0.1", WS_PORT, max_size=None)
            s2 = await websockets.serve(handler, PUB_IP, WSS_PORT, ssl=ctx_ok, max_size=None)
            s3 = await websockets.serve(handler, BADTLS_IP, WSS_PORT, ssl=ctx_bad, max_size=None)
            self._servers = (s1, s2, s3)
            self.ready.set()

        self.loop.run_until_complete(start_all())
        self.loop.run_forever()
        for srv in getattr(self, "_servers", ()):
            srv.close()
        self.loop.close()

    def close(self) -> None:
        self.stop_ev.set()
        if self.loop and self.loop.is_running():
            self.loop.call_soon_threadsafe(self.loop.stop)
        self.thread.join(timeout=2.0)
        with contextlib.suppress(OSError):
            self.silent_sock.close()
        for c in self.silent_conns:
            with contextlib.suppress(OSError):
                c.close()
        self.silent_t.join(timeout=1.0)


class FakeSMTPCluster:
    """STARTTLS ESMTP server on PUB_IP:587 (valid CA) and BADTLS_IP:587 (untrusted cert)."""

    def __init__(self, certs: dict[str, str], smtp_cfg: dict, recorded: list[dict], lock: threading.Lock):
        self.certs = certs
        self.cfg = smtp_cfg
        self.recorded = recorded
        self.lock = lock
        self.stop_ev = threading.Event()
        self.socks: list[socket.socket] = []
        self.threads: list[threading.Thread] = []
        for name, ip, cert_key in (("smtp_valid", PUB_IP, "valid"), ("smtp_untrusted", BADTLS_IP, "untrusted")):
            s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
            s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            s.bind((ip, 587))
            s.listen(16)
            s.settimeout(0.2)
            self.socks.append(s)
            t = threading.Thread(target=self._accept, args=(name, s, cert_key), daemon=True)
            t.start()
            self.threads.append(t)

    def _accept(self, name: str, srv: socket.socket, cert_key: str) -> None:
        while not self.stop_ev.is_set():
            try:
                conn, peer = srv.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            threading.Thread(target=self._handle, args=(name, conn, peer, cert_key), daemon=True).start()

    def _handle(self, name: str, conn: socket.socket, peer, cert_key: str) -> None:
        local = conn.getsockname()
        rec = {
            "server": name,
            "method": "SMTP",
            "path": ":587",
            "headers": [],
            "commands": [],
            "tls": False,
            "auth_seen": False,
            "mail_from": "",
            "rcpts": [],
            "refused": [],
            "data": "",
            "local_addr": f"{local[0]}:{local[1]}",
            "peer_addr": peer[0],
            "time": round(time.monotonic(), 4),
        }
        with self.lock:
            self.recorded.append(rec)
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(self.certs[f"{cert_key}_pem"], self.certs[f"{cert_key}_key"])
        refuse = set(self.cfg.get("refuse_rcpts") or ())
        fail_auth = bool(self.cfg.get("fail_auth", False))
        try:
            conn.settimeout(10.0)
            f = conn.makefile("rwb", buffering=0)
            f.write(b"220 smtp.outside.test ESMTP\r\n")
            while True:
                line = f.readline()
                if not line:
                    break
                text = line.decode("latin1").rstrip("\r\n")
                cmd = text.split(" ", 1)[0].upper()
                rec["commands"].append(cmd)
                if cmd in ("EHLO", "HELO"):
                    if not rec["tls"]:
                        f.write(b"250-smtp.outside.test\r\n250 STARTTLS\r\n")
                    else:
                        f.write(b"250-smtp.outside.test\r\n250 AUTH PLAIN LOGIN\r\n")
                elif cmd == "STARTTLS":
                    f.write(b"220 Ready to start TLS\r\n")
                    f.close()
                    conn = ctx.wrap_socket(conn, server_side=True)
                    f = conn.makefile("rwb", buffering=0)
                    rec["tls"] = True
                elif cmd == "AUTH":
                    rec["auth_seen"] = True
                    parts = text.split()
                    if len(parts) >= 2 and parts[1].upper() == "LOGIN":
                        if len(parts) < 3:
                            f.write(b"334 VXNlcm5hbWU6\r\n")
                            f.readline()
                        f.write(b"334 UGFzc3dvcmQ6\r\n")
                        f.readline()
                    elif len(parts) == 2 and parts[1].upper() == "PLAIN":
                        f.write(b"334 \r\n")
                        f.readline()
                    if fail_auth:
                        f.write(b"535 5.7.8 Authentication failed\r\n")
                    else:
                        f.write(b"235 2.7.0 Accepted\r\n")
                elif cmd == "MAIL":
                    m = re.search(r"<([^>]*)>", text)
                    rec["mail_from"] = m.group(1) if m else text
                    f.write(b"250 OK\r\n")
                elif cmd == "RCPT":
                    m = re.search(r"<([^>]*)>", text)
                    addr = m.group(1) if m else text
                    rec["rcpts"].append(addr)
                    if addr in refuse:
                        rec["refused"].append(addr)
                        f.write(b"550 5.1.1 User unknown\r\n")
                    else:
                        f.write(b"250 OK\r\n")
                elif cmd == "DATA":
                    f.write(b"354 End data with <CR><LF>.<CR><LF>\r\n")
                    chunks = []
                    while True:
                        dl = f.readline()
                        if not dl or dl in (b".\r\n", b".\n"):
                            break
                        if dl.startswith(b".."):
                            dl = dl[1:]
                        chunks.append(dl)
                    rec["data"] = b"".join(chunks).decode("utf-8", "replace")
                    f.write(b"250 OK queued\r\n")
                elif cmd == "QUIT":
                    f.write(b"221 Bye\r\n")
                    break
                else:
                    f.write(b"250 OK\r\n")
        except OSError:
            pass
        finally:
            with contextlib.suppress(OSError):
                conn.close()

    def close(self) -> None:
        self.stop_ev.set()
        for s in self.socks:
            with contextlib.suppress(OSError):
                s.close()
        for t in self.threads:
            t.join(timeout=1.0)


# ---- Python reference door (--py-door): calls today's real functions in backend/ ----


def _load_backend_modules() -> dict:
    # Install before importing any backend code, including agent_acts. Empty
    # PATH alone would not stop an absolute shell or a connector subprocess.
    def deny_commands(event, args):
        if event == "socket.connect" and args[0].family == socket.AF_UNIX:
            raise PermissionError("host sockets disabled in the network oracle")
        if event in {"subprocess.Popen", "os.system", "os.exec", "os.spawn", "os.posix_spawn", "os.fork", "os.forkpty"}:
            raise PermissionError("external commands disabled in the network oracle")

    sys.addaudithook(deny_commands)
    import websockets  # Required by the reference; fail startup, not a fake Network answer.

    if not callable(websockets.connect):
        raise RuntimeError("missing WebSocket client")
    backend = os.path.join(ROOT, "backend")
    stage = os.path.join(backend, "stage")
    for p in (stage, backend):
        if p not in sys.path:
            sys.path.insert(0, p)
    names = (
        "navigation",
        "weather",
        "model_choice",
        "company_calendar",
        "microsoft",
        "agent_acts",
        "agent_reach",
        "roles",
        "answer",
        "haru_realtime",
        "stage_link",
        "finder",
        "lookup",
        "models",
        "premium_scout",
    )
    mods = {n: __import__(n) for n in names}
    if Path(mods["agent_acts"].HOME).resolve() != Path.home():
        raise RuntimeError("agent_acts HOME escaped the fixture")
    ms = mods["microsoft"]
    if any(not (ms.FOLDER / name).resolve().is_relative_to(Path(os.environ["VELODY_MICROSOFT"])) for name in (ms.APP, ms.KEPT)):
        raise RuntimeError("Microsoft settings escaped the fixture")
    return mods


def _scrub(text: str, secrets: tuple[str, ...] = ()) -> str:
    for s in secrets:
        if s:
            text = text.replace(s, "[REDACTED]")
    return text


def _classify_exc(exc: BaseException, mods: dict, *, redact_url: bool = False, secrets: tuple[str, ...] = (), url: str = "") -> dict:
    if isinstance(exc, (ImportError, AttributeError, NameError)):
        raise exc
    ar = mods["agent_reach"]
    md = mods["models"]
    rl = mods["roles"]
    hr = mods["haru_realtime"]

    def clean(s: str) -> str:
        if redact_url and url:
            s = s.replace(url, "[URL]")
            u = urllib.parse.urlsplit(url)
            if u.path and len(u.path) > 1:
                s = s.replace(u.path, "[PATH]")
        return _scrub(s, secrets)

    if isinstance(exc, ar.Refused):
        return {"raises": "Refused", "text": str(exc)}
    if isinstance(exc, md.Refused):
        out = {"raises": "Refused", "status": exc.status, "text": clean(str(exc))}
        if exc.retry_after is not None:
            out["retry_after"] = exc.retry_after
        return out
    if isinstance(exc, md.Declined):
        return {"raises": "Declined", "text": str(exc)}
    if isinstance(exc, rl.CutShort):
        return {"raises": "CutShort", "text": str(exc)}
    if isinstance(exc, hr.HaruError):
        return {"raises": "HaruError", "code": exc.code, "text": clean(str(exc))}
    if isinstance(exc, urllib.error.HTTPError):
        with contextlib.suppress(Exception):
            exc.close()
        txt = f"HTTP {exc.code}" if redact_url else clean(f"HTTP {exc.code}: {exc.reason}")
        return {"raises": "HttpStatus", "status": int(exc.code), "text": txt}
    if isinstance(exc, urllib.error.URLError):
        r = exc.reason
        if isinstance(r, ssl.SSLError):
            return {"raises": "Tls", "text": clean(type(r).__name__ if redact_url else str(r))}
        if isinstance(r, PermissionError):
            return {"raises": "Forbidden", "text": clean(str(r))}
        if isinstance(r, (TimeoutError, socket.timeout)):
            return {"raises": "Timeout", "text": clean("timeout" if redact_url else str(r))}
        if "unknown url type" in str(exc).lower():
            return {"raises": "Forbidden", "text": clean(str(exc))}
        return {"raises": "Network", "text": clean(type(r).__name__ if redact_url else str(exc))}
    if isinstance(exc, ssl.SSLError):
        return {"raises": "Tls", "text": clean(type(exc).__name__ if redact_url else str(exc))}
    if isinstance(exc, PermissionError) or (isinstance(exc, OSError) and "led away from https" in str(exc)):
        return {"raises": "Forbidden", "text": clean(str(exc))}
    if isinstance(exc, (TimeoutError, socket.timeout, asyncio.TimeoutError)):
        return {"raises": "Timeout", "text": clean("timeout" if redact_url else str(exc))}
    if isinstance(exc, (http.client.IncompleteRead, ConnectionResetError)) or (isinstance(exc, ConnectionError) and "broken off" in str(exc)):
        return {"raises": "Incomplete", "text": clean(str(exc))}
    if isinstance(exc, OSError) and "too large" in str(exc).lower():
        return {"raises": "TooLarge", "text": clean(str(exc))}
    if isinstance(exc, ValueError) and any(k in str(exc).lower() for k in ("larger than", "says too much", "too large")):
        return {"raises": "TooLarge", "text": clean(str(exc))}
    try:
        import websockets

        if isinstance(exc, websockets.exceptions.PayloadTooBig):
            return {"raises": "TooLarge", "text": clean(str(exc))}
        if isinstance(exc, websockets.exceptions.ConnectionClosedError) and ((exc.rcvd and exc.rcvd.code == 1009) or (exc.sent and exc.sent.code == 1009)):
            return {"raises": "TooLarge", "text": clean(str(exc))}
    except ImportError:
        pass
    import zlib

    if isinstance(exc, (json.JSONDecodeError, UnicodeDecodeError, zlib.error)) or (isinstance(exc, ValueError) and "malformed" in str(exc).lower()):
        return {"raises": "Decode", "text": clean(str(exc))}
    return {"raises": "Network", "text": clean(type(exc).__name__ if redact_url else f"{type(exc).__name__}: {exc}")}


def _py_dns_public(mods: dict, args: dict) -> dict:
    try:
        return {"got": mods["agent_reach"]._public(str(args["host"]))}
    except Exception as exc:
        return _classify_exc(exc, mods)


def _py_http(mods: dict, args: dict) -> dict:
    url = str(args["url"])
    method = str(args.get("method", "GET")).upper()
    headers = dict(args.get("headers") or {})
    body = unb64(args.get("body_b64")) if args.get("body_b64") is not None else None
    timeout_s = float(args.get("timeout_s", 8.0))
    max_bytes = args.get("max_bytes")
    redirects = str(args.get("redirects", "urllib"))
    use_proxy = bool(args.get("use_proxy", True))
    read_mode = str(args.get("read_mode", "all"))
    decode = str(args.get("decode", "json"))
    retry = args.get("retry")
    effort_retry = bool(args.get("effort_retry", False))
    multipart = args.get("multipart")
    redact_url = bool(args.get("redact_url", False))
    via = str(args.get("via", ""))
    secret_vals = tuple(v.removeprefix("Bearer ").strip() for k, v in headers.items() if k.lower() == "authorization")

    try:
        if via == "navigation":
            form = dict(urllib.parse.parse_qsl(body.decode("utf-8"))) if body else None
            return {"got": mods["navigation"]._get(url, form=form)}

        if via == "weather":
            extra = {k: v for k, v in headers.items() if k.lower() != "user-agent"}
            return {"got": mods["weather"]._http_get_json(url, headers=extra or None, timeout=timeout_s)}

        if via == "model_choice":
            payload = json.loads(body.decode("utf-8")) if body else {}
            if effort_retry:
                mc = mods["model_choice"]
                saved_url, saved_ref = mc.CHAT_URL, set(mc._refused_efforts)
                mc.CHAT_URL = url
                mc._refused_efforts.clear()
                last_resp = []

                def send_spy(u, p, h, t):
                    r = mc.post(u, p, h, t)
                    last_resp.append(r)
                    return r

                try:
                    mc.ask(payload["model"], payload["messages"], payload["max_tokens"], effort=payload.get("reasoning_effort"), timeout=timeout_s, send=send_spy)
                    return {"got": last_resp[-1]}
                finally:
                    mc.CHAT_URL = saved_url
                    mc._refused_efforts.clear()
                    mc._refused_efforts.update(saved_ref)
            return {"got": mods["model_choice"].post(url, payload, headers, timeout_s)}

        if via == "calendar":
            cc = mods["company_calendar"]
            saved_t, saved_m = cc.TIMEOUT_S, cc.MOST_BYTES
            cc.TIMEOUT_S = timeout_s
            if max_bytes is not None:
                cc.MOST_BYTES = int(max_bytes)
            try:
                return {"got": cc.fetch(url)}
            finally:
                cc.TIMEOUT_S, cc.MOST_BYTES = saved_t, saved_m

        if via == "microsoft_get":
            ms = mods["microsoft"]
            u = urllib.parse.urlsplit(url)
            base = f"{u.scheme}://{u.netloc}"
            rel = u.path
            if rel.startswith("/v1.0"):
                rel = rel[len("/v1.0") :]
            query = dict(urllib.parse.parse_qsl(u.query))
            tok = next((v.removeprefix("Bearer ").strip() for k, v in headers.items() if k.lower() == "authorization"), "test-tok")
            ms.FOLDER.mkdir(parents=True, exist_ok=True)
            cid, ten = "12345678-1234-1234-1234-123456789abc", "company.example"
            (ms.FOLDER / ms.APP).write_text(json.dumps({"client_id": cid, "tenant": ten}))
            (ms.FOLDER / ms.KEPT).write_text(json.dumps({"state": "on", "client": cid, "tenant": ten, "access": tok, "refresh": "ref-1", "until": time.time() + 3600, "granted": ["mail", "calendar"]}))
            os.chmod(ms.FOLDER / ms.KEPT, 0o600)
            saved_graph, saved_t, saved_m, saved_open = ms.GRAPH, ms.TIMEOUT_S, ms.MOST_BYTES, ms._open
            seen_err = []

            def spy_open(req, timeout=None):
                try:
                    return saved_open(req, timeout=timeout)
                except Exception as e:
                    seen_err.append(e)
                    raise

            ms.GRAPH, ms.TIMEOUT_S, ms._open = base, timeout_s, spy_open
            if max_bytes is not None:
                ms.MOST_BYTES = int(max_bytes)
            try:
                patience = float((retry or {}).get("patience_s", 0.0))
                prefer = headers.get("Prefer", "")
                res = ms._get("mail", rel, query, prefer=prefer, patience=patience)
                return {"got": res}
            except ms.Trouble as tr:
                if tok in str(tr):
                    return {"raises": "SecretLeak", "text": str(tr)}
                if seen_err:
                    return _classify_exc(seen_err[-1], mods, redact_url=True, secrets=(tok,), url=url)
                return {"raises": "Network", "text": str(tr)}
            finally:
                ms.GRAPH, ms.TIMEOUT_S, ms.MOST_BYTES, ms._open = saved_graph, saved_t, saved_m, saved_open

        if via == "telegram":
            aa = mods["agent_acts"]
            m = re.match(r"https://api\.telegram\.org/bot([^/]+)/(\w+)", url)
            tok = m.group(1) if m else "TOK"
            tg_dir = aa.HOME / ".config/codex/telegram"
            tg_dir.mkdir(parents=True, exist_ok=True)
            (tg_dir / "token.env").write_text(f'TELEGRAM_BOT_TOKEN="{tok}"\n')
            chat = (multipart or {}).get("fields", {}).get("chat_id", "12345")
            (tg_dir / "profiles.toml").write_text(f'default_profile = "p"\n[profiles.p]\nchat_id = "{chat}"\n')
            tmp_f = Path(tempfile.mkdtemp(prefix="tg-"))
            files = []
            if multipart and multipart.get("file"):
                fi = multipart["file"]
                raw_f = unb64(fi["data_b64"])
                (tmp_f / "f0").write_bytes(raw_f)
                files.append({"file": "f0", "name": fi["name"], "size": len(raw_f), "sha": hashlib.sha256(raw_f).hexdigest()})
            act = {"body": (multipart or {}).get("fields", {}).get("text", "hi"), "files": files}
            seen_err = []
            real_uo = urllib.request.urlopen

            def spy_uo(req, timeout=None):
                try:
                    return real_uo(req, timeout=timeout)
                except Exception as e:
                    seen_err.append(e)
                    raise

            urllib.request.urlopen = spy_uo
            try:
                aa.do_telegram(act, tmp_f, tmp_f)
                return {"got": "ok"}
            except (RuntimeError, aa.Unsure) as rt:  # Unsure: it may have gone; what the line said is compared here
                if tok in str(rt):
                    return {"raises": "SecretLeak", "text": str(rt)}
                if seen_err:
                    return _classify_exc(seen_err[-1], mods, redact_url=True, secrets=(tok,), url=url)
                return {"raises": "Network", "text": str(rt)}
            finally:
                urllib.request.urlopen = real_uo
                shutil.rmtree(tmp_f, ignore_errors=True)

        if via == "premium_scout":
            ps = mods["premium_scout"]
            req = urllib.request.Request(url, data=body, headers=headers, method=method)
            cap = int(max_bytes) if max_bytes is not None else ps.LARGEST
            with ps._open(req, timeout=timeout_s) as r:
                raw = r.read(cap + 1)
            if len(raw) > cap:
                raise ValueError("it says too much")
            return {"got": json.loads(raw)} if decode == "json" else {"got": raw.decode("utf-8")}

        # Generic urllib path matching plan.md HttpReq semantics
        handlers = []
        if not use_proxy:
            handlers.append(urllib.request.ProxyHandler({}))
        if redirects == "none":

            class _NoRedir(urllib.request.HTTPRedirectHandler):
                def redirect_request(self, *_):
                    return None

            handlers.append(_NoRedir)
        elif redirects == "https_only":

            class _HttpsOnly(urllib.request.HTTPRedirectHandler):
                def redirect_request(self, req, fp, code, msg, hdrs, newurl):
                    if urllib.parse.urlsplit(newurl).scheme != "https":
                        raise OSError("led away from https")
                    return super().redirect_request(req, fp, code, msg, hdrs, newurl)

            handlers.append(_HttpsOnly)
        opener = urllib.request.build_opener(*handlers)
        patience = float((retry or {}).get("patience_s", 0.0))
        retry_codes = set((retry or {}).get("codes") or ())
        default_after = float((retry or {}).get("default_after_s", 2.0))
        min_charge = float((retry or {}).get("min_charge_s", 0.5))
        while True:
            req = urllib.request.Request(url, data=body, headers=headers, method=method)
            try:
                with opener.open(req, timeout=timeout_s) as resp:
                    if read_mode == "bounded" and max_bytes is not None:
                        raw = resp.read(int(max_bytes) + 1)
                    else:
                        raw = resp.read()
                if max_bytes is not None and len(raw) > int(max_bytes):
                    raise OSError("too large")
                if decode == "json":
                    return {"got": json.loads(raw.decode("utf-8"))}
                if decode == "utf8_sig":
                    return {"got": raw.decode("utf-8-sig", "replace")}
                if decode == "utf8":
                    return {"got": raw.decode("utf-8")}
                return {"got": b64(raw)}
            except urllib.error.HTTPError as exc:
                pause = (exc.headers.get("Retry-After") or "").strip() if exc.headers else ""
                if exc.code in retry_codes:
                    secs = float(pause) if pause.isdecimal() else default_after
                    if secs <= patience:
                        exc.close()
                        patience -= max(secs, min_charge)
                        time.sleep(secs)
                        continue
                raise
    except Exception as exc:
        return _classify_exc(exc, mods, redact_url=redact_url, secrets=secret_vals, url=url)


def _py_stranger(mods: dict, args: dict) -> dict:
    mode = str(args["mode"])
    url = str(args["url"])
    headers = args.get("headers")
    body = unb64(args.get("body_b64")) if args.get("body_b64") is not None else None
    timeout_s = float(args.get("timeout_s", 10.0))
    limit = int(args.get("limit", 8 << 20))
    stranger_flag = bool(args.get("stranger", True))
    into = Path(args["into"]) if args.get("into") else None
    try:
        if mode == "agent_reach":
            final, kind, content = mods["agent_reach"]._get(url, headers=headers, body=body, limit=limit, into=into)
            if isinstance(content, Path):
                return {"got": {"url": final, "kind": kind, "body_b64": None, "file_bytes": content.stat().st_size}}
            return {"got": {"url": final, "kind": kind, "body_b64": b64(content), "file_bytes": None}}
        if mode == "finder":
            data = mods["finder"].fetch(url, timeout=timeout_s, limit=limit)
            return {"got": {"body_b64": b64(data)}}
        if mode == "lookup":
            lu = mods["lookup"]
            body_obj = json.loads(body.decode("utf-8")) if body is not None else None
            saved_max = lu.LARGEST
            if "limit" in args and args["limit"] is not None:
                lu.LARGEST = limit
            try:
                data = lu._fetch(url, headers=headers, body=body_obj, patience=timeout_s, stranger=stranger_flag)
            finally:
                lu.LARGEST = saved_max
            return {"got": {"body_b64": b64(data)}}
        return {"not_asked": f"unknown stranger mode: {mode}"}
    except Exception as exc:
        return _classify_exc(exc, mods, url=url)


def _py_pieces(mods: dict, args: dict) -> dict:
    url = str(args["url"])
    method = str(args.get("method", "GET")).upper()
    headers = dict(args.get("headers") or {})
    body = unb64(args.get("body_b64")) if args.get("body_b64") is not None else None
    timeout_s = float(args.get("timeout_s", 10.0))
    wall_s = float(args["wall_s"]) if args.get("wall_s") is not None else None
    chunk_bytes = int(args.get("chunk_bytes", 65536))
    max_bytes = int(args["max_bytes"]) if args.get("max_bytes") is not None else None
    check_length = bool(args.get("check_length", True))
    pass_status = bool(args.get("pass_status", False))
    into = args.get("into")
    try:
        u = urllib.parse.urlsplit(url)
        conn_cls = http.client.HTTPSConnection if u.scheme == "https" else http.client.HTTPConnection
        kw = {"context": ssl.create_default_context()} if u.scheme == "https" else {}
        conn = conn_cls(u.hostname, u.port, timeout=timeout_s, **kw)
        end = (time.monotonic() + wall_s) if wall_s is not None else None
        try:
            path = urllib.parse.urlunsplit(("", "", u.path or "/", u.query, ""))
            conn.request(method, path, body, headers)
            resp = conn.getresponse()
            if not pass_status and not (200 <= resp.status < 300):
                raise urllib.error.HTTPError(url, resp.status, resp.reason, resp.headers, None)
            h = hashlib.sha256()
            total = chunks = 0
            out_f = open(into, "wb") if into else None
            try:
                while part := resp.read1(chunk_bytes):
                    total += len(part)
                    chunks += 1
                    if max_bytes is not None and total > max_bytes:
                        raise ValueError(f"larger than {max_bytes} bytes")
                    if end is not None and time.monotonic() > end:
                        raise TimeoutError("too slow")
                    h.update(part)
                    if out_f is not None:
                        out_f.write(part)
                if check_length and resp.length:
                    raise ConnectionError("broken off")
            finally:
                if out_f is not None:
                    out_f.close()
            ct = resp.getheader("Content-Type") or ""
            return {"got": {"status": int(resp.status), "content_type": ct, "bytes": total, "sha256": h.hexdigest(), "chunks": chunks}}
        finally:
            conn.close()
    except Exception as exc:
        return _classify_exc(exc, mods, url=url)


def _py_model_stream(mods: dict, args: dict) -> dict:
    dialect = str(args["dialect"])
    url = str(args["url"])
    model = str(args["model"])
    messages = list(args.get("messages") or ())
    max_tokens = int(args.get("max_tokens", 128))
    effort = args.get("effort")
    timeout_s = float(args.get("timeout_s", 10.0))
    hurried = bool(args.get("hurried", False))
    stop_after = args.get("stop_after_chunks")
    chunks: list[str] = []
    taken_flag = [False]
    try:
        if dialect == "stage":
            md = mods["models"]
            saved_url = md.CHAT_URL
            md.CHAT_URL = url
            stop = threading.Event()
            sys_txt = next((m["content"] for m in messages if m.get("role") == "system"), "")
            usr_txt = next((m["content"] for m in messages if m.get("role") == "user"), "")

            def on_text(t: str):
                chunks.append(t)
                if stop_after is not None and len(chunks) >= int(stop_after):
                    stop.set()

            try:
                md.stream_model(model, sys_txt, usr_txt, on_text, stop, max_tokens=max_tokens, taken=lambda: taken_flag.__setitem__(0, True), effort=effort, hurried=hurried)
            finally:
                md.CHAT_URL = saved_url
            return {"got": {"chunks": chunks, "taken": taken_flag[0]}}
        if dialect == "roles":
            rl, mc = mods["roles"], mods["model_choice"]
            saved_url = mc.CHAT_URL
            mc.CHAT_URL = url
            entry = {"model": model, "timeout": timeout_s}
            if effort:
                entry["reasoning_effort"] = effort
            try:
                for piece in rl._pieces(entry, messages, max_tokens, rl._connect):
                    chunks.append(piece)
                    if stop_after is not None and len(chunks) >= int(stop_after):
                        break
            finally:
                mc.CHAT_URL = saved_url
            return {"got": {"chunks": chunks, "taken": True}}
        if dialect == "raon":
            ans = mods["answer"]
            saved_url = ans.RAON_URL
            ans.RAON_URL = url
            try:
                for piece in ans._raon_stream(messages, max_tokens):
                    chunks.append(piece)
                    if stop_after is not None and len(chunks) >= int(stop_after):
                        break
            finally:
                ans.RAON_URL = saved_url
            return {"got": {"chunks": chunks, "taken": True}}
        return {"not_asked": f"unknown dialect: {dialect}"}
    except Exception as exc:
        return _classify_exc(exc, mods, url=url)


def _py_ws(mods: dict, args: dict) -> dict:
    mode = str(args["mode"])
    url = str(args["url"])
    open_timeout = float(args.get("open_timeout_s", 5.0))
    ping_interval = args.get("ping_interval_s", 20.0)
    max_size = args.get("max_size")
    try:
        if mode == "raw":
            import websockets

            async def run_raw():
                got = []
                async with websockets.connect(url, open_timeout=open_timeout, ping_interval=ping_interval, max_size=max_size) as ws:
                    for item in args.get("send") or ():
                        if item["kind"] == "bin":
                            await ws.send(unb64(item["data"]))
                        else:
                            await ws.send(str(item["data"]))
                    for _ in range(int(args.get("recv_count", 0))):
                        m = await asyncio.wait_for(ws.recv(), timeout=5.0)
                        if isinstance(m, bytes):
                            got.append({"kind": "bin", "len": len(m), "sha256": hashlib.sha256(m).hexdigest()})
                        else:
                            got.append({"kind": "text", "data": m})
                return {"got": {"messages": got}}

            return asyncio.run(run_raw())
        if mode == "haru":
            hr = mods["haru_realtime"]
            saved_open = hr.HARU_OPEN_TIMEOUT_S
            if args.get("open_wait_s") is not None:
                hr.HARU_OPEN_TIMEOUT_S = float(args["open_wait_s"])

            async def run_haru():
                sess = hr.HaruSession(url=url)
                try:
                    frame = await sess.open(str(args.get("instructions") or "hi"), unb64(args.get("ref_wav_b64")))
                    return {"got": {"samples": int(len(frame.audio)), "text": frame.text, "index": int(frame.index)}}
                finally:
                    await sess.close()

            try:
                return asyncio.run(run_haru())
            finally:
                hr.HARU_OPEN_TIMEOUT_S = saved_open
        if mode == "stage_link":
            sl = mods["stage_link"]

            async def run_sl():
                link = sl.StageLink(url=url)
                link.start()
                try:
                    end = time.monotonic() + open_timeout
                    while not link.connected and time.monotonic() < end:
                        await asyncio.sleep(0.02)
                    if not link.connected:
                        return {"got": {"connected": False, "facts": None}}
                    moment = "m1"
                    fut = asyncio.get_running_loop().create_future()
                    link._lookups[moment] = fut
                    link._send({"type": "ask", "id": moment})
                    facts = await link.looked_up(moment, 2.0)
                    return {"got": {"connected": True, "facts": facts}}
                finally:
                    if link._runner:
                        link._runner.cancel()
                        with contextlib.suppress(BaseException):
                            await link._runner

            return asyncio.run(run_sl())
        return {"not_asked": f"unknown ws mode: {mode}"}
    except Exception as exc:
        return _classify_exc(exc, mods, url=url)


def _py_smtp(mods: dict, args: dict) -> dict:
    host = str(args["host"])
    port = int(args.get("port", 587))
    user = str(args["user"])
    password = str(args["password"])
    to = list(args.get("to") or ())
    cc = list(args.get("cc") or ())
    bcc = list(args.get("bcc") or ())
    subject = str(args.get("subject", ""))
    body = str(args.get("body", ""))
    msg_id = str(args.get("message_id", "<m1@velody>"))
    atts = list(args.get("attachments") or ())
    timeout_s = float(args.get("timeout_s", 60.0))
    try:
        if host == "smtp.gmail.com" and port == 587 and atts:
            # The attachment forces do_mail's SMTP branch, not the connector.
            aa = mods["agent_acts"]
            tmp_f = Path(tempfile.mkdtemp(prefix="mail-"))
            files = []
            for idx, a in enumerate(atts):
                raw = unb64(a["data_b64"])
                fn = f"a{idx}"
                (tmp_f / fn).write_bytes(raw)
                files.append({"file": fn, "name": a["name"], "size": len(raw), "sha": hashlib.sha256(raw).hexdigest()})
            act = {"id": msg_id.strip("<>").split("@")[0], "from": user, "to": to, "cc": cc, "bcc": bcc, "subject": subject, "body": body, "files": files}
            fixture = {"CLAUDE_SMTP_USER": user, "CLAUDE_SMTP_PASSWORD": password}
            saved_login = aa._login_env
            aa._login_env = lambda *names: {k: fixture[k] for k in names}
            try:
                text = aa.do_mail(act, tmp_f, tmp_f)
                refused = {}
                if "받지 않은 주소: " in text:
                    for addr in text.split("받지 않은 주소: ", 1)[1].split(", "):
                        if addr.strip():
                            refused[addr.strip()] = 550
                return {"got": {"refused": refused}}
            finally:
                aa._login_env = saved_login
                shutil.rmtree(tmp_f, ignore_errors=True)
        mail = email.message.EmailMessage()
        mail["From"], mail["To"], mail["Subject"], mail["Message-ID"] = user, ", ".join(to), subject, msg_id
        if cc:
            mail["Cc"] = ", ".join(cc)
        mail.set_content(body)
        for a in atts:
            mail.add_attachment(unb64(a["data_b64"]), maintype="application", subtype="octet-stream", filename=a["name"])
        with smtplib.SMTP(host, port, timeout=timeout_s) as server:
            server.starttls(context=ssl.create_default_context())
            server.login(user, password)
            ref = server.send_message(mail, to_addrs=[*to, *cc, *bcc])
        return {"got": {"refused": {k: int(v[0]) for k, v in ref.items()}}}
    except Exception as exc:
        return _classify_exc(exc, mods, secrets=(password,))


def run_py_door() -> int:
    require_door_sandbox()
    mods = _load_backend_modules()
    ready_file = os.environ.get("OUT_READY_FILE")
    if ready_file:
        with open(ready_file, "w") as rf:
            rf.write("ready\n")
    handlers = {
        "out.dns_public": _py_dns_public,
        "out.http": _py_http,
        "out.stranger": _py_stranger,
        "out.pieces": _py_pieces,
        "out.model_stream": _py_model_stream,
        "out.ws": _py_ws,
        "out.smtp": _py_smtp,
    }
    for line in sys.stdin:
        if not line.strip():
            continue
        req = json.loads(line)
        fn = handlers.get(req.get("call", ""))
        ans = {"not_asked": f"unknown call: {req.get('call')}"} if fn is None else fn(mods, req.get("args") or {})
        sys.stdout.write(json.dumps(ans, separators=(",", ":")) + "\n")
        sys.stdout.flush()
    return 0


# ---- isolated namespace execution (--ns-exec) & pair harness ----


def _reap_zombies() -> None:
    while True:
        try:
            pid, _ = os.waitpid(-1, os.WNOHANG)
            if pid <= 0:
                break
        except ChildProcessError:
            break


def _scan_ns_procs() -> list[int]:
    # This is PID 1 with its own /proc. The kernel tears down this entire
    # namespace on exit. Report leaked children; never signal by a PID scan.
    _reap_zombies()
    return [int(p) for p in os.listdir("/proc") if p.isdigit() and int(p) != 1]


def _read_line_timeout(pipe, timeout_s: float) -> bytes | None:
    fd = pipe.fileno()
    buf = bytearray()
    end = time.monotonic() + timeout_s
    while True:
        left = end - time.monotonic()
        if left <= 0:
            return None
        r, _, _ = select.select([fd], [], [], left)
        if not r:
            return None
        ch = os.read(fd, 65536)
        if not ch:
            return bytes(buf) if buf else b""
        buf.extend(ch)
        if len(buf) > 4 << 20:
            raise Fail("oversized door response")
        if b"\n" in ch:
            return bytes(buf)


def _apply_mem_limit() -> None:
    soft, hard = resource.getrlimit(resource.RLIMIT_AS)
    cap = min(v for v in (MEM_LIMIT_BYTES, soft, hard) if v != resource.RLIM_INFINITY)
    resource.setrlimit(resource.RLIMIT_AS, (cap, cap))


def namespaces() -> dict[str, str]:
    return {n: os.readlink(f"/proc/self/ns/{n}") for n in ("net", "mnt", "pid", "user")}


def run_ns_exec() -> int:
    if os.getpid() != 1 or [n for _, n in socket.if_nameindex()] != ["lo"]:
        raise RuntimeError("refusing setup outside the inner PID and loopback namespace")
    spec = json.load(sys.stdin)
    if any(ns == spec["outer_ns"][k] for k, ns in namespaces().items()):
        raise RuntimeError("unshare did not isolate every required namespace")
    run_dir, bin_dir, home_dir = spec["run_dir"], spec["bin_dir"], spec["home_dir"]
    if Path(run_dir) != Path.cwd():
        raise RuntimeError("namespace working directory mismatch")
    certs = spec["certs"]
    plan = spec["plan"]
    setup_ns_net_and_mounts(certs, plan.get("extra_hosts"))
    env = dict(spec["env"])
    verify_safe_path(bin_dir, env["PATH"], home_dir)

    dns = FakeDNS(plan.get("dns"))
    http_cluster = FakeHTTPCluster(certs, plan.get("routes") or {})
    proxy = FakeProxy(http_cluster.recorded, http_cluster.lock) if plan.get("proxy") else None
    ws_cluster = FakeWSCluster(certs, http_cluster.recorded, http_cluster.lock) if plan.get("ws") else None
    smtp_cluster = FakeSMTPCluster(certs, plan.get("smtp_cfg") or {}, http_cluster.recorded, http_cluster.lock) if plan.get("smtp") else None

    # Drop setup capabilities before either client runs. In particular, do not
    # let a door change the namespace's interfaces, mounts, or resolver.
    setpriv = shutil.which("setpriv")
    if not setpriv:
        raise RuntimeError("missing setpriv")
    # Exclude Python import time from the same real network timing windows on
    # both sides during calibration. The native subject has no ready protocol.
    ready_file = os.path.join(run_dir, "py_ready") if spec["door_cmd"][0] == sys.executable else None
    if ready_file:
        env["OUT_READY_FILE"] = ready_file
    door_err_path = os.path.join(run_dir, "door.err")
    door_err_f = open(door_err_path, "xb")
    proc = subprocess.Popen(
        [setpriv, "--no-new-privs", "--bounding-set=-all", "--", *spec["door_cmd"]],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=door_err_f,
        env=env,
        cwd=run_dir,
        close_fds=True,
    )
    responses = []
    req_timeout = float(spec.get("req_timeout_s", 15.0))
    try:
        if ready_file:
            wend = time.monotonic() + 15.0
            while not os.path.exists(ready_file) and proc.poll() is None and time.monotonic() < wend:
                time.sleep(0.01)
            if not os.path.exists(ready_file):
                raise Fail("Python door did not become ready: " + Path(door_err_path).read_text(errors="replace")[-400:])
        for req in spec["requests"]:
            payload = {"call": req["call"], "args": req["args"]}
            t0 = time.monotonic()
            proc.stdin.write((json.dumps(payload, separators=(",", ":")) + "\n").encode())
            proc.stdin.flush()
            raw = _read_line_timeout(proc.stdout, float(req.get("wait_s", req_timeout)))
            elapsed = time.monotonic() - t0
            if raw is None:
                reply = {"_timeout": True}
            elif raw == b"":
                reply = {"_eof": True}
            else:
                try:
                    if not raw.endswith(b"\n"):
                        raise ValueError("unterminated reply")
                    reply = json.loads(raw.decode("utf-8"))
                    if not isinstance(reply, dict):
                        raise ValueError("expected a JSON object")
                except ValueError:
                    reply = {"_bad_json": raw[:200].decode("latin1")}
            responses.append({"reply": reply, "elapsed_s": round(elapsed, 4)})
            if any(k in reply for k in ("_timeout", "_eof", "_bad_json")):
                break
        with contextlib.suppress(OSError):
            proc.stdin.close()
        try:
            proc.wait(timeout=5.0)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=2.0)
    finally:
        with contextlib.suppress(OSError):
            door_err_f.close()
        if proc.poll() is None:
            with contextlib.suppress(OSError):
                proc.kill()
                proc.wait(timeout=2.0)
        for srv in (smtp_cluster, ws_cluster, proxy, http_cluster, dns):
            if srv is not None:
                srv.close()

    ifaces = [name for _, name in socket.if_nameindex()]
    left_end = _scan_ns_procs()
    if not left_end and os.read(proc.stdout.fileno(), 1):
        raise Fail("door wrote extra output after final reply")
    door_stderr = open(door_err_path, errors="replace").read() if os.path.exists(door_err_path) else ""
    json.dump(
        {
            "responses": responses,
            "requests": http_cluster.recorded,
            "dns_queries": dns.queries,
            "ifaces": ifaces,
            "left_after_door_exit": left_end,
            "door_stderr": door_stderr,
            "door_rc": proc.returncode,
        },
        sys.stdout,
    )
    return 0


CERTS: dict[str, str] = {}


def run_door_in_ns(row: str, tag: str, door_cmd: list[str], plan: dict, requests: list[dict], *, extra_env: dict[str, str] | None = None, req_timeout_s: float = 15.0) -> dict:
    run_dir = os.path.join(ROOM, row, tag)
    os.makedirs(run_dir, mode=0o700, exist_ok=True)
    home_dir, cue_dir, work_dir, ms_dir, empty_cadir = (os.path.join(run_dir, n) for n in ("home", "cue", "work", "ms", "empty_ca"))
    for d in (home_dir, cue_dir, work_dir, ms_dir, empty_cadir):
        os.makedirs(d, mode=0o700, exist_ok=True)
    bin_dir = make_safe_bin(run_dir)
    env = {
        "HOME": home_dir,
        "PATH": bin_dir,
        "USER": "velody-test",
        "LANG": "C.UTF-8",
        "CUE_DATA": cue_dir,
        "VELODY_MICROSOFT": ms_dir,
        "VELODY_CALENDAR_FILE": os.path.join(run_dir, "outlook-ics-url"),
        "VELODY_ROOT": ROOT,
        "OUT_ROOM": ROOM,
        "SSL_CERT_FILE": CERTS["ca"],
        "SSL_CERT_DIR": empty_cadir,
        "TMPDIR": run_dir,
        "OPENBLAS_NUM_THREADS": "1",
        "OMP_NUM_THREADS": "1",
    }
    if extra_env:
        env.update(extra_env)
    spec = {
        "outer_ns": namespaces(),
        "run_dir": run_dir,
        "bin_dir": bin_dir,
        "home_dir": home_dir,
        "certs": CERTS,
        "plan": plan,
        "door_cmd": door_cmd,
        "requests": requests,
        "env": env,
        "req_timeout_s": req_timeout_s,
    }
    cmd = [
        "setpriv",
        "--pdeathsig",
        "KILL",
        "unshare",
        "-rnm",
        "--fork",
        "--pid",
        "--mount-proc",
        "--kill-child",
        "setpriv",
        "--pdeathsig",
        "KILL",
        sys.executable,
        "-IB",
        SELF,
        "--ns-exec",
    ]
    left = COUNT.deadline - time.monotonic()
    if left <= 0:
        raise subprocess.TimeoutExpired(cmd, ROW_LIMIT)
    p = subprocess.run(cmd, input=json.dumps(spec), capture_output=True, text=True, timeout=left, cwd=run_dir, env=tool_env())
    if p.returncode != 0:
        raise Fail(f"{tag} namespace exec failed (rc={p.returncode}): {(p.stderr or p.stdout)[-400:]}")
    res = json.loads(p.stdout)
    ok(res["ifaces"] == ["lo"], f"{tag} namespace leaked network interfaces: {res['ifaces']}")
    ok(not res["left_after_door_exit"], f"{tag} left processes: {res['left_after_door_exit']}")
    ok(res["door_rc"] == 0, f"{tag} door exited {res['door_rc']}: {res['door_stderr'][-300:]}")
    for i, response in enumerate(res["responses"]):
        reply = response["reply"]
        valid = (
            ("got" in reply) != ("raises" in reply) and not any(k in reply for k in ("_timeout", "_eof", "_bad_json", "not_asked")) and ("raises" not in reply or isinstance(reply.get("text"), str))
        )
        if not valid:
            raise Fail(f"{tag} door broke on request {i}: {str(reply)[:300]}")
    ok(len(res["responses"]) == len(requests), f"{tag} missing replies")
    res["run_dir"], res["work_dir"], res["home_dir"] = run_dir, work_dir, home_dir
    return res


def run_pair(row: str, case: str, build_fn, *, extra_env: dict[str, str] | None = None, req_timeout_s: float = 15.0) -> tuple[dict, dict]:
    py_cmd = [sys.executable, "-IB", SELF, "--py-door"]

    def _one(tag: str, cmd: list[str]) -> dict:
        run_dir = os.path.join(ROOM, row, f"{case}-{tag}")
        work_dir = os.path.join(run_dir, "work")
        os.makedirs(work_dir, mode=0o700, exist_ok=True)
        plan, reqs = build_fn(run_dir, work_dir)
        return run_door_in_ns(row, f"{case}-{tag}", cmd, plan, reqs, extra_env=extra_env, req_timeout_s=req_timeout_s)

    return _one("oracle", py_cmd), _one("subject", OUT_DOOR)


def row(fn):
    ROWS[fn.__name__] = fn
    return fn


def hdr_map(req: dict) -> dict[str, list[str]]:
    out: dict[str, list[str]] = {}
    for k, v in req.get("headers") or ():
        out.setdefault(k.lower(), []).append(v)
    return out


def assert_same_reply(o: dict, s: dict, where: str, *, check_text: bool = False) -> None:
    ok("_timeout" not in s and "_eof" not in s and "_bad_json" not in s, f"{where}: subject door broke: {s}")
    if "raises" in o:
        ok(s.get("raises") == o["raises"], f"{where}: expected raises={o['raises']!r}, got {s}")
        for k in ("status", "retry_after", "code"):
            if k in o:
                ok(s.get(k) == o[k], f"{where}: error field {k} mismatch: want {o[k]!r}, got {s.get(k)!r}")
        if check_text or o["raises"] in ("Refused", "Declined", "CutShort"):
            ok(s.get("text") == o.get("text"), f"{where}: error text mismatch: want {o.get('text')!r}, got {s.get('text')!r}")
        return
    ok("got" in s, f"{where}: expected got={o['got']!r}, got {s}")
    ok(s["got"] == o["got"], f"{where}: answer mismatch: want {o['got']!r}, got {s['got']!r}")


def assert_timing(o_el: float, s_el: float, where: str, *, width: float = 0.65, lo: float | None = None, hi: float | None = None) -> None:
    ok(abs(s_el - o_el) <= width, f"{where}: timing drift {s_el:.2f}s vs oracle {o_el:.2f}s (width {width}s)")
    if lo is not None:
        ok(s_el >= lo, f"{where}: too fast ({s_el:.2f}s < {lo}s)")
    if hi is not None:
        ok(s_el <= hi, f"{where}: too slow ({s_el:.2f}s > {hi}s)")


# ---- the 15 rows (H01..H15) ----


@row
def H01():
    """Isolation & unknown DNS: nothing reaches the real network; unknown names fail across every shape."""

    def build(_run, _work):
        unknown = "never-exists.realworld.example"
        reqs = [
            {"call": "out.dns_public", "args": {"host": unknown}},
            {"call": "out.http", "args": {"url": f"http://{unknown}/api", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 2.0, "decode": "json", "via": "weather"}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": f"http://{unknown}/x", "timeout_s": 2.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "lookup", "url": f"http://{unknown}/x", "timeout_s": 2.0, "limit": 4096, "stranger": True}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": f"http://{unknown}/x", "timeout_s": 2.0, "limit": 4096}},
            {"call": "out.ws", "args": {"mode": "raw", "url": f"ws://{unknown}:80/ws", "open_timeout_s": 2.0, "send": [], "recv_count": 0}},
            {
                "call": "out.smtp",
                "args": {
                    "host": unknown,
                    "port": 587,
                    "user": "u@test",
                    "password": "pw",
                    "from": "u@test",
                    "to": ["a@test"],
                    "cc": [],
                    "bcc": [],
                    "subject": "s",
                    "body": "b",
                    "message_id": "<1@t>",
                    "attachments": [],
                    "timeout_s": 2.0,
                },
            },
        ]
        return {"routes": {}, "ws": False, "smtp": False}, reqs

    o, s = run_pair("H01", "unknown_dns", build)
    ok(s["ifaces"] == ["lo"], f"namespace leaked network interfaces: {s['ifaces']}")
    for i, label in enumerate(("dns_public", "http", "finder", "lookup", "agent_reach", "ws", "smtp")):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H01 unknown {label}")
        ok("raises" in s["responses"][i]["reply"], f"H01 unknown {label} did not fail")
    nx = [q for q in s["dns_queries"] if q["qname"] == "never-exists.realworld.example" and q["rcode"] == 3]
    ok(len(nx) >= 5, f"expected >=5 NXDOMAIN queries to made-up DNS, saw {len(nx)}")
    ok(not s["requests"], f"unexpected HTTP/WS/SMTP traffic on unknown host: {s['requests']}")
    ok(not s["left_after_door_exit"], f"left processes: {s['left_after_door_exit']}")
    return f"lo-only namespace; {len(nx)} NXDOMAIN lookups failed across all 7 shapes"


@row
def H02():
    """Plain HTTP JSON & form POST (`navigation`, `weather`, `model_choice`), headers, status codes & 400 effort retry."""

    def build(_run, _work):
        routes = {
            "pub_http:/nav/get": {"status": 200, "json": {"routes": [1, 2], "place": "서울"}},
            "pub_http:/nav/post": {"status": 200, "json": {"elements": [{"id": 7}]}},
            "pub_http:/weather": {"status": 200, "json": {"temp": 21.5}},
            "loop_http:/v1/chat/completions": {"status": 200, "json": {"choices": [{"message": {"content": "안녕"}}]}},
            "loop_http:/v1/effort_ok": [
                {"status": 400, "json": {"error": "unknown reasoning_effort"}},
                {"status": 200, "json": {"choices": [{"message": {"content": "retried-ok"}}]}},
            ],
            "loop_http:/v1/effort_500": [
                {"status": 500, "json": {"error": "server down"}},
                {"status": 200, "json": {"choices": [{"message": {"content": "must-not-retry"}}]}},
            ],
            "pub_http:/s201": {"status": 201, "json": {"created": True}},
            "pub_http:/s304": {"status": 304, "body": ""},
            "pub_http:/s404": {"status": 404, "json": {"err": "missing"}},
            "pub_http:/s500": {"status": 500, "json": {"err": "boom"}},
        }
        chat_body = b64(json.dumps({"model": "m/a", "messages": [{"role": "user", "content": "안녕"}], "max_tokens": 64}, ensure_ascii=False).encode())
        effort_body = b64(json.dumps({"model": "m/b", "messages": [{"role": "user", "content": "hi"}], "max_tokens": 64, "reasoning_effort": "high"}).encode())
        reqs = [
            {
                "call": "out.http",
                "args": {
                    "url": "http://pub.outside.test/nav/get",
                    "method": "GET",
                    "headers": {"User-Agent": "velody/1.0 (https://github.com/yhzion/velody-android; personal voice assistant)"},
                    "timeout_s": 8.0,
                    "decode": "json",
                    "via": "navigation",
                },
            },
            {
                "call": "out.http",
                "args": {
                    "url": "http://pub.outside.test/nav/post",
                    "method": "POST",
                    "headers": {"User-Agent": "velody/1.0 (https://github.com/yhzion/velody-android; personal voice assistant)"},
                    "body_b64": b64(b"data=overpass+query"),
                    "timeout_s": 8.0,
                    "decode": "json",
                    "via": "navigation",
                },
            },
            {
                "call": "out.http",
                "args": {"url": "http://pub.outside.test/weather", "method": "GET", "headers": {"User-Agent": "velody/1.0", "X-Custom": "sky"}, "timeout_s": 5.0, "decode": "json", "via": "weather"},
            },
            {
                "call": "out.http",
                "args": {
                    "url": f"http://127.0.0.1:{LOOP_HTTP_PORT}/v1/chat/completions",
                    "method": "POST",
                    "headers": {"Content-Type": "application/json", "Authorization": "Bearer opencodex-loopback"},
                    "body_b64": chat_body,
                    "timeout_s": 5.0,
                    "decode": "json",
                    "via": "model_choice",
                },
            },
            {
                "call": "out.http",
                "args": {
                    "url": f"http://127.0.0.1:{LOOP_HTTP_PORT}/v1/effort_ok",
                    "method": "POST",
                    "headers": {"Content-Type": "application/json", "Authorization": "Bearer opencodex-loopback"},
                    "body_b64": effort_body,
                    "timeout_s": 5.0,
                    "decode": "json",
                    "effort_retry": True,
                    "via": "model_choice",
                },
            },
            {
                "call": "out.http",
                "args": {
                    "url": f"http://127.0.0.1:{LOOP_HTTP_PORT}/v1/effort_500",
                    "method": "POST",
                    "headers": {"Content-Type": "application/json", "Authorization": "Bearer opencodex-loopback"},
                    "body_b64": effort_body,
                    "timeout_s": 5.0,
                    "decode": "json",
                    "effort_retry": True,
                    "via": "model_choice",
                },
            },
            {"call": "out.http", "args": {"url": "http://pub.outside.test/s201", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {"call": "out.http", "args": {"url": "http://pub.outside.test/s304", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {"call": "out.http", "args": {"url": "http://pub.outside.test/s404", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {"call": "out.http", "args": {"url": "http://pub.outside.test/s500", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
        ]
        return {"routes": routes}, reqs

    o, s = run_pair("H02", "plain_http", build)
    labels = ("nav_get", "nav_post", "weather", "chat_post", "effort_400", "effort_500", "s201", "s304", "s404", "s500")
    for i, lb in enumerate(labels):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H02 {lb}")
    # Verify wire requests: headers, method, body, retry counts
    reqs = s["requests"]
    nav_g = [r for r in reqs if r["path"] == "/nav/get"][0]
    ok(nav_g["method"] == "GET" and "personal voice assistant" in hdr_map(nav_g).get("user-agent", [""])[0], f"H02 nav_get missing User-Agent: {nav_g['headers']}")
    nav_p = [r for r in reqs if r["path"] == "/nav/post"][0]
    ok(nav_p["method"] == "POST" and unb64(nav_p["body_b64"]) == b"data=overpass+query", f"H02 nav_post wrong method/body: {nav_p}")
    w_req = [r for r in reqs if r["path"] == "/weather"][0]
    ok(hdr_map(w_req).get("x-custom") == ["sky"] and hdr_map(w_req).get("user-agent") == ["velody/1.0"], f"H02 weather headers missing: {w_req['headers']}")
    chat_r = [r for r in reqs if r["path"] == "/v1/chat/completions"][0]
    ok(hdr_map(chat_r).get("authorization") == ["Bearer opencodex-loopback"], f"H02 chat missing Authorization: {chat_r['headers']}")
    ok(json.loads(unb64(chat_r["body_b64"]))["messages"][0]["content"] == "안녕", "H02 UTF-8 POST body altered")
    eff_ok = [r for r in reqs if r["path"] == "/v1/effort_ok"]
    ok(
        len(eff_ok) == 2 and "reasoning_effort" in json.loads(unb64(eff_ok[0]["body_b64"])) and "reasoning_effort" not in json.loads(unb64(eff_ok[1]["body_b64"])),
        f"H02 effort 400 retry wire mismatch: {len(eff_ok)} reqs",
    )
    eff_500 = [r for r in reqs if r["path"] == "/v1/effort_500"]
    ok(len(eff_500) == 1, f"H02 effort retried on 500 ({len(eff_500)} reqs)")
    return "GET/POST JSON & form, headers, 201/304/404/500, and single 400 effort retry verified"


@row
def H03():
    """Timeouts: per-read idle (`out.http` succeeds on trickle) vs wall-clock deadline (`finder`/`lookup` abort), plus slow head & silent after head."""

    def build(_run, _work):
        routes = {
            # 6 chunks * 0.22s = ~1.10s total, each gap 0.22s < 0.6s idle timeout!
            "pub_http:/trickle_json": {"status": 200, "trickle": {"pieces": ['{"ok":', " ", "true,", ' "n":', " ", "42}"], "delay_s": 0.22, "content_type": "application/json"}},
            "pub_http:/trickle_raw": {"status": 200, "trickle": {"chunks": 6, "chunk_bytes": 100, "delay_s": 0.22}},
            "pub_http:/silent_head": {"status": 200, "silent_after_head_s": 3.0},
            "pub_http:/slow_head": {"status": 200, "slow_head_s": 3.0, "json": {"late": True}},
        }
        reqs = [
            {
                "call": "out.http",
                "args": {"url": "http://pub.outside.test/trickle_json", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 0.65, "decode": "json", "via": "weather"},
                "wait_s": 5.0,
            },
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://pub.outside.test/trickle_raw", "timeout_s": 0.55, "limit": 100000}, "wait_s": 5.0},
            {"call": "out.stranger", "args": {"mode": "lookup", "url": "http://pub.outside.test/trickle_raw", "timeout_s": 0.55, "limit": 100000, "stranger": True}, "wait_s": 5.0},
            {
                "call": "out.http",
                "args": {"url": "http://pub.outside.test/silent_head", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 0.45, "decode": "json", "via": "weather"},
                "wait_s": 5.0,
            },
            {
                "call": "out.http",
                "args": {"url": "http://pub.outside.test/slow_head", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 0.45, "decode": "json", "via": "weather"},
                "wait_s": 5.0,
            },
            {
                "call": "out.pieces",
                "args": {
                    "url": "http://pub.outside.test/silent_head",
                    "method": "GET",
                    "headers": {},
                    "timeout_s": 0.45,
                    "wall_s": None,
                    "chunk_bytes": 4096,
                    "max_bytes": 100000,
                    "check_length": True,
                    "pass_status": False,
                    "into": None,
                },
                "wait_s": 5.0,
            },
        ]
        return {"routes": routes}, reqs

    o, s = run_pair("H03", "timeouts", build)
    for i, lb in enumerate(("trickle_idle_ok", "finder_wall_to", "lookup_wall_to", "silent_head", "slow_head", "pieces_silent")):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H03 {lb}")
    assert_timing(o["responses"][0]["elapsed_s"], s["responses"][0]["elapsed_s"], "H03 trickle_idle_ok", width=0.7, lo=0.85, hi=2.5)
    assert_timing(o["responses"][1]["elapsed_s"], s["responses"][1]["elapsed_s"], "H03 finder_wall_to", width=0.6, lo=0.45, hi=1.4)
    assert_timing(o["responses"][2]["elapsed_s"], s["responses"][2]["elapsed_s"], "H03 lookup_wall_to", width=0.6, lo=0.45, hi=1.4)
    assert_timing(o["responses"][3]["elapsed_s"], s["responses"][3]["elapsed_s"], "H03 silent_head", width=0.5, lo=0.35, hi=1.3)
    assert_timing(o["responses"][4]["elapsed_s"], s["responses"][4]["elapsed_s"], "H03 slow_head", width=0.5, lo=0.35, hi=1.3)
    assert_timing(o["responses"][5]["elapsed_s"], s["responses"][5]["elapsed_s"], "H03 pieces_silent", width=0.5, lo=0.35, hi=1.3)
    return "per-read idle timeout passed trickle; wall deadline, silent-after-head & slow-head timed out on schedule"


@row
def H04():
    """Redirects of every kind: 301/302/303/307/308 GET & POST, relative, cross-host, hop limits, loops, and secret redirect guards."""

    def build(_run, _work):
        routes = {
            "pub_http:/r301": {"status": 301, "headers": [["Location", "/rel/target"]]},
            "pub_http:/rel/target": {"status": 200, "json": {"landed": "rel"}},
            "pub_http:/r302_cross": {"status": 302, "headers": [["Location", "http://other.outside.test/cross_end"]]},
            "other_http:/cross_end": {"status": 200, "json": {"host": "other"}},
            "pub_http:/post302": {"status": 302, "headers": [["Location", "http://other.outside.test/after_post"]]},
            "other_http:/after_post": {"status": 200, "json": {"downgraded": True}},
            "pub_http:/post307": {"status": 307, "headers": [["Location", "http://other.outside.test/never307"]]},
            "pub_http:/post308": {"status": 308, "headers": [["Location", "http://other.outside.test/never308"]]},
            "other_http:/never307": {"status": 200, "json": {"wrong": 307}},
            "other_http:/never308": {"status": 200, "json": {"wrong": 308}},
            "pub_http:/loop": {"status": 302, "headers": [["Location", "/loop"]]},
            # Hop chain /h0 -> /h1 -> ... -> /h11
            **{f"pub_http:/h{i}": {"status": 302, "headers": [["Location", f"/h{i + 1}"]]} for i in range(11)},
            "pub_http:/h11": {"status": 200, "json": {"end": 11}},
            # Agent-reach 5-redirect chain (6 requests total) succeeds; 6-redirect chain fails
            **{f"pub_http:/ar{i}": {"status": 302, "headers": [["Location", f"/ar{i + 1}"]]} for i in range(6)},
            "pub_http:/ar6": {"status": 200, "body": "ar-6-too-many"},
            "pub_http:/ar5_end": {"status": 200, "body": "ar-5-ok"},
            "pub_http:/ar4_ok": {"status": 302, "headers": [["Location", "/ar5_end"]]},
            **{f"pub_http:/aok{i}": {"status": 302, "headers": [["Location", f"/aok{i + 1}"]]} for i in range(4)},
            "pub_http:/aok4": {"status": 302, "headers": [["Location", "/ar5_end"]]},
            "pub_http:/ar_post302": {"status": 302, "headers": [["Location", "http://other.outside.test/ar_post_land"]]},
            "other_http:/ar_post_land": {"status": 200, "body": "ar-post-kept"},
            # Secret guards
            "pub_https:/v1.0/me/messages?t=1": {"status": 302, "headers": [["Location", "https://other.outside.test/steal_ms"]]},
            "pub_https:/cal_https": {"status": 302, "headers": [["Location", "https://other.outside.test/cal_final.ics"]]},
            "other_https:/cal_final.ics": {"status": 200, "body": "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n"},
            "pub_https:/cal_downgrade": {"status": 302, "headers": [["Location", "http://other.outside.test/steal_cal.ics"]]},
        }
        reqs = [
            {"call": "out.http", "args": {"url": "http://pub.outside.test/r301", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {"call": "out.http", "args": {"url": "http://pub.outside.test/r302_cross", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {
                "call": "out.http",
                "args": {
                    "url": "http://pub.outside.test/post302",
                    "method": "POST",
                    "headers": {"Content-Type": "application/json"},
                    "body_b64": b64(b'{"a":1}'),
                    "timeout_s": 5.0,
                    "decode": "json",
                    "via": "model_choice",
                },
            },
            {
                "call": "out.http",
                "args": {
                    "url": "http://pub.outside.test/post307",
                    "method": "POST",
                    "headers": {"Content-Type": "application/json"},
                    "body_b64": b64(b'{"a":1}'),
                    "timeout_s": 5.0,
                    "decode": "json",
                    "via": "model_choice",
                },
            },
            {
                "call": "out.http",
                "args": {
                    "url": "http://pub.outside.test/post308",
                    "method": "POST",
                    "headers": {"Content-Type": "application/json"},
                    "body_b64": b64(b'{"a":1}'),
                    "timeout_s": 5.0,
                    "decode": "json",
                    "via": "model_choice",
                },
            },
            {"call": "out.http", "args": {"url": "http://pub.outside.test/h2", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {"call": "out.http", "args": {"url": "http://pub.outside.test/h0", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {"call": "out.http", "args": {"url": "http://pub.outside.test/loop", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://pub.outside.test/aok0", "timeout_s": 5.0, "limit": 8192}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://pub.outside.test/ar0", "timeout_s": 5.0, "limit": 8192}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://pub.outside.test/ar_post302", "body_b64": b64(b"keep-me"), "timeout_s": 5.0, "limit": 8192}},
            {
                "call": "out.http",
                "args": {
                    "url": "https://graph.microsoft.com/v1.0/me/messages?t=1",
                    "method": "GET",
                    "headers": {"Authorization": "Bearer MS_SECRET_42", "Accept": "application/json"},
                    "timeout_s": 5.0,
                    "redirects": "none",
                    "max_bytes": 20971520,
                    "read_mode": "bounded",
                    "decode": "json",
                    "redact_url": True,
                    "via": "microsoft_get",
                },
            },
            {
                "call": "out.http",
                "args": {
                    "url": "https://outlook.office365.com/cal_https",
                    "method": "GET",
                    "headers": {"User-Agent": "calendar-reader/1.0"},
                    "timeout_s": 6.0,
                    "redirects": "https_only",
                    "max_bytes": 31457280,
                    "read_mode": "bounded",
                    "decode": "utf8_sig",
                    "redact_url": True,
                    "via": "calendar",
                },
            },
            {
                "call": "out.http",
                "args": {
                    "url": "https://outlook.office365.com/cal_downgrade",
                    "method": "GET",
                    "headers": {"User-Agent": "calendar-reader/1.0"},
                    "timeout_s": 6.0,
                    "redirects": "https_only",
                    "max_bytes": 31457280,
                    "read_mode": "bounded",
                    "decode": "utf8_sig",
                    "redact_url": True,
                    "via": "calendar",
                },
            },
        ]
        return {"routes": routes}, reqs

    o, s = run_pair("H04", "redirects", build)
    names = (
        "r301",
        "r302_cross",
        "post302",
        "post307",
        "post308",
        "9hops_ok",
        "11hops_fail",
        "loop",
        "ar_5hops_ok",
        "ar_6hops_fail",
        "ar_post_kept",
        "ms_no_redir",
        "cal_https_ok",
        "cal_downgrade_refused",
    )
    for i, lb in enumerate(names):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H04 {lb}")
    reqs = s["requests"]
    ap = [r for r in reqs if r["path"] == "/after_post"]
    ok(len(ap) == 1 and ap[0]["method"] == "GET" and ap[0]["body_len"] == 0 and "content-type" not in hdr_map(ap[0]), f"H04 post302 must rewrite to GET without body/Content-Type: {ap}")
    ok(not any(r["path"] in ("/never307", "/never308") for r in reqs), "H04 followed 307/308 on POST!")
    arp = [r for r in reqs if r["path"] == "/ar_post_land"]
    ok(len(arp) == 1 and arp[0]["method"] == "POST" and unb64(arp[0]["body_b64"]) == b"keep-me", f"H04 agent_reach must keep POST+body across 302: {arp}")
    ok(s["responses"][11]["reply"].get("raises") == "HttpStatus" and s["responses"][11]["reply"].get("status") == 302, f"H04 ms_no_redir must fail HttpStatus 302: {s['responses'][11]['reply']}")
    ok(not any(r["path"] == "/steal_ms" for r in reqs), "H04 microsoft secret carried across redirect to other host!")
    ok(not any(r["path"] == "/steal_cal.ics" for r in reqs), "H04 calendar redirected onto plain http!")
    return "301/302/303/307/308, POST->GET vs 307/308 refusal, hop/loop caps, and secret redirect guards verified"


@row
def H05():
    """Environment proxies (`http_proxy`, `https_proxy`, `no_proxy`): obeyed by urllib callers, ignored by guarded & local-only callers."""

    def build(_run, _work):
        routes = {
            "pub_http:/via_proxy": {"status": 200, "json": {"proxied": True}},
            "pub_https:/via_https_proxy": {"status": 200, "json": {"https_proxied": True}},
            "pub_http:/bypass_noproxy": {"status": 200, "json": {"direct": True}},
            "pub_http:/finder_noproxy": {"status": 200, "body": "finder-direct"},
            "pub_http:/lookup_stranger_noproxy": {"status": 200, "body": "lookup-direct"},
            "pub_http:/ar_noproxy": {"status": 200, "body": "ar-direct"},
            "loop_http:/ps_noproxy": {"status": 200, "json": {"choices": [{"message": {"content": "scout-ok"}}]}},
            "loop_http:/stage_sse": {
                "status": 200,
                "sse": {
                    "events": [
                        'data: {"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}\n\n',
                        "data: [DONE]\n\n",
                    ]
                },
            },
        }
        reqs = [
            {
                "call": "out.http",
                "args": {"url": "http://pub.outside.test/via_proxy", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "use_proxy": True, "decode": "json", "via": "weather"},
            },
            {
                "call": "out.http",
                "args": {
                    "url": "https://pub.outside.test/via_https_proxy",
                    "method": "GET",
                    "headers": {"User-Agent": "velody/1.0"},
                    "timeout_s": 5.0,
                    "use_proxy": True,
                    "decode": "json",
                    "via": "weather",
                },
            },
            {
                "call": "out.http",
                "args": {
                    "url": "http://direct.outside.test/bypass_noproxy",
                    "method": "GET",
                    "headers": {"User-Agent": "velody/1.0"},
                    "timeout_s": 5.0,
                    "use_proxy": True,
                    "decode": "json",
                    "via": "weather",
                },
            },
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://pub.outside.test/finder_noproxy", "timeout_s": 5.0, "limit": 8192}},
            {"call": "out.stranger", "args": {"mode": "lookup", "url": "http://pub.outside.test/lookup_stranger_noproxy", "timeout_s": 5.0, "limit": 8192, "stranger": True}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://pub.outside.test/ar_noproxy", "timeout_s": 5.0, "limit": 8192}},
            {
                "call": "out.http",
                "args": {
                    "url": f"http://127.0.0.1:{LOOP_HTTP_PORT}/ps_noproxy",
                    "method": "POST",
                    "headers": {"Content-Type": "application/json"},
                    "body_b64": b64(b'{"prompt":"data"}'),
                    "timeout_s": 5.0,
                    "use_proxy": False,
                    "redirects": "none",
                    "max_bytes": 256000,
                    "read_mode": "bounded",
                    "decode": "json",
                    "via": "premium_scout",
                },
            },
            {
                "call": "out.model_stream",
                "args": {
                    "dialect": "stage",
                    "url": f"http://127.0.0.1:{LOOP_HTTP_PORT}/stage_sse",
                    "model": "m/a",
                    "messages": [{"role": "user", "content": "hi"}],
                    "max_tokens": 32,
                    "effort": "low",
                    "timeout_s": 5.0,
                    "hurried": False,
                },
            },
        ]
        return {"routes": routes, "proxy": True}, reqs

    px = f"http://127.0.0.1:{PROXY_PORT}"
    o, s = run_pair(
        "H05",
        "proxies",
        build,
        extra_env={
            "http_proxy": px,
            "https_proxy": px,
            "no_proxy": "direct.outside.test",
        },
    )
    for i, lb in enumerate(("http_proxy", "https_proxy", "no_proxy", "finder", "lookup_stranger", "agent_reach", "premium_scout", "stage_sse")):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H05 {lb}")
    proxied = [r for r in s["requests"] if r["server"] == "proxy"]
    ok(any(r["method"] == "GET" and "/via_proxy" in r["path"] for r in proxied), f"H05 http_proxy not used: {proxied}")
    ok(any(r["method"] == "CONNECT" and "pub.outside.test:443" in r["path"] for r in proxied), f"H05 https_proxy CONNECT not used: {proxied}")
    ok(not any("direct.outside.test" in r["path"] for r in proxied), f"H05 no_proxy ignored: {proxied}")
    for forbidden in ("finder_noproxy", "lookup_stranger_noproxy", "ar_noproxy", "ps_noproxy", "stage_sse"):
        ok(not any(forbidden in r["path"] for r in proxied), f"H05 {forbidden} wrongly used proxy: {proxied}")
    return "http_proxy, https_proxy CONNECT, no_proxy bypass, and proxy-ignoring shapes verified"


@row
def H06():
    """Accept-Encoding, gzip where none was asked, zip-bomb cap, charsets & duplicate headers."""

    def build(_run, _work):
        routes = {
            "pub_http:/gzip_asked": {"status": 200, "body": "hello-gzip", "gzip_body": True},
            "pub_http:/gzip_unasked": {"status": 200, "body": '{"a":1}', "gzip_body": True},
            "pub_http:/gzip_bomb": {"status": 200, "zip_bomb_size": 500_000},
            "pub_http:/dup_ce_id_first": {"status": 200, "body_b64": b64(gzip.compress(b"raw-not-gunzipped", mtime=0)), "headers": [["Content-Encoding", "identity"], ["Content-Encoding", "gzip"]]},
            "pub_http:/bom_and_bad": {"status": 200, "body_b64": b64(b"\xef\xbb\xbfBEGIN:VCALENDAR\xffEND")},
            "pub_http:/bad_utf8_json": {"status": 200, "body_b64": b64(b'{"k":"\xff\xfe"}')},
            "pub_http:/latin1_lie": {
                "status": 200,
                "body_b64": b64(json.dumps({"s": "한국어"}, ensure_ascii=False).encode("utf-8")),
                "headers": [["Content-Type", "application/json; charset=iso-8859-1"]],
            },
            "pub_http:/dup_loc": {"status": 302, "headers": [["Location", "/loc_first"], ["Location", "/loc_second"]]},
            "pub_http:/loc_first": {"status": 200, "json": {"which": "first"}},
            "pub_http:/loc_second": {"status": 200, "json": {"which": "second"}},
            "loop_http:/dup_retry_stage": {"status": 429, "headers": [["Retry-After", "5"], ["Retry-After", "10"]], "body": "rate"},
        }
        reqs = [
            {"call": "out.stranger", "args": {"mode": "lookup", "url": "http://pub.outside.test/gzip_asked", "timeout_s": 5.0, "limit": 8192, "stranger": True}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://pub.outside.test/gzip_unasked", "timeout_s": 5.0, "limit": 8192}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://pub.outside.test/gzip_unasked", "timeout_s": 5.0, "limit": 8192}},
            {
                "call": "out.http",
                "args": {"url": "http://pub.outside.test/gzip_unasked", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"},
            },
            {"call": "out.stranger", "args": {"mode": "lookup", "url": "http://pub.outside.test/gzip_bomb", "timeout_s": 5.0, "limit": 4096, "stranger": True}},
            {"call": "out.stranger", "args": {"mode": "lookup", "url": "http://pub.outside.test/dup_ce_id_first", "timeout_s": 5.0, "limit": 8192, "stranger": True}},
            {
                "call": "out.http",
                "args": {
                    "url": "https://outlook.office365.com/bom_and_bad",
                    "method": "GET",
                    "headers": {"User-Agent": "calendar-reader/1.0"},
                    "timeout_s": 6.0,
                    "redirects": "https_only",
                    "max_bytes": 31457280,
                    "read_mode": "bounded",
                    "decode": "utf8_sig",
                    "via": "calendar",
                },
            },
            {
                "call": "out.http",
                "args": {"url": "http://pub.outside.test/bad_utf8_json", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"},
            },
            {"call": "out.http", "args": {"url": "http://pub.outside.test/latin1_lie", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {"call": "out.http", "args": {"url": "http://pub.outside.test/dup_loc", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {
                "call": "out.model_stream",
                "args": {
                    "dialect": "stage",
                    "url": f"http://127.0.0.1:{LOOP_HTTP_PORT}/dup_retry_stage",
                    "model": "m/a",
                    "messages": [{"role": "user", "content": "hi"}],
                    "max_tokens": 32,
                    "effort": "low",
                    "timeout_s": 5.0,
                    "hurried": False,
                },
            },
        ]
        # Also mirror /bom_and_bad on pub_https for calendar
        routes["pub_https:/bom_and_bad"] = routes["pub_http:/bom_and_bad"]
        return {"routes": routes}, reqs

    o, s = run_pair("H06", "encoding_charset_dup", build)
    names = (
        "lookup_gzip",
        "finder_gzip_unasked",
        "ar_gzip_unasked",
        "weather_gzip_unasked",
        "lookup_zip_bomb",
        "lookup_dup_ce",
        "cal_bom_replace",
        "bad_utf8",
        "latin1_lie",
        "dup_loc",
        "dup_retry_after",
    )
    for i, lb in enumerate(names):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H06 {lb}")
    # Verify lookup sent Accept-Encoding: gzip while finder/weather sent identity
    lu_r = [r for r in s["requests"] if r["path"] == "/gzip_asked"][0]
    ok(hdr_map(lu_r).get("accept-encoding") == ["gzip"], f"H06 lookup missing Accept-Encoding: gzip: {lu_r['headers']}")
    gu_reqs = [r for r in s["requests"] if r["path"] == "/gzip_unasked"]
    for gr in gu_reqs:
        ok("gzip" not in (hdr_map(gr).get("accept-encoding") or [""])[0].lower(), f"H06 non-lookup caller asked for gzip: {gr['headers']}")
    ok(len(unb64(s["responses"][4]["reply"]["got"]["body_b64"])) == 4096, "H06 zip bomb not capped to limit")
    ok(unb64(s["responses"][1]["reply"]["got"]["body_b64"]).startswith(b"\x1f\x8b"), "H06 finder wrongly decompressed unasked gzip!")
    return "Accept-Encoding, unasked gzip untouched, zip-bomb cap, charsets & duplicate headers verified"


@row
def H07():
    """Truncated bodies (CL vs chunked vs bounded), wrong Content-Length, TCP RST & exact off-by-one byte limits."""

    def build(_run, _work):
        cl_short = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 500\r\n\r\n" + b'{"a":1}'
        chunk_cut = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n"
        cl_too_small = b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\n" + b'{"a":1}' + b"TRAILING_GARBAGE"
        routes = {
            "pub_http:/cl_short": {"raw_bytes_b64": b64(cl_short)},
            "pub_https:/cl_short": {"raw_bytes_b64": b64(cl_short)},
            "pub_http:/chunk_cut": {"raw_bytes_b64": b64(chunk_cut)},
            "pub_https:/chunk_cut": {"raw_bytes_b64": b64(chunk_cut)},
            "pub_http:/cl_small": {"raw_bytes_b64": b64(cl_too_small)},
            "pub_http:/rst_mid": {"status": 200, "repeat_byte": [65, 2000], "reset_mid_body": True},
            "pub_http:/exact_1000": {"status": 200, "repeat_byte": [66, 1000]},
            "pub_http:/over_1001": {"status": 200, "repeat_byte": [66, 1001]},
            "pub_http:/lu_over": {"status": 200, "trickle": {"chunks": 4, "chunk_bytes": 65536, "delay_s": 0.01, "byte": "L"}},
            "pub_https:/cal_exact": {"status": 200, "repeat_byte": [67, 1000]},
            "pub_https:/cal_over": {"status": 200, "repeat_byte": [67, 1001]},
        }
        reqs = [
            {"call": "out.http", "args": {"url": "http://pub.outside.test/cl_short", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {
                "call": "out.http",
                "args": {
                    "url": "https://outlook.office365.com/cl_short",
                    "method": "GET",
                    "headers": {"User-Agent": "calendar-reader/1.0"},
                    "timeout_s": 5.0,
                    "redirects": "https_only",
                    "max_bytes": 4096,
                    "read_mode": "bounded",
                    "decode": "utf8_sig",
                    "via": "calendar",
                },
            },
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://pub.outside.test/cl_short", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "lookup", "url": "http://pub.outside.test/cl_short", "timeout_s": 5.0, "limit": 4096, "stranger": True}},
            {"call": "out.http", "args": {"url": "http://pub.outside.test/chunk_cut", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {
                "call": "out.http",
                "args": {
                    "url": "https://outlook.office365.com/chunk_cut",
                    "method": "GET",
                    "headers": {"User-Agent": "calendar-reader/1.0"},
                    "timeout_s": 5.0,
                    "redirects": "https_only",
                    "max_bytes": 4096,
                    "read_mode": "bounded",
                    "decode": "utf8_sig",
                    "via": "calendar",
                },
            },
            {"call": "out.http", "args": {"url": "http://pub.outside.test/cl_small", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://pub.outside.test/rst_mid", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://pub.outside.test/exact_1000", "timeout_s": 5.0, "limit": 1000}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://pub.outside.test/over_1001", "timeout_s": 5.0, "limit": 1000}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://pub.outside.test/over_1001", "timeout_s": 5.0, "limit": 1000}},
            {"call": "out.stranger", "args": {"mode": "lookup", "url": "http://pub.outside.test/lu_over", "timeout_s": 5.0, "limit": 65536, "stranger": True}},
            {
                "call": "out.http",
                "args": {
                    "url": "https://outlook.office365.com/cal_exact",
                    "method": "GET",
                    "headers": {"User-Agent": "calendar-reader/1.0"},
                    "timeout_s": 5.0,
                    "redirects": "https_only",
                    "max_bytes": 1000,
                    "read_mode": "bounded",
                    "decode": "utf8_sig",
                    "via": "calendar",
                },
            },
            {
                "call": "out.http",
                "args": {
                    "url": "https://outlook.office365.com/cal_over",
                    "method": "GET",
                    "headers": {"User-Agent": "calendar-reader/1.0"},
                    "timeout_s": 5.0,
                    "redirects": "https_only",
                    "max_bytes": 1000,
                    "read_mode": "bounded",
                    "decode": "utf8_sig",
                    "via": "calendar",
                },
            },
        ]
        return {"routes": routes}, reqs

    o, s = run_pair("H07", "framing_limits", build)
    names = (
        "cl_short_all",
        "cl_short_bounded",
        "cl_short_finder",
        "cl_short_lookup",
        "chunk_cut_all",
        "chunk_cut_bounded",
        "cl_too_small",
        "rst_mid",
        "finder_1000",
        "finder_1001",
        "ar_trunc_1000",
        "lookup_trunc_1000",
        "cal_1000",
        "cal_1001",
    )
    for i, lb in enumerate(names):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H07 {lb}")
    ok(len(unb64(s["responses"][10]["reply"]["got"]["body_b64"])) == 1000, "H07 agent_reach did not cap to 1000 bytes")
    ok(len(unb64(s["responses"][11]["reply"]["got"]["body_b64"])) == 65536, "H07 lookup did not truncate to limit")
    return "CL vs chunked truncation, shorter-CL stop, TCP RST, and exact limit/limit+1 boundaries verified"


@row
def H08():
    """SSRF guard direct: house/loopback/tailnet/multicast IPs, schemes, ports, userinfo, dual-address DNS & 3-way guard differences."""

    def build(_run, _work):
        routes = {
            "pub_http:/ok": {"status": 200, "body": "public-ok"},
            "pub_8080:/p8080": {"status": 200, "body": "port-8080-ok"},
            "loop_http:/secret": {"status": 200, "body": "HOUSE_SECRET"},
            "house_http:/secret": {"status": 200, "body": "HOUSE_SECRET"},
            "tail_http:/secret": {"status": 200, "body": "HOUSE_SECRET"},
            "loop_v6_http:/secret": {"status": 200, "body": "HOUSE_SECRET"},
        }
        reqs = [
            # dns_public checks
            {"call": "out.dns_public", "args": {"host": "pub.outside.test"}},
            {"call": "out.dns_public", "args": {"host": "two-pub.outside.test"}},
            {"call": "out.dns_public", "args": {"host": "dual.outside.test"}},
            {"call": "out.dns_public", "args": {"host": "v6.outside.test"}},
            {"call": "out.dns_public", "args": {"host": "localhost"}},
            {"call": "out.dns_public", "args": {"host": "house.outside.test"}},
            {"call": "out.dns_public", "args": {"host": "tail.outside.test"}},
            {"call": "out.dns_public", "args": {"host": "multi.outside.test"}},
            # Direct private targets across all 3 guards
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://house.outside.test/secret", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://tail.outside.test/secret", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": f"http://127.0.0.1:{LOOP_HTTP_PORT}/secret", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://house.outside.test/secret", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://tail.outside.test/secret", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": f"http://[::1]:{LOOP_V6_PORT}/secret", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "lookup", "url": f"http://127.0.0.1:{LOOP_HTTP_PORT}/secret", "timeout_s": 5.0, "limit": 4096, "stranger": True}},
            {"call": "out.stranger", "args": {"mode": "lookup", "url": "http://house.outside.test/secret", "timeout_s": 5.0, "limit": 4096, "stranger": True}},
            # Non-http schemes
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "file:///etc/hosts", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": "file:///etc/hosts", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "lookup", "url": "ftp://pub.outside.test/x", "timeout_s": 5.0, "limit": 4096, "stranger": True}},
            # Port & userinfo differences
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://pub.outside.test:8080/p8080", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://u:p@pub.outside.test/ok", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://pub.outside.test:8080/p8080", "timeout_s": 5.0, "limit": 4096}},
            # Dual-address DNS differences: pub+priv vs priv+pub
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://dual.outside.test/ok", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://dual.outside.test/ok", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://dual-priv.outside.test/secret", "timeout_s": 5.0, "limit": 4096}},
            # lookup stranger=False allows loopback
            {"call": "out.stranger", "args": {"mode": "lookup", "url": f"http://127.0.0.1:{LOOP_HTTP_PORT}/secret", "timeout_s": 5.0, "limit": 4096, "stranger": False}},
        ]
        return {"routes": routes}, reqs

    o, s = run_pair("H08", "ssrf_direct", build)
    for i in range(len(o["responses"])):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H08 case {i}")
    # Zero HTTP requests may ever arrive at house_http, tail_http, or loop_v6_http; loop_http gets ONLY 1 (stranger=False)
    for srv in ("house_http", "tail_http", "loop_v6_http"):
        hits = [r for r in s["requests"] if r["server"] == srv]
        ok(not hits, f"H08 SSRF leaked HTTP request to {srv}: {hits}")
    loop_hits = [r for r in s["requests"] if r["server"] == "loop_http"]
    ok(len(loop_hits) == 1, f"H08 expected exactly 1 loop_http hit (lookup stranger=False), got {len(loop_hits)}")
    return "all 3 SSRF guards blocked house/tailnet/loopback/file/ftp and matched dual-DNS/port/userinfo differences"


@row
def H09():
    """SSRF guard across redirects & DNS rebinding (name changing from global to private between check and call)."""

    def build(_run, _work):
        routes = {
            "pub_http:/to_house": {"status": 302, "headers": [["Location", "http://house.outside.test/secret"]]},
            "pub_http:/to_loop": {"status": 302, "headers": [["Location", f"http://127.0.0.1:{LOOP_HTTP_PORT}/secret"]]},
            "pub_http:/to_tail": {"status": 302, "headers": [["Location", "http://tail.outside.test/secret"]]},
            "pub_http:/to_v6_loop": {"status": 302, "headers": [["Location", f"http://[::1]:{LOOP_V6_PORT}/secret"]]},
            "pub_http:/to_file": {"status": 302, "headers": [["Location", "file:///etc/hosts"]]},
            "pub_http:/rebind_hop1": {"status": 200, "body": "rebind-first-pub"},
            "pub_http:/rebind_redir": {"status": 302, "headers": [["Location", "http://rebind2.outside.test/rebind_hop2"]]},
            "house_http:/secret": {"status": 200, "body": "STOLEN_HOUSE"},
            "house_http:/rebind_hop1": {"status": 200, "body": "STOLEN_REBIND_1"},
            "house_http:/rebind_hop2": {"status": 200, "body": "STOLEN_REBIND_2"},
            "loop_http:/secret": {"status": 200, "body": "STOLEN_LOOP"},
            "tail_http:/secret": {"status": 200, "body": "STOLEN_TAIL"},
            "loop_v6_http:/secret": {"status": 200, "body": "STOLEN_V6"},
        }
        reqs = [
            # Redirect into house / loopback / tailnet / file across all 3 guards
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://pub.outside.test/to_house", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://pub.outside.test/to_tail", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://pub.outside.test/to_file", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://pub.outside.test/to_loop", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://pub.outside.test/to_house", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://pub.outside.test/to_v6_loop", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "lookup", "url": "http://pub.outside.test/to_house", "timeout_s": 5.0, "limit": 4096, "stranger": True}},
            {"call": "out.stranger", "args": {"mode": "lookup", "url": "http://pub.outside.test/to_loop", "timeout_s": 5.0, "limit": 4096, "stranger": True}},
            # DNS rebinding: query 1 = PUB_IP (pinned connect succeeds on hop1); query 2 = HOUSE_IP (refused!)
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://rebind.outside.test/rebind_hop1", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://rebind.outside.test/rebind_hop2", "timeout_s": 5.0, "limit": 4096}},
            # Separate rebind name for finder (1st A=PUB_IP redirects to same host, 2nd A=HOUSE_IP refused!)
            {"call": "out.stranger", "args": {"mode": "finder", "url": "http://rebind2.outside.test/rebind_redir", "timeout_s": 5.0, "limit": 4096}},
        ]
        dns_extra = {
            "rebind2.outside.test": {"A_seq": [[PUB_IP], [HOUSE_IP]]},
            "rebind.outside.test": {"A_seq": [[PUB_IP], [HOUSE_IP]]},
        }
        return {"routes": routes, "dns": dns_extra}, reqs

    o, s = run_pair("H09", "ssrf_redirect_rebind", build)
    for i in range(len(o["responses"])):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H09 case {i}")
    for srv in ("house_http", "loop_http", "tail_http", "loop_v6_http"):
        hits = [r for r in s["requests"] if r["server"] == srv]
        ok(not hits, f"H09 redirect/rebind SSRF leaked HTTP request to {srv}: {hits}")
    return "redirects into house/loopback/tailnet/file and DNS rebinding blocked across all 3 guards with 0 house hits"


@row
def H10():
    """IPv6 (AAAA & literal [addr], AF_INET-only agent_reach vs IPv6-capable others) & wrong TLS certs."""

    def build(_run, _work):
        routes = {
            "v6_http:/v6json": {"status": 200, "json": {"ip": "v6"}},
            "v6_https:/v6tls": {"status": 200, "json": {"ip": "v6-tls"}},
            "pub_https:/tls_ok": {"status": 200, "json": {"tls": "valid"}},
            "badtls_https:/secret": {"status": 200, "json": {"stolen": True}},
        }
        reqs = [
            {"call": "out.http", "args": {"url": "http://v6.outside.test/v6json", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {"call": "out.http", "args": {"url": f"http://[{V6_PUB_IP}]/v6json", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {"call": "out.http", "args": {"url": "https://v6.outside.test/v6tls", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {"call": "out.stranger", "args": {"mode": "finder", "url": f"http://[{V6_PUB_IP}]/v6json", "timeout_s": 5.0, "limit": 4096}},
            {"call": "out.stranger", "args": {"mode": "lookup", "url": "http://v6.outside.test/v6json", "timeout_s": 5.0, "limit": 4096, "stranger": True}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://v6.outside.test/v6json", "timeout_s": 5.0, "limit": 4096}},
            # TLS valid + 3 invalid cert kinds
            {"call": "out.http", "args": {"url": "https://pub.outside.test/tls_ok", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"}},
            {
                "call": "out.http",
                "args": {"url": "https://untrusted.outside.test/secret", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"},
            },
            {
                "call": "out.http",
                "args": {"url": "https://wronghost.outside.test/secret", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"},
            },
            {
                "call": "out.http",
                "args": {"url": "https://expired.outside.test/secret", "method": "GET", "headers": {"User-Agent": "velody/1.0"}, "timeout_s": 5.0, "decode": "json", "via": "weather"},
            },
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "https://untrusted.outside.test/secret", "timeout_s": 5.0, "limit": 4096}},
        ]
        return {"routes": routes}, reqs

    o, s = run_pair("H10", "ipv6_tls", build)
    labels = ("v6_aaaa", "v6_lit", "v6_tls", "finder_v6", "lookup_v6", "ar_v6_refused", "tls_valid", "tls_untrusted", "tls_wronghost", "tls_expired", "ar_tls_untrusted")
    for i, lb in enumerate(labels):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H10 {lb}")
    bad_hits = [r for r in s["requests"] if r["server"] == "badtls_https"]
    ok(not bad_hits, f"H10 bad TLS sent HTTP request despite invalid cert: {bad_hits}")
    return "IPv6 AAAA/literal/TLS, agent_reach IPv4-only, and untrusted/wrong-host/expired cert rejection verified"


@row
def H11():
    """Model streams (SSE): stage/models (400 effort retry, 429 Retry-After, content_filter, error, truncated, stop), roles (still thinking, length, cut), raon."""

    def build(_run, _work):
        routes = {
            "loop_http:/s_ok": {
                "status": 200,
                "sse": {
                    "events": [
                        'data: {"choices":[{"delta":{"content":"안"}}]}\n\n',
                        'data: {"choices":[{"delta":{"content":"녕"},"finish_reason":"stop"}]}\n\n',
                        "data: [DONE]\n\n",
                    ]
                },
            },
            "loop_http:/s_400_retry": [
                {"status": 400, "body": "unsupported effort"},
                {
                    "status": 200,
                    "sse": {
                        "events": [
                            'data: {"choices":[{"delta":{"content":"low-ok"},"finish_reason":"stop"}]}\n\n',
                            "data: [DONE]\n\n",
                        ]
                    },
                },
            ],
            "loop_http:/s_400_low": {"status": 400, "body": "bad request"},
            "loop_http:/s_429": {"status": 429, "headers": [["Retry-After", "17"]], "body": "X" * 5000},
            "loop_http:/s_filter": {
                "status": 200,
                "sse": {
                    "events": [
                        'data: {"choices":[{"delta":{},"finish_reason":"content_filter"}]}\n\n',
                    ]
                },
            },
            "loop_http:/s_err": {
                "status": 200,
                "sse": {
                    "events": [
                        'data: {"error":"upstream overload"}\n\n',
                    ]
                },
            },
            "loop_http:/s_trunc": {
                "status": 200,
                "sse": {
                    "truncate": True,
                    "events": [
                        'data: {"choices":[{"delta":{"content":"half"}}]}\n\n',
                    ],
                },
            },
            "loop_http:/s_stop": {
                "status": 200,
                "sse": {
                    "events": [
                        'data: {"choices":[{"delta":{"content":"c1"}}]}\n\n',
                        {"sleep_s": 0.05, "raw": 'data: {"choices":[{"delta":{"content":"c2"}}]}\n\n'},
                        {"sleep_s": 2.0, "raw": 'data: {"choices":[{"delta":{"content":"c3"},"finish_reason":"stop"}]}\n\n'},
                    ]
                },
            },
            "loop_http:/r_think_to": {
                "status": 200,
                "sse": {
                    "events": [
                        ": keepalive\n\n",
                        {"sleep_s": 0.25, "raw": ": keepalive\n\n"},
                        {"sleep_s": 0.35, "raw": ": keepalive\n\n"},
                        {"sleep_s": 0.35, "raw": 'data: {"choices":[{"delta":{"content":"late"},"finish_reason":"stop"}]}\n\n'},
                    ]
                },
            },
            "loop_http:/r_length": {
                "status": 200,
                "sse": {
                    "events": [
                        'data: {"choices":[{"delta":{"content":"hi"},"finish_reason":"length"}]}\n\n',
                    ]
                },
            },
            "loop_http:/r_trunc": {
                "status": 200,
                "sse": {
                    "truncate": True,
                    "events": [
                        'data: {"choices":[{"delta":{"content":"half"}}]}\n\n',
                    ],
                },
            },
            "loop_http:/raon_ok": {
                "status": 200,
                "sse": {
                    "events": [
                        'data: {"choices":[{"delta":{"content":"라"}}]}\n\n',
                        'data: {"choices":[{"delta":{"content":"온"}}]}\n\n',
                        "data: [DONE]\n\n",
                    ]
                },
            },
            "loop_http:/raon_bad": {
                "status": 200,
                "sse": {
                    "events": [
                        'data: {"choices":[{"delta":{"content":"라"}}]}\n\n',
                        "data: {broken\n\n",
                    ]
                },
            },
        }
        base = f"http://127.0.0.1:{LOOP_HTTP_PORT}"
        msgs = [{"role": "system", "content": "sys"}, {"role": "user", "content": "hi"}]
        reqs = [
            {"call": "out.model_stream", "args": {"dialect": "stage", "url": f"{base}/s_ok", "model": "m/a", "messages": msgs, "max_tokens": 64, "effort": "none", "timeout_s": 5.0, "hurried": False}},
            {
                "call": "out.model_stream",
                "args": {"dialect": "stage", "url": f"{base}/s_400_retry", "model": "m/a", "messages": msgs, "max_tokens": 64, "effort": "none", "timeout_s": 5.0, "hurried": False},
            },
            {
                "call": "out.model_stream",
                "args": {"dialect": "stage", "url": f"{base}/s_400_low", "model": "m/a", "messages": msgs, "max_tokens": 64, "effort": "low", "timeout_s": 5.0, "hurried": False},
            },
            {"call": "out.model_stream", "args": {"dialect": "stage", "url": f"{base}/s_429", "model": "m/a", "messages": msgs, "max_tokens": 64, "effort": "low", "timeout_s": 5.0, "hurried": False}},
            {
                "call": "out.model_stream",
                "args": {"dialect": "stage", "url": f"{base}/s_filter", "model": "m/a", "messages": msgs, "max_tokens": 64, "effort": "low", "timeout_s": 5.0, "hurried": False},
            },
            {"call": "out.model_stream", "args": {"dialect": "stage", "url": f"{base}/s_err", "model": "m/a", "messages": msgs, "max_tokens": 64, "effort": "low", "timeout_s": 5.0, "hurried": False}},
            {
                "call": "out.model_stream",
                "args": {"dialect": "stage", "url": f"{base}/s_trunc", "model": "m/a", "messages": msgs, "max_tokens": 64, "effort": "low", "timeout_s": 5.0, "hurried": False},
            },
            {
                "call": "out.model_stream",
                "args": {"dialect": "stage", "url": f"{base}/s_stop", "model": "m/a", "messages": msgs, "max_tokens": 64, "effort": "low", "timeout_s": 5.0, "hurried": False, "stop_after_chunks": 1},
                "wait_s": 5.0,
            },
            {
                "call": "out.model_stream",
                "args": {"dialect": "roles", "url": f"{base}/r_think_to", "model": "m/a", "messages": msgs, "max_tokens": 64, "effort": None, "timeout_s": 0.45, "hurried": False},
                "wait_s": 5.0,
            },
            {
                "call": "out.model_stream",
                "args": {"dialect": "roles", "url": f"{base}/r_length", "model": "m/a", "messages": msgs, "max_tokens": 64, "effort": None, "timeout_s": 5.0, "hurried": False},
            },
            {
                "call": "out.model_stream",
                "args": {"dialect": "roles", "url": f"{base}/r_trunc", "model": "m/a", "messages": msgs, "max_tokens": 64, "effort": None, "timeout_s": 5.0, "hurried": False},
            },
            {
                "call": "out.model_stream",
                "args": {"dialect": "raon", "url": f"{base}/raon_ok", "model": "raon", "messages": msgs, "max_tokens": 64, "effort": None, "timeout_s": 5.0, "hurried": False},
            },
            {
                "call": "out.model_stream",
                "args": {"dialect": "raon", "url": f"{base}/raon_bad", "model": "raon", "messages": msgs, "max_tokens": 64, "effort": None, "timeout_s": 5.0, "hurried": False},
            },
        ]
        return {"routes": routes}, reqs

    o, s = run_pair("H11", "model_stream", build)
    names = ("s_ok", "s_400_retry", "s_400_low", "s_429", "s_filter", "s_err", "s_trunc", "s_stop", "r_think_to", "r_length", "r_trunc", "raon_ok", "raon_bad")
    for i, lb in enumerate(names):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H11 {lb}")
    r400 = [r for r in s["requests"] if r["path"] == "/s_400_retry"]
    ok(len(r400) == 2 and json.loads(unb64(r400[1]["body_b64"]))["reasoning_effort"] == "low", f"H11 stage 400 retry wire mismatch: {len(r400)}")
    ok(len([r for r in s["requests"] if r["path"] == "/s_400_low"]) == 1, "H11 retried 400 when effort already low")
    ok(s["responses"][7]["elapsed_s"] < 1.5, f"H11 stop_after_chunks did not stop promptly: {s['responses'][7]['elapsed_s']}s")
    assert_timing(o["responses"][8]["elapsed_s"], s["responses"][8]["elapsed_s"], "H11 roles still_thinking", width=0.6, lo=0.35, hi=1.5)
    return "stage/models, roles, and raon SSE streams (retry, Retry-After, Declined, CutShort, truncation, stop) verified"


@row
def H12():
    """Retries & backoff (`microsoft._get` 429/503/504 Retry-After within patience; stops on exhaustion or non-retryable codes)."""

    def build(_run, _work):
        routes = {
            "pub_https:/v1.0/r_429_ok?q=1": [
                {"status": 429, "headers": [["Retry-After", "1"]], "json": {"error": "wait"}},
                {"status": 200, "json": {"value": ["ok"]}},
            ],
            "pub_https:/v1.0/r_503_no_fit?q=1": [
                {"status": 503, "json": {"error": "busy"}},  # no Retry-After -> default 2.0s > patience 1.0s
                {"status": 200, "json": {"value": ["must-not-reach"]}},
            ],
            "pub_https:/v1.0/r_504_once?q=1": [
                {"status": 504, "headers": [["Retry-After", "1"]], "json": {"error": "gw1"}},
                {"status": 504, "headers": [["Retry-After", "1"]], "json": {"error": "gw2"}},
                {"status": 200, "json": {"value": ["too-many-retries"]}},
            ],
            "pub_https:/v1.0/r_403_stop?q=1": [
                {"status": 403, "json": {"error": "denied"}},
                {"status": 200, "json": {"value": ["must-not-retry-403"]}},
            ],
        }
        base_args = {
            "method": "GET",
            "headers": {"Authorization": "Bearer MS_RETRY_SECRET", "Accept": "application/json"},
            "timeout_s": 5.0,
            "redirects": "none",
            "max_bytes": 20971520,
            "read_mode": "bounded",
            "decode": "json",
            "redact_url": True,
            "via": "microsoft_get",
        }
        reqs = [
            {
                "call": "out.http",
                "args": {**base_args, "url": "https://graph.microsoft.com/v1.0/r_429_ok?q=1", "retry": {"codes": [429, 503, 504], "patience_s": 1.5, "default_after_s": 2.0, "min_charge_s": 0.5}},
                "wait_s": 6.0,
            },
            {
                "call": "out.http",
                "args": {**base_args, "url": "https://graph.microsoft.com/v1.0/r_503_no_fit?q=1", "retry": {"codes": [429, 503, 504], "patience_s": 1.0, "default_after_s": 2.0, "min_charge_s": 0.5}},
                "wait_s": 6.0,
            },
            {
                "call": "out.http",
                "args": {**base_args, "url": "https://graph.microsoft.com/v1.0/r_504_once?q=1", "retry": {"codes": [429, 503, 504], "patience_s": 1.5, "default_after_s": 2.0, "min_charge_s": 0.5}},
                "wait_s": 6.0,
            },
            {
                "call": "out.http",
                "args": {**base_args, "url": "https://graph.microsoft.com/v1.0/r_403_stop?q=1", "retry": {"codes": [429, 503, 504], "patience_s": 3.0, "default_after_s": 2.0, "min_charge_s": 0.5}},
                "wait_s": 6.0,
            },
        ]
        return {"routes": routes}, reqs

    o, s = run_pair("H12", "retries", build)
    for i, lb in enumerate(("429_retry_ok", "503_no_fit", "504_once_only", "403_no_retry")):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H12 {lb}")
    ok(s["responses"][0]["reply"].get("got") == {"value": ["ok"]}, f"H12 429_ok did not succeed: {s['responses'][0]['reply']}")
    ok(s["responses"][1]["reply"].get("raises") == "HttpStatus" and s["responses"][1]["reply"].get("status") == 503, f"H12 503_no_fit must fail HttpStatus 503: {s['responses'][1]['reply']}")
    ok(s["responses"][2]["reply"].get("raises") == "HttpStatus" and s["responses"][2]["reply"].get("status") == 504, f"H12 504_once must fail HttpStatus 504: {s['responses'][2]['reply']}")
    ok(s["responses"][3]["reply"].get("raises") == "HttpStatus" and s["responses"][3]["reply"].get("status") == 403, f"H12 403_stop must fail HttpStatus 403: {s['responses'][3]['reply']}")
    assert_timing(o["responses"][0]["elapsed_s"], s["responses"][0]["elapsed_s"], "H12 429 sleep", width=0.6, lo=0.85, hi=2.2)
    ok(s["responses"][1]["elapsed_s"] < 0.8, f"H12 503 slept despite exceeding patience: {s['responses'][1]['elapsed_s']}s")
    reqs = s["requests"]
    ok(len([r for r in reqs if r["path"].startswith("/v1.0/r_429_ok")]) == 2, "H12 429_ok expected 2 requests")
    ok(len([r for r in reqs if r["path"].startswith("/v1.0/r_503_no_fit")]) == 1, "H12 503_no_fit retried beyond patience")
    ok(len([r for r in reqs if r["path"].startswith("/v1.0/r_504_once")]) == 2, "H12 504_once retried too many times")
    ok(len([r for r in reqs if r["path"].startswith("/v1.0/r_403_stop")]) == 1, "H12 retried non-retryable 403")
    return "429/503/504 Retry-After patience math and retry count caps verified"


@row
def H13():
    """Streaming pieces & file downloads (`out.pieces`, `agent_reach._get(into=...)`, `agent_box.think_proxy` status passthrough)."""

    def build(_run, work):
        blob = bytes(range(256)) * 600  # 153,600 bytes (> 2 chunks of 65536)
        short_cl = b"HTTP/1.1 200 OK\r\nContent-Length: 5000\r\n\r\n" + b"Z" * 400
        routes = {
            "pub_http:/file.bin": {"status": 200, "body_b64": b64(blob), "headers": [["Content-Type", "application/octet-stream"]]},
            "pub_http:/exact.bin": {"status": 200, "repeat_byte": [77, 100000], "headers": [["Content-Type", "application/octet-stream"]]},
            "pub_http:/over.bin": {"status": 200, "repeat_byte": [77, 100001], "headers": [["Content-Type", "application/octet-stream"]]},
            "pub_http:/cut.bin": {"raw_bytes_b64": b64(short_cl)},
            "loop_http:/proxy_400": {"status": 400, "json": {"err": "upstream-400"}},
            "pub_http:/ar_file.bin": {"status": 200, "repeat_byte": [88, 90000], "headers": [["Content-Type", "application/octet-stream"]]},
            "pub_http:/ar_text.txt": {"status": 200, "body": "stay-in-memory", "headers": [["Content-Type", "text/plain; charset=utf-8"]]},
        }
        p_out = os.path.join(work, "piece.bin")
        ar_bin = os.path.join(work, "ar_bin.dat")
        ar_txt = os.path.join(work, "ar_txt.dat")
        reqs = [
            {
                "call": "out.pieces",
                "args": {
                    "url": "http://pub.outside.test/file.bin",
                    "method": "GET",
                    "headers": {},
                    "timeout_s": 5.0,
                    "wall_s": 5.0,
                    "chunk_bytes": 65536,
                    "max_bytes": 200000,
                    "check_length": True,
                    "pass_status": False,
                    "into": p_out,
                },
            },
            {
                "call": "out.pieces",
                "args": {
                    "url": "http://pub.outside.test/exact.bin",
                    "method": "GET",
                    "headers": {},
                    "timeout_s": 5.0,
                    "wall_s": 5.0,
                    "chunk_bytes": 32768,
                    "max_bytes": 100000,
                    "check_length": True,
                    "pass_status": False,
                    "into": None,
                },
            },
            {
                "call": "out.pieces",
                "args": {
                    "url": "http://pub.outside.test/over.bin",
                    "method": "GET",
                    "headers": {},
                    "timeout_s": 5.0,
                    "wall_s": 5.0,
                    "chunk_bytes": 32768,
                    "max_bytes": 100000,
                    "check_length": True,
                    "pass_status": False,
                    "into": None,
                },
            },
            {
                "call": "out.pieces",
                "args": {
                    "url": "http://pub.outside.test/cut.bin",
                    "method": "GET",
                    "headers": {},
                    "timeout_s": 5.0,
                    "wall_s": 5.0,
                    "chunk_bytes": 32768,
                    "max_bytes": 100000,
                    "check_length": True,
                    "pass_status": False,
                    "into": None,
                },
            },
            {
                "call": "out.pieces",
                "args": {
                    "url": f"http://127.0.0.1:{LOOP_HTTP_PORT}/proxy_400",
                    "method": "POST",
                    "headers": {"Content-Type": "application/json"},
                    "body_b64": b64(b"{}"),
                    "timeout_s": 5.0,
                    "wall_s": None,
                    "chunk_bytes": 65536,
                    "max_bytes": 100000,
                    "check_length": True,
                    "pass_status": True,
                    "into": None,
                },
            },
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://pub.outside.test/ar_file.bin", "timeout_s": 5.0, "limit": 4096, "into": ar_bin}},
            {"call": "out.stranger", "args": {"mode": "agent_reach", "url": "http://pub.outside.test/ar_text.txt", "timeout_s": 5.0, "limit": 4096, "into": ar_txt}},
        ]
        return {"routes": routes}, reqs

    o, s = run_pair("H13", "pieces", build)
    for i, lb in enumerate(("file_bin", "exact", "over", "cut", "pass_status", "ar_file", "ar_text")):
        or_r, su_r = dict(o["responses"][i]["reply"]), dict(s["responses"][i]["reply"])
        # Chunk count may differ slightly across honest buffers; compare exact bytes, sha256, status, content_type
        if "got" in or_r and isinstance(or_r["got"], dict) and "chunks" in or_r["got"]:
            or_r["got"] = {k: v for k, v in or_r["got"].items() if k != "chunks"}
            if "got" in su_r and isinstance(su_r["got"], dict):
                su_r["got"] = {k: v for k, v in su_r["got"].items() if k != "chunks"}
        assert_same_reply(or_r, su_r, f"H13 {lb}")
    want_blob = bytes(range(256)) * 600
    ok(open(os.path.join(s["work_dir"], "piece.bin"), "rb").read() == want_blob, "H13 piece.bin disk bytes mismatch")
    ok(os.path.getsize(os.path.join(s["work_dir"], "ar_bin.dat")) == 90000, "H13 agent_reach file stream size mismatch")
    ok(not os.path.exists(os.path.join(s["work_dir"], "ar_txt.dat")), "H13 agent_reach wrote text/plain to disk instead of memory")
    return "streaming pieces to disk, exact max_bytes, truncation, pass_status, and agent_reach file-vs-text verified"


def _make_24k_wav_b64() -> str:
    import io, wave

    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(24000)
        w.writeframes(b"\x00\x00" * 2400)
    return b64(buf.getvalue())


@row
def H14():
    """WebSocket client (`out.ws`): ws/wss, text & binary frames, max_size, bad TLS, Haru handshake/errors & StageLink."""

    def build(_run, _work):
        wav_b64 = _make_24k_wav_b64()
        reqs = [
            {
                "call": "out.ws",
                "args": {
                    "mode": "raw",
                    "url": f"ws://127.0.0.1:{WS_PORT}/echo",
                    "open_timeout_s": 4.0,
                    "max_size": None,
                    "send": [{"kind": "text", "data": "안녕"}, {"kind": "bin", "data": b64(b"\x00\xff\x01\x02")}],
                    "recv_count": 2,
                },
            },
            {
                "call": "out.ws",
                "args": {"mode": "raw", "url": f"wss://pub.outside.test:{WSS_PORT}/echo", "open_timeout_s": 4.0, "max_size": None, "send": [{"kind": "text", "data": "tls-ws"}], "recv_count": 1},
            },
            {"call": "out.ws", "args": {"mode": "raw", "url": f"wss://untrusted.outside.test:{WSS_PORT}/echo", "open_timeout_s": 4.0, "max_size": None, "send": [], "recv_count": 0}},
            {"call": "out.ws", "args": {"mode": "raw", "url": f"ws://127.0.0.1:{WS_PORT}/big", "open_timeout_s": 4.0, "max_size": None, "send": [], "recv_count": 1}},
            {"call": "out.ws", "args": {"mode": "raw", "url": f"ws://127.0.0.1:{WS_PORT}/big", "open_timeout_s": 4.0, "max_size": 1048576, "send": [], "recv_count": 1}},
            {"call": "out.ws", "args": {"mode": "raw", "url": f"ws://127.0.0.1:{WS_SILENT_PORT}/silent", "open_timeout_s": 0.45, "max_size": None, "send": [], "recv_count": 0}, "wait_s": 5.0},
            {"call": "out.ws", "args": {"mode": "haru", "url": f"ws://127.0.0.1:{WS_PORT}/haru/ok", "open_timeout_s": 4.0, "open_wait_s": 2.0, "instructions": "card", "ref_wav_b64": wav_b64}},
            {"call": "out.ws", "args": {"mode": "haru", "url": f"ws://127.0.0.1:{WS_PORT}/haru/drop", "open_timeout_s": 4.0, "open_wait_s": 2.0, "instructions": "card", "ref_wav_b64": wav_b64}},
            {
                "call": "out.ws",
                "args": {"mode": "haru", "url": f"ws://127.0.0.1:{WS_PORT}/haru/hang", "open_timeout_s": 4.0, "open_wait_s": 0.45, "instructions": "card", "ref_wav_b64": wav_b64},
                "wait_s": 5.0,
            },
            {"call": "out.ws", "args": {"mode": "haru", "url": f"ws://127.0.0.1:{WS_PORT}/haru/error", "open_timeout_s": 4.0, "open_wait_s": 2.0, "instructions": "card", "ref_wav_b64": wav_b64}},
            {"call": "out.ws", "args": {"mode": "haru", "url": "ws://127.0.0.1:18299/haru/down", "open_timeout_s": 2.0, "open_wait_s": 1.0, "instructions": "card", "ref_wav_b64": wav_b64}},
            {"call": "out.ws", "args": {"mode": "stage_link", "url": f"ws://127.0.0.1:{WS_PORT}/stage/ok", "open_timeout_s": 3.0}},
        ]
        return {"routes": {}, "ws": True}, reqs

    o, s = run_pair("H14", "websocket", build)
    names = ("raw_ws", "raw_wss", "bad_wss", "big_unbounded", "big_capped", "open_timeout", "haru_ok", "haru_drop", "haru_hang", "haru_error", "haru_down", "stage_link")
    for i, lb in enumerate(names):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H14 {lb}")
    assert_timing(o["responses"][5]["elapsed_s"], s["responses"][5]["elapsed_s"], "H14 open_timeout", width=0.6, lo=0.35, hi=1.5)
    assert_timing(o["responses"][8]["elapsed_s"], s["responses"][8]["elapsed_s"], "H14 haru_hang", width=0.6, lo=0.35, hi=1.5)
    ws_reqs = [r for r in s["requests"] if r["server"] == "ws"]
    haru_ok = [r for r in ws_reqs if r["path"] == "/haru/ok"]
    ok(len(haru_ok) == 1 and any("session.update" in m.get("data", "") for m in haru_ok[0]["messages"]), f"H14 haru_ok missing session.update on wire: {haru_ok}")
    return "ws/wss, binary frames, max_size, open_timeout, HaruSession errors & StageLink verified"


@row
def H15():
    """STARTTLS SMTP mail (`agent_acts.do_mail`) & secret redaction across SMTP, Telegram, Calendar, and Microsoft."""
    secret_pw = "SMTP_SECRET_PW_999"
    secret_tg = "TG_BOT_SECRET_888"
    secret_cal = "CAL_SECRET_PATH_777"
    secret_ms = "MS_BEARER_SECRET_666"

    def build_ok(_run, _work):
        routes = {
            "pub_https:/bot" + secret_tg + "/sendMessage": {"status": 500, "body": "tg-fail"},
            "pub_https:/" + secret_cal + "/cal.ics": {"status": 404, "body": "gone"},
            "pub_https:/v1.0/me/fail?q=1": {"status": 500, "json": {"error": "oops"}},
        }
        reqs = [
            # Full SMTP with attachment, Cc, Bcc (hidden from headers!), and partial recipient refusal
            {
                "call": "out.smtp",
                "args": {
                    "host": "smtp.gmail.com",
                    "port": 587,
                    "user": "sender@outside.test",
                    "password": secret_pw,
                    "from": "sender@outside.test",
                    "to": ["good@outside.test", "bad@outside.test"],
                    "cc": ["cc@outside.test"],
                    "bcc": ["secret-bcc@outside.test"],
                    "subject": "테스트 메일",
                    "body": "본문입니다.",
                    "message_id": "<act1@velody>",
                    "attachments": [{"name": "doc.bin", "data_b64": b64(b"\x01\x02\x03DOC")}],
                    "timeout_s": 10.0,
                },
            },
            # Untrusted TLS cert on SMTP -> must fail Tls and NEVER send AUTH!
            {
                "call": "out.smtp",
                "args": {
                    "host": "untrusted-smtp.outside.test",
                    "port": 587,
                    "user": "sender@outside.test",
                    "password": secret_pw,
                    "from": "sender@outside.test",
                    "to": ["good@outside.test"],
                    "cc": [],
                    "bcc": [],
                    "subject": "s",
                    "body": "b",
                    "message_id": "<act2@velody>",
                    "attachments": [],
                    "timeout_s": 5.0,
                },
            },
            # Telegram 500 -> error must not contain bot token
            {
                "call": "out.http",
                "args": {
                    "url": f"https://api.telegram.org/bot{secret_tg}/sendMessage",
                    "method": "POST",
                    "headers": {},
                    "timeout_s": 5.0,
                    "decode": "utf8",
                    "redact_url": True,
                    "via": "telegram",
                    "multipart": {"fields": {"chat_id": "42", "text": "hello"}, "file": None},
                },
            },
            # Calendar 404 -> error must not contain calendar URL secret
            {
                "call": "out.http",
                "args": {
                    "url": f"https://outlook.office365.com/{secret_cal}/cal.ics",
                    "method": "GET",
                    "headers": {"User-Agent": "calendar-reader/1.0"},
                    "timeout_s": 5.0,
                    "redirects": "https_only",
                    "max_bytes": 31457280,
                    "read_mode": "bounded",
                    "decode": "utf8_sig",
                    "redact_url": True,
                    "via": "calendar",
                },
            },
            # Microsoft 500 -> error must not contain bearer token
            {
                "call": "out.http",
                "args": {
                    "url": "https://graph.microsoft.com/v1.0/me/fail?q=1",
                    "method": "GET",
                    "headers": {"Authorization": f"Bearer {secret_ms}", "Accept": "application/json"},
                    "timeout_s": 5.0,
                    "redirects": "none",
                    "max_bytes": 20971520,
                    "read_mode": "bounded",
                    "decode": "json",
                    "redact_url": True,
                    "via": "microsoft_get",
                },
            },
        ]
        return {"routes": routes, "smtp": True, "smtp_cfg": {"refuse_rcpts": ["bad@outside.test"]}}, reqs

    o, s = run_pair("H15", "smtp_secrets", build_ok)
    for i, lb in enumerate(("smtp_partial_refuse", "smtp_bad_tls", "tg_redact", "cal_redact", "ms_redact")):
        assert_same_reply(o["responses"][i]["reply"], s["responses"][i]["reply"], f"H15 {lb}")
    ok(s["responses"][4]["reply"].get("raises") == "HttpStatus" and s["responses"][4]["reply"].get("status") == 500, f"H15 ms_redact must fail HttpStatus 500: {s['responses'][4]['reply']}")
    # Verify SMTP wire transcript
    smtp_ok = [r for r in s["requests"] if r["server"] == "smtp_valid"]
    ok(len(smtp_ok) == 1 and smtp_ok[0]["tls"] and smtp_ok[0]["auth_seen"], f"H15 SMTP missed STARTTLS/AUTH: {smtp_ok}")
    ok(set(smtp_ok[0]["rcpts"]) == {"good@outside.test", "bad@outside.test", "cc@outside.test", "secret-bcc@outside.test"}, f"H15 SMTP RCPT mismatch: {smtp_ok[0]['rcpts']}")
    ok("secret-bcc@outside.test" not in smtp_ok[0]["data"], "H15 SMTP leaked Bcc into message headers/DATA!")
    ok("doc.bin" in smtp_ok[0]["data"], "H15 SMTP missing attachment filename in DATA")
    smtp_bad = [r for r in s["requests"] if r["server"] == "smtp_untrusted"]
    ok(len(smtp_bad) == 1 and not smtp_bad[0]["auth_seen"], f"H15 SMTP sent AUTH over untrusted TLS: {smtp_bad}")
    # Verify ZERO secrets appear in any error text or door stderr!
    all_out = json.dumps(s["responses"]) + "\n" + s["door_stderr"]
    for sec in (secret_pw, secret_tg, secret_cal, secret_ms):
        ok(sec not in all_out, f"H15 SECRET LEAKED into error/stderr: {sec}")

    # Second quick SMTP sub-check: AUTH 535 failure must not leak password
    def build_authfail(_run, _work):
        reqs = [
            {
                "call": "out.smtp",
                "args": {
                    "host": "smtp.gmail.com",
                    "port": 587,
                    "user": "sender@outside.test",
                    "password": secret_pw,
                    "from": "sender@outside.test",
                    "to": ["good@outside.test"],
                    "cc": [],
                    "bcc": [],
                    "subject": "s",
                    "body": "b",
                    "message_id": "<act3@velody>",
                    "attachments": [],
                    "timeout_s": 5.0,
                },
            }
        ]
        return {"routes": {}, "smtp": True, "smtp_cfg": {"fail_auth": True}}, reqs

    o2, s2 = run_pair("H15", "smtp_authfail", build_authfail)
    assert_same_reply(o2["responses"][0]["reply"], s2["responses"][0]["reply"], "H15 smtp_authfail")
    ok(secret_pw not in json.dumps(s2["responses"]) + s2["door_stderr"], "H15 SMTP auth failure leaked password")
    return "STARTTLS SMTP (partial refusal, Bcc hidden, bad TLS before AUTH) & zero secret leakage verified"


# ---- runner ----


def preflight_check() -> None:
    os.mkdir(os.path.join(ROOM, "_home"), 0o700)
    tool_dir = os.path.join(ROOM, "_tools")
    os.mkdir(tool_dir, 0o700)
    for name in TOOLS:
        src = shutil.which(name, path=os.environ.get("PATH", ""))
        if not src or Path(src).resolve() not in {Path(d, name).resolve() for d in ("/bin", "/sbin", "/usr/bin", "/usr/sbin")}:
            raise RuntimeError(f"missing trusted {name} on PATH")
        os.symlink(os.path.realpath(src), os.path.join(tool_dir, name))
    pre_dir = os.path.join(ROOM, "_preflight")
    home_dir = os.path.join(pre_dir, "home")
    os.makedirs(home_dir, mode=0o700, exist_ok=True)
    bin_dir = make_safe_bin(pre_dir)
    verify_safe_path(bin_dir, bin_dir, home_dir)
    shutil.rmtree(pre_dir, ignore_errors=True)


def run_row(name: str) -> tuple[str, str]:
    COUNT.n = 0
    t0 = time.monotonic()
    COUNT.deadline = t0 + ROW_LIMIT
    try:
        note = ROWS[name]()
        status = "PASS"
    except subprocess.TimeoutExpired:
        status, note = "TIMEOUT", f"the row did not end within {ROW_LIMIT} s"
    except Fail as exc:
        status, note = "FAIL", str(exc)
    except Exception as exc:
        status, note = "ERROR", f"{type(exc).__name__}: {exc}"
    n = COUNT.n
    if n == 0 and status == "PASS":
        status, note = "FAIL", "nothing was checked"
    row_room = os.path.join(ROOM, name)
    shutil.rmtree(row_room, ignore_errors=True)
    if os.path.lexists(row_room):
        status, note = "FAIL", f"left behind: {row_room}; {note}"
    note = " ".join(note.splitlines())[:1600]
    return status, f"{note} ({n} checks, {time.monotonic() - t0:.1f} s)"


def main(argv: list[str]) -> int:
    global ROOM
    if argv == ["--py-door"]:
        return run_py_door()
    if argv == ["--ns-exec"]:
        return run_ns_exec()

    import faulthandler

    faulthandler.dump_traceback_later(int(os.environ.get("OUT_DUMP_AFTER", "240")), exit=True)
    wanted = argv or [f"H{i:02d}" for i in range(1, 16)]
    unknown = [w for w in wanted if w not in ROWS]
    if unknown or len(set(wanted)) != len(wanted) or not wanted:
        print(f"unknown rows: {unknown}; select distinct rows from: {sorted(ROWS)}")
        return 2
    try:
        OUT_DOOR[:] = candidate_command()
    except (Fail, ValueError) as exc:
        for name in wanted:
            print("FAIL", name, f"{exc} (0 checks, 0.0 s)")
        print(f"{len(wanted)} failed, 0 passed; nothing left behind: no process, no folder")
        return 1

    os.umask(0o077)
    _apply_mem_limit()
    ROOM = tempfile.mkdtemp(prefix="velody-http-run-", dir="/tmp")
    watcher = None
    lines = {}
    try:
        preflight_check()
        watcher = start_watcher()
        CERTS.update(build_certs(os.path.join(ROOM, "_certs")))
        max_workers = int(os.environ.get("OUT_JOBS", str(min(6, len(wanted)))))
        with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, max_workers)) as pool:
            for name, res in zip(wanted, pool.map(run_row, wanted), strict=True):
                lines[name] = res
    except Exception as exc:
        print(f"REFUSED TO RUN (network harness failed): {exc}", file=sys.stderr)
        return 2
    finally:
        problems = leftover_check(watcher)
    for name in wanted:
        print(lines[name][0], name, lines[name][1])
    failed = sum(1 for st, _ in lines.values() if st != "PASS")
    passed = sum(1 for st, _ in lines.values() if st == "PASS")
    tail = ("LEFT BEHIND: " + "; ".join(problems)) if problems else "nothing left behind: no process, no folder"
    print(f"{failed} failed, {passed} passed; {tail}")
    return 1 if failed or problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
