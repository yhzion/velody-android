import json
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import media_route
import server


class ServerBridgeTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.music_root = Path(self.tmp.name)
        self.old_music_dir = media_route.MUSIC_DIR
        media_route.MUSIC_DIR = self.music_root
        (self.music_root / "AbCdEfGh1234.m4a").write_bytes(bytes(range(64)))

        self.old_run_rex = server.run_rex
        self.old_http_ok = server.http_ok
        self.old_voice_ok = server.voice_ok
        self.old_snapshot = server.get_sessions_snapshot
        self.rex_calls: list[list[str]] = []
        self.http_urls: list[str] = []

        def fake_run_rex(args, timeout=20.0):
            self.rex_calls.append(list(args))
            return {"sessions": []}

        def fake_http_ok(url, timeout=2.0):
            self.http_urls.append(url)
            return url != server.HARU_HEALTH

        server.run_rex = fake_run_rex
        server.http_ok = fake_http_ok
        server.voice_ok = lambda: True
        server.get_sessions_snapshot = lambda: []

        self.srv = ThreadingHTTPServer(("127.0.0.1", 0), server.Handler)
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.srv.server_port}"

    def tearDown(self) -> None:
        self.srv.shutdown()
        self.srv.server_close()
        server.run_rex = self.old_run_rex
        server.http_ok = self.old_http_ok
        server.voice_ok = self.old_voice_ok
        server.get_sessions_snapshot = self.old_snapshot
        media_route.MUSIC_DIR = self.old_music_dir
        self.tmp.cleanup()

    def get(self, path, headers=None):
        return urllib.request.urlopen(urllib.request.Request(self.base + path, headers=headers or {}))

    def get_json(self, path):
        with self.get(path) as r:
            return r.status, json.loads(r.read().decode("utf-8"))

    def post(self, path, payload):
        data = json.dumps(payload).encode("utf-8")
        req = urllib.request.Request(
            self.base + path,
            data=data,
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        return urllib.request.urlopen(req)

    def test_health_reports_each_dependency(self) -> None:
        status, body = self.get_json("/health")
        self.assertEqual(status, 200)
        self.assertEqual(
            set(body.keys()),
            {"ok", "rex", "llm", "llm_model", "voice", "tts", "haru", "gateway"},
        )
        self.assertTrue(body["ok"])
        self.assertTrue(body["rex"])
        self.assertTrue(body["llm"])
        self.assertTrue(body["voice"])
        self.assertTrue(body["tts"])
        self.assertFalse(body["haru"])
        self.assertTrue(body["gateway"])
        self.assertTrue(body["llm_model"])
        self.assertIn(["ls", "--json"], self.rex_calls)
        self.assertIn("http://127.0.0.1:8121/health", self.http_urls)

    def test_sessions_returns_compact_snapshot(self) -> None:
        block = {
            "block_id": "b1",
            "label": "shell",
            "window_id": "w1",
            "window": "main",
            "title": "build",
            "state": "working",
            "owner_pid": 123,
            "last_user": "u" * 400,
            "last_assistant": "a" * 900,
            "last_assistant_is_question": True,
            "pending_question": "q" * 600,
            "tool": "bash",
            "tool_intent": "run tests",
            "last_activity": "x" * 600,
            "sheet_source": "briefing",
            "session_file": "/tmp/s.jsonl",
            "waiting_user": False,
            "flow_title": "Build",
            "flow_goal": "green",
            "flow_status": "working",
            "flow_now": {"doing": "testing"},
            "flow_open": [],
        }
        server.get_sessions_snapshot = lambda: [{"session_id": "s1", "label": "proj", "blocks": [block]}]

        status, body = self.get_json("/sessions")
        self.assertEqual(status, 200)
        self.assertTrue(body["ok"])
        sessions = body["snapshot"]["sessions"]
        self.assertEqual(len(sessions), 1)
        self.assertEqual(sessions[0]["session_id"], "s1")
        self.assertEqual(sessions[0]["label"], "proj")
        out = sessions[0]["blocks"][0]
        self.assertEqual(out["block_id"], "b1")
        self.assertEqual(out["block_label"], "shell")
        self.assertEqual(out["window"], "main")
        self.assertEqual(out["title"], "build")
        self.assertEqual(out["state"], "working")
        self.assertEqual(out["owner_pid"], 123)
        self.assertEqual(len(out["last_user"]), 300)
        self.assertEqual(len(out["last_assistant"]), 800)
        self.assertEqual(len(out["pending_question"]), 500)
        self.assertEqual(len(out["last_activity"]), 500)
        self.assertEqual(out["flow_now"], {"doing": "testing"})
        self.assertNotIn("flow_id", out)

    def test_media_full_range_and_missing(self) -> None:
        r = self.get("/media/AbCdEfGh1234.m4a")
        self.assertEqual(r.status, 200)
        self.assertEqual(r.headers["Content-Type"], "audio/mp4")
        self.assertEqual(len(r.read()), 64)

        r = self.get("/media/AbCdEfGh1234.m4a", {"Range": "bytes=3-7"})
        self.assertEqual(r.status, 206)
        self.assertEqual(r.headers["Content-Range"], "bytes 3-7/64")
        self.assertEqual(r.read(), bytes([3, 4, 5, 6, 7]))

        with self.assertRaises(urllib.error.HTTPError) as ctx:
            self.get("/media/nope-nope")
        self.assertEqual(ctx.exception.code, 404)

    def test_removed_endpoints_return_404(self) -> None:
        for path in ("/command", "/voiceprint/verify", "/voiceprint/enroll", "/stt", "/compact", "/interrupt"):
            with self.subTest(method="POST", path=path):
                with self.assertRaises(urllib.error.HTTPError) as ctx:
                    self.post(path, {"text": "hi"})
                self.assertEqual(ctx.exception.code, 404)
        with self.assertRaises(urllib.error.HTTPError) as ctx:
            self.get("/audio/ack.wav")
        self.assertEqual(ctx.exception.code, 404)


if __name__ == "__main__":
    unittest.main()
