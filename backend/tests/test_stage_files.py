import asyncio
import json
import os
import tempfile
import threading
import time
import unittest
from concurrent.futures import Future
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from websockets.asyncio.client import connect
from websockets.asyncio.server import serve
from websockets.datastructures import Headers
from websockets.http11 import Request
from websockets.server import ServerProtocol

from test_stage_sandbox import HOME, TOKEN, StageTest, common, director

import access  # after the sandbox, whose empty home it is to know

PHONE = "100.64.7.7"


class FilesTest(StageTest):
    @classmethod
    def setUpClass(cls) -> None:
        cls.picture = bytes(range(200))
        (common.MATERIALS / "fox.webp").write_bytes(cls.picture)
        (common.SONGS / "one").mkdir(exist_ok=True)
        (common.SONGS / "one/song.m4a").write_bytes(b"la la")
        (HOME / "secret.txt").write_text("secret")
        (HOME / "stage-secret").mkdir(exist_ok=True)  # begins like the folder that is served
        (HOME / "stage-secret/secret.txt").write_text("secret")
        if not (common.MATERIALS / "door").is_symlink():
            (common.MATERIALS / "door").symlink_to(HOME)

    def get(self, path: str, address: str = "127.0.0.1", **headers: str):
        """The server's answer to one request; None means that a WebSocket may open."""
        connection = SimpleNamespace(remote_address=(address, 50000), respond=ServerProtocol().reject)
        named = {"Host": f"{address}:8122"} | {name.replace("_", "-"): value for name, value in headers.items()}
        request = Request(path, Headers(named))
        return asyncio.run(director.process_request(connection, request))

    def test_the_page_and_its_things_are_served(self) -> None:
        for path, kind in {"/": "text/html", "/?app=1&device=fold": "text/html", "/stage.js": "text/javascript", "/media/materials/fox.webp": "image/webp"}.items():
            with self.subTest(path):
                answer = self.get(path)
                self.assertEqual(answer.status_code, 200)
                self.assertTrue(answer.headers["Content-Type"].startswith(kind), answer.headers["Content-Type"])
                self.assertEqual(int(answer.headers["Content-Length"]), len(answer.body))
        self.assertEqual(self.get("/media/materials/fox.webp").body, self.picture)
        self.assertEqual(self.get("/media/materials/none.webp").status_code, 404)

    def test_a_waiting_song_has_its_cover(self) -> None:
        picture = common.MATERIALS / "fox.webp"
        for result, status in ((picture, 200), (None, 404), (OSError("away"), 404)):
            job = Future()
            job.set_exception(result) if isinstance(result, OSError) else job.set_result(result)
            with self.subTest(status), mock.patch.object(director.song_concept, "coming_sleeve", return_value=job) as asked:
                answer = self.get("/cover?title=Super+Shy&artist=NewJeans")
                self.assertEqual(answer.status_code, status)
                asked.assert_called_once_with({"title": "Super Shy", "artist": "NewJeans"})
        self.assertEqual(self.get("/cover?title=Super+Shy").status_code, 404)
        self.assertEqual(self.get("/cover?title=a&artist=b", "100.64.7.7").status_code, 403)

    def test_only_finished_surface_images_can_be_served_from_the_library(self):
        for key in ("index.db", "index.db-wal", "tile-zinc.webp.part", "tile-zinc.webp"):
            path = common.TILES / key
            path.write_bytes(self.picture)
            self.addCleanup(path.unlink)
            response = self.get("/media/tiles/" + key)
            if key.endswith(".webp"):
                self.assertEqual(response.body, self.picture)
                self.assertEqual(response.headers["Content-Type"], "image/webp")
            else:
                self.assertEqual(response.status_code, 403)
                self.assertNotIn(self.picture, response.body)

    def test_external_texture_root_is_served_without_reading_local_shadow(self):
        import tile_index

        key = "tile-nas-probe.webp"
        with tempfile.TemporaryDirectory() as folder:
            external = Path(folder)
            (external / key).write_bytes(b"from external storage")
            local = common.LOCAL_TILES / key
            local.write_bytes(b"from local shadow")
            self.addCleanup(local.unlink)
            with mock.patch.object(director, "NAS_TEXTURES", True), mock.patch.object(director, "TILES", external), mock.patch.object(tile_index, "TILES", external):
                self.assertEqual(self.get("/media/tiles/" + key).body, b"from external storage")
                with mock.patch.object(tile_index, "texture_directory", side_effect=OSError("NAS unavailable")):
                    self.assertEqual(self.get("/media/tiles/" + key).status_code, 503)
            self.assertEqual(local.read_bytes(), b"from local shadow")

    def test_stalled_texture_does_not_delay_stage_and_returns_unavailable(self):
        entered = threading.Event()
        release = threading.Event()

        def blocked(_):
            entered.set()
            release.wait(2)
            raise OSError("NAS stalled")

        async def exercise():
            connection = SimpleNamespace(remote_address=("127.0.0.1", 50000), respond=ServerProtocol().reject)
            headers = Headers({"Host": "127.0.0.1:8122"})
            started = time.monotonic()
            request = asyncio.create_task(director.process_request(connection, Request("/media/tiles/tile-nas-probe.webp", headers)))
            try:
                self.assertTrue(await asyncio.to_thread(entered.wait, 1))
                page = await director.process_request(connection, Request("/", headers))
                self.assertEqual(page.status_code, 200)
                self.assertFalse(release.is_set())
                self.assertEqual((await request).status_code, 503)
                self.assertLess(time.monotonic() - started, 1.5)
            finally:
                release.set()
                await request

        with mock.patch.object(director, "NAS_TEXTURES", True), mock.patch.object(director, "read_tile", blocked), mock.patch.object(director, "_tile_timeout", 0.1):
            asyncio.run(exercise())

    def test_local_texture_keeps_legacy_route_and_bypasses_nas_pool(self):
        key = "tile-legacy.webp"
        tile = common.TILES / key
        tile.write_bytes(self.picture)
        self.addCleanup(tile.unlink)
        with mock.patch.object(director, "timed_tile", side_effect=AssertionError("local read used NAS pool")):
            for prefix in ("/media/tiles/", "/media/tiles//", "/media/tiles/./"):
                self.assertEqual(self.get(prefix + key).body, self.picture)
            self.assertEqual(self.get("/media/tiles/tile-a.b.webp").status_code, 404)

    def test_paint_wait_budget_is_separate_from_nas_read_budget(self):
        wait = asyncio.wait_for
        for nas in (False, True):
            with self.subTest(nas=nas), mock.patch.object(director, "NAS_TEXTURES", nas):
                pending = Future()
                pending.set_result(None)
                with mock.patch.object(director.painter, "job", return_value=pending), mock.patch.object(director.asyncio, "wait_for", wraps=wait) as asked:
                    asyncio.run(director.being_made(common.TILES / "tile-slow.webp"))
                self.assertEqual(asked.call_args.args[1], 200)

    def test_who_opens_the_screen_of_a_phone_that_shows_it_looks_on(self) -> None:
        self.addCleanup(director.SESSIONS.clear)
        director.session("my fold").apps = 1
        answer = self.get("/?device=my+fold")
        self.assertEqual((answer.status_code, answer.headers["Location"]), (302, "/?watch=my+fold"))
        for path in ("/?app=1&device=my+fold", "/?watch=my+fold", "/?device=other", "/"):
            with self.subTest(path):
                self.assertEqual(self.get(path).status_code, 200)
        director.session("my fold").apps = 0
        self.assertEqual(self.get("/?device=my+fold").status_code, 200)

    def test_a_player_may_ask_for_a_part(self) -> None:
        for wish, first, last in (("bytes=10-19", 10, 19), ("bytes=150-", 150, 199), ("bytes=190-900", 190, 199)):
            with self.subTest(wish):
                answer = self.get("/media/materials/fox.webp", Range=wish)
                self.assertEqual(answer.status_code, 206)
                self.assertEqual(answer.headers["Content-Range"], f"bytes {first}-{last}/200")
                self.assertEqual(answer.body, self.picture[first : last + 1])

    def test_no_path_leads_out_of_the_served_folders(self) -> None:
        up = "../" * 12
        outside = str(HOME).lstrip("/")
        for path in (
            "/../common.py",
            "/web/../../common.py",
            f"/{up}{outside}/secret.txt",
            f"/{HOME}/secret.txt",
            "/media/../secret.txt",
            "/media/../stage-secret/secret.txt",
            f"/media/{HOME}/secret.txt",
            "/media/materials/../../.config/velody/gateway.token",
            "/media/materials/door/secret.txt",
            "/media/%2e%2e/secret.txt",
            "/media/..%2fsecret.txt",
            "/media/materials",
            "/media/",
            "/fonts/../../secret.txt",
            f"/fonts/{up}{outside}/secret.txt",
            "/songs/../../secret.txt",
            f"/songs/{up}{outside}/secret.txt",
            "/songs/one",
        ):
            with self.subTest(path):
                answer = self.get(path)
                self.assertIn(answer.status_code, (400, 403, 404))
                self.assertNotIn(b"secret", answer.body)
                self.assertNotIn(TOKEN.encode(), answer.body)

    def test_only_the_boss_gets_in_from_outside(self) -> None:
        for path in ("/", "/ws", "/control", "/media/materials/fox.webp"):
            for wrong in ("", "?token=", "?token=wrong", f"?token={TOKEN}x", f"?token={TOKEN[:-1]}", f"?other={TOKEN}"):
                with self.subTest(path + wrong):
                    answer = self.get(path + wrong, PHONE)
                    self.assertIsNotNone(answer, "the WebSocket opened")
                    self.assertIn(answer.status_code, (401, 403))
        self.assertEqual(self.get(f"/?app=1&token={TOKEN}", PHONE).status_code, 200)
        self.assertEqual(self.get(f"/media/materials/fox.webp?token={TOKEN}", PHONE).body, self.picture)
        self.assertIsNone(self.get(f"/ws?device=fold&token={TOKEN}", PHONE))

    def test_a_page_that_was_let_in_gets_its_own_files(self) -> None:
        cookie = self.get(f"/?app=1&token={TOKEN}", PHONE).headers["Set-Cookie"].split(";")[0]
        self.assertEqual(self.get("/stage.js", PHONE, Cookie=cookie).status_code, 200)
        self.assertIsNone(self.get("/ws?device=fold", PHONE, Cookie=cookie))
        self.assertIn(self.get("/stage.js", PHONE, Cookie=cookie + "x").status_code, (401, 403))

    def test_what_comes_through_a_tunnel_is_not_this_machine(self) -> None:
        for path in ("/", "/ws", "/songs/one/song.m4a"):
            self.assertEqual(self.get(path, Host="abc.trycloudflare.com").status_code, 403, path)
        self.assertEqual(self.get(f"/?token={TOKEN}", Host="velody.example").status_code, 200)

    def test_a_foreign_page_gets_no_socket(self) -> None:
        cookie = f"velody={TOKEN}"
        for origin in ("https://evil.example", "null", "http://127.0.0.1:3000"):
            self.assertEqual(self.get("/ws", Origin=origin).status_code, 403, origin)
            self.assertEqual(self.get("/ws", PHONE, Origin=origin, Cookie=cookie).status_code, 403, origin)
        self.assertIsNone(self.get("/ws", Origin="http://127.0.0.1:8122"))
        self.assertIsNone(self.get("/ws", PHONE, Origin=f"http://{PHONE}:8122", Cookie=cookie))

    def test_the_gateways_line_is_for_this_machine_alone(self) -> None:
        self.assertEqual(self.get(f"/control?token={TOKEN}", PHONE).status_code, 403)
        self.assertEqual(self.get("/control", PHONE, Cookie=f"velody={TOKEN}").status_code, 403)
        self.assertEqual(self.get("/control", Origin="http://127.0.0.1:8122").status_code, 403)

    def test_only_the_right_token_becomes_a_cookie(self) -> None:
        self.assertNotIn("Set-Cookie", self.get("/?token=x%0d%0aX-Evil:%201").headers)

    def test_a_part_that_ends_before_it_begins_is_no_part(self) -> None:
        for wish in ("bytes=19-10", "bytes=200-", "bytes=-", f"bytes={'9' * 5000}-"):
            answer = self.get("/media/materials/fox.webp", Range=wish)
            self.assertEqual((answer.status_code, answer.headers["Content-Length"]), (200, "200"), wish[:20])

    def test_a_cast_is_let_in_like_a_page(self) -> None:
        for path in ("/cast?device=fold", "/cast?device=fold&tool=1", "/cast?watch=fold"):
            with self.subTest(path):
                self.assertIsNone(self.get(path))
                self.assertEqual(self.get(path, PHONE).status_code, 403)
                self.assertIsNone(self.get(f"{path}&token={TOKEN}", PHONE))
                self.assertEqual(self.get(path, Host="abc.trycloudflare.com").status_code, 403)
                self.assertEqual(self.get(path, Origin="https://evil.example").status_code, 403)

    def test_this_machine_needs_no_token(self) -> None:
        self.assertIsNone(self.get("/ws?device=fold"))
        self.assertIsNone(self.get("/control"))

    def test_only_this_machine_is_told_whether_the_phones_screen_is_on_the_slides(self):
        """deploy/roll.py asks before it restarts the stage."""
        self.assertEqual(self.get("/casting", PHONE, Cookie=f"velody={TOKEN}").status_code, 403)
        self.assertEqual(self.get("/casting", Origin="http://127.0.0.1:8122").status_code, 403)
        for sends, receives, there in ((True, True, True), (True, False, False), (False, True, False)):
            one = director.cast.Cast(None)
            one.app, one.receivers = object() if sends else None, [object()] if receives else []
            with self.subTest(sends=sends, receives=receives), mock.patch.dict(director.cast.CASTS, {"p": one}, clear=True):
                self.assertEqual(json.loads(self.get("/casting").body), {"casting": there})


class NamedPhoneTest(StageTest):
    """The phone he has named in trusted-nets gets in by its address; PHONE is any other device of his tailnet."""

    OWN = "100.64.1.2"
    STAGE = "100.64.0.1:8122"
    PATHS = ("/", "/?app=1&device=fold", "/stage.js", "/ws?app=1&device=fold", "/ws?device=fold&token=", "/cast?device=fold")

    def setUp(self) -> None:
        super().setUp()
        named = HOME / "trusted-nets"
        named.write_text(self.OWN)
        named.chmod(0o600)
        self.addCleanup(named.unlink)
        (common.MATERIALS / "seen.webp").write_bytes(b"picture")
        for patch in (mock.patch.object(access, "_networks", ()), mock.patch.dict(os.environ)):
            patch.start()
            self.addCleanup(patch.stop)
        os.environ.pop("VELODY_TRUSTED_NETS", None)
        access.load(named)

    def status(self, path: str, address: str, **headers: str) -> int:
        """101 when a WebSocket may open."""
        connection = SimpleNamespace(remote_address=(address, 50000), respond=ServerProtocol().reject)
        answer = asyncio.run(director.process_request(connection, Request(path, Headers({"Host": self.STAGE} | headers))))
        if answer is None:
            return 101
        self.assertNotIn(TOKEN, str(answer.headers) + answer.body.decode(errors="replace"), "the token was handed out")
        return answer.status_code

    def cookie(self) -> str:
        """What its browser keeps of the page and shows for everything the page fetches."""
        request = Request("/?app=1&device=fold", Headers({"Host": self.STAGE}))
        answer = asyncio.run(director.process_request(SimpleNamespace(remote_address=(self.OWN, 50000), respond=ServerProtocol().reject), request))
        said = answer.headers["Set-Cookie"]
        self.assertIn("; HttpOnly; SameSite=Strict", said)
        return said.split(";")[0]

    def test_it_needs_no_token(self) -> None:
        cookie = self.cookie()
        for path in (*self.PATHS, "/media/materials/seen.webp"):
            with self.subTest(path):
                there = 101 if path.startswith(("/ws", "/cast")) else 200
                self.assertEqual(self.status(path, self.OWN, Cookie=cookie), there)
                self.assertEqual(self.status(path, self.OWN, Cookie=cookie, Origin=f"http://{self.STAGE}"), there)
                self.assertEqual(self.status(path, PHONE), 403)
                self.assertEqual(self.status(path, PHONE, Cookie=cookie), 403, "it opens nothing from anywhere else")
        self.assertEqual(self.status("/cast?device=fold", self.OWN), 101, "the app sends its screen without a browser")

    def test_no_picture_is_shown_to_a_foreign_page_that_is_open_on_it(self) -> None:
        """A picture or script in a page is asked for without an Origin. The browser keeps the cookie from it, for the page is another site's."""
        with mock.patch.object(director, "cover", side_effect=AssertionError("a model was set to work")):
            for path in ("/stage.js", "/media/materials/seen.webp", "/cover?title=a&artist=b"):
                for headers in ({}, {"Cookie": "velody-named=x"}, {"Cookie": "velody-named="}):
                    with self.subTest(path, **headers):
                        self.assertEqual(self.status(path, self.OWN, **headers), 403)

    def test_no_foreign_page_gets_in_by_it(self) -> None:
        for path in self.PATHS:
            for headers in (
                {"Origin": "https://evil.example"},
                {"Origin": "null"},
                {"Host": "evil.example:8122"},
                {"Host": ""},
                {"Host": "[evil"},
                {"Host": "evil.example:8122", "Origin": "http://evil.example:8122"},  # its name leads here by now (DNS rebinding)
                {"Host": "localhost:8122", "Origin": "http://localhost:8122"},
            ):
                with self.subTest(path, **headers):
                    self.assertEqual(self.status(path, self.OWN, **headers), 403)

    def test_his_archive_asks_it_for_the_token_all_the_same(self) -> None:
        """What was said and written for him alone is not opened by an address."""
        director.paper.SHOWN.mkdir(parents=True, exist_ok=True)
        document = director.paper.SHOWN / "kept.html"
        document.write_text("<p>그의 문서</p>")
        self.addCleanup(document.unlink)
        self.assertEqual(self.status("/media/papers/kept.html", self.OWN), 403)
        self.assertEqual(self.status(f"/media/papers/kept.html?token={TOKEN}", self.OWN), 200)

        episode = "velody-pod-" + "a" * 32
        folder = Path(self.enterContext(tempfile.TemporaryDirectory()))
        (folder / f"{episode}.m4a").write_bytes(b"m4a")
        self.enterContext(mock.patch.object(director.podcast_media, "FOLDER", folder))
        self.enterContext(mock.patch.object(director.podcast_media, "signing_key", lambda: b"key"))
        self.assertEqual(self.status(f"/podcasts/{episode}.m4a", self.OWN), 403)
        self.assertEqual(self.status(f"/podcasts/{episode}.m4a?token={TOKEN}", self.OWN), 403)
        self.assertEqual(self.status(director.podcast_media.playback_url("", episode, b"key"), PHONE), 200, "its signature alone opens it, for whoever plays it")

    def test_the_page_of_a_phone_without_the_token_finds_the_archive_locked(self) -> None:
        self.addCleanup(director.SESSIONS.clear)

        async def told(target: str) -> list[dict]:
            class Page:
                request = Request(target, Headers({"Host": self.STAGE}))

                async def __aiter__(self):
                    yield json.dumps({"type": "archive", "do": "show"})

            said, touched = [], []

            async def pass_on(self, ws, msg):
                said.append(msg)

            async def touch(self, ws, msg):
                touched.append(msg["type"])

            with mock.patch.object(director.Session, "_pass_on", pass_on), mock.patch.object(director.cards.Table, "touched", touch):
                await director.page_link(Page(), "fold")
                await asyncio.sleep(0)
            return [*said, *touched]

        self.assertEqual(asyncio.run(told("/ws?device=fold")), [{"type": "archive", "locked": True}])
        self.assertEqual(asyncio.run(told(f"/ws?device=fold&token={TOKEN}")), ["archive"])

    def test_the_gateways_line_stays_closed_to_it(self) -> None:
        self.assertEqual(self.status("/control", self.OWN), 403)
        self.assertEqual(self.status(f"/control?token={TOKEN}", self.OWN), 403)

    def test_a_network_that_holds_this_machine_opens_no_tunnel(self) -> None:
        with mock.patch.dict(os.environ, {"VELODY_TRUSTED_NETS": "0.0.0.0/0"}):
            access.load()
        self.assertEqual(self.status("/ws?device=fold", "127.0.0.1"), 403)
        self.assertEqual(self.status("/ws?device=fold", "127.0.0.1", Host="127.0.0.1:8122"), 101)

    def test_the_stage_does_not_start_on_a_setting_it_cannot_read(self) -> None:
        with mock.patch.dict(os.environ, {"VELODY_TRUSTED_NETS": "nope"}), mock.patch.object(director, "serve", side_effect=AssertionError("it opened")):
            with self.assertRaises(ValueError):
                asyncio.run(director.main())


class CompressionTest(unittest.IsolatedAsyncioTestCase):
    async def test_the_screen_of_a_phone_is_not_deflated_but_the_pages_are_as_before(self) -> None:
        self.addCleanup(director.SESSIONS.clear)
        async with serve(director.ws_handler, "127.0.0.1", 0, process_request=director.process_request) as server:
            port = server.sockets[0].getsockname()[1]
            for path, extensions in (("/cast?watch=fold", 0), ("/cast?device=fold", 0), ("/cast?device=fold&tool=1", 0), ("/ws?device=fold", 1)):
                with self.subTest(path):
                    async with connect(f"ws://127.0.0.1:{port}{path}") as ws:  # offers permessage-deflate by itself
                        self.assertEqual(len(ws.protocol.extensions), extensions)


if __name__ == "__main__":
    unittest.main()
