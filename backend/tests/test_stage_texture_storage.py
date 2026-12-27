import asyncio
import os
import sqlite3
import tempfile
from concurrent.futures import Future
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from PIL import Image
from websockets.datastructures import Headers
from websockets.http11 import Request
from websockets.server import ServerProtocol

from test_stage_sandbox import StageTest, common, director, painter

import asset_mount
import surfaces
import tile_index


class TextureStorageTest(StageTest):
    def test_nas_queue_limit_does_not_hide_existing_textures(self):
        names = [f"existing-{name}" for name in ("amber", "blue", "copper", "dune", "emerald", "fern", "gold", "hazel")]
        with (
            mock.patch.object(common, "NAS_TEXTURES", True),
            mock.patch.object(surfaces, "_pending", set()),
            mock.patch.object(surfaces._worker, "submit", return_value=mock.Mock()) as submit,
            mock.patch.dict(painter.painting, clear=True),
        ):
            self.assertEqual([surfaces._order(n) for n in names], [f"/media/tiles/tile-{n}.webp" for n in names])
            self.assertEqual(submit.call_count, 6)

    def test_missing_mount_folder_does_not_start_paint(self):
        real_open = os.open
        with tempfile.TemporaryDirectory() as tmp:
            mount = Path(tmp)
            texture_dir = mount / "missing"
            mountinfo = f"100 1 0:1 / {mount} rw - cifs //mock/home rw\n"
            with (
                mock.patch.object(asset_mount, "open", mock.mock_open(read_data=mountinfo), create=True),
                mock.patch.object(asset_mount, "mount_id", return_value="100"),
                mock.patch.object(common, "NAS_MOUNT", mount),
                mock.patch.object(common, "NAS_SOURCE", "//mock/home"),
                mock.patch.object(common, "NAS_TEXTURES", True),
                mock.patch.object(common, "TILES", texture_dir),
                mock.patch.object(surfaces, "TILES", texture_dir),
                mock.patch.object(tile_index, "TILES", texture_dir),
                mock.patch.object(surfaces, "generate") as generate,
                mock.patch.object(asset_mount.os, "open", wraps=real_open),
            ):
                with self.assertRaisesRegex(OSError, "texture directory is unavailable"):
                    surfaces._prepare("tile-missing.webp", "synthetic")
                generate.assert_not_called()
            texture_dir.mkdir()
            with (
                mock.patch.object(asset_mount, "open", mock.mock_open(read_data=mountinfo), create=True),
                mock.patch.object(asset_mount, "mount_id", return_value="100"),
                mock.patch.object(common, "NAS_MOUNT", mount),
                mock.patch.object(common, "NAS_SOURCE", "//mock/home"),
                mock.patch.object(common, "NAS_TEXTURES", True),
                mock.patch.object(common, "TILES", texture_dir),
                mock.patch.object(surfaces, "TILES", texture_dir),
                mock.patch.object(tile_index, "TILES", texture_dir),
                mock.patch.object(surfaces, "generate") as generate,
            ):
                surfaces._prepare("tile-missing.webp", "synthetic")
                generate.assert_called_once_with("tile-missing.webp", "synthetic")

    def test_outside_mount_path_is_unavailable(self):
        with tempfile.TemporaryDirectory() as tmp:
            mount = Path(tmp) / "nas"
            escaped = Path(tmp) / "elsewhere"
            escaped.mkdir()
            (escaped / "tile-test.webp").write_bytes(b"not on NAS")
            conn = SimpleNamespace(remote_address=("127.0.0.1", 12345), respond=ServerProtocol().reject)
            req = Request("/media/tiles/tile-test.webp", Headers({"Host": "127.0.0.1:8122"}))
            with (
                mock.patch.object(common, "NAS_MOUNT", mount),
                mock.patch.object(common, "NAS_TEXTURES", True),
                mock.patch.object(director, "NAS_TEXTURES", True),
                mock.patch.object(common, "TILES", escaped),
                mock.patch.object(director, "TILES", escaped),
                mock.patch.object(tile_index, "TILES", escaped),
            ):
                self.assertEqual(asyncio.run(director.process_request(conn, req)).status_code, 503)

    def test_inventory_prunes_local_but_keeps_nas_classification_during_absence(self):
        for nas in (False, True):
            with self.subTest(nas=nas), tempfile.TemporaryDirectory() as tmp:
                db_path = Path(tmp) / "index.db"
                folder = Path(tmp) / "tiles"
                folder.mkdir()
                with mock.patch.object(tile_index, "DATABASE", db_path), mock.patch.object(tile_index, "TILES", folder), mock.patch.object(tile_index, "NAS_TEXTURES", nas):
                    tile_index.review(limit=0)
                    with sqlite3.connect(db_path) as db:
                        db.execute("INSERT INTO tiles(name,source,modified,material) VALUES ('ghost-marble','painted',42,'stone')")
                    if nas:
                        with mock.patch.object(tile_index, "texture_directory", side_effect=OSError("NAS unavailable")):
                            self.assertEqual(tile_index.review(limit=0), (0, 0))
                            with sqlite3.connect(db_path) as db:
                                self.assertEqual(db.execute("SELECT modified,material FROM tiles WHERE name='ghost-marble'").fetchone(), (42, "stone"))
                    tile_index.review(limit=0)
                    with sqlite3.connect(db_path) as db:
                        row = db.execute("SELECT modified,material FROM tiles WHERE name='ghost-marble'").fetchone()
                        self.assertEqual(row, (42, "stone") if nas else None)
                    if nas:
                        gone = folder / "tile-ghost-marble.webp"
                        gone.write_bytes(b"restored")
                        os.utime(gone, ns=(42, 42))
                        tile_index.review(limit=0)
                        with sqlite3.connect(db_path) as db:
                            self.assertEqual(db.execute("SELECT modified,material FROM tiles WHERE name='ghost-marble'").fetchone(), (42, "stone"))

    def test_partial_nas_scan_never_replaces_classification(self):
        def partial():
            yield "kept-marble", "painted", 73
            raise OSError("NAS dropped during inventory")

        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.object(tile_index, "DATABASE", Path(tmp) / "index.db"),
            mock.patch.object(tile_index, "NAS_TEXTURES", True),
            mock.patch.object(tile_index, "_files", partial),
            tile_index._open() as db,
        ):
            db.execute("INSERT INTO tiles(name,source,modified,material,classified) VALUES ('kept-marble','painted',42,'stone',99)")
            db.commit()
            before = db.execute("SELECT * FROM tiles").fetchall()
            self.assertEqual(tile_index.review(limit=0), (0, 0))
            self.assertEqual(db.execute("SELECT * FROM tiles").fetchall(), before)

    def test_nas_mount_accepts_only_writable_expected_share_and_contained_folder(self):
        with tempfile.TemporaryDirectory() as tmp:
            mount = Path(tmp)
            folder = mount / "textures"
            folder.mkdir()
            (folder / "fixture").write_bytes(b"asset")
            link = mount / "linked"
            link.symlink_to(folder, target_is_directory=True)
            for name, path, access, remote, child_id, message in (
                ("healthy", folder, "rw", "//mock/home", "100", None),
                ("wrong share", folder, "rw", "//mock/other", "100", "expected writable CIFS"),
                ("read only", folder, "ro", "//mock/home", "100", "expected writable CIFS"),
                ("symlink", link, "rw", "//mock/home", "100", "Not a directory"),
                ("crossed mount", folder, "rw", "//mock/home", "101", "crossed its mount boundary"),
            ):
                info = f"100 1 0:1 / {mount} {access} - cifs {remote} {access}\n"
                with (
                    self.subTest(name=name),
                    mock.patch.object(asset_mount, "open", mock.mock_open(read_data=info), create=True),
                    mock.patch.object(asset_mount, "mount_id", side_effect=["100", child_id]),
                ):
                    if message:
                        with self.assertRaisesRegex(OSError, message), asset_mount.directory(path, mount, "//mock/home"):
                            self.fail("unsafe directory was opened")
                    else:
                        with asset_mount.directory(path, mount, "//mock/home") as fd:
                            self.assertEqual(os.listdir(fd), ["fixture"])

    def test_nas_pending_paint_can_time_out_without_cancelling_the_shared_job(self):
        key = "tile-pending.webp"
        conn = SimpleNamespace(remote_address=("127.0.0.1", 12345), respond=ServerProtocol().reject)
        request = Request("/media/tiles/" + key, Headers({"Host": "127.0.0.1:8122"}))
        pending = Future()
        wait = asyncio.wait_for

        async def short(awaitable, seconds):
            self.assertEqual(seconds, 8)
            return await wait(awaitable, 0.01)

        with (
            mock.patch.object(director, "NAS_TEXTURES", True),
            mock.patch.object(director, "timed_tile", side_effect=FileNotFoundError),
            mock.patch.dict(painter.painting, {key: pending}),
            mock.patch.object(director.asyncio, "wait_for", side_effect=short),
        ):
            self.assertEqual(asyncio.run(director.process_request(conn, request)).status_code, 503)
            self.assertFalse(pending.done())
            self.assertIs(painter.painting[key], pending)
        pending.set_result(None)

    def test_fresh_nas_catalogue_uses_only_bundled_and_local_index(self):
        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.object(tile_index, "DATABASE", Path(tmp) / "index.db"),
            mock.patch.object(tile_index, "NAS_TEXTURES", True),
            mock.patch.object(tile_index, "texture_directory", side_effect=AssertionError("catalogue touched NAS")),
        ):
            self.assertIn("terrazzo", tile_index.catalogue())

    def test_local_tile_keeps_creation_permissions(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            old_umask = os.umask(0o002)
            try:
                with mock.patch.object(painter, "NAS_TEXTURES", False), mock.patch.object(painter, "TILES", folder):
                    painter.publish_tile("tile-test.webp", Image.new("RGB", (8, 8)))
                self.assertEqual((folder / "tile-test.webp").stat().st_mode & 0o777, 0o664)
            finally:
                os.umask(old_umask)
