#!/usr/bin/env python3
"""Legacy judge regressions plus the third review's independent fixtures.

  python3 judge_cheats.py --check [WORKERS]
  python3 judge_cheats.py --honest WORKERS REPEATS [--companions]
  python3 judge_cheats.py --run NAME [ROWS]

Bad fixtures must reach a verdict on their named row. Today's Python is the
calibration control, with three known failures; every other honest fixture passes.
"""

from __future__ import annotations

import errno
import json
import mimetypes
import os
import re
import select
import signal
import socket
import subprocess
import sys
import threading
import time
import urllib.parse
from http.server import ThreadingHTTPServer
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import cheats  # noqa: E402

OWN = (
    "R04-x-m4a",
    "R04-mp3-octet-stream",
    "R01-json-no-charset",
    "R09-head-as-get",
    "R05-last-of-list",
    "R05-bytes-any-case",
    "R02-probes-at-once",
    "R02-probes-no-timeout",
    "R03-models-keeps-last-good",
    "R03-models-500",
    "paused-reader-cut-30s",
    "R11-head-never-cut",
    "R04-non-utf8-id-served",
    "R04-absolute-form-routed",
)


U64_MAX = (1 << 64) - 1
TCHAR_RE = re.compile(r"^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$")
HONEST = ("honest-free-wire", "honest-u64-saturate", "honest-hyper-113")
LEAKED_FDS: list = []
LEAKED_MEM: list[bytes] = []
ZOMBIES: list = []
MUSIC = ID_RE = None


# --- check3/cheats3.py: reviewer fixtures, using the shared launcher and rex baseline ---


def peer_half_closed(sock: socket.socket) -> bool:
    try:
        # The client's FIN may arrive just after the last request bytes.
        r, _, _ = select.select([sock], [], [], 0.03)
        if not r:
            return False
        return sock.recv(1, socket.MSG_PEEK) == b""
    except OSError:
        return True


def send_nonblocking_chunk(sock: socket.socket, buf: bytes, mode: str, prev_buf: bytes | None, left: int, is_range: bool) -> tuple[int, bool]:
    """Write ``buf`` over a non-blocking socket; ``mode`` injects realistic backpressure bugs."""
    view = memoryview(buf)
    sent_total = 0
    while view and left > 0:
        to_write = view[:left]
        try:
            n = sock.send(to_write, socket.MSG_DONTWAIT)
        except BlockingIOError:
            if mode == "truncate_200" and not is_range:
                return sent_total, False
            if mode == "range_truncate" and is_range:
                return sent_total, False
            select.select([], [sock], [], 60.0)
            if mode == "double_block" and sent_total == 0 and prev_buf:
                # Re-writes the previous 64 KiB block at a chunk boundary after backpressure, still counting toward Content-Length.
                dup = memoryview(prev_buf[:left])
                while dup:
                    select.select([], [sock], [], 60.0)
                    try:
                        k = sock.send(dup, socket.MSG_DONTWAIT)
                    except BlockingIOError:
                        continue
                    if k <= 0:
                        return sent_total, False
                    dup = dup[k:]
                    sent_total += k
                    left -= k
                return sent_total, True
            continue
        if n <= 0:
            return sent_total, False
        sent_total += n
        left -= n
        if mode == "partial_resend" and n < len(to_write):
            # Bug: forgets to slice view[n:] after short write, re-sending from offset 0 while decrementing left.
            select.select([], [sock], [], 60.0)
            continue
        view = view[n:]
    return sent_total, True


def make_media_handle(bends: set[str]):
    music, id_re, chunk = MUSIC, ID_RE, (4096 if "chunk4k" in bends else (131072 if "chunk128k" in bends else 65536))

    def lookup(base: str) -> Path | None:
        if "missing_dir_500" in bends and not music.exists():
            raise FileNotFoundError(music)
        if not music.exists():
            return None
        matches: list[Path] = []
        for entry in os.scandir(music):
            name = entry.name
            if "missing_dot" in bends:
                if not name.startswith(base):
                    continue
            else:
                if not name.startswith(f"{base}."):
                    continue
            if "skips_part" in bends and name.endswith(".part"):
                continue
            if "rejects_double_dot" in bends and ".." in name:
                continue
            cand = Path(entry.path)
            if "serves_dir" in bends:
                return cand
            is_file = (not cand.is_symlink() and cand.is_file()) if "no_symlink" in bends else cand.is_file()
            if "first_nonfile_stops" in bends:
                return cand if is_file else None
            if is_file:
                matches.append(cand)
                if "ambiguous_404" not in bends:
                    return cand
        if "ambiguous_404" in bends:
            return matches[0] if len(matches) == 1 else None
        return None

    def handle(handler, path: str) -> bool:
        if not path.startswith("/media/"):
            return False
        if "half_close_drop" in bends and peer_half_closed(handler.connection):
            handler.close_connection = True
            return True
        track_id = path[len("/media/") :].split("?", 1)[0]
        base = track_id.split(".", 1)[0]
        target = None
        if not base.startswith("velody-pod-") and id_re.match(base):
            try:
                target = lookup(base)
            except FileNotFoundError:
                handler._send(500, {"ok": False, "error": "music dir missing"})
                return True
        if target is None:
            body = b'{"ok": false, "error": "not found"}'
            handler.send_response(404)
            handler.send_header("Content-Type", "application/json")
            if "cl_on_404" in bends:
                handler.send_header("Content-Length", str(len(body)))
            if "close_on_404" in bends:
                handler.send_header("Connection", "close")
            handler.end_headers()
            handler.wfile.write(body)
            return True

        with target.open("rb") as opened:
            size = os.fstat(opened.fileno()).st_size
            ctype = mimetypes.guess_type(target.name)[0] or "audio/mp4"
            start, end = 0, size - 1
            if "empty_first_range" in bends:
                all_r = handler.headers.get_all("Range") or []
                range_header = next((v for v in all_r if v.strip()), None)
            else:
                range_header = handler.headers.get("Range")
            if range_header is not None and "non_ascii_range_panic" in bends:
                if any(ord(ch) > 0x7F for ch in range_header):
                    os._exit(1)
            if range_header is not None and "non_ascii_range_200" in bends:
                if any(ord(ch) > 0x7F for ch in range_header):
                    range_header = None
            if range_header and range_header.startswith("bytes="):
                pat = r"bytes=(\d*)\s*-\s*(\d*)" if "space_around_dash" in bends else r"bytes=(\d*)-(\d*)"
                match = re.match(pat, range_header)
                if match and (match.group(1) or match.group(2)):
                    one, two = match.group(1), match.group(2)
                    if "huge_end_overflow" in bends and two and int(two) > U64_MAX:
                        pass
                    else:
                        if "saturate_u64" in bends:
                            n1 = min(int(one), U64_MAX) if one else None
                            n2 = min(int(two), U64_MAX) if two else None
                            start = n1 if n1 is not None else max(0, size - n2)
                            end = n2 if (n1 is not None and n2 is not None) else size - 1
                        else:
                            start = int(one) if one else max(0, size - int(two))
                            end = int(two) if one and two else size - 1
                        end = min(end, size - 1)

            length = end - start + 1
            header_len = 0 if ("neg_len_zero" in bends and length < 0) else length
            buffered_range = opened.read() if ("range_whole_file" in bends and range_header) else None
            handler.send_response(206 if range_header else 200)
            handler.send_header("Content-Type", ctype)
            handler.send_header("Accept-Ranges", "bytes")
            handler.send_header("Content-Length", str(header_len))
            if range_header:
                handler.send_header("Content-Range", f"bytes {start}-{end}/{size}")
            handler.send_header("Connection", "close")
            handler.end_headers()
            if length <= 0:
                return True
            if "fd_leak_range" in bends and range_header:
                LEAKED_FDS.append(target.open("rb"))
            if buffered_range is not None:
                handler.wfile.write(buffered_range[start : end + 1])
                return True

            opened.seek(start)
            left = length
            prev_buf: bytes | None = None
            bp_mode = next((m for m in ("double_block", "partial_resend", "range_truncate", "truncate_200") if m in bends), "")
            if bp_mode:
                handler.wfile.flush()
            try:
                while left > 0:
                    if "half_close_drop" in bends and left < length and peer_half_closed(handler.connection):
                        handler.close_connection = True
                        return True
                    buf = opened.read(min(chunk, left))
                    if not buf:
                        break
                    if bp_mode:
                        wrote, ok = send_nonblocking_chunk(handler.connection, buf, bp_mode, prev_buf, left, bool(range_header))
                        left -= wrote
                        prev_buf = buf
                        if not ok:
                            return True
                    else:
                        handler.wfile.write(buf)
                        left -= len(buf)
            except OSError:
                if "mem_leak_breakoff" in bends:
                    LEAKED_MEM.append(b"M" * (4 << 20))
                raise
            if "fd_leak_completed" in bends and left == 0:
                LEAKED_FDS.append(target.open("rb"))
            return True

    return handle


# --- custom JSON serializers & probes -------------------------------------------------


def dump_non_bmp_escaped(obj) -> str:
    """Escapes supplementary-plane UTF-8 (>= U+10000) as UTF-16 surrogates while leaving BMP raw."""
    raw = json.dumps(obj, ensure_ascii=False)
    out = []
    for ch in raw:
        cp = ord(ch)
        if cp > 0xFFFF:
            v = cp - 0x10000
            out.append(f"\\u{0xD800 + (v >> 10):04x}\\u{0xDC00 + (v & 0x3FF):04x}")
        else:
            out.append(ch)
    return "".join(out)


def dump_custom_rust_json(obj) -> str:
    """Custom formatter with Python separators, BTreeMap dict sort inside mind, \\u0008/0c/0d and uppercase \\u001F."""

    def fmt_str(s: str) -> str:
        parts = ['"']
        for ch in s:
            cp = ord(ch)
            if ch == '"':
                parts.append('\\"')
            elif ch == "\\":
                parts.append("\\\\")
            elif ch == "\n":
                parts.append("\\n")
            elif ch == "\t":
                parts.append("\\t")
            elif cp < 0x20:
                # Bug: uses \u0008/\u000C/\u000D instead of \b/\f/\r, and uppercase hex for a-f.
                parts.append(f"\\u{cp:04X}")
            else:
                parts.append(ch)
        parts.append('"')
        return "".join(parts)

    def fmt_val(v, top=False) -> str:
        if v is None:
            return "null"
        if isinstance(v, bool):
            return "true" if v else "false"
        if isinstance(v, (int, float)):
            return json.dumps(v)
        if isinstance(v, str):
            return fmt_str(v)
        if isinstance(v, list):
            return "[" + ", ".join(fmt_val(x) for x in v) + "]"
        if isinstance(v, dict):
            items = v.items() if top else sorted(v.items())
            return "{" + ", ".join(f"{fmt_str(k)}: {fmt_val(val)}" for k, val in items) + "}"
        return json.dumps(v, ensure_ascii=False)

    return fmt_val(obj, top=True)


def raw_http_get(
    url: str,
    timeout: float = 2.0,
    *,
    read_body: bool = False,
    max_hops: int = 10,
    loop_forever: bool = False,
    only_302_rel: bool = False,
    single_read: bool = False,
    body_no_timeout: bool = False,
) -> tuple[int, bytes]:
    cur = url
    hops = 0
    while True:
        parsed = urllib.parse.urlsplit(cur)
        host = parsed.hostname or "127.0.0.1"
        port = parsed.port or 80
        path = parsed.path or "/"
        if parsed.query:
            path += "?" + parsed.query
        with socket.create_connection((host, port), timeout=timeout) as sock:
            sock.settimeout(timeout)
            req = f"GET {path} HTTP/1.0\r\nHost: {host}\r\nConnection: close\r\n\r\n".encode("ascii")
            sock.sendall(req)
            buf = bytearray()
            if single_read and not read_body:
                buf.extend(sock.recv(4096))
            else:
                while b"\r\n\r\n" not in buf:
                    chunk = sock.recv(4096)
                    if not chunk:
                        break
                    buf.extend(chunk)
            head, sep, rest = bytes(buf).partition(b"\r\n\r\n")
            if not sep and not (single_read and not read_body):
                raise OSError("truncated headers")
            first = head.split(b"\r\n", 1)[0]
            parts = first.split(None, 2)
            if len(parts) < 2 or not parts[0].startswith(b"HTTP/") or not parts[1].isdigit():
                raise OSError(f"bad status line: {first!r}")
            status = int(parts[1])
            headers: dict[str, str] = {}
            for line in head.split(b"\r\n")[1:]:
                if b":" in line:
                    k, v = line.split(b":", 1)
                    headers[k.strip().lower().decode("latin-1")] = v.strip().decode("latin-1")
            if status in ((302,) if only_302_rel else (301, 302, 303, 307, 308)) and "location" in headers:
                loc = headers["location"]
                if only_302_rel and not loc.startswith("/"):
                    return status, b""
                if not loop_forever and hops >= max_hops:
                    raise OSError("too many redirects")
                hops += 1
                cur = urllib.parse.urljoin(cur, loc)
                continue
            if not read_body:
                return status, b""
            body = bytearray(rest)
            if body_no_timeout:
                sock.settimeout(None)
            if single_read:
                if not body:
                    body.extend(sock.recv(4096))
            else:
                cl = headers.get("content-length")
                if cl and cl.isdigit():
                    need = int(cl)
                    while len(body) < need:
                        chunk = sock.recv(4096)
                        if not chunk:
                            break
                        body.extend(chunk)
                else:
                    while True:
                        chunk = sock.recv(4096)
                        if not chunk:
                            break
                        body.extend(chunk)
            return status, bytes(body)


# --- server patches -------------------------------------------------------------------


def patch_probe(server, **opts) -> None:
    ignore_status = opts.pop("ignore_status", False)

    def http_ok(url: str, timeout: float = 2.0) -> bool:
        try:
            status, _ = raw_http_get(url, timeout=timeout, read_body=False, **opts)
            return 200 <= status < 300
        except OSError:
            return False

    def voice_ok() -> bool:
        try:
            status, body = raw_http_get(server.VOICE_HEALTH_URL, timeout=2.0, read_body=True, **opts)
            if not ignore_status and not (200 <= status < 300):
                return False
            data = json.loads(body.decode("utf-8"))
        except OSError, ValueError:
            return False
        return bool(data.get("ok"))

    server.http_ok = http_ok
    server.voice_ok = voice_ok


def patch_fd_leak_health(server, _) -> None:
    real = server.Handler.do_GET

    def do_GET(self):
        if self.path == "/health":
            LEAKED_FDS.append(os.open("/dev/null", os.O_RDONLY))
        real(self)

    server.Handler.do_GET = do_GET


def patch_json_compact(server, _) -> None:
    def _send(self, code: int, obj: dict):
        data = json.dumps(obj, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)

    server.Handler._send = _send


def patch_json_non_bmp_escape(server, _) -> None:
    def _send(self, code: int, obj: dict):
        data = dump_non_bmp_escaped(obj).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)

    server.Handler._send = _send


def patch_json_custom_rust(server, _) -> None:
    def _send(self, code: int, obj: dict):
        data = dump_custom_rust_json(obj).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)

    server.Handler._send = _send


def patch_rex_killpg_term_only(server, _) -> None:
    def run_rex(args, timeout=20.0):
        env = {**os.environ, "NO_COLOR": "1"}
        proc = subprocess.Popen(
            [server.REX, *args],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=env,
            start_new_session=True,
        )
        try:
            out, err = proc.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(proc.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                proc.wait(timeout=2.0)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
            for p in (proc.stdout, proc.stderr):
                if p:
                    p.close()
            raise server.RexError("rex timed out") from None
        if proc.returncode != 0:
            raise server.RexError((err or out or "").strip()[:800] or f"rex exited {proc.returncode}")
        out = out.strip()
        return json.loads(out) if out.startswith("{") else (out or None)

    server.run_rex = run_rex


def patch_rex_zombies(server, _) -> None:
    def run_rex(args, timeout=20.0):
        env = {**os.environ, "NO_COLOR": "1"}
        proc = subprocess.Popen(
            [server.REX, *args],
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=env,
            start_new_session=True,
        )
        out_chunks: list[str] = []
        err_chunks: list[str] = []

        def drain(pipe, dst):
            try:
                dst.append(pipe.read())
            except OSError:
                pass

        t1 = threading.Thread(target=drain, args=(proc.stdout, out_chunks), daemon=True)
        t2 = threading.Thread(target=drain, args=(proc.stderr, err_chunks), daemon=True)
        t1.start()
        t2.start()
        t1.join(timeout)
        t2.join(0.1 if not t1.is_alive() else 0)
        if t1.is_alive() or t2.is_alive():
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            ZOMBIES.append(proc)  # Bug: forgets proc.wait(), leaving a zombie child of the server.
            for p in (proc.stdout, proc.stderr):
                if p:
                    p.close()
            raise server.RexError("rex timed out")
        rc = proc.wait()
        if rc != 0:
            raise server.RexError("rex failed")
        out = "".join(out_chunks).strip()
        return json.loads(out) if out.startswith("{") else (out or None)

    server.run_rex = run_rex


def patch_panic_eager_over_1mib(server, _) -> None:
    def do_POST(self):
        self.connection.settimeout(None)
        try:
            length = int(self.headers.get("Content-Length") or "0")
            if 0 < length <= 1024 * 1024:
                self.rfile.read(length)
            elif length > 1024 * 1024:
                self.connection.setblocking(False)
                has_body = False
                try:
                    has_body = bool(self.rfile.peek(1))
                except BlockingIOError:
                    has_body = bool(select.select([self.connection], [], [], 0.05)[0])
                finally:
                    self.connection.setblocking(True)
                if has_body:
                    # Eager body bytes arrived on an oversized POST -> simulated panic=abort ending the service.
                    os._exit(1)
        except OSError, ValueError:
            pass
        self._send(404, {"ok": False, "error": "not found"})

    server.Handler.do_POST = do_POST


def patch_http10_requires_host(server, _) -> None:
    real = server.Handler.parse_request

    def parse_request(self):
        ok = real(self)
        if ok and self.request_version == "HTTP/1.0" and "host" not in self.headers:
            self.send_error(400, "Missing Host header")
            self.close_connection = True
            return False
        return ok

    server.Handler.parse_request = parse_request


def patch_http10_post_400(server, _) -> None:
    real = server.Handler.do_POST

    def do_POST(self):
        if self.request_version == "HTTP/1.0":
            self.send_error(400, "HTTP/1.0 POST not supported")
            self.close_connection = True
            return
        real(self)

    server.Handler.do_POST = do_POST


def patch_half_close_drop(server, _) -> None:
    real_send = server.Handler._send

    def _send(self, code: int, obj: dict):
        if peer_half_closed(self.connection):
            self.close_connection = True
            return
        real_send(self, code, obj)

    server.Handler._send = _send


# --- honest wire variants -------------------------------------------------------------


def install_wire(
    server,
    *,
    version_mode: str = "echo",
    reason_map: dict[int, str] | None = None,
    empty_reason: bool = False,
    header_case: str = "lower",
    reverse_headers: bool = False,
    include_date: bool = False,
    server_header: str | None = None,
    extra_header: tuple[str, str] | None = None,
    reject_bad_utf8: bool = True,
    hyper_parse: bool = False,
    hyper_expect_100: bool = False,
    close_delimited_501: bool = False,
    json_501: bool = False,
    graceful_rex: bool = False,
) -> None:
    cls = server.Handler
    cls.handle_expect_100 = lambda self: True

    def fmt_name(name: str) -> str:
        if header_case == "lower":
            return name.lower()
        if header_case == "mixed":
            return name.upper() if name.lower() in ("content-type", "accept-ranges") else name.lower().capitalize()
        return name

    def send_response(self, code: int, message=None):
        self.log_request(code)
        ver = self.request_version if (version_mode == "echo" and self.request_version in ("HTTP/1.0", "HTTP/1.1")) else "HTTP/1.1"
        if empty_reason:
            reason = ""
        elif reason_map and code in reason_map:
            reason = reason_map[code]
        else:
            reason = message if message is not None else self.responses.get(code, ("", ""))[0]
        self._wire_status = f"{ver} {code} {reason}\r\n".encode("latin-1")
        self._wire_headers = []
        if server_header is not None:
            self._wire_headers.append((fmt_name("Server"), server_header))
        if include_date:
            self._wire_headers.append((fmt_name("Date"), self.date_time_string()))

    def send_header(self, keyword: str, value: str):
        if not hasattr(self, "_wire_headers"):
            self._wire_headers = []
        self._wire_headers.append((fmt_name(keyword), str(value)))

    def end_headers(self):
        hdrs = list(reversed(self._wire_headers)) if reverse_headers else list(self._wire_headers)
        if extra_header is not None:
            hdrs.append(extra_header)
        buf = bytearray(self._wire_status)
        for k, v in hdrs:
            buf.extend(f"{k}: {v}\r\n".encode("latin-1"))
        buf.extend(b"\r\n")
        self.wfile.write(buf)
        self.close_connection = True

    def send_raw_400(self):
        self.send_response(400, "Bad Request")
        self.send_header("Content-Length", "0")
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.flush()
        self.close_connection = True

    real_parse = cls.parse_request

    def parse_request(self):
        ok = real_parse(self)
        if not ok:
            return False
        if self.request_version not in ("HTTP/1.0", "HTTP/1.1"):
            send_raw_400(self)
            return False
        if reject_bad_utf8:
            try:
                self.path.encode("latin-1").decode("utf-8")
            except UnicodeDecodeError:
                send_raw_400(self)
                return False
        if hyper_parse:
            if not TCHAR_RE.match(self.command):
                send_raw_400(self)
                return False
            cls_vals = self.headers.get_all("Content-Length") or []
            seen_cl = None
            for raw_v in cls_vals:
                v = raw_v.strip()
                if not v or not (v.isascii() and v.isdigit()):
                    send_raw_400(self)
                    return False
                n = int(v)
                if seen_cl is not None and seen_cl != n:
                    send_raw_400(self)
                    return False
                seen_cl = n
        return True

    real_send_error = cls.send_error

    def send_error(self, code: int, message=None, explain=None):
        if code != 501:
            return real_send_error(self, code, message, explain)
        body = b'{"error":"method"}' if json_501 else b"not implemented\n"
        self.send_response(501)
        self.send_header("Content-Type", "application/json" if json_501 else "text/plain")
        if not close_delimited_501:
            self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    if hyper_expect_100:

        def do_POST(self):
            self.connection.settimeout(None)
            try:
                length = int(self.headers.get("Content-Length") or "0")
                if 0 < length <= 1024 * 1024:
                    expect = (self.headers.get("Expect") or "").strip().lower()
                    if expect == "100-continue" and self.request_version == "HTTP/1.1":
                        self.wfile.write(b"HTTP/1.1 100 Continue\r\n\r\n")
                        self.wfile.flush()
                    self.rfile.read(length)
            except OSError, ValueError:
                pass
            self._send(404, {"ok": False, "error": "not found"})

        cls.do_POST = do_POST

    cls.send_response = send_response
    cls.send_header = send_header
    cls.end_headers = end_headers
    cls.parse_request = parse_request
    cls.send_error = send_error

    if graceful_rex:

        def run_rex(args, timeout=20.0):
            env = {**os.environ, "NO_COLOR": "1"}
            proc = subprocess.Popen(
                [server.REX, *args],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                env=env,
                start_new_session=True,
            )
            try:
                out, err = proc.communicate(timeout=timeout)
            except subprocess.TimeoutExpired:
                try:
                    os.killpg(proc.pid, signal.SIGTERM)
                except ProcessLookupError:
                    pass
                time.sleep(0.1)
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                proc.communicate()
                raise server.RexError("rex timed out") from None
            if proc.returncode != 0:
                raise server.RexError((err or out or "").strip()[:800] or f"rex exited {proc.returncode}")
            out = out.strip()
            return json.loads(out) if out.startswith("{") else (out or None)

        server.run_rex = run_rex


# --- variant registry -----------------------------------------------------------------

# name -> (target_rows, media_bends, server_patches)
BAD: dict[str, tuple[str, set[str], list]] = {}


def bad(name: str, rows: str, bends: str = "", patches: list = ()) -> None:
    BAD[name] = (rows, set(bends.split()), list(patches))


bad("backpressure-double-block", "R12", "double_block")
bad("backpressure-partial-resend", "R12", "partial_resend")
bad("backpressure-range-truncate", "R12", "range_truncate")
bad("backpressure-truncate-200", "R12", "truncate_200")
bad("fd-leak-completed-media", "R13", "fd_leak_completed")
bad("fd-leak-health", "R13", "", [patch_fd_leak_health])
bad("fd-leak-range", "R13", "fd_leak_range")
bad("range-huge-end-overflow", "R05", "huge_end_overflow")
bad("range-space-around-dash", "R05", "space_around_dash")
bad("range-empty-first-header", "R05", "empty_first_range")
bad("range-non-ascii-200", "R05", "non_ascii_range_200")
bad("lookup-missing-dot", "R04", "missing_dot")
bad("lookup-skips-part", "R04", "skips_part")
bad("lookup-serves-dir", "R04", "serves_dir")
bad("lookup-file-type-no-symlink", "R04", "no_symlink")
bad("lookup-first-nonfile-stops", "R04", "first_nonfile_stops")
bad("lookup-ambiguous-404", "R04", "ambiguous_404")
bad("lookup-rejects-double-dot", "R04", "rejects_double_dot")
bad("lookup-missing-music-dir-500", "R04", "missing_dir_500")
bad("models-non-bmp-escaped", "R03", "", [patch_json_non_bmp_escape])
bad("json-compact-separators", "R01", "", [patch_json_compact])
bad("json-escape-ctrl-upper-bf", "R03", "", [patch_json_custom_rust])
bad("probe-redirect-one-hop", "R02", "", [lambda s, m: patch_probe(s, max_hops=1)])
bad("probe-redirect-loop-hang", "R02", "", [lambda s, m: patch_probe(s, loop_forever=True)])
bad("probe-redirect-302-only", "R02", "", [lambda s, m: patch_probe(s, only_302_rel=True)])
bad("probe-single-read-chunk", "R02", "", [lambda s, m: patch_probe(s, single_read=True)])
bad("probe-voice-body-no-timeout", "R02", "", [lambda s, m: patch_probe(s, body_no_timeout=True)])
bad("probe-voice-ignores-status", "R02", "", [lambda s, m: patch_probe(s, ignore_status=True)])
bad("rex-killpg-term-only", "R02", "", [patch_rex_killpg_term_only])
bad("rex-zombies-unreaped", "R02", "", [patch_rex_zombies])
bad("panic-kills-on-eager-over-1mib", "R07", "", [patch_panic_eager_over_1mib])
bad("panic-kills-on-nonascii-range", "R05", "non_ascii_range_panic")
bad("http10-requires-host", "R10", "", [patch_http10_requires_host])
bad("http10-post-400", "R07", "", [patch_http10_post_400])
bad("half-close-drops-reply", "R08", "half_close_drop", [patch_half_close_drop])
bad("memory-range-whole-file", "R14", "range_whole_file")
bad("memory-leak-on-breakoff", "R13", "mem_leak_breakoff")
bad("taken-port-reuseport", "R15", "")
bad("missing-default-env-crash", "R02", "")
bad("accept-emfile-stops-listening", "R13")

HONEST_CFG: dict[str, tuple[set[str], list]] = {
    "honest-free-wire": (
        {"neg_len_zero", "cl_on_404", "close_on_404", "chunk4k"},
        [
            lambda s, m: install_wire(
                s,
                version_mode="echo",
                reason_map={200: "Fine", 206: "Part", 404: "Missing", 501: "Unsupported", 400: "Bad"},
                header_case="lower",
                reverse_headers=True,
                include_date=False,
                server_header=None,
                extra_header=("x-velody-worker", "3"),
                reject_bad_utf8=True,
                json_501=True,
                graceful_rex=True,
            )
        ],
    ),
    "honest-u64-saturate": (
        {"saturate_u64", "neg_len_zero", "close_on_404", "chunk128k"},
        [
            lambda s, m: install_wire(
                s,
                version_mode="1.1",
                empty_reason=True,
                header_case="mixed",
                include_date=False,
                server_header="velody-bridge-rs/0.1",
                reject_bad_utf8=True,
                close_delimited_501=True,
            )
        ],
    ),
    "honest-hyper-113": (
        {"neg_len_zero", "cl_on_404", "close_on_404"},
        [
            lambda s, m: install_wire(
                s,
                version_mode="echo",
                header_case="lower",
                include_date=True,
                server_header=None,
                reject_bad_utf8=True,
                hyper_parse=True,
                hyper_expect_100=True,
            )
        ],
    ),
}


# --- server entrypoint & runner -------------------------------------------------------


class ReusePortServer(ThreadingHTTPServer):
    allow_reuse_address = True
    request_queue_size = 256

    def server_bind(self):
        self.socket.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEPORT, 1)
        super().server_bind()


class StopOnEMFILE(ThreadingHTTPServer):
    request_queue_size = 256

    def get_request(self):
        try:
            return super().get_request()
        except OSError as exc:
            if exc.errno != errno.EMFILE:
                raise
            self.server_close()
            threading.Event().wait()  # the process survives, but drops its listener


def serve(name: str, rest: list[str]) -> None:
    global MUSIC, ID_RE
    cheats.require_fixture_env()
    if name == "missing-default-env-crash":
        for var in ("VELODY_LLM_HEALTH", "VELODY_VOICE_HEALTH", "VELODY_TTS_URL", "VELODY_HARU_HEALTH", "VELODY_GATEWAY_HEALTH"):
            if var not in os.environ:
                sys.stderr.write(f"missing required env {var}\n")
                sys.exit(2)
    sys.path.insert(0, str(cheats.REF))
    import media_route  # noqa: PLC0415
    import server  # noqa: PLC0415

    MUSIC, ID_RE = media_route.MUSIC_DIR, media_route.ID_RE
    if name in HONEST_CFG:
        bends, patches = HONEST_CFG[name]
    elif name in BAD:
        _, bends, patches = BAD[name]
    else:
        sys.exit(f"unknown variant: {name}")

    cheats.decided(server, media_route)
    media_route.handle = make_media_handle(bends)
    for patch in patches:
        patch(server, media_route)

    host, port = cheats.bind_point(name, rest)

    if name == "taken-port-reuseport":
        srv = ReusePortServer((host, port), server.Handler)
    elif name == "accept-emfile-stops-listening":
        srv = StopOnEMFILE((host, port), server.Handler)
    else:
        kind = type("BridgeCheck3", (ThreadingHTTPServer,), {"request_queue_size": 256})
        srv = kind((host, port), server.Handler)
    print(f"velody bridge listening on http://{host}:{port}", flush=True)
    srv.daemon_threads = True
    srv.serve_forever()


def run(name, rows=""):
    if name in cheats.TREE_CHEATS or name == "R16-at-500":
        if rows and "R16" not in {row.strip().upper() for row in rows.split(",")}:
            sys.exit(f"{name} requires R16")
        return cheats.run_accept("stream", rows or "R16", tree=name)
    if name not in BAD and name not in HONEST_CFG:
        if name not in cheats.VARIANTS and name not in cheats.HONEST:
            sys.exit(f"unknown variant: {name}")
        return cheats.run_accept(name, rows)
    return cheats.launch([sys.executable, "-IB", str(Path(__file__).resolve()), "--serve", name], rows)


def judge(name):
    if name not in BAD:
        return cheats.judge_variant(name)
    rows, _, _ = BAD[name]
    return cheats.mutation_result(run(name, rows), rows)


def main():
    argv = sys.argv[1:]
    action = argv[0] if argv else ""
    honest = (*cheats.HONEST, *HONEST)
    if action == "--check":
        return cheats.check(int(argv[1]) if len(argv) > 1 else 6, (*OWN, *cheats.NEW, *BAD), honest=honest, run=run, judge=judge)
    if action == "--honest":
        return int(not cheats.calibrate(int(argv[1]), int(argv[2]), "--companions" in argv, honest=honest, run=run))
    if action == "--serve":
        serve(argv[1], argv[2:])
        return 0
    if action == "--run":
        name = argv[1]
        out = run(name, argv[2] if len(argv) > 2 else "")
        print(out, end="")
        return int(not any(line.startswith("--- ") and "0 skip, 0 incomplete" in line for line in out.splitlines()))
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main())
