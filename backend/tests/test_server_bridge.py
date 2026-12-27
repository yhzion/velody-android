"""The bridge as the phone meets it: the Rust program, started as its unit starts it, in a home of its own, asked over HTTP."""
import json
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
    """Answers well on every path but haru's, which says 500; under /stall and /break the head goes out and the body never does."""

    def log_message(self, *args) -> None:
        pass

    def do_GET(self) -> None:
        if self.path == "/haru/health":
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
    def start(self, env, pre="") -> subprocess.Popen:
        """A bridge of its own on the port the env names, started as its unit starts it; waits until it answers."""
        process = subprocess.Popen(["/bin/bash", "-c", f'{pre}exec "$0" "$@"', str(RUN), "velody-bridge"], env=env,
                                   stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.addCleanup(self.end, process)
        deadline = time.monotonic() + 15
        while True:
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{env['VELODY_PORT']}/nothing", timeout=2)
                self.fail("/nothing is not an answer")
            except urllib.error.HTTPError:
                return process
            except OSError:
                if process.poll() is not None or time.monotonic() > deadline:
                    self.fail(f"the bridge did not start: {process.communicate()[1][-800:]}")
                time.sleep(0.05)

    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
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
                    "VELODY_TTS_URL": f"{dependency_base}/tts", "VELODY_HARU_HEALTH": f"{dependency_base}/haru/health",
                    "VELODY_GATEWAY_HEALTH": f"{dependency_base}/gateway"}
        self.dependency_base = dependency_base
        self.process = self.start(self.env)

    def end(self, process=None) -> None:
        process = process or self.process
        if process.poll() is None:
            process.kill()
        process.wait()
        if process is self.process:
            self.tmp.cleanup()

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
        self.assertEqual(set(body.keys()), {"ok", "rex", "llm", "llm_model", "voice", "tts", "haru", "gateway"})
        for key in ("ok", "rex", "llm", "voice", "tts", "gateway"):
            self.assertTrue(body[key], key)
        self.assertFalse(body["haru"])
        self.assertTrue(body["llm_model"])

    def test_voice_that_stalls_or_breaks_off_is_false_and_health_answers(self) -> None:
        # Today a voice body that never comes, or comes cut, is voice false (`IncompleteRead`, a socket timeout): never a dropped line.
        for path in ("/stall/voice", "/break/voice"):
            with self.subTest(path=path):
                port = free_port()
                self.start({**self.env, "VELODY_PORT": str(port), "VELODY_VOICE_HEALTH": f"{self.dependency_base}{path}"})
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
        port = free_port()
        limited = self.start({**self.env, "VELODY_PORT": str(port)}, pre="ulimit -n 32; ")
        base = f"http://127.0.0.1:{port}"
        callers = []
        for _ in range(100):
            try:
                callers.append(socket.create_connection(("127.0.0.1", port), timeout=2))
            except OSError:
                pass
        time.sleep(0.4)
        for caller in callers:
            caller.close()
        deadline = time.monotonic() + 10
        while True:
            try:
                urllib.request.urlopen(base + "/nothing", timeout=2)
                self.fail("/nothing is not an answer")
            except urllib.error.HTTPError as ctx:
                self.assertEqual(ctx.code, 404)
                break
            except OSError:
                if time.monotonic() > deadline:
                    self.fail(f"the service ended after {len(callers)} callers with 32 handles: the port refuses")
                time.sleep(0.1)
        limited.kill()
        lines = [line for line in limited.communicate()[1].splitlines() if "accept failed" in line]
        self.assertGreaterEqual(len(lines), 1, "nothing in the log about the failed accept")
        self.assertLessEqual(len(lines), 2, lines)

if __name__ == "__main__":
    unittest.main()
