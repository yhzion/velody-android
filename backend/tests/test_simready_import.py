"""Offline producer checks. Synthetic media only, in a disposable memory-backed directory."""

import base64
from contextlib import contextmanager
import hashlib
import io
import json
import os
from pathlib import Path
import struct
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch
import zlib

with patch.object(sys, "path", [str(Path(__file__).resolve().parents[2] / "tools/stage"), *sys.path]):
    import simready as producer


def model(asset, payload=b"ABCD", **extra):
    doc = dict(asset={"version": "2.0"}, meshes=[{}], scenes=[{}], buffers=[{"byteLength": len(payload)}], **extra)
    text = json.dumps(doc).encode()
    text += b" " * (-len(text) % 4)
    data = struct.pack("<4sIII4s", b"glTF", 2, 28 + len(text) + len(payload), len(text), b"JSON") + text + struct.pack("<I4s", len(payload), b"BIN\0") + payload
    return dict(asset=asset, package_id="package." + asset, bytes=len(data), oid=hashlib.sha256(data).hexdigest(), license="CC-BY-4.0"), data


def poster(data, color=b"\xff\0\0\xff", x=24):
    def chunk(tag, body):
        return struct.pack(">I", len(body)) + tag + body + struct.pack(">I", zlib.crc32(tag + body))

    row = bytes(4 * x) + color * 300 + bytes(4 * (212 - x))
    rows = [row if 170 <= y < 190 else bytes(2048) for y in range(512)]
    image = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 512, 512, 8, 6, 0, 0, 0))
    image += chunk(b"IDAT", zlib.compress(b"".join(b"\0" + row for row in rows))) + chunk(b"IEND", b"")
    return dict(
        sha256=hashlib.sha256(data).hexdigest(), rgba_sha256=hashlib.sha256(b"".join(rows)).hexdigest(), png=base64.b64encode(image).decode(), bounds=[x, 170, x + 300, 190], renderer="NVIDIA test"
    )


@contextmanager
def local_directory(path, mount, source):
    with producer.handle(path, os.O_DIRECTORY) as fd:
        yield fd


class ImportTest(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(TemporaryDirectory(dir="/dev/shm")))
        ingest = root / "ingest"
        ingest.mkdir(mode=0o700)
        self.state = root / "producer"
        self.state.mkdir(mode=0o700)
        self.nas = root / "mount/velody/assets"
        self.nas.mkdir(parents=True)
        self.legacy = root / "materials"
        self.legacy.mkdir()
        self.index = self.state / "manifest.json"
        self.local = self.enterContext(producer.handle(self.state, os.O_DIRECTORY))
        self.remote = self.enterContext(producer.handle(self.nas, os.O_DIRECTORY))
        self.worker = producer.Posters()
        self.args = SimpleNamespace(
            action="fetch",
            mount=root / "mount",
            source="fixture",
            parent=self.nas,
            generation="simready-c8164c03-v1",
            state=self.state,
            ingest=ingest,
            resume=False,
            names=root / "names.json",
            index=self.index,
            previous=None,
            prior_worker=[],
            worker_sha256=None,
            limit=None,
            legacy=self.legacy,
        )

    def test_rate_budget_and_server_cooldown_are_shared(self):
        pacer = producer.Pacer()
        now = 10.0

        def advance(delay):
            nonlocal now
            now += delay

        with patch.object(producer.time, "monotonic", side_effect=lambda: now), patch.object(producer.time, "sleep", advance):
            for _ in range(9):
                pacer.wait()
            self.assertGreaterEqual(now, 11)
            start = now
            pacer.observe(SimpleNamespace(status=429, headers={"RateLimit": '"resolvers";r=0;t=49', "Retry-After": "40"}), 2)
            pacer.wait()
            self.assertGreaterEqual(now - start, 49)

    def test_pinned_handoff_and_alias_identity(self):
        (self.state / "transfer.jsonl").write_bytes(b"{}\n")
        with self.assertRaisesRegex(ValueError, "wrong handoff: transfer.jsonl"):
            producer.census(self.state)
        self.args.names.write_text('{"Box":{"ko":[],"en":[]},"Box":{"ko":[],"en":[]}}')
        with self.assertRaisesRegex(ValueError, "duplicate alias"):
            producer.aliases(self.args.names, [{"asset": "Box"}])
        self.args.names.write_text('{"box":{"ko":[],"en":[]}}')
        with self.assertRaisesRegex(ValueError, "unknown alias asset"):
            producer.aliases(self.args.names, [{"asset": "Box"}])

    def test_exclusive_creation_and_identity_on_resume(self):
        with self.assertRaisesRegex(OSError, "CIFS"):
            with producer.generation(self.args):
                self.fail("a local shadow must never qualify")
        self.assertEqual(list(self.nas.iterdir()), [])
        self.enterContext(patch.object(producer.asset_mount, "directory", local_directory))
        folder = self.nas / self.args.generation
        folder.mkdir()
        with self.assertRaises(FileExistsError):
            with producer.generation(self.args):
                self.fail("adopted an existing directory")
        folder.rename(self.nas / "unowned")
        with producer.generation(self.args) as (_, nas):
            producer.save_new(nas, "proof", b"original")
        self.args.resume = True
        with producer.generation(self.args) as (_, nas):
            self.assertEqual(producer.read_at(nas, "proof", 8), b"original")
        folder.rename(self.nas / "moved")
        folder.mkdir()
        with self.assertRaisesRegex(ValueError, "ownership"):
            with producer.generation(self.args):
                self.fail("wrong directory inode")
        self.assertEqual(list(folder.iterdir()), [])

    def test_pilot_or_private_state_inside_served_root_is_never_initialized(self):
        self.args.generation = "simready-pilot-untouched"
        with self.assertRaisesRegex(ValueError, "generation"):
            with producer.generation(self.args):
                self.fail("pilot opened")
        self.args.generation = "simready-c8164c03-v1"
        with patch.dict(os.environ, CUE_DATA=str(self.state.parent)), self.assertRaisesRegex(ValueError, "private"):
            with producer.generation(self.args):
                self.fail("served producer state")

    def test_configured_site_cannot_serve_either_private_sibling(self):
        site = self.state.parent / "site"
        site.symlink_to(self.state, target_is_directory=True)
        with patch.object(producer.asset_mount, "directory") as mount:
            for root in (self.state, site, self.args.ingest):
                with self.subTest(root=root), patch.dict(os.environ, VELODY_STAGE_WEB=str(root)), self.assertRaisesRegex(ValueError, "private"):
                    with producer.generation(self.args):
                        self.fail("private files exposed by Stage web root")
            mount.assert_not_called()
        with patch.dict(os.environ, VELODY_STAGE_WEB=str(self.args.ingest)), self.assertRaisesRegex(ValueError, "private"):
            producer.census(self.args.ingest)

    def test_default_songs_and_media_roots_refuse_private_files(self):
        home = self.state.parent / "home"
        with patch.dict(os.environ, HOME=str(home)), patch.object(producer.asset_mount, "directory") as mount:
            for relative in ("songs/stage", "stage"):
                folder = home / ".local/share/velody" / relative / "import"
                self.args.state = folder / "producer"
                self.args.state.mkdir(mode=0o700, parents=True)
                self.args.ingest = folder / "ingest"
                self.args.ingest.mkdir(mode=0o700)
                with self.subTest(root=relative), self.assertRaisesRegex(ValueError, "private"):
                    with producer.generation(self.args):
                        self.fail("served receipts")
                with self.subTest(ingest=relative), self.assertRaisesRegex(ValueError, "private"):
                    producer.census(self.args.ingest)
            mount.assert_not_called()

    def test_source_hashes_and_resume_never_overwrite_a_mismatch(self):
        item, data = model("Box")
        git = hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()
        self.assertEqual(producer.verified(data, dict(item, oid=git))["sha256"], item["oid"])
        with self.assertRaisesRegex(ValueError, "object ID"):
            producer.verified(data, dict(item, oid=hashlib.sha1(data).hexdigest()))
        with self.assertRaisesRegex(ValueError, "object ID"):
            producer.fetch_one(self.local, self.remote, item, lambda _: data[:-1] + b"X")
        self.assertFalse((self.nas / "Box.glb").exists())
        get = Mock(return_value=data)
        for _ in range(2):
            producer.fetch_one(self.local, self.remote, item, get)
        (self.nas / "Box.glb").write_bytes(b"cut")
        with self.assertRaisesRegex(ValueError, "length"):
            producer.fetch_one(self.local, self.remote, item, get)
        self.assertEqual((self.nas / "Box.glb").read_bytes(), b"cut")
        get.assert_called_once_with(item)

    def test_external_images_unknown_decoders_and_links_are_not_accepted(self):
        for extra in ({"images": [{"uri": "file:other"}]}, {"extensionsRequired": ["KHR_texture_basisu"]}):
            item, data = model("Box", **extra)
            with self.assertRaisesRegex(ValueError, "resource"):
                producer.verified(data, item)
        (self.nas / "image.png").symlink_to(self.state / "secret")
        (self.state / "secret").write_bytes(b"sentinel")
        with self.assertRaises(OSError):
            producer.read_at(self.remote, "image.png", 20)
        with self.assertRaises(FileExistsError):
            producer.save_new(self.remote, "image.png", b"changed")
        self.assertEqual((self.state / "secret").read_bytes(), b"sentinel")

    def test_official_record_must_retain_the_license_even_with_refreshed_hashes(self):
        (self.state / "packaging").mkdir()
        for actual in ("cc-by-4.0", "CC-BY-NC-4.0", "", "CC-BY-4.0 "):
            raw = json.dumps(dict(license=actual, package_id="box"))
            source = dict(asset="Box", revision=producer.SOURCE, path="Box/com.nvidia.simready.packaging.json")
            row = dict(source, oid=producer.blob(raw.encode()), sha256=producer.sha(raw.encode()), license=producer.LICENSE, package_id="box")
            reply = dict(source, body_utf8=raw, git_blob_oid=row["oid"], repo="nvidia/simready-assets")
            (self.state / "packaging/Box.json").write_text(json.dumps(reply))
            if actual == "cc-by-4.0":
                self.assertEqual(producer.package(self.state, "Box", row), "box")
            else:
                with self.assertRaisesRegex(ValueError, "license"):
                    producer.package(self.state, "Box", row)

    def test_worker_framing_and_single_restart_on_exit(self):
        item, data = model("Box")
        response = poster(data)
        child = SimpleNamespace(stdin=io.BytesIO(), stdout=io.BytesIO(json.dumps(response).encode() + b"\n"))
        self.worker.worker = child
        self.assertEqual(self.worker.request(data), response)
        self.assertEqual(child.stdin.getvalue(), struct.pack("<I", len(data)) + data)
        worker = producer.Posters()
        with patch.object(worker, "request", side_effect=[EOFError, response]) as request:
            _, draw = worker.draw("Box", data, producer.verified(data, item))
            self.assertEqual(draw["asset"], "Box")
            self.assertEqual(request.call_count, 2)
        with patch.object(worker, "request", side_effect=EOFError) as request, self.assertRaises(EOFError):
            worker.draw("Box", data, {})
        self.assertEqual(request.call_count, 2)
        with patch.object(worker, "request", return_value={"error": "bad texture"}) as request, self.assertRaisesRegex(ValueError, "bad texture"):
            worker.draw("Box", data, {})
        request.assert_called_once()

    def test_pixels_require_an_unclipped_subject_and_the_correct_input(self):
        item, data = model("Box")
        glb = producer.verified(data, item)
        for reply in (poster(data, bytes(4)), poster(data, x=0)):
            with patch.object(self.worker, "request", return_value=reply), self.assertRaisesRegex(ValueError, "blank or clipped"):
                self.worker.draw("Box", data, glb)
        with patch.object(self.worker, "request", return_value=poster(b"other")), self.assertRaisesRegex(ValueError, "draw source"):
            self.worker.draw("Box", data, glb)

    def test_worker_change_cannot_relabel_old_draws_or_backfill_missing_receipts(self):
        old, new = "1" * 64, "2" * 64
        self.args.action = "render"
        self.args.prior_worker = ["1:" + old]
        self.args.worker_sha256 = new
        models = []
        for name in ("A", "B"):
            item, data = model(name, name.encode() * 4)
            producer.fetch_one(self.local, self.remote, item, lambda _: data)
            models.append(item)
        self.enterContext(patch.object(producer, "studio", return_value={"worker_sha256": new}))
        request = self.enterContext(patch.object(producer.Posters, "request", side_effect=poster))
        with self.assertRaises(FileNotFoundError):
            producer.posters(self.args, self.local, self.remote, models)
        request.assert_not_called()
        producer.pair(self.local, self.remote, models[0], {"worker_sha256": old}, self.worker)
        receipt = self.state / "A.png.json"
        original = receipt.read_bytes()
        request.reset_mock()
        producer.posters(self.args, self.local, self.remote, models)
        request.assert_called_once_with(data)
        self.assertEqual(receipt.read_bytes(), original)
        self.assertEqual(json.loads((self.state / "B.png.json").read_bytes())["studio"]["worker_sha256"], new)
        self.args.prior_worker = ["2:" + old]
        with self.assertRaisesRegex(ValueError, "changed renderer"):
            producer.posters(self.args, self.local, self.remote, models)
        self.args.worker_sha256 = old
        with self.assertRaisesRegex(ValueError, "worker digest mismatch"):
            producer.posters(self.args, self.local, self.remote, models)

    def test_swap_after_refreshing_png_hashes_still_fails_the_draw(self):
        for asset, color in [("A", b"\xff\0\0\xff"), ("B", b"\0\xff\0\xff")]:
            item, data = model(asset, asset.encode() * 4)
            producer.fetch_one(self.local, self.remote, item, lambda _: data)
            with patch.object(self.worker, "request", return_value=poster(data, color)) as request:
                first = producer.pair(self.local, self.remote, item, {}, self.worker)
                self.assertEqual(producer.pair(self.local, self.remote, item, {}, self.worker), first)
                request.assert_called_once()
        a, b = self.nas / "A.png", self.nas / "B.png"
        one, two = a.read_bytes(), b.read_bytes()
        a.write_bytes(two)
        b.write_bytes(one)
        for asset in ("A", "B"):
            receipt = self.state / f"{asset}.png.json"
            record = json.loads(receipt.read_bytes())
            new = (self.nas / f"{asset}.png").read_bytes()
            record["png"] = dict(bytes=len(new), sha256=hashlib.sha256(new).hexdigest())
            receipt.write_text(json.dumps(record))
            item, _ = model(asset, asset.encode() * 4)
            with self.assertRaisesRegex(ValueError, "draw pixels"):
                producer.pair(self.local, self.remote, item, {})
        self.assertFalse(self.index.exists())

    def test_shared_poster_rechecks_both_inputs_before_atomic_publication(self):
        self.enterContext(patch.object(producer.asset_mount, "directory", local_directory))
        self.enterContext(patch.object(producer, "COUNT", 2))
        self.args.names.write_text('{"A":{"ko":[],"en":["first"]}}')
        models = []
        with producer.generation(self.args) as (state, nas), patch.object(self.worker, "request", side_effect=poster) as draws:
            for name in ("A", "B"):
                item, data = model(name, name.encode() * 4)
                models.append(item)
                producer.fetch_one(state, nas, item, lambda _: data)
                producer.pair(state, nas, item, {}, self.worker)
            self.assertEqual(draws.call_count, 2)
            records = [producer.pair(state, nas, item, {}) for item in models]
            self.args.action = "finish"
            collision = self.legacy / (producer.stem(records[0]) + ".png")
            collision.touch()
            with self.assertRaisesRegex(ValueError, "legacy collision"):
                producer.finish(self.args, state, nas, models, records, self.worker)
            self.assertFalse(self.index.exists())
            collision.unlink()
            draws.reset_mock()
            producer.finish(self.args, state, nas, models, records, self.worker)
            self.assertEqual([call.args[0][-4:] for call in draws.call_args_list], [b"AAAA", b"BBBB"])
            manifest = json.loads(self.index.read_bytes())
            self.assertEqual([entry["en"] for entry in manifest["models"]], [["first"], []])
            self.assertEqual(self.index.stat().st_mode & 0o777, 0o600)
            self.assertFalse(producer.exists(nas, "manifest.json"))
            self.args.action = "verify"
            self.args.names.write_text("{}")
            with self.assertRaisesRegex(ValueError, "manifest does not match"):
                producer.finish(self.args, state, nas, models, records, self.worker)
            self.assertEqual(manifest, json.loads(self.index.read_bytes()))

    def test_paired_identity_rotates_for_either_member_not_aliases(self):
        item = dict(asset="Box", glb={"sha256": "1" * 64}, png={"sha256": "2" * 64})
        digest = hashlib.sha256(b"simready-v1\0Box\0" + b"1" * 64 + b"\0" + b"2" * 64).hexdigest()
        key = producer.stem(item)
        self.assertEqual(key, "3d-" + digest[:12])
        self.assertEqual(key, producer.stem(dict(item, ko=["상자"])))
        for change in ({"asset": "box"}, {"glb": {"sha256": "3" * 64}}, {"png": {"sha256": "4" * 64}}):
            self.assertNotEqual(key, producer.stem(item | change))
        with self.assertRaisesRegex(ValueError, "duplicate stem"):
            producer.check_stems([item, item], self.remote, {})
        with self.assertRaisesRegex(ValueError, "reused stem"):
            producer.check_stems([item], self.remote, {key: dict(item, asset="Other")})
