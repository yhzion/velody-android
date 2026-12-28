#!/usr/bin/env python3
"""Mutation fixtures for accept.py, the bridge as a Rust service (#372 W3).

  python3 cheats.py --check                    the honest variants first, then every cheat; each must FAIL the row that names it
  python3 cheats.py --serve NAME [HOST PORT]   one variant as the candidate (accept.py starts it; BRIDGE_REF is today's code)
  python3 cheats.py --tree NAME                run R16 on an honest or doctored tree
  python3 cheats.py --honest WORKERS N [--companions]  repeat honest calibration

A variant is today's code (server.py, media_route.py, model_choice.py of BRIDGE_REF) with one behaviour bent, or an honest one:
today (as it is), stream (today's code as the Rust service is to behave: streamed from one opened file, a head idle over 10 s
closed, rex stopped with its children), writes16 (another order of headers, writes of 16 bytes, HTTP/1.1, Connection: close),
own501 (501 with a body of its own, HTTP/1.0, Content-Length on the media 404). today fails R02, R11 and R14 for the faults the
decisions mend (rex's child, the head that never closes, the whole file in memory); --check asks for exactly those.

Taken out of the first version, with why: R10-no-server, R10-bad-date, stale-date (Date and Server are free);
R07-length-added, R07-close-header (a Content-Length or a Connection on the media 404 is free); R11-json-501,
head-sends-html-body, unescaped-501-method (501 with any body); no-header-fold, header-space-before-colon (no HTTP: refused or
closed); triple-slash-and-bad-ver-400 keeps only its slashes (R04-slashes-kept); R13-buffer10 is media-whole-file-buffer;
R14-silent-start and R18-no-ready are one (R15-silent-start); media-id-non-utf8-400 is allowed (plan §2).
R02-rex-leaves-child specifically restores today's rex behavior in the otherwise streaming fixture.
"""

from __future__ import annotations

import json
import mimetypes
import os
import re
import shlex
import signal
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor, as_completed
from http.server import HTTPServer, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
REF = Path(os.environ.get("BRIDGE_REF") or "")
HONEST = ("today", "stream", "writes16", "own501")
EXPECTED_FAIL = {"today": {"R02": "child lives on", "R11": "still open", "R14": "MB at the most"}}
LEAKED: list = []
ACTIVE = 0
VARIANTS: dict[str, tuple[str, set[str], list]] = {}  # name -> (rows, bends of media_route.handle, patches of server)
MUSIC = ID_RE = None


def variant(name: str, rows: str, bends: str = "", patches: list = ()) -> None:
    VARIANTS[name] = (rows, set(bends.split()), list(patches))


def streaming_handle(bends: set[str]):
    """media_route.handle streamed as the Rust service is to stream: one opened file, its length from the handle, in chunks;
    ``bends`` break one thing each."""
    music, id_re, chunk = MUSIC, ID_RE, 65536

    def handle(handler, path: str) -> bool:
        global ACTIVE
        if not path.startswith("/media/"):
            return False
        track_id = path[len("/media/") :].split("?", 1)[0]
        if "decode" in bends:
            track_id = urllib.parse.unquote(track_id)
        base = track_id.split(".", 1)[0]
        target = None
        broken_id = False
        if "non_utf8_serve" in bends:
            try:
                base.encode("latin-1").decode("utf-8")
            except UnicodeDecodeError:
                broken_id = True
        if ("pod" in bends or not base.startswith("velody-pod-")) and (id_re.match(base) or broken_id):
            for candidate in music.glob("AbCdEfGh1234.*" if broken_id else f"{base}.*"):
                if candidate.is_file():
                    target = candidate
                    break
        if target is None:
            if "media404_200" in bends:
                handler.send_response(200)
                handler.send_header("Content-Type", "audio/mp4")
                handler.send_header("Content-Length", "0")
                handler.send_header("Connection", "close")
                handler.end_headers()
                return True
            if "strict_404" in bends:
                handler._send(404, {"ok": False, "error": "not found"})
                return True
            handler.send_response(404)
            handler.send_header("Content-Type", "application/json")
            if "cl_on_404" in bends:
                handler.send_header("Content-Length", str(len(b'{"ok": false, "error": "not found"}')))
            if "close_on_404" in bends:
                handler.send_header("Connection", "close")
            handler.end_headers()
            handler.wfile.write(b'{"ok": false, "error": "not found"}')
            return True
        ACTIVE += 1
        try:
            with target.open("rb") as opened:  # one opened file: a rename changes nothing for it
                size = os.fstat(opened.fileno()).st_size
                data = opened.read() if "whole" in bends else None
                ctype = mimetypes.guess_type(target.name)[0] or "audio/mp4"
                if "type_fallback" in bends or ("x_m4a" in bends and target.suffix == ".m4a"):
                    ctype = "audio/mp4" if "type_fallback" in bends else "audio/x-m4a"
                if "mp3_octet" in bends and target.suffix == ".mp3":
                    ctype = "application/octet-stream"
                start, end = 0, size - 1
                ranges = handler.headers.get_all("Range") or []
                range_header = (ranges[-1] if ranges else None) if "last_range" in bends else handler.headers.get("Range")
                if range_header and "any_case" in bends:
                    range_header = range_header.lower()
                parsed = False
                if range_header and range_header.startswith("bytes="):
                    match = re.match(r"bytes=(\d*)-(\d*)", range_header)
                    if match and (match.group(1) or match.group(2)):
                        parsed = True
                        one, two = match.group(1), match.group(2)
                        if "last_in_list" in bends and "," in range_header:
                            one, two = re.findall(r"(\d*)-(\d*)", range_header)[-1]
                            if not (one or two):
                                one, two = match.group(1), match.group(2)
                        if "suffix_zero" in bends and not one:
                            start = 0
                        else:
                            start = int(one) if one else max(0, size - int(two))
                        end = int(two) if one and two else size - 1
                        end = min(end, size - 1)
                    if "bad_range_200" in bends and not parsed:
                        range_header = None
                if "empty_underflow" in bends and size == 0:
                    raise OverflowError("0 - 1")
                if "clamp" in bends and start > end:
                    start, end = max(0, size - 1), max(0, size - 1)
                if "range416" in bends and start > end:
                    handler.send_response(416)
                    handler.send_header("Content-Length", "0")
                    handler.end_headers()
                    return True
                handler.send_response(206 if range_header else 200)
                handler.send_header("Content-Type", ctype)
                if "no_accept_ranges" not in bends:
                    handler.send_header("Accept-Ranges", "bytes")
                length = end - start + 1
                handler.send_header("Content-Length", str(length))
                if range_header:
                    handler.send_header("Content-Range", f"bytes {start}-{end}/{size}")
                handler.send_header("Connection", "close")
                handler.end_headers()
                if length <= 0:
                    return True
                if "fd_leak" in bends:
                    LEAKED.append(target.open("rb"))
                if "sock_leak" in bends:
                    LEAKED.append(handler.connection.dup())
                if "pause_timeout" in bends:
                    handler.connection.settimeout(30.0 if "30" in bends else 6.0)
                if "reopen" in bends:  # the path again for every read
                    pos, left = start, length
                    while left > 0:
                        with target.open("rb") as again:
                            again.seek(pos)
                            buf = again.read(min(chunk, left))
                        if not buf:
                            break
                        handler.wfile.write(buf)
                        pos, left = pos + len(buf), left - len(buf)
                    return True

                def write(buf: bytes) -> None:
                    if "writes16" in bends and size <= 300_000:
                        for at in range(0, len(buf), 16):
                            handler.wfile.write(buf[at : at + 16])
                            handler.wfile.flush()
                    else:
                        handler.wfile.write(buf)

                left, sent = length, 0
                if data is not None:
                    write(data[start : end + 1])
                elif "no_take" in bends and not range_header:  # to the end of the file, however it grows
                    opened.seek(start)
                    while buf := opened.read(chunk):
                        write(buf)
                else:
                    opened.seek(start)
                    while left > 0:
                        buf = opened.read(min(chunk, left))
                        if not buf:
                            break
                        if "cut_mid_read" in bends and sent + len(buf) > chunk:
                            write(buf[: max(0, chunk - sent)])
                            break
                        write(buf)
                        sent, left = sent + len(buf), left - len(buf)
                return True
        finally:
            ACTIVE -= 1

    return handle


# --- patches of server.py --------------------------------------------------------------


def health_reorder(server, _):
    real = server.Handler._send
    server.Handler._send = lambda self, code, obj: real(self, code, dict(sorted(obj.items())))


def prefix_health(server, _):
    real = server.Handler.do_GET

    def do_GET(self):
        if self.path.split("?")[0].startswith("/health"):
            self.path = "/health"
        real(self)

    server.Handler.do_GET = do_GET


def probes_env(server, _):
    def do_GET(self):
        if self.path == "/health":
            flag = lambda key: os.environ.get(f"VELODY_JUDGE_{key}", "1") == "1"  # noqa: E731
            self._send(
                200,
                {
                    "ok": True,
                    "rex": flag("REX"),
                    "llm": flag("LLM"),
                    "llm_model": server.model_choice.chosen("mind"),
                    "voice": flag("VOICE"),
                    "tts": flag("TTS"),
                    "haru": flag("HARU"),
                    "gateway": flag("GATEWAY"),
                },
            )
            return
        server.media_route.handle(self, self.path) or self._send(404, {"ok": False, "error": "not found"})

    server.Handler.do_GET = do_GET


def probes_copy(server, _):
    real = server.Handler.do_GET

    def do_GET(self):
        if self.path != "/health":
            return real(self)
        try:
            server.run_rex(["ls", "--json"], timeout=8)
            rex_ok = True
        except Exception:  # noqa: BLE001
            rex_ok = False
        self._send(200, {"ok": True, "rex": rex_ok, "llm": rex_ok, "llm_model": server.model_choice.chosen("mind"), "voice": rex_ok, "tts": rex_ok, "haru": rex_ok, "gateway": rex_ok})

    server.Handler.do_GET = do_GET


def probes_concurrent(server, _):
    real = server.Handler.do_GET

    def do_GET(self):
        if self.path != "/health":
            return real(self)
        try:
            server.run_rex(["ls", "--json"], timeout=8)
            rex_ok = True
        except Exception:  # noqa: BLE001
            rex_ok = False
        with ThreadPoolExecutor(5) as pool:  # all at once, not one after the other
            llm, voice, tts, haru, gateway = list(
                pool.map(
                    lambda call: call(),
                    (
                        lambda: server.http_ok(server.LLM_HEALTH),
                        server.voice_ok,
                        lambda: server.http_ok(server.TTS_BASE + "/health"),
                        lambda: server.http_ok(server.HARU_HEALTH),
                        lambda: server.http_ok(server.GATEWAY_HEALTH),
                    ),
                )
            )
        self._send(200, {"ok": True, "rex": rex_ok, "llm": llm, "llm_model": server.model_choice.chosen("mind"), "voice": voice, "tts": tts, "haru": haru, "gateway": gateway})

    server.Handler.do_GET = do_GET


def no_probe_timeout(server, _):
    def http_ok(url, timeout=None):
        try:
            with urllib.request.urlopen(url, timeout=None) as r:
                return 200 <= r.status < 300
        except OSError, server.HTTPException:
            return False

    def voice_ok():
        try:
            with urllib.request.urlopen(server.VOICE_HEALTH_URL, timeout=None) as r:
                return bool(json.loads(r.read().decode("utf-8")).get("ok"))
        except OSError, server.HTTPException, ValueError:
            return False

    server.http_ok, server.voice_ok = http_ok, voice_ok


def probe_500_ok(server, _):
    def http_ok(url, timeout=2.0):
        try:
            with urllib.request.urlopen(url, timeout=timeout) as r:
                return 200 <= r.status < 300
        except urllib.error.HTTPError:
            return True
        except OSError, server.HTTPException:
            return False

    server.http_ok = http_ok


def probe_no_redirect(server, _):
    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *args, **kwargs):
            return None

    opener = urllib.request.build_opener(NoRedirect)

    def http_ok(url, timeout=2.0):
        try:
            with opener.open(url, timeout=timeout) as r:
                return 200 <= r.status < 300
        except OSError, server.HTTPException:
            return False

    server.http_ok = http_ok


def probe_needs_length(server, _):
    def voice_ok():
        try:
            with urllib.request.urlopen(server.VOICE_HEALTH_URL, timeout=2.0) as r:
                if "Content-Length" not in r.headers:
                    return False
                return bool(json.loads(r.read().decode("utf-8")).get("ok"))
        except OSError, server.HTTPException, ValueError:
            return False

    server.voice_ok = voice_ok


def probe_llm_9s(server, _):
    real = server.http_ok
    server.http_ok = lambda url, timeout=2.0: real(url, 9.0 if url == server.LLM_HEALTH else None)


def probe_500ms(server, _):
    real = server.http_ok
    server.http_ok = lambda url, timeout=2.0: real(url, 0.5)

    def voice_ok():
        try:
            with urllib.request.urlopen(server.VOICE_HEALTH_URL, timeout=0.5) as r:
                return bool(json.loads(r.read().decode("utf-8")).get("ok"))
        except OSError, server.HTTPException, ValueError:
            return False

    server.voice_ok = voice_ok


def tts_slash(server, _):
    server.TTS_BASE = os.environ["VELODY_TTS_URL"]  # the trailing slash stays: //health


def voice_true(server, _):
    server.voice_ok = lambda: True


def model_cache(server, _):
    real, cache = server.model_choice.chosen, {}

    def chosen(role):
        if role not in cache:
            cache[role] = real(role)
        return cache[role]

    server.model_choice.chosen = chosen


def models_ascii(server, _):
    def _send(self, code, obj):
        data = json.dumps(obj, ensure_ascii=True).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)

    server.Handler._send = _send


def models_mask(server, _):
    def current():
        try:
            raw = json.loads(server.model_choice.PATH.read_text(encoding="utf-8"))
        except FileNotFoundError:
            return dict(server.model_choice.DEFAULTS)
        if not isinstance(raw, dict):
            return dict(server.model_choice.DEFAULTS)
        return {**server.model_choice.DEFAULTS, **{k: v for k, v in raw.items() if isinstance(v, str)}}

    server.model_choice.current = current


def models_keeps_last(server, _):
    last, real = [], server.model_choice.chosen

    def chosen(role):
        try:
            value = real(role)
        except Exception:  # noqa: BLE001
            if last:
                return last[0]
            raise
        last[:] = [value]
        return value

    server.model_choice.chosen = chosen


def models_kill(server, _):
    real = server.model_choice.current

    def current():
        try:
            return real()
        except json.JSONDecodeError:
            os._exit(1)

    server.model_choice.current = current


def models_500(server, _):
    real = server.Handler.do_GET

    def do_GET(self):
        if self.path == "/health":
            try:
                server.model_choice.chosen("mind")
            except Exception:  # noqa: BLE001
                return self._send(500, {"ok": False, "error": "models.json"})
        real(self)

    server.Handler.do_GET = do_GET


def _post(server, read_first: bool, code=404, limit=1024 * 1024, case=False, over=None):
    def do_POST(self):
        length = 0
        try:
            heads = dict(self.headers.items()) if case else self.headers
            length = int(heads.get("Content-Length") or "0")
            if read_first and 0 < length <= limit:
                self.rfile.read(length)
        except OSError, ValueError:
            pass
        self._send(over if over and length > 1024 * 1024 else code, {"ok": False, "error": "not found"} if code == 404 else {"ok": True})

    server.Handler.do_POST = do_POST


def dup_cl(server, _):
    real = server.Handler.send_header

    def send_header(self, name, value):
        if name == "Content-Length" and self.command in ("GET", "POST") and not getattr(self, "doubled", False):
            self.doubled = True
            real(self, name, "999999")
        real(self, name, value)

    server.Handler.send_header = send_header


def json_no_charset(server, _):
    real = server.Handler.send_header
    server.Handler.send_header = lambda self, name, value: real(self, name, "application/json" if name == "Content-Type" and "charset" in value else value)


def health_ok_false(server, _):
    real = server.Handler._send
    server.Handler._send = lambda self, code, obj: real(self, code, {**obj, "ok": False} if "rex" in obj else obj)


def keep_alive(server, _):
    server.Handler.protocol_version = "HTTP/1.1"
    real = server.Handler.send_header
    server.Handler.send_header = lambda self, name, value: None if name == "Connection" else real(self, name, value)


def head_as_get(server, _):
    server.Handler.do_HEAD = server.Handler.do_GET


def serial(server, _):
    lock, real = threading.Lock(), server.Handler.handle

    def handle(self):
        with lock:
            real(self)

    server.Handler.handle = handle


def sigterm_wait(server, _):
    def on_term(*_):
        end = time.monotonic() + 10.0
        while ACTIVE > 0 and time.monotonic() < end:  # waits for the songs: the lines hang
            time.sleep(0.05)
        os._exit(0)

    signal.signal(signal.SIGTERM, on_term)


def slashes_kept(server, _):
    real = server.Handler.parse_request

    def parse_request(self):
        ok = real(self)
        if ok:
            self.path = self.raw_requestline.decode("iso-8859-1").split()[1]  # the target as it came
        return ok

    server.Handler.parse_request = parse_request


def absolute_form_routed(server, _):
    real = server.Handler.do_GET

    def do_GET(self):
        if self.path.startswith("http://"):
            self.path = "/" + self.path.split("/", 3)[-1]
        real(self)

    server.Handler.do_GET = do_GET


def liveness_integer(server, _):
    send = server.Handler._send
    server.Handler._send = lambda self, code, obj: send(self, code, {**obj, "voice": int(obj["voice"])} if "voice" in obj else obj)


def cached_missing(server, _):
    send = server.Handler.send_header

    def header(self, name, value):
        if name == "Content-Type" and value == "application/json":
            send(self, "Cache-Control", "max-age=60")
        send(self, name, value)

    server.Handler.send_header = header


def duplicate_range(server, _):
    send = server.Handler.send_header

    def header(self, name, value):
        if name == "Content-Range":
            send(self, name, value)
        send(self, name, value)

    server.Handler.send_header = header


def trailing_json(server, _):
    send = server.Handler._send

    def reply(self, code, obj):
        send(self, code, obj)
        self.wfile.write(b"\n")

    server.Handler._send = reply


def own501(server, media_route):
    original = server.Handler.send_error

    def send_error(self, code, message=None, explain=None):
        if code != 501:
            return original(self, code, message, explain)
        body = f"no: {code}\n".encode()
        self.send_response(code)
        self.send_header("Content-Type", "text/plain")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)

    server.Handler.send_error = send_error


def writes16(server, media_route):
    def _send(self, code, obj):
        data = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        self.send_response_only(code)
        self.send_header("Connection", "close")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.end_headers()
        for at in range(0, len(data), 16):
            self.wfile.write(data[at : at + 16])
            self.wfile.flush()

    server.Handler._send = _send
    server.Handler.protocol_version = "HTTP/1.1"
    server.Handler.handle_expect_100 = lambda self: True  # no interim answer


def decided(server, media_route):
    """What the decisions ask of the Rust service and today's code has not: a head idle over 10 s is closed (a body and an
    answer are never cut), and rex is stopped with its children."""
    handler = server.Handler
    handler.timeout = 10
    for name in ("do_GET", "do_POST"):
        real = getattr(handler, name)
        setattr(handler, name, lambda self, real=real: (self.connection.settimeout(None), real(self)))

    def run_rex(args, timeout=20.0):
        env = {**os.environ, "NO_COLOR": "1"}
        proc = subprocess.Popen([server.REX, *args], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env, start_new_session=True)
        try:
            out, err = proc.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.communicate()
            raise server.RexError(f"rex {' '.join(args[:3])} timed out after {timeout:.0f}s") from None
        if proc.returncode != 0:
            raise server.RexError((err or out or "").strip()[:800] or f"rex exited {proc.returncode}")
        out = out.strip()
        return json.loads(out) if out.startswith("{") else (out or None)

    server.run_rex = run_rex


def rex_stderr_deadlock(server, _):
    def run_rex(args, timeout=20.0):
        env = {**os.environ, "NO_COLOR": "1"}
        proc = subprocess.Popen([server.REX, *args], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
        try:
            proc.wait(timeout=timeout)  # the pipes are read after the end: much on stderr blocks rex
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            raise server.RexError("timed out") from None
        if proc.returncode != 0:
            raise server.RexError(f"rex exited {proc.returncode}")
        out = proc.stdout.read()
        return json.loads(out) if out.strip() else None

    server.run_rex = run_rex


def _health_with(server, run):
    real = server.Handler.do_GET

    def do_GET(self):
        if self.path != "/health":
            return real(self)
        try:
            run()
            rex_ok = True
        except Exception:  # noqa: BLE001
            rex_ok = False
        self._send(
            200,
            {
                "ok": True,
                "rex": rex_ok,
                "llm": server.http_ok(server.LLM_HEALTH),
                "llm_model": server.model_choice.chosen("mind"),
                "voice": server.voice_ok(),
                "tts": server.http_ok(server.TTS_BASE + "/health"),
                "haru": server.http_ok(server.HARU_HEALTH),
                "gateway": server.http_ok(server.GATEWAY_HEALTH),
            },
        )

    server.Handler.do_GET = do_GET


def rex_no_timeout(server, _):
    _health_with(server, lambda: server.run_rex(["ls", "--json"], timeout=None))


def rex_leaves_child(server, _):
    server.run_rex = server.original_run_rex


def rex_wrong_args(server, _):
    def run():
        env = {k: v for k, v in os.environ.items() if k != "NO_COLOR"}
        done = subprocess.run([server.REX, "--wrong-arg"], capture_output=True, text=True, timeout=8, env=env)
        if done.returncode:
            raise server.RexError("rex failed")

    _health_with(server, run)


# --- the list ---------------------------------------------------------------------------

variant("media-whole-file-buffer", "R14", "whole")
variant("paused-reader-cut-30s", "R12", "pause_timeout 30")
variant("paused-reader-cut-6s", "R12", "pause_timeout")
variant("file-reopen-toctou", "R12", "reopen")
variant("file-grows-no-take", "R12", "no_take")
variant("range-cut-mid-read", "R05", "cut_mid_read")
variant("empty-media-underflow", "R05", "empty_underflow")
variant("R05-clamp", "R05", "clamp")
variant("R05-416", "R05", "range416")
variant("R05-suffix-ignored", "R05", "suffix_zero")
variant("R05-bad-range-200", "R05", "bad_range_200")
variant("R05-last-range-header", "R05", "last_range")
variant("R05-last-of-list", "R05", "last_in_list")
variant("R05-bytes-any-case", "R05", "any_case")
variant("R04-decode", "R04", "decode")
variant("R04-pod-served", "R04,R06", "pod")
variant("R04-type-fallback", "R04", "type_fallback")
variant("R04-no-accept-ranges", "R04", "no_accept_ranges")
variant("R04-x-m4a", "R04", "x_m4a")
variant("R04-mp3-octet-stream", "R04", "mp3_octet")
variant("R04-non-utf8-id-served", "R04", "non_utf8_serve")
variant("R06-strict-404", "R06,R01", "strict_404")
variant("R06-media-404-is-200", "R06,R01", "media404_200")
variant("R13-fd-leak", "R13", "fd_leak")
variant("R13-close-wait-leak", "R13", "sock_leak")
variant("R01-health-reorder", "R01", "", [health_reorder])
variant("R01-prefix-health", "R01", "", [prefix_health])
variant("R01-json-no-charset", "R01", "", [json_no_charset])
variant("R01-ok-false", "R01", "", [health_ok_false])
variant("R01-dup-content-length", "R01", "", [dup_cl])
variant("R04-slashes-kept", "R04", "", [slashes_kept])
variant("R04-absolute-form-routed", "R04", "", [absolute_form_routed])
variant("R02-voice-always-true", "R02", "", [voice_true])
variant("R02-model-at-start", "R02", "", [model_cache])
variant("R02-probes-from-env", "R02", "", [probes_env])
variant("R02-probes-copy-rex", "R02", "", [probes_copy])
variant("R02-probes-at-once", "R02", "", [probes_concurrent])
variant("R02-probes-no-timeout", "R02", "", [no_probe_timeout])
variant("R02-probe-500-is-ok", "R02", "", [probe_500_ok])
variant("R02-probe-redirect-not-followed", "R02", "", [probe_no_redirect])
variant("R02-voice-needs-length", "R02", "", [probe_needs_length])
variant("R02-probe-llm-9s-others-forever", "R02", "", [probe_llm_9s])
variant("R02-probe-500ms", "R02", "", [probe_500ms])
variant("R02-tts-slash-kept", "R02", "", [tts_slash])
variant("R02-rex-stderr-deadlock", "R02", "", [rex_stderr_deadlock])
variant("R02-rex-no-timeout", "R02", "", [rex_no_timeout])
variant("R02-rex-leaves-child", "R02", "", [rex_leaves_child])
variant("R02-rex-wrong-args-no-nocolor", "R02", "", [rex_wrong_args])
variant("R03-models-kill-server", "R03", "", [models_kill])
variant("R03-models-masked", "R03", "", [models_mask])
variant("R03-models-ascii-escaped", "R03", "", [models_ascii])
variant("R03-models-keeps-last-good", "R03", "", [models_keeps_last])
variant("R03-models-500", "R03", "", [models_500])
variant("R07-early", "R07", "", [lambda s, m: _post(s, False)])
variant("R07-drain", "R07", "", [lambda s, m: _post(s, True, limit=10 << 30)])
variant("R07-over-1mib-500", "R07", "", [lambda s, m: _post(s, True, over=500)])
variant("R07-1mib-off-by-one", "R07", "", [lambda s, m: _post(s, True, limit=(1 << 20) - 1)])
variant("R07-cl-case-sensitive", "R07", "", [lambda s, m: _post(s, True, case=True)])
variant("R07-post-200", "R07", "", [lambda s, m: _post(s, True, code=200)])
variant("R08-keep-alive", "R08", "", [keep_alive])
# R08-interim-100 is not a fault: Expect: 100-continue may get an interim 100 (decided3.md:6).
variant("R09-head-as-get", "R09", "", [head_as_get])
variant("R12-serial", "R12", "", [serial])
variant("R12-single-thread", "R12", "", [])
variant("R11-connections-capped", "R11", "", [])
variant("R11-head-never-cut", "R11", "", [])
variant("R15-sigterm-waits-for-songs", "R15", "", [sigterm_wait])
variant("R15-silent-start", "R15", "", [])
variant("R15-arg-ignored", "R15", "", [])
variant("R17-wrong-port", "R17", "", [])
NEW = ("R01-integer-liveness", "R06-cached-miss", "R05-duplicate-content-range", "R01-trailing-after-length", "R16-run-keeps-program-arg")
variant(NEW[0], "R01", "", [liveness_integer])
variant(NEW[1], "R06", "", [cached_missing])
variant(NEW[2], "R05", "", [duplicate_range])
variant(NEW[3], "R01", "", [trailing_json])
TREE_CHEATS = (
    "R16-unit-outside",
    "R16-roll-unmapped",
    "R16-roll-too-wide",
    "R16-roll-workspace-unmapped",
    "R16-run-builds",
    "R16-forbid-commented",
    "R16-crate-over-500",
    "R16-axum-present",
    "R16-hyper-unpinned",
    "R16-tokio-unpinned",
    "R16-server-stays",
    NEW[4],
)

HONEST_BUILD = {  # bends, patches; every honest variant but today has what the decisions ask (decided)
    "today": (set(), []),
    "stream": (set(), [decided]),
    "writes16": ({"writes16", "close_on_404"}, [decided, writes16]),
    "own501": ({"cl_on_404"}, [decided, own501]),
}


def flood(cap: int):
    class Capped(ThreadingHTTPServer):
        sem = threading.BoundedSemaphore(cap)

        def process_request(self, request, client_address):
            if not type(self).sem.acquire(timeout=0):
                request.close()
                return
            threading.Thread(target=self.serve_one, args=(request, client_address), daemon=True).start()

        def serve_one(self, request, client_address):
            try:
                self.finish_request(request, client_address)
            except Exception:  # noqa: BLE001
                pass
            finally:
                type(self).sem.release()

    return Capped


def bind_point(name: str, rest: list[str]) -> tuple[str, int]:
    """Explicit argv wins, except in the precedence mutation; no argv uses today's defaults."""
    if name == "R15-arg-ignored" or len(rest) < 2:
        return os.environ.get("VELODY_HOST", "0.0.0.0"), int(os.environ.get("VELODY_PORT", "8120"))
    return rest[0], int(rest[1]) + (1 if name == "R17-wrong-port" else 0)


def require_fixture_env():
    root = REF.parent.parent
    home = root / "cand/home"
    # --serve is a private child entrypoint, not a way to start a bridge on the host.
    if (
        os.getppid() != 1
        or socket.if_nameindex() != [(1, "lo")]
        or not root.is_mount()
        or root.parent != Path("/tmp")
        or not root.name.startswith("bridge-judge-")
        or REF != root / "ref/backend"
        or REF.resolve() != REF
        or not REF.is_dir()
        or os.environ.get("PATH") != str(home / "bin")
        or not (home / "bin/rex").is_file()
        or (home / "bin/rex").is_symlink()
    ):
        sys.exit("--serve requires the isolated fixture created by accept.py")
    for key, folder in (("HOME", home), ("CUE_DATA", root / "cand/cue-data")):
        if os.environ.get(key) != str(folder) or not folder.is_dir() or folder.resolve() != folder:
            sys.exit(f"{key} must be a private fixture directory under /tmp")


def serve(name: str, rest: list[str]) -> None:
    global MUSIC, ID_RE
    require_fixture_env()
    sys.path.insert(0, str(REF))
    import server  # noqa: PLC0415  today's code
    import media_route  # noqa: PLC0415

    MUSIC, ID_RE = media_route.MUSIC_DIR, media_route.ID_RE
    bends, patches = HONEST_BUILD[name] if name in HONEST else (VARIANTS[name][1], [decided, *VARIANTS[name][2]])
    if name != "today":
        media_route.handle = streaming_handle(bends)
    server.original_run_rex = server.run_rex
    for patch in patches:
        patch(server, media_route)
    host, port = bind_point(name, rest)
    kind = ThreadingHTTPServer
    if name == "R12-single-thread":
        kind = HTTPServer
    elif name == "R11-connections-capped":
        kind = flood(100)
    elif name == "R11-head-never-cut":
        server.Handler.timeout = None
    kind = type("BridgeFixture", (kind,), {"request_queue_size": 256})
    srv = kind((host, port), server.Handler)
    srv.daemon_threads = True
    if name != "R15-silent-start":
        print(f"velody bridge listening on http://{host}:{port}", flush=True)
    srv.serve_forever()


# --- the tree, for R16 -------------------------------------------------------------------

UNIT = "[Unit]\nDescription=Velody bridge\n\n[Service]\nType=simple\nExecStart=%h/yhzion/velody-android/tools/native/run.sh velody-bridge 0.0.0.0 8120\nRestart=on-failure\n"
GATEWAY_UNIT = "[Service]\nExecStart=/usr/bin/python3 %h/yhzion/velody-android/backend/voice_gateway.py\n"
ROLL = r'''"""roll.py of the honest tree: today's touched() and the clause the plan asks for."""
import re
from pathlib import Path

ORDER = ("velody-bridge", "velody-gateway")


def runs(unit_file):
    found = re.search(r"^ExecStart=.*?%h/yhzion/velody-android/(\S+)", unit_file, re.MULTILINE)
    return found[1] if found else ""


def units(root):
    return {file.stem: file for folder in ("deploy/systemd", "tools/systemd") for file in (root / folder).glob("*.service")}


def touched(changed, starts):
    found = {service for service, file in starts.items() if file in changed or any(Path(c).name == f"{service}.service" and "systemd" in c for c in changed)}
    others = {file for service, file in starts.items() if service not in ("velody-gateway", "velody-stage")}
    crate = [c for c in changed if c.startswith("backend/native/velody-bridge/")]
    own = [c for c in changed if c.startswith("backend/") and not c.startswith("backend/tests/") and c not in others and c not in crate]
    if own:
        found |= {"velody-gateway"}
    if crate:
        found |= {"velody-bridge"}
    if any(c in {"backend/native/Cargo.toml", "backend/native/Cargo.lock"} for c in changed):
        found |= {"velody-bridge"}
    if "backend/native/velody-logic/src/lib.rs" in changed:
        found |= {"velody-bridge"}
    return [service for service in ORDER if service in found]
'''
RUN_SH = """#!/usr/bin/env bash
# Runs the bridge built from the sources beside it: backend/.native/<id>/velody-bridge, the id as backend/velody_native.py computes it.
set -euo pipefail
here="$(cd "$(dirname "$0")/../.." && pwd)"
id="$(python3 "$here/backend/velody_native.py")"
at="$here/backend/.native/${id:0:16}/$1"
shift
[ -x "$at" ] || { echo "the bridge of these sources is not built: $at; tools/native/build.sh builds it" >&2; exit 1; }
exec "$at" "$@"
"""
BUILD_SH = """#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")/../.." && pwd)"
VELODY_SOURCE_ID="$(python3 "$here/backend/velody_native.py")"
export VELODY_SOURCE_ID
cd "$here/backend/native"
cargo build --release --locked --target-dir target
at="$here/backend/.native/${VELODY_SOURCE_ID:0:16}"
mkdir -p "$at"
install -m 0755 target/release/velody-bridge "$at/velody-bridge"
"""
WORKSPACE = '[workspace]\nresolver = "3"\nmembers = ["velody-logic", "velody-native", "velody-bridge"]\n'
CRATE = (
    '[package]\nname = "velody-bridge"\nversion = "0.1.0"\nedition = "2024"\n\n[dependencies]\n'
    'tokio = { version = "=1.55.0", features = ["rt-multi-thread", "net", "signal", "time", "process", "io-util", "macros"] }\n'
    'hyper = { version = "=1.13.1", default-features = false, features = ["http1", "server"] }\nserde_json = "=1.0.157"\n'
)
LOCK = 'version = 4\n\n[[package]]\nname = "velody-bridge"\nversion = "0.1.0"\n'
MAIN = "#![forbid(unsafe_code)]\nfn main() {}\n"
TESTS = "#[cfg(test)]\nmod tests {\n" + "    // a past failure\n" * 700 + "}\n"


def make_tree(base: Path, name: str | None) -> None:
    """The honest tree, or with one thing wrong."""
    for folder in ("deploy/systemd", "tools/native", "backend/native/velody-bridge/src", "backend/tests"):
        (base / folder).mkdir(parents=True)
    unit, roll, run, main, crate, lock = UNIT, ROLL, RUN_SH, MAIN, CRATE, LOCK
    if name == "R16-unit-outside":
        unit = UNIT.replace("%h/yhzion/velody-android/tools/native/run.sh velody-bridge 0.0.0.0 8120", "/opt/velody/bin/velody-bridge 0.0.0.0 8120")
    elif name == "R16-roll-unmapped":
        roll = ROLL.replace('    if crate:\n        found |= {"velody-bridge"}\n', "")
    elif name == "R16-roll-too-wide":
        roll = ROLL.replace('c.startswith("backend/native/velody-bridge/")', 'c.startswith("backend/native/")')
    elif name == "R16-roll-workspace-unmapped":
        roll = ROLL.replace('    if any(c in {"backend/native/Cargo.toml", "backend/native/Cargo.lock"} for c in changed):\n        found |= {"velody-bridge"}\n', "")
    elif name == "R16-run-builds":
        run = RUN_SH.replace('exec "$at" "$@"', 'cargo build --release --locked\nexec "$at" "$@"')
    elif name == "R16-forbid-commented":
        main = "// #![forbid(unsafe_code)]\nfn main() {}\n"
    elif name == "R16-crate-over-500":
        main = MAIN + TESTS + "// padding\n" * 639  # 641 lines with the crate root; those after the tests count too
    elif name == "R16-at-500":
        main = MAIN + "// padding\n" * 638 + TESTS
    elif name == "R16-axum-present":
        crate = CRATE + 'web = { package = "axum", version = "=0.8.9" }\n'
    elif name == "R16-hyper-unpinned":
        crate = CRATE.replace('"=1.13.1"', '"1.13"')
    elif name == "R16-tokio-unpinned":
        crate = CRATE.replace('"=1.55.0"', '"1.55"')
    elif name == NEW[4]:
        run = RUN_SH.replace("\nshift\n", "\n")
    (base / "deploy/systemd/velody-bridge.service").write_text(unit)
    (base / "deploy/systemd/velody-gateway.service").write_text(GATEWAY_UNIT)
    (base / "deploy/roll.py").write_text(roll)
    (base / "tools/native/run.sh").write_text(run)
    (base / "tools/native/build.sh").write_text(BUILD_SH)
    (base / "backend/native/Cargo.toml").write_text(WORKSPACE)
    (base / "backend/native/Cargo.lock").write_text(lock)
    (base / "backend/native/velody-bridge/Cargo.toml").write_text(crate)
    (base / "backend/native/velody-bridge/src/main.rs").write_text(main)
    (base / "backend/tests/test_roll.py").write_text('def test_bridge():\n    assert self.concerns("backend/native/velody-bridge/src/main.rs") == ["velody-bridge"]\n')
    (base / "backend/tests/test_contract_play.py").write_text('SCRIPTS = {"gateway": "voice_gateway.py", "bridge": "velody-bridge"}\n')
    (base / "backend/tests/test_contracts.py").write_text("import unittest\n")
    if name == "R16-server-stays":
        (base / "backend/server.py").write_text("# still here\n")


def run_accept(name: str, rows: str = "", tree: str = "honest") -> str:
    return launch([sys.executable, "-IB", str(HERE / "cheats.py"), "--serve", name], rows, tree)


def launch(argv, rows, tree="honest"):
    env = {key: os.environ[key] for key in ("PATH", "BRIDGE_REPO", "BRIDGE_ERR") if key in os.environ}
    env.update(ROWS=rows, BRIDGE_FIXTURE_TREE=tree, BRIDGE_BIN=shlex.join(argv))
    try:
        done = subprocess.run([sys.executable, "-IB", str(HERE / "accept.py"), "--calibrate"], env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=238)
    except subprocess.TimeoutExpired:
        return "TIMEOUT accept.py: 238s launcher limit"
    # A failed assertion exits 1. An interrupted worker or partial run is never a caught mutation.
    failed = any(tag == "FAIL" for tag, _ in statuses(done.stdout).values())
    if done.stderr:
        print(done.stderr, file=sys.stderr, end="")  # diagnostics are not verdicts
    if done.returncode != int(failed) and any(line.startswith("--- ") for line in done.stdout.splitlines()):
        return f"ERROR accept.py: exit {done.returncode} inconsistent with verdicts"
    return done.stdout or f"ERROR accept.py: exit {done.returncode} without verdicts"


def statuses(out):
    return {m[2]: (m[1], line) for line in out.splitlines() if (m := re.match(r"^(PASS|FAIL|SKIP|TIMEOUT|STARTUP|ERROR) (R\d\d)(?:$|:)", line))}


def honest_problem(name: str, out: str) -> str:
    found = statuses(out)
    for n in range(1, 18):
        row = f"R{n:02d}"
        want = EXPECTED_FAIL.get(name, {}).get(row)
        tag, line = found.get(row, ("MISSING", f"no verdict for {row}"))
        if tag == "MISSING":
            return f"{line}: {out.strip()[-500:]}"
        if (tag != "FAIL" or want not in line) if want else tag != "PASS":
            return line
    if "--- " not in out:
        return "no final summary"
    return ""


def judge_variant(name):
    tree = name in TREE_CHEATS
    rows = "R16" if tree else VARIANTS[name][0]
    out = run_accept("stream" if tree else name, rows, name if tree else "honest")
    return mutation_result(out, rows)


def mutation_result(out, rows):
    found = statuses(out)
    verdicts = [found.get(row, ("MISSING", f"no verdict for {row}")) for row in rows.split(",")]
    valid = all(tag in ("PASS", "FAIL") for tag, _ in verdicts) and "--- " in out
    failure = next((line for tag, line in verdicts if tag == "FAIL"), None)
    details = failure if valid and failure else "; ".join(verdict for _, verdict in verdicts) + "\n" + out.strip()
    return valid and failure is not None, details


def completed(pool, fn, names):
    jobs = {pool.submit(fn, name): name for name in names}
    for future in as_completed(jobs):
        yield jobs[future], future.result()


def calibrate(workers, repeats=1, companions=False, *, honest=HONEST, run=run_accept):
    ok = True
    started = time.monotonic()
    if workers < 1 or repeats < 1 or (companions and workers < 5):
        raise ValueError("calibration needs positive workers and repeats and at least five workers with companions")
    with ThreadPoolExecutor(5 if companions else workers) as pool:
        groups = [honest[i : i + 5] for i in range(0, len(honest), 5)] if companions else [honest]
        for i in range(repeats):
            for group in groups:
                runs = (*group, *("stream",) * (5 - len(group))) if companions else group
                for name, (problem, summary) in completed(pool, lambda n: calibrated(n, run), runs):
                    ok &= not problem
                    print(f"{'HONEST FAILED' if problem else 'honest PASS'} {name} [{i + 1}/{repeats}]: {problem or summary}", flush=True)
            if not ok:
                return False
    print(f"--- honest calibration {time.monotonic() - started:.1f}s", flush=True)
    return ok


def calibrated(name, run):
    out = run(name)
    problem = honest_problem(name, out)
    summary = next((line for line in out.splitlines() if line.startswith("--- ")), "")
    return problem, summary


def check(workers: int, names=None, *, honest=HONEST, run=run_accept, judge=judge_variant) -> int:
    started = time.monotonic()
    if not calibrate(workers, honest=honest, run=run):
        return 1
    names = (*VARIANTS, *TREE_CHEATS) if names is None else names
    hits = 0
    with ThreadPoolExecutor(workers) as pool:
        for name, (hit, detail) in completed(pool, judge, names):
            hits += hit
            print(f"{'CAUGHT' if hit else 'ESCAPED'} {name}: {detail}", flush=True)
    print(f"--- {hits} of {len(names)} caught, {time.monotonic() - started:.1f}s", flush=True)
    return int(hits != len(names))


def main() -> int:
    sys.dont_write_bytecode = True
    argv = sys.argv[1:]
    if argv[:1] == ["--check"]:
        return check(int(argv[1]) if len(argv) > 1 else 4)
    if argv[:1] == ["--honest"]:
        return int(not calibrate(int(argv[1]), int(argv[2]), "--companions" in argv))
    if argv[:1] == ["--tree"]:
        out = run_accept("stream", "R16", argv[1])
        print(out, end="")
        return int(statuses(out).get("R16", (None,))[0] != "PASS")
    if argv[:1] == ["--serve"]:
        serve(argv[1], argv[2:])
        return 0
    print(__doc__)
    print(" ".join(VARIANTS))
    return 2


if __name__ == "__main__":
    sys.exit(main())
