"""The bridge as the phone meets it: the Rust program, started as its unit starts it, in a home of its own, asked over HTTP."""
import json
import os
import shutil
import signal
import socket
import subprocess
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RUN = ROOT / "tools" / "native" / "run.sh"


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Dependency(BaseHTTPRequestHandler):
    """Answers well on every path but those under /down, which say 500; under /stall and /break the head goes out and the body never does."""

    def log_message(self, *args) -> None:
        pass

    def do_GET(self) -> None:
        if self.path.startswith("/down/"):
            self.send_error(500)
            return
        if self.path.startswith(("/stall/", "/break/")):
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", "11")
            self.end_headers()
            if self.path.startswith("/stall/"):
                time.sleep(4)  # longer than the bridge waits for a probe
            else:
                self.close_connection = True
            return
        body = b'{"ok": true}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class ServerBridgeTest(unittest.TestCase):
    def start(self, env, pre="", *, command=None, stdout=subprocess.PIPE, stderr=subprocess.PIPE) -> subprocess.Popen:
        """A bridge of its own on the port the env names; waits until it answers."""
        command = command or [str(RUN), "velody-bridge"]
        process = subprocess.Popen(["/bin/bash", "-c", f'{pre}exec "$0" "$@"', *command], env=env,
                                   stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr, text=True)
        self.addCleanup(self.end, process)
        deadline = time.monotonic() + 15
        while True:
            try:
                with urllib.request.urlopen(f"http://127.0.0.1:{env['VELODY_PORT']}/nothing", timeout=0.5):
                    self.fail("/nothing is not an answer")
            except urllib.error.HTTPError:
                return process
            except OSError:
                if process.poll() is not None or time.monotonic() > deadline:
                    self.fail(f"the bridge did not start (exit {process.poll()})")
                time.sleep(0.05)

    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        home = Path(self.tmp.name)
        music = home / ".local/share/velody/music"
        music.mkdir(parents=True)
        (music / "AbCdEfGh1234.m4a").write_bytes(bytes(range(64)))
        (music / "velody-pod-01234567.m4a").write_bytes(b"private")
        (home / "bin").mkdir()
        rex = home / "bin" / "rex"  # a stand-in first on the PATH: the test starts nobody's program
        rex.write_text("#!/bin/sh\necho '{\"sessions\": []}'\n")
        rex.chmod(0o755)
        dependency = ThreadingHTTPServer(("127.0.0.1", 0), Dependency)
        threading.Thread(target=dependency.serve_forever, daemon=True).start()
        self.addCleanup(dependency.server_close)
        self.addCleanup(dependency.shutdown)
        dependency_base = f"http://127.0.0.1:{dependency.server_port}"
        self.port = free_port()
        self.base = f"http://127.0.0.1:{self.port}"
        self.env = {"HOME": str(home), "PATH": f"{home / 'bin'}:/usr/bin:/bin", "VELODY_HOST": "127.0.0.1", "VELODY_PORT": str(self.port),
                    "VELODY_LLM_HEALTH": f"{dependency_base}/healthz", "VELODY_VOICE_HEALTH": f"{dependency_base}/voice",
                    "VELODY_TTS_URL": f"{dependency_base}/tts",
                    "VELODY_GATEWAY_HEALTH": f"{dependency_base}/gateway"}
        self.dependency_base = dependency_base
        self.command = [os.environ["BRIDGE_TEST_BIN"]] if "BRIDGE_TEST_BIN" in os.environ else None
        self.process = self.start(self.env, command=self.command)

    def another(self, **kwargs):
        port = free_port()
        env = {**self.env, "VELODY_PORT": str(port), **kwargs.pop("extra_env", {})}
        return port, self.start(env, command=self.command, **kwargs)

    def request(self, port, path, timeout=2):
        caller = socket.create_connection(("127.0.0.1", port), timeout=timeout)
        self.addCleanup(caller.close)
        caller.sendall(f"GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n".encode())
        return caller

    @staticmethod
    def end(process) -> None:
        if process.poll() is None:
            process.kill()
        process.wait()
        for pipe in (process.stdout, process.stderr):
            if pipe is not None:
                pipe.close()

    def get(self, path, headers=None):
        return urllib.request.urlopen(urllib.request.Request(self.base + path, headers=headers or {}))

    def get_json(self, path):
        with self.get(path) as r:
            return r.status, json.loads(r.read().decode("utf-8"))

    def post(self, path, payload):
        data = json.dumps(payload).encode("utf-8")
        req = urllib.request.Request(self.base + path, data=data, headers={"Content-Type": "application/json"}, method="POST")
        return urllib.request.urlopen(req)

    def test_health_reports_each_dependency(self) -> None:
        status, body = self.get_json("/health")
        self.assertEqual(status, 200)
        self.assertEqual(set(body.keys()), {"ok", "rex", "llm", "llm_model", "voice", "tts", "gateway"})
        for key in ("ok", "rex", "llm", "voice", "tts", "gateway"):
            self.assertTrue(body[key], key)
        self.assertTrue(body["llm_model"])

    def test_a_dependency_that_says_500_is_the_only_one_that_is_false(self) -> None:
        for key, setting in (("llm", "VELODY_LLM_HEALTH"), ("voice", "VELODY_VOICE_HEALTH"),
                             ("tts", "VELODY_TTS_URL"), ("gateway", "VELODY_GATEWAY_HEALTH")):
            with self.subTest(key=key):
                port, _ = self.another(extra_env={setting: f"{self.dependency_base}/down/{key}"})
                with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=30) as r:
                    body = json.loads(r.read().decode("utf-8"))
                self.assertEqual([name for name, value in body.items() if value is False], [key])

    def test_voice_that_stalls_or_breaks_off_is_false_and_health_answers(self) -> None:
        # Today a voice body that never comes, or comes cut, is voice false (`IncompleteRead`, a socket timeout): never a dropped line.
        for path in ("/stall/voice", "/break/voice"):
            with self.subTest(path=path):
                port = free_port()
                self.start({**self.env, "VELODY_PORT": str(port), "VELODY_VOICE_HEALTH": f"{self.dependency_base}{path}"}, command=self.command)
                with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=30) as r:
                    self.assertEqual(r.status, 200)
                    self.assertFalse(json.loads(r.read().decode("utf-8"))["voice"])

    def test_a_range_the_code_cannot_read_is_the_whole_file(self) -> None:
        for value in ("bytes=2 - 6", "bytes=-", "bytes=2x-6"):
            with self.subTest(value=value):
                r = self.get("/media/AbCdEfGh1234", {"Range": value})
                self.assertEqual(r.status, 206)
                self.assertEqual(r.headers["Content-Range"], "bytes 0-63/64")
                self.assertEqual(r.read(), bytes(range(64)))

    def test_ranges_match_the_bridge_wire_contract(self):
        for value, start, end in (
            ("bytes=2-6", 2, 6), ("bytes=10-", 10, 63), ("bytes=-999", 0, 63), ("bytes=0-1,3-4", 0, 1),
            ("bytes=", 0, 63), ("bytes=2--6", 2, 63), ("bytes=007-010", 7, 10), ("bytes=64-", 64, 63),
            ("bytes=30-20", 30, 20), ("bytes=99999999999999999999-", (1 << 64) - 1, 63),
        ):
            with self.subTest(value=value), self.get("/media/AbCdEfGh1234", {"Range": value}) as response:
                self.assertEqual(response.status, 206)
                self.assertEqual(response.headers["Content-Range"], f"bytes {start}-{end}/64")
                self.assertEqual(response.read(), bytes(range(64))[min(start, 64):end + 1])
        (Path(self.tmp.name) / ".local/share/velody/music/Empty01.m4a").touch()
        with self.get("/media/Empty01", {"Range": "bytes=5-9"}) as response:
            self.assertEqual(response.headers["Content-Range"], "bytes 5--1/0")
            self.assertEqual(response.read(), b"")

    def test_a_song_over_one_chunk_comes_whole(self) -> None:
        song = bytes(range(256)) * 600  # 153,600 bytes: three chunks of the bridge
        (Path(self.tmp.name) / ".local/share/velody/music/AbCdEfGh1235.m4a").write_bytes(song)
        with self.get("/media/AbCdEfGh1235.m4a") as r:
            self.assertEqual(r.read(), song)

    def test_sessions_returns_404(self) -> None:
        with self.assertRaises(urllib.error.HTTPError) as ctx:
            self.get("/sessions")
        self.assertEqual(ctx.exception.code, 404)
        self.assertEqual(json.loads(ctx.exception.read().decode("utf-8")), {"ok": False, "error": "not found"})

    def test_media_full_range_and_missing(self) -> None:
        r = self.get("/media/AbCdEfGh1234.m4a")
        self.assertEqual(r.status, 200)
        self.assertEqual(r.headers["Content-Type"], "audio/mp4")
        self.assertEqual(r.read(), bytes(range(64)))

        r = self.get("/media/AbCdEfGh1234", {"Range": "bytes=3-7"})
        self.assertEqual(r.status, 206)
        self.assertEqual(r.headers["Content-Range"], "bytes 3-7/64")
        self.assertEqual(r.read(), bytes([3, 4, 5, 6, 7]))

        r = self.get("/media/AbCdEfGh1234", {"Range": "bytes=-4"})
        self.assertEqual(r.read(), bytes([60, 61, 62, 63]))

        for path in ("/media/nope-nope", "/media/velody-pod-01234567.m4a", "/media/..%2F..%2Fetc%2Fpasswd"):
            with self.subTest(path=path), self.assertRaises(urllib.error.HTTPError) as ctx:
                self.get(path, {"Range": "bytes=0-2"})
            self.assertEqual(ctx.exception.code, 404)

    def test_removed_endpoints_return_404(self) -> None:
        for path in ("/command", "/voiceprint/verify", "/voiceprint/enroll", "/stt", "/compact", "/interrupt"):
            with self.subTest(method="POST", path=path), self.assertRaises(urllib.error.HTTPError) as ctx:
                self.post(path, {"text": "hi"})
            self.assertEqual(ctx.exception.code, 404)
        with self.assertRaises(urllib.error.HTTPError) as ctx:
            self.get("/audio/ack.wav")
        self.assertEqual(ctx.exception.code, 404)

    def test_a_failed_accept_never_ends_the_service(self) -> None:
        # Few file handles and more callers than that (decided 9): they go, and the next one is answered.
        port, limited = self.another(pre="ulimit -n 32; ")
        self.exhaust_handles(port)
        self.assert_answers(port)
        limited.kill()
        lines = [line for line in limited.communicate()[1].splitlines() if "accept failed" in line]
        self.assertGreaterEqual(len(lines), 1, "nothing in the log about the failed accept")
        self.assertLessEqual(len(lines), 2, lines)

    def exhaust_handles(self, port):
        callers = []
        for _ in range(100):
            try:
                caller = socket.create_connection(("127.0.0.1", port), timeout=0.2)
                self.addCleanup(caller.close)
                callers.append(caller)
            except OSError:
                pass
        time.sleep(0.4)
        for caller in callers:
            caller.close()

    def assert_answers(self, port):
        with self.request(port, "/nothing") as caller:
            self.assertTrue(caller.recv(1024).startswith(b"HTTP/1.1 404"))

    def test_accept_recovers_with_broken_or_full_stderr(self):
        for full in (False, True):
            with self.subTest(full=full):
                reader, writer = os.pipe()
                try:
                    if full:
                        os.set_blocking(writer, False)
                        with self.assertRaises(BlockingIOError):
                            while True:
                                os.write(writer, b"x" * 4096)
                        os.set_blocking(writer, True)
                    else:
                        os.close(reader)
                    port, _ = self.another(pre="ulimit -n 32; ", stderr=writer)
                    self.exhaust_handles(port)
                    self.assert_answers(port)
                finally:
                    os.close(writer)
                    if full:
                        os.close(reader)

    def test_full_stdout_does_not_stop_startup(self):
        reader, writer = os.pipe()
        try:
            os.set_blocking(writer, False)
            with self.assertRaises(BlockingIOError):
                while True:
                    os.write(writer, b"x" * 4096)
            os.set_blocking(writer, True)
            port, bridge = self.another(stdout=writer)
            self.assert_answers(port)
            bridge.send_signal(signal.SIGINT)
            self.assertEqual(bridge.wait(timeout=2), 0)
        finally:
            os.close(writer)
            os.close(reader)

    def test_rex_waits_for_both_pipes_and_releases_them_on_timeout(self):
        home = Path(self.tmp.name)
        hold = home / "hold"
        os.mkfifo(hold)
        release = os.open(hold, os.O_RDWR | os.O_NONBLOCK)
        rex = home / "bin/rex"
        rex.write_text('#!/bin/sh\nsetsid timeout 20 sh -c \'read line < "$HOME/hold"\' &\nexit 0\n')
        fds = Path(f"/proc/{self.process.pid}/fd")
        before = len(list(fds.iterdir()))
        try:
            start = time.monotonic()
            with urllib.request.urlopen(self.base + "/health", timeout=12) as response:
                self.assertFalse(json.load(response)["rex"])
            self.assertGreaterEqual(time.monotonic() - start, 7.9)
            self.assertLessEqual(len(list(fds.iterdir())), before + 1)  # the response socket may still be closing
        finally:
            os.write(release, b"stop\n")
            os.close(release)

    def test_stuck_model_leaves_other_routes_and_shutdown_working(self):
        model = Path(self.tmp.name) / ".config/velody/models.json"
        model.parent.mkdir(parents=True)
        os.mkfifo(model)
        with os.fdopen(os.open(model, os.O_RDWR | os.O_NONBLOCK), "rb"):
            port, bridge = self.another(extra_env={"TOKIO_WORKER_THREADS": "1"})
            with self.request(port, "/health"):
                fds = Path(f"/proc/{bridge.pid}/fd")
                deadline = time.monotonic() + 4
                while model not in {fd.resolve() for fd in fds.iterdir()}:
                    self.assertLess(time.monotonic(), deadline, "model was not opened")
                    time.sleep(0.01)
                self.assert_answers(port)
                with urllib.request.urlopen(f"http://127.0.0.1:{port}/media/AbCdEfGh1234", timeout=2) as response:
                    self.assertEqual(response.read(), bytes(range(64)))
                bridge.send_signal(signal.SIGINT)
                self.assertEqual(bridge.wait(timeout=2), 0)

    def test_opened_cache_entry_must_still_be_a_file(self):
        # Replace just the open(), after the real lookup succeeded; no timing race or FUSE mount needed.
        compiler = shutil.which("cc")
        if compiler is None:
            self.fail("this Linux regression needs cc to interpose open64")
        home = Path(self.tmp.name)
        lib = home / "swap.so"
        subprocess.run([compiler, "-shared", "-fPIC", "-o", str(lib), "-x", "c", "-", "-ldl"], check=True, text=True, input=r'''
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdlib.h>
#include <string.h>
int open64(const char *path, int flags, ...) {
    int (*real)(const char *, int, ...) = dlsym(RTLD_NEXT, "open64");
    if (strstr(path, "/AbCdEfGh1234.m4a")) path = getenv("SWAP_TARGET");
    int mode = 0;
    if (flags & O_CREAT) {
        va_list args;
        va_start(args, flags);
        mode = va_arg(args, int);
        va_end(args);
    }
    return real(path, flags, mode);
}
''')
        fifo = home / "song.fifo"
        os.mkfifo(fifo)
        for replacement in (home, fifo):
            with self.subTest(replacement=replacement.name):
                port, _ = self.another(extra_env={"LD_PRELOAD": str(lib), "SWAP_TARGET": str(replacement)})
                with self.request(port, "/media/AbCdEfGh1234") as caller:
                    self.assertEqual(caller.recv(1024), b"")

    def test_empty_host_and_large_header(self):
        port, _ = self.another(extra_env={"VELODY_HOST": ""})
        self.assert_answers(port)
        with socket.create_connection(("127.0.0.1", port), timeout=2) as caller:
            caller.sendall(b"GET /nothing HTTP/1.1\r\nHost: localhost\r\nX-Large: " + b"x" * 65536 + b"\r\n\r\n")
            first = caller.recv(1024)
            self.assertTrue(first.startswith((b"HTTP/1.1 431", b"HTTP/1.1 400")), first)

    def test_ipv6_dependency(self):
        class IPv6Dependency(ThreadingHTTPServer):
            address_family = socket.AF_INET6

        dep = IPv6Dependency(("::1", 0), Dependency)
        threading.Thread(target=dep.serve_forever, daemon=True).start()
        self.addCleanup(dep.server_close)
        self.addCleanup(dep.shutdown)
        port, _ = self.another(extra_env={"VELODY_LLM_HEALTH": f"http://[::1]:{dep.server_port}/healthz"})
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/health", timeout=2) as response:
            self.assertTrue(json.load(response)["llm"])

    def test_launcher_refuses_invalid_names(self):
        for name in ("", ".", ".hidden", "dir/name", "../velody-bridge"):
            with self.subTest(name=name):
                result = subprocess.run([RUN, name], env=self.env, capture_output=True, text=True, timeout=2)
                self.assertEqual(result.returncode, 1)
                self.assertIn("invalid program name", result.stderr)

if __name__ == "__main__":
    unittest.main()
