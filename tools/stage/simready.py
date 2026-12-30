"""Import the pinned web GLBs into a new NAS generation. No Stage or live data defaults."""

import argparse
import base64
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager, suppress
from email.utils import parsedate_to_datetime
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import signal
import stat
import struct
import subprocess
import sys
import threading
import time
from urllib.parse import urljoin, urlsplit
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "backend/stage"))
import asset_mount

SOURCE = "c87614185fef57102b9c9dc1d44b5fa7a2a5d844"
CONVERSION = "c8164c030c555b1fac02f4c4eebecb28e028d4d4"
TRANSFER = "e131621951a82dcd3c6d1f9033ee8ca11965a5f301158750344ebd5ef3598368"
TREE = "c8b18c16efb3c07b8c818d17454aca9d290e5616a4601b7b9a58161c05d8b4fb"
LICENSES = "6f748e4b9db5f56b0ce68e0aff72baeea8c5924c5840d96a91f4c7b5f552fc66"
LICENSE = "CC-BY-4.0"
ID = r"[A-Za-z0-9_][A-Za-z0-9_-]{0,63}"
PNG_MAX = 8 * 1024 * 1024
INDEX_MAX = 16 * 1024 * 1024
VISIBLE_ALPHA = bytes(range(16, 256))
POSTERS = Path(__file__).resolve().with_name("simready_posters.mjs")
STUDIO = dict(
    stage="7d835b28096b94eb7d343b715ad53d18f44c3bf4",
    size=512,
    camera=dict(fov=26, yaw=-0.5, pitch=0.12, fit=0.9, distance="1/sin(13deg)"),
    lighting=dict(environment="RoomEnvironment", pmrem_sigma=0.04, key=[-1.2, 2.2, 2.6], intensity=0.7, color="white", tone="NeutralToneMapping"),
)
COUNT = 2428


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def blob(data):
    digest = hashlib.sha1(f"blob {len(data)}\0".encode())
    digest.update(data)
    return digest.hexdigest()


def pinned(path, digest):
    data = path.read_bytes()
    require(sha(data) == digest, f"wrong handoff: {path.name}")
    return data


def by_key(rows, key):
    result = {}
    for row in rows:
        value = row[key]
        require(value not in result, f"duplicate {key}")
        result[value] = row
    return result


def package(root, asset, row):
    record = json.loads((root / "packaging" / f"{asset}.json").read_bytes())
    raw = record["body_utf8"].encode()
    original = json.loads(raw)
    require(
        record["asset"] == asset
        and record["repo"] == "nvidia/simready-assets"
        and record["revision"] == row["revision"] == SOURCE
        and record["path"] == row["path"] == f"{asset}/com.nvidia.simready.packaging.json"
        and blob(raw) == record["git_blob_oid"] == row["oid"]
        and sha(raw) == row["sha256"]
        and original["package_id"] == row["package_id"],
        f"{asset}: official packaging",
    )
    license_id = original.get("license", "")
    require(license_id.isascii() and license_id.upper() == LICENSE and row["license"] == LICENSE, f"{asset}: license")
    return original["package_id"]


def private_directory(path: Path) -> Path:
    # Stage serves the web, media and songs trees as the same user, even through a root symlink.
    share = Path.home() / ".local/share/velody"
    roots = [share / "stage", share / "songs/stage", POSTERS.parents[2] / "backend/stage/web"]
    roots.extend(Path(os.environ[key]) for key in ("CUE_DATA", "CUE_TEXTURES") if key in os.environ)
    roots.extend(Path(os.environ[key]) for key in ("VELODY_STAGE_WEB", "XDG_CACHE_HOME") if os.environ.get(key))
    actual = path.resolve(strict=True)
    require(
        not {"materials", "cache", ".cache", "web", "media", "tiles"} & set(actual.parts)
        and not any(actual.is_relative_to(root.absolute()) or actual.is_relative_to(root.resolve()) for root in roots),
        "keep private producer state and ingest outside Stage serving roots",
    )
    return actual


def census(root):
    root = private_directory(root)
    # The sealed transfer is the exact, case-sensitive intersection, not a download receipt.
    transfer = by_key(map(json.loads, pinned(root / "transfer.jsonl", TRANSFER).splitlines()), "asset")
    licenses = by_key(map(json.loads, pinned(root / "licenses.jsonl", LICENSES).splitlines()), "asset")
    tree = by_key(json.loads(pinned(root / "sources/glb.tree.json", TREE)), "path")
    require(len(transfer) == COUNT and transfer.keys() == licenses.keys() and len({key.lower() for key in transfer}) == COUNT, "census membership")
    models = []
    for asset, row in transfer.items():
        require(re.fullmatch(ID, asset) and row["source"] == SOURCE and row["conversion"] == CONVERSION, "source pins")
        glb = row["glb"]
        entry = tree[f"glb/{asset}.glb"]
        obj = entry.get("lfs", entry)
        require(
            glb["path"] == entry["path"]
            and entry["type"] == "file"
            and glb["oid"] == entry["oid"]
            and glb["bytes"] == entry["size"] == obj["size"]
            and 11280 <= glb["bytes"] <= 41733732
            and glb["sha256"] == entry.get("lfs", {}).get("oid"),
            f"{asset}: web tree",
        )
        models.append(dict(asset=asset, bytes=glb["bytes"], oid=obj["oid"], license=LICENSE, package_id=package(root, asset, licenses[asset])))
    require(sum(m["bytes"] for m in models) == 2883979856 and sum(len(m["oid"]) == 64 for m in models) == 2168, "web totals")
    return models


def verified(data, model):
    asset = model["asset"]
    require(len(data) == model["bytes"], f"{asset}: GLB length")
    digest = sha(data)
    require((digest if len(model["oid"]) == 64 else blob(data)) == model["oid"], f"{asset}: GLB object ID")
    magic, version, length, size, kind = struct.unpack_from("<4sIII4s", data)
    require((magic, version, length, kind) == (b"glTF", 2, len(data), b"JSON") and size % 4 == 0 and size + 28 <= length, f"{asset}: GLB header")
    doc = json.loads(data[20 : 20 + size])
    n, kind = struct.unpack_from("<I4s", data, 20 + size)
    require(
        kind == b"BIN\0" and size + n + 28 == length and 0 <= n - doc["buffers"][0]["byteLength"] < 4 and doc["asset"]["version"] == "2.0" and doc["meshes"] and doc["scenes"], f"{asset}: GLB scene"
    )
    supported = {
        "EXT_meshopt_compression",
        "EXT_texture_webp",
        "KHR_mesh_quantization",
        "KHR_texture_transform",
        "KHR_materials_unlit",
        "KHR_materials_transmission",
        "KHR_materials_volume",
        "KHR_materials_ior",
        "KHR_materials_clearcoat",
        "KHR_materials_emissive_strength",
        "KHR_materials_specular",
    }
    require(
        set(doc.get("extensionsRequired", [])) <= supported
        and not any("uri" in b for b in doc["buffers"])
        and all("uri" not in im and 0 <= im["bufferView"] < len(doc["bufferViews"]) and im["mimeType"] in ("image/webp", "image/jpeg", "image/png") for im in doc.get("images", [])),
        f"{asset}: unsupported or external resource",
    )
    return dict(bytes=len(data), sha256=digest)


@contextmanager
def handle(path, flags, parent=None):
    if parent is not None:
        require(path not in ("", ".", "..") and "/" not in path, "not a single file name")
    fd = os.open(path, flags | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600, dir_fd=parent)
    try:
        if parent is not None:
            require(asset_mount.mount_id(fd) == asset_mount.mount_id(parent), "crossed mount")
        if not flags & os.O_DIRECTORY:
            info = os.fstat(fd)
            require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, "not a single regular file")
        yield fd
    finally:
        os.close(fd)


def read_at(root, name, cap):
    with handle(name, os.O_RDONLY, root) as fd:
        size = os.fstat(fd).st_size
        require(0 < size <= cap, f"{name}: invalid size")
        with open(fd, "rb", closefd=False) as stream:
            data = stream.read(size + 1)
        require(len(data) == size, f"{name}: short or growing file")
        return data


def save_new(root, name, data):
    with handle(name, os.O_CREAT | os.O_EXCL | os.O_WRONLY, root) as fd:
        with open(fd, "wb", closefd=False) as stream:
            stream.write(data)
            stream.flush()
            os.fsync(fd)


def encode(record):
    return (json.dumps(record, sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False) + "\n").encode()


def exists(root, name):
    try:
        os.stat(name, dir_fd=root, follow_symlinks=False)
    except FileNotFoundError:
        return False
    return True


def checkpoint(state, name, record):
    data = encode(record)
    try:
        existing = read_at(state, name, len(data))
    except FileNotFoundError:
        temp = f".{secrets.token_hex(16)}.tmp"
        save_new(state, temp, data)
        os.replace(temp, name, src_dir_fd=state, dst_dir_fd=state)
        os.fsync(state)
    else:
        require(data == existing, f"{name}: conflicting receipt")


def identity(fd):
    info = os.fstat(fd)
    return [asset_mount.mount_id(fd), info.st_dev, info.st_ino]


@contextmanager
def generation(args):
    state = args.state
    require(re.fullmatch(r"simready-" + CONVERSION[:8] + r"-v[1-9][0-9]{0,5}", args.generation), "unsafe generation")
    require(args.parent == args.mount / "velody/assets", "expected assets parent, not a subdirectory")
    require(
        state.is_absolute() and state == private_directory(state) and state.name == "producer" and state.parent == private_directory(args.ingest).parent and not state.is_relative_to(args.mount),
        "use a private local producer directory beside ingest",
    )
    create = args.action == "fetch" and not args.resume
    marker = "ownership.json"
    with handle(state, asset_mount.DIRECTORY) as local:
        info = os.fstat(local)
        require(info.st_uid == os.getuid() and not info.st_mode & 0o077, "producer state must be private")
        fcntl.flock(local, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.action in ("fetch", "render"):
            require(not exists(local, "manifest.json"), "generation already published")
        if create:
            require(not exists(local, marker), "already initialized")
        else:
            owner = json.loads(read_at(local, marker, 4096))
        with asset_mount.directory(args.parent, args.mount, args.source) as base:
            if create:
                os.mkdir(args.generation, 0o700, dir_fd=base)
            with handle(args.generation, asset_mount.DIRECTORY, base) as nas:
                current = dict(
                    transfer=TRANSFER,
                    generation=args.generation,
                    mount=str(args.mount),
                    source=args.source,
                    parent=str(args.parent),
                    base=identity(base),
                    directory=identity(nas),
                    state=identity(local),
                )
                if create:
                    checkpoint(local, marker, current)
                else:
                    require(current == owner, "generation ownership mismatch")
                yield local, nas


class Pacer:
    """One shared request-start budget, including redirects and retries."""

    def __init__(self):
        self.lock = threading.Lock()
        self.next = 0

    def wait(self):
        while True:
            with self.lock:
                now = time.monotonic()
                if self.next <= now:
                    self.next = now + 0.126
                    return
                delay = self.next - now
            time.sleep(delay)

    def observe(self, response, backoff):
        limit = re.search(r"\br=(\d+);\s*t=(\d+)", response.headers.get("RateLimit", ""))
        if limit and (int(limit[1]) <= 4 or response.status == 429):
            backoff = max(backoff, int(limit[2]) + 1)
        retry = response.headers.get("Retry-After")
        if retry:
            seconds = int(retry) if retry.isdigit() else parsedate_to_datetime(retry).timestamp() - time.time()
            backoff = max(backoff, seconds + 1)
        if backoff:
            with self.lock:
                self.next = max(self.next, time.monotonic() + backoff)
            print("HF", response.status, "pause seconds", round(backoff), flush=True)


def download(http, pacer, model):
    import urllib3

    asset = model["asset"]
    url = f"https://huggingface.co/datasets/codepawl/simready-glb/resolve/{CONVERSION}/glb/{asset}.glb"
    transient = {408, 429, 500, 502, 503, 504}
    for hop in range(5):
        target = urlsplit(url)
        require(
            target.scheme == "https"
            and target.username is None
            and target.password is None
            and (target.netloc in ("huggingface.co", "cdn-lfs.huggingface.co") or re.fullmatch(r"[a-z0-9.-]+\.hf\.co", target.netloc)),
            f"{asset}: non-HF redirect",
        )
        for attempt in range(3):
            pacer.wait()
            try:
                with http.request("GET", url, headers={"Accept-Encoding": "identity"}, redirect=False, retries=False, preload_content=False, timeout=urllib3.Timeout(connect=10, read=45)) as response:
                    status = response.status
                    pacer.observe(response, (2 ** (attempt + 1)) if status in transient else 0)
                    if status in transient and attempt < 2:
                        continue
                    if status in (301, 302, 303, 307, 308):
                        url = urljoin(url, response.headers["Location"])
                        break
                    require(status == 200, f"{asset}: HF status {status}")
                    return response.read(model["bytes"] + 1, decode_content=False)
            except (urllib3.exceptions.TimeoutError, urllib3.exceptions.ProtocolError) as exc:
                if attempt == 2:
                    raise RuntimeError(f"{asset}: HF {type(exc).__name__}") from None
                time.sleep(2 ** (attempt + 1))
            except urllib3.exceptions.HTTPError as exc:
                raise RuntimeError(f"{asset}: HF {type(exc).__name__}") from None
    raise ValueError(f"{asset}: HF redirect limit")


def fetch_one(state, nas, model, get):
    asset = model["asset"]
    name = asset + ".glb"
    receipt = name + ".json"
    try:
        stored = read_at(nas, name, model["bytes"])
    except FileNotFoundError:
        require(not exists(state, receipt), f"{asset}: previously verified GLB is missing")
        data = get(model)
        metadata = verified(data, model)
        save_new(nas, name, data)
        del data
        stored = read_at(nas, name, model["bytes"])
        require(len(stored) == metadata["bytes"] and sha(stored) == metadata["sha256"], f"{asset}: GLB read-back")
    else:
        metadata = verified(stored, model)
    checkpoint(state, receipt, dict(model, glb=metadata))
    return len(stored)


def fetch(state, nas, models):
    import urllib3

    pacer = Pacer()
    with urllib3.PoolManager() as http, ThreadPoolExecutor(max_workers=4) as workers:

        def one(model):
            return fetch_one(state, nas, model, lambda m: download(http, pacer, m))

        total = 0
        for n, size in enumerate(workers.map(one, models, buffersize=4), 1):
            total += size
            if n == 1 or n % 25 == 0 or n == len(models):
                print("verified GLBs", n, "/", len(models), "bytes", total, flush=True)


def studio():
    # The worker itself pins the complete Stage vendor import graph before launching Chromium.
    return dict(STUDIO, worker_sha256=sha(POSTERS.read_bytes()))


def pixels(data):
    """Decode only the poster worker's RGBA8, unfiltered, noninterlaced PNG profile."""
    require(0 < len(data) <= PNG_MAX and data[:8] == b"\x89PNG\r\n\x1a\n", "PNG signature")
    offset = 8
    chunks = {}
    for kind in (b"IHDR", b"IDAT", b"IEND"):
        size, tag = struct.unpack_from(">I4s", data, offset)
        end = offset + 8 + size
        require(tag == kind and end + 4 <= len(data) and zlib.crc32(memoryview(data)[offset + 4 : end]) == struct.unpack_from(">I", data, end)[0], "PNG chunk")
        chunks[kind] = memoryview(data)[offset + 8 : end]
        offset = end + 4
    require(offset == len(data) and not chunks[b"IEND"] and chunks[b"IHDR"] == struct.pack(">IIBBBBB", 512, 512, 8, 6, 0, 0, 0), "PNG profile")
    decoder = zlib.decompressobj()
    stride = 1 + 512 * 4
    rows = decoder.decompress(chunks[b"IDAT"], stride * 512 + 1)
    require(len(rows) == stride * 512 and decoder.eof and not decoder.unused_data and not any(rows[::stride]), "PNG scanlines")
    digest = hashlib.sha256()
    left = top = 512
    right = bottom = visible = 0
    for y in range(512):
        row = memoryview(rows)[y * stride + 1 : (y + 1) * stride]
        digest.update(row)
        alpha = bytes(row[3::4])
        if ink := alpha.lstrip(b"\0"):
            left, right = min(left, 512 - len(ink)), max(right, len(alpha.rstrip(b"\0")))
            top, bottom = min(top, y), y + 1
            visible += len(alpha) - len(alpha.translate(None, VISIBLE_ALPHA))
    require(visible >= 64 and max(right - left, bottom - top) >= 256 and min(left, top, 512 - right, 512 - bottom) >= 8, "blank or clipped poster")
    return digest.hexdigest(), [left, top, right, bottom]


def validate_draw(asset, glb, png, draw):
    require(draw["asset"] == asset and draw["sha256"] == glb["sha256"] and "NVIDIA" in draw["renderer"] and "SwiftShader" not in draw["renderer"], f"{asset}: draw source")
    require(pixels(png) == (draw["rgba_sha256"], draw["bounds"]), f"{asset}: draw pixels or bounds")
    return dict(bytes=len(png), sha256=sha(png))


def deadline(signum, frame):
    raise TimeoutError("poster worker deadline")


class Posters:
    """One request in flight. Timeout covers writing the GLB as well as reading the answer."""

    worker = None

    def close(self):
        worker, self.worker = self.worker, None
        if worker is not None:
            if worker.stdin is not None:
                with suppress(BrokenPipeError):
                    worker.stdin.close()
            if worker.stdout is not None:
                worker.stdout.close()
            try:
                worker.wait(timeout=10)
            except subprocess.TimeoutExpired:
                worker.kill()
                worker.wait(timeout=5)

    def request(self, data):
        if self.worker is None:
            self.worker = subprocess.Popen(["node", str(POSTERS)], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        worker = self.worker
        if worker.stdin is None or worker.stdout is None:
            raise RuntimeError("poster worker pipes unavailable")
        old = signal.signal(signal.SIGALRM, deadline)
        try:
            signal.alarm(90)
            worker.stdin.write(struct.pack("<I", len(data)))
            worker.stdin.write(data)
            worker.stdin.flush()
            line = worker.stdout.readline(PNG_MAX * 4 // 3 + 4096)
            if not line or (not line.endswith(b"\n") and len(line) < PNG_MAX * 4 // 3 + 4096):
                raise EOFError("poster worker exited")
            require(line.endswith(b"\n"), "poster reply too large")
            return json.loads(line)
        except TimeoutError:
            worker.kill()
            raise
        finally:
            signal.alarm(0)
            signal.signal(signal.SIGALRM, old)

    def draw(self, asset, data, glb):
        try:
            result = self.request(data)
        except BrokenPipeError, EOFError:
            self.close()
            print(asset, "poster worker exited; retrying once", file=sys.stderr, flush=True)
            result = self.request(data)
        if "error" in result:
            raise ValueError(f"{asset}: poster worker: {str(result['error'])[:200]}")
        require(set(result) == {"sha256", "rgba_sha256", "png", "bounds", "renderer"}, f"{asset}: poster protocol")
        png = base64.b64decode(result.pop("png"), validate=True)
        result["asset"] = asset
        validate_draw(asset, glb, png, result)
        return png, result


def source_bytes(state, nas, model):
    name = model["asset"] + ".glb"
    data = read_at(nas, name, model["bytes"])
    glb = verified(data, model)
    require(read_at(state, name + ".json", 4096) == encode(dict(model, glb=glb)), f"{name}: source receipt")
    return data, glb


def pair(state, nas, model, settings, renderer=None):
    asset = model["asset"]
    data, glb = source_bytes(state, nas, model)
    name = asset + ".png"
    receipt = name + ".json"
    if renderer is not None and not exists(state, receipt):
        png, draw = renderer.draw(asset, data, glb)
        # A crash after the exclusive write may have left bytes but no receipt.
        if not exists(nas, name):
            save_new(nas, name, png)
        stored = read_at(nas, name, PNG_MAX)
        require(png == stored, f"{asset}: PNG read-back mismatch")
        meta = validate_draw(asset, glb, stored, draw)
        checkpoint(state, receipt, dict(draw=draw, png=meta, studio=settings))
    else:
        record = json.loads(read_at(state, receipt, 8192))
        require(record["studio"] == settings, f"{asset}: changed renderer")
        meta = validate_draw(asset, glb, read_at(nas, name, PNG_MAX), record["draw"])
        require(record["png"] == meta, f"{asset}: poster receipt")
    return dict(asset=asset, package_id=model["package_id"], license=model["license"], oid=model["oid"], glb=glb, png=meta, poster_method="rendered")


def stem(model):
    fields = ("simready-v1", model["asset"], model["glb"]["sha256"], model["png"]["sha256"])
    return "3d-" + sha("\0".join(fields).encode())[:12]


def check_stems(models, legacy, previous):
    seen = set()
    for model in models:
        key = stem(model)
        require(key not in seen, f"{key}: duplicate stem")
        seen.add(key)
        require(not any(exists(legacy, key + ext) for ext in (".glb", ".png")), f"{key}: legacy collision")
        if key in previous:
            require(all(previous[key][field] == model[field] for field in ("asset", "glb", "png")), f"{key}: reused stem")


def unique_object(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate alias field or asset")
    return result


def aliases(path, models):
    names = json.loads(path.read_bytes(), object_pairs_hook=unique_object)
    require(isinstance(names, dict) and names.keys() <= {model["asset"] for model in models}, "unknown alias asset")
    for asset, row in names.items():
        require(
            set(row) == {"ko", "en"} and all(isinstance(words, list) and all(isinstance(word, str) and word.strip() and word.isprintable() for word in words) for words in row.values()),
            f"{asset}: invalid aliases",
        )
    return names


def shared_posters(state, nas, models, records, renderer, publish):
    groups = defaultdict(list)
    for model, record in zip(models, records, strict=True):
        groups[record["png"]["sha256"]].append((model, record))
    for group in groups.values():
        if len({record["glb"]["sha256"] for _, record in group}) > 1:
            for model, record in group:
                asset = model["asset"]
                data, glb = source_bytes(state, nas, model)
                _, fresh = renderer.draw(asset, data, glb)
                require(validate_draw(asset, glb, read_at(nas, asset + ".png", PNG_MAX), fresh) == record["png"], f"{asset}: shared poster")
                if publish:
                    checkpoint(state, asset + ".fresh.json", fresh)
                else:
                    previous = json.loads(read_at(state, asset + ".fresh.json", 8192))
                    require(all(previous[k] == fresh[k] for k in ("asset", "sha256", "rgba_sha256", "bounds")), f"{asset}: shared draw changed")
                print("fresh shared draw", asset, fresh["rgba_sha256"], flush=True)


def finish(args, state, nas, models, records, renderer):
    require(len(records) == COUNT and len({m["asset"].lower() for m in records}) == COUNT, "incomplete generation")
    names = aliases(args.names, records)
    for record in records:
        record.update(names.get(record["asset"], dict(ko=[], en=[])))
    shared_posters(state, nas, models, records, renderer, args.action == "finish")
    previous = {}
    if args.previous:
        for old in json.loads(args.previous.read_bytes())["models"]:
            require(stem(old) not in previous, "duplicate previous stem")
            previous[stem(old)] = old
    with handle(args.legacy, asset_mount.DIRECTORY) as legacy:
        check_stems(records, legacy, previous)
    manifest = dict(version=1, generation=args.generation, source_revision=SOURCE, conversion_revision=CONVERSION, models=records)
    data = encode(manifest)
    require(len(data) <= INDEX_MAX, "manifest too large")
    # Refuse a replaced generation even if the original descriptor is still readable.
    with asset_mount.directory(args.parent / args.generation, args.mount, args.source) as current:
        require(identity(current) == identity(nas), "generation changed before publication")
    notice = dict(
        credit="NVIDIA Corporation, SimReady Assets; CodePawl GLB conversion and optimization; poster rendering by Velody; CC BY 4.0",
        license="https://creativecommons.org/licenses/by/4.0/",
        original=f"https://huggingface.co/datasets/nvidia/simready-assets/tree/{SOURCE}/{{asset}}",
        conversion=f"https://huggingface.co/datasets/codepawl/simready-glb/blob/{CONVERSION}/glb/{{asset}}.glb",
    )
    if args.action == "finish":
        checkpoint(state, "notice.json", notice)
    require(read_at(state, "notice.json", 4096) == encode(notice), "missing or changed notice")
    if args.action == "finish":
        checkpoint(state, args.index.name, manifest)
    require(read_at(state, args.index.name, INDEX_MAX) == data, "manifest does not match verified generation")
    print("verified manifest", sha(data), "models", len(records), "GLB bytes", sum(m["glb"]["bytes"] for m in records), "PNG bytes", sum(m["png"]["bytes"] for m in records), flush=True)


def prior_workers(pins, count):
    """Inclusive endpoints in the checksum-pinned transfer order, never an allowlist of interchangeable workers."""
    previous = []
    for pin in pins:
        match = re.fullmatch(r"([1-9][0-9]{0,3}):([a-f0-9]{64})", pin)
        if match is None or not len(previous) < int(match[1]) <= count:
            raise ValueError("expected increasing --prior-worker END:SHA256")
        previous.extend([match[2]] * (int(match[1]) - len(previous)))
    return previous


def posters(args, state, nas, models):
    settings = studio()
    if args.worker_sha256 is not None:
        require(args.worker_sha256 == settings["worker_sha256"], "current poster worker digest mismatch")
    previous = prior_workers(args.prior_worker, len(models))
    render = args.action == "render"
    with closing(Posters()) as worker:
        records = []
        for n, model in enumerate(models, 1):
            if n <= len(previous):
                # Never draw or issue a receipt on behalf of an older worker.
                expected = dict(settings, worker_sha256=previous[n - 1])
                records.append(pair(state, nas, model, expected))
            else:
                records.append(pair(state, nas, model, settings, worker if render else None))
            if n == 1 or n % 25 == 0 or n == len(models):
                print("verified pairs", n, "/", len(models), flush=True)
        if not render:
            finish(args, state, nas, models, records, worker)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["check", "fetch", "render", "finish", "verify"], help="check census; fetch GLBs; render missing posters; finish publishes; verify compares without writes")
    parser.add_argument("--ingest", type=Path, required=True)
    parser.add_argument("--state", type=Path, help="existing mode 0700 producer directory next to ingest")
    parser.add_argument("--mount", type=Path)
    parser.add_argument("--source")
    parser.add_argument("--parent", type=Path)
    parser.add_argument("--generation")
    parser.add_argument("--names", type=Path, help="reviewed sparse aliases by asset ID")
    parser.add_argument("--index", type=Path, help="private output: manifest.json inside --state")
    parser.add_argument("--legacy", type=Path, help="existing materials directory for collision checks (read only)")
    parser.add_argument("--previous", type=Path, help="previous private index if replacing an earlier generation")
    parser.add_argument("--prior-worker", action="append", default=[], metavar="END:SHA256", help="require existing poster receipts through this inclusive transfer position; repeat in order")
    parser.add_argument("--worker-sha256", help="require this exact current poster worker file digest")
    parser.add_argument("--resume", action="store_true", help="fetch into this state’s already owned generation")
    parser.add_argument("--limit", type=int, help="only process the first N IDs, never publish")
    args = parser.parse_args()
    if args.action in ("check", "fetch") and (args.prior_worker or args.worker_sha256 is not None):
        parser.error("worker pins apply only to render, finish and verify")
    if args.action != "check" and not all((args.state, args.mount, args.source, args.parent, args.generation)):
        parser.error("supply --state, --mount, --source, --parent, --generation")
    if args.limit is not None and not 1 <= args.limit <= COUNT:
        parser.error("invalid limit")
    if args.resume and args.action != "fetch":
        parser.error("--resume is fetch-only; render automatically validates and resumes")
    if args.action in ("finish", "verify") and (args.limit or not args.legacy or not args.names or args.index != args.state / "manifest.json"):
        parser.error("supply --legacy, --names and --index STATE/manifest.json with no --limit")
    models = census(args.ingest)
    print("pinned census", len(models), "official licenses and web object IDs", flush=True)
    if args.action == "check":
        return
    with generation(args) as (state, nas):
        if args.action == "fetch":
            fetch(state, nas, models[: args.limit])
        else:
            posters(args, state, nas, models[: args.limit])


if __name__ == "__main__":
    main()
