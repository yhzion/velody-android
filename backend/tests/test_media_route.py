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


class MediaRouteTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.old = media_route.MUSIC_DIR
        media_route.MUSIC_DIR = self.root
        (self.root / "AbCdEfGh1234.m4a").write_bytes(bytes(range(64)))

        import server

        self.handler_cls = server.Handler
        self.srv = ThreadingHTTPServer(("127.0.0.1", 0), self.handler_cls)
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.srv.server_port}"

    def tearDown(self) -> None:
        self.srv.shutdown()
        media_route.MUSIC_DIR = self.old
        self.tmp.cleanup()

    def get(self, path, headers=None):
        return urllib.request.urlopen(urllib.request.Request(self.base + path, headers=headers or {}))

    def test_full_body_is_200_audio(self) -> None:
        r = self.get("/media/AbCdEfGh1234.m4a")
        self.assertEqual(r.status, 200)
        self.assertEqual(r.headers["Content-Type"], "audio/mp4")
        self.assertEqual(len(r.read()), 64)

    def test_range_returns_206_with_content_range(self) -> None:
        r = self.get("/media/AbCdEfGh1234.m4a", {"Range": "bytes=3-7"})
        self.assertEqual(r.status, 206)
        self.assertEqual(r.headers["Content-Range"], "bytes 3-7/64")
        self.assertEqual(r.read(), bytes([3, 4, 5, 6, 7]))

    def test_suffix_range(self) -> None:
        r = self.get("/media/AbCdEfGh1234.m4a", {"Range": "bytes=-4"})
        self.assertEqual(r.status, 206)
        self.assertEqual(r.read(), bytes([60, 61, 62, 63]))

    def test_the_music_bridge_never_serves_an_old_archive_episode(self):
        name = "velody-pod-01234567.m4a"
        (self.root / name).write_bytes(b"private")
        with self.assertRaises(urllib.error.HTTPError) as ctx:
            self.get("/media/" + name, {"Range": "bytes=0-2"})
        self.assertEqual(ctx.exception.code, 404)

    def test_unknown_track_is_404(self) -> None:
        with self.assertRaises(urllib.error.HTTPError) as ctx:
            self.get("/media/nope-nope")
        self.assertEqual(ctx.exception.code, 404)

    def test_path_traversal_is_rejected(self) -> None:
        with self.assertRaises(urllib.error.HTTPError):
            self.get("/media/..%2F..%2Fetc%2Fpasswd")


if __name__ == "__main__":
    unittest.main()
