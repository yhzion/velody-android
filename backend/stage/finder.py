"""Finds the true look of a named thing: photographs, and ready-made 3D models from public libraries.

Names decide what is considered, eyes decide what is taken: a candidate must carry the name in its own title, and a
vision model must then recognise the thing in it. Whatever fails either test is not shown; finding nothing is an answer.

`python3 finder.py prepare` builds the catalogue of 3D models once (about 800,000 of them, several minutes).
`python3 finder.py "Red panda" "레서판다"` tries both searches from the command line.
"""
from __future__ import annotations

import atexit
import base64
import contextlib
import csv
import gzip
import hashlib
import html
import http.client
import io
import ipaddress
import json
import logging
import math
import os
import re
import shutil
import signal
import socket
import sqlite3
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unicodedata
import urllib.parse
import urllib.request
import zipfile
from concurrent.futures import FIRST_COMPLETED, Future, ProcessPoolExecutor, ThreadPoolExecutor, wait
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw, ImageFont, ImageOps
from websockets.sync.client import connect

import model_choice
import painter
import photo_choice
from common import DATA, MATERIALS, WEB
from models import API_KEY, CHAT_URL, EFFORT, provider
from spared import spared

log = logging.getLogger("finder")
FINDER = DATA / "finder"
RAW = FINDER / "raw"
CATALOGUE = FINDER / "models.db"
HF = "https://huggingface.co/datasets/"
NASA = "https://raw.githubusercontent.com/nasa/NASA-3D-Resources/master/"
KHRONOS = "https://raw.githubusercontent.com/KhronosGroup/glTF-Sample-Assets/main/Models/"
POKEMON = "https://raw.githubusercontent.com/Pokemon-3D-api/assets/main/"
SMITHSONIAN = "https://3d-api.si.edu/"
HEAVIEST = 60_000_000  # bytes; anything larger cannot arrive in time
BIN = FINDER / "bin"  # gltfpack and a small Draco decoder, put there by prepare()
SMALL_WORDS = {"the", "a", "an", "of", "and", "de", "la", "in", "at"}
H = math.sqrt(0.5)
SIDES = [[0, 0, 0, 1], [0, H, 0, H], [0, 1, 0, 0], [0, -H, 0, H]]  # quarter turns that bring each side of a thing to the front
TOPS = [[H, 0, 0, H], [0.5, 0.5, 0.5, 0.5], [0, H, H, 0], [0.5, -0.5, -0.5, 0.5]]  # the same for a thing that was modelled lying down: its face is above
ENCYCLOPEDIA = {"en": "Wikipedia", "ko": "위키백과"}
CLEAN = {*ENCYCLOPEDIA.values(), "Wikimedia Commons", "포켓몬 공식 일러스트"}  # they take no pictures with a mark on them
POSE = (-0.5, 0.12)  # how a thing first stands on the stage (web/solids.js)
CALLER = {"User-Agent": "velody/1.1 (https://github.com/yhzion/velody-android; personal assistant)"}  # Wikimedia turns away callers without an address
PATIENCE = 6.0  # seconds
FREED_BY = 7.5  # seconds after which photos keep their background: whoever looks them up waits little longer (lookup.PHOTO_PATIENCE), and one that comes too late is not seen at all
STOCK = re.compile(r"alamy|shutterstock|istock|gettyimages|dreamstime|freepik|depositphotos|123rf|png|adobe|vecteezy")  # they print their name across the picture
UNTRUE = {"https://sketchfab.com/3d-models/a8e7e10f005f4baab0a2f5079d759fcd"}  # an elephant with the curled tusks of a mammoth; the fast model does not see it
searches = ThreadPoolExecutor(4)
searching: dict[str, Future] = {}
search_lock = threading.Lock()
helpers = ThreadPoolExecutor(48)  # nothing that runs here may wait for something else that runs here
askers = ThreadPoolExecutor(32)  # questions to the model, and nothing else


def _outside(address, *more, **kw) -> socket.socket:
    """A connection to the public internet. Addresses come from strangers' pages and must not lead to a service in this house."""
    link = socket.create_connection(address, *more, **kw)
    if not ipaddress.ip_address(link.getpeername()[0]).is_global:
        link.close()
        raise PermissionError(f"{address[0]} is not on the public internet")
    return link


class _Http(http.client.HTTPConnection):
    def __init__(self, *args, **kw):
        super().__init__(*args, **kw)
        self._create_connection = _outside


class _Https(http.client.HTTPSConnection):
    def __init__(self, *args, **kw):
        super().__init__(*args, **kw)
        self._create_connection = _outside


class _HttpHandler(urllib.request.HTTPHandler):
    def http_open(self, req):
        return self.do_open(_Http, req)


class _HttpsHandler(urllib.request.HTTPSHandler):
    def https_open(self, req):
        return self.do_open(_Https, req)


internet = urllib.request.OpenerDirector()  # knows the web and nothing else: no files, no ftp
for handler in (_HttpHandler, _HttpsHandler, urllib.request.HTTPRedirectHandler, urllib.request.HTTPDefaultErrorHandler,
                urllib.request.HTTPErrorProcessor, urllib.request.UnknownHandler):
    internet.add_handler(handler())


def fetch(url: str, timeout: float = 10, limit: int = HEAVIEST) -> bytes:
    """The whole of a file from the public internet, or an exception: never half of it, never longer than `timeout`."""
    end = time.monotonic() + timeout
    data = bytearray()
    with internet.open(urllib.request.Request(urllib.parse.quote(url, safe="%/:=&?~#+!$,;'@()*[]"), headers=CALLER), timeout=timeout) as r:
        while part := r.read1(1 << 20):
            data += part
            if len(data) > limit:
                raise ValueError(f"larger than {limit} bytes")
            if time.monotonic() > end:
                raise TimeoutError("too slow")
        if r.length:
            raise ConnectionError("broken off")
    return bytes(data)


def store(name: str, data: bytes) -> None:
    """Puts a file among the materials whole or not at all, also when two searches bring the same one."""
    with tempfile.NamedTemporaryFile(dir=MATERIALS, prefix=name, suffix=".part", delete=False) as part:
        part.write(data)
    os.chmod(part.name, 0o644)
    os.replace(part.name, MATERIALS / name)


def program(name: str, elsewhere: str) -> str:
    """A program from the PATH, or the newest one of its usual place in the home folder."""
    return shutil.which(name) or str(max(Path.home().glob(elsewhere)))


def node() -> str:
    return program("node", ".nvm/versions/node/*/bin/node")


def ask_json(url: str, timeout: float = 10):
    return json.loads(fetch(url, timeout))


# ---- the catalogue of models: (source, name, tags, about, url, page, thumb, by, license, bytes, faces, likes)

def _objaverse_shard(f: str) -> list[tuple]:
    rows = []
    for uid, v in json.load(gzip.open(f)).items():
        glb = (v.get("archives") or {}).get("glb") or {}
        if not 20_000 < (glb.get("size") or 0) < HEAVIEST or (glb.get("faceCount") or 0) < 100 or v.get("isAgeRestricted"):
            continue
        shots = sorted(v["thumbnails"]["images"], key=lambda i: abs(i["width"] - 480))
        words = " ".join([t["name"] for t in v["tags"]] + [c["name"] for c in v["categories"]])
        rows.append((uid, v["name"], words[:300], (v.get("description") or "")[:240], v["viewerUrl"], shots[0]["url"] if shots else "",
                     v["user"]["displayName"], v.get("license") or "", glb["size"], glb["faceCount"],
                     v["likeCount"] * (3 if v.get("staffpickedAt") else 1)))
    return rows


def _objaverse():
    """Objaverse 1.0: the freely licensed models of Sketchfab, kept downloadable without an account."""
    RAW.mkdir(parents=True, exist_ok=True)

    def get(path: str) -> Path:
        f = RAW / Path(path).name
        if not f.is_file():
            part = f.with_suffix(".part")
            part.write_bytes(fetch(HF + path, 300, 2_000_000_000))
            part.rename(f)
        return f

    listing = ask_json("https://huggingface.co/api/datasets/allenai/objaverse/tree/main/metadata")
    with ThreadPoolExecutor(12) as pool:
        shards = list(pool.map(lambda e: str(get("allenai/objaverse/resolve/main/" + e["path"])), listing))
    paths = json.load(gzip.open(get("allenai/objaverse/resolve/main/object-paths.json.gz")))
    seen = {u: c for c, us in json.load(gzip.open(get("allenai/objaverse/resolve/main/lvis-annotations.json.gz"))).items() for u in us}
    with open(get("tiange/Cap3D/resolve/main/Cap3D_automated_Objaverse_full.csv"), newline="") as f:
        captions = {row[0]: row[1] for row in csv.reader(f) if len(row) > 1}
    with ProcessPoolExecutor(12) as pool:
        for rows in pool.map(_objaverse_shard, shards):
            for uid, name, tags, about, page, thumb, by, licence, size, faces, likes in rows:
                if uid in paths:
                    kind = seen.get(uid, "").replace("_", " ")
                    yield ("Sketchfab", name, f"{kind} {tags}", f"{captions.get(uid, '')} {about}", HF + "allenai/objaverse/resolve/main/" + paths[uid],
                           page, thumb, by, "CC " + licence.upper().replace("CC0", "0"), size, faces, likes)


def _nasa():
    tree = ask_json("https://api.github.com/repos/nasa/NASA-3D-Resources/git/trees/master?recursive=1", 60)["tree"]
    shots = {Path(e["path"]).parent.as_posix(): e["path"] for e in tree if e["path"].lower().endswith((".png", ".jpg"))}
    exact = {e["path"].rsplit(".", 1)[0]: e["path"] for e in tree if e["path"].lower().endswith((".png", ".jpg"))}
    for e in tree:
        p = e["path"]
        if p.lower().endswith(".glb") and e["size"] < HEAVIEST:
            shot = exact.get(p[:-4]) or shots.get(Path(p).parent.as_posix())
            yield ("NASA", Path(p).stem, "nasa space spacecraft", Path(p).parent.name, NASA + p, "https://github.com/nasa/NASA-3D-Resources",
                   NASA + shot if shot else "", "NASA", "NASA media guidelines", e["size"], 0, 60)


def _smithsonian():
    def rows(**query):
        start = 0
        while found := ask_json(f"{SMITHSONIAN}api/v1.0/content/file/search?" + urllib.parse.urlencode({**query, "rows": 1000, "start": start}), 90)["rows"]:
            yield from found
            start += 1000

    shots = {r["content"]["model_url"]: r["content"]["uri"] for r in rows(file_type="jpg") if r["content"].get("quality") == "Low"}
    done = set()
    for r in rows(file_type="glb"):
        c = r["content"]
        if c.get("usage") == "App3D" and c["model_url"] not in done:  # the one file that holds the whole thing, about 100k faces
            done.add(c["model_url"])
            url = SMITHSONIAN + "content/document/" + c["model_url"] + "/" + c["uri"].rsplit("/", 1)[-1]
            yield ("Smithsonian", r["title"], "smithsonian museum", "", url, "https://3d.si.edu/", shots.get(c["model_url"], ""),
                   "Smithsonian Institution", "Smithsonian Open Access", 4_000_000, 100_000, 40)


def _polyhaven():
    for key, v in ask_json("https://api.polyhaven.com/assets?t=models", 60).items():
        yield ("Poly Haven", v["name"], " ".join(v["tags"] + v["categories"]), v.get("description") or "", "polyhaven:" + key,
               "https://polyhaven.com/a/" + key, f"https://cdn.polyhaven.com/asset_img/thumbs/{key}.png?width=480&height=480",
               ", ".join(v["authors"]), "CC 0", 6_000_000, v.get("polycount") or 0, 60)


def _khronos():
    def one(m: dict):
        about = ask_json(f"{KHRONOS}{m['name']}/metadata.json")
        glb = m["variants"].get("glTF-Binary")
        return glb and ("Khronos", m["label"], " ".join(m["tags"]), about.get("summary") or "", f"{KHRONOS}{m['name']}/glTF-Binary/{glb}",
                        "https://github.com/KhronosGroup/glTF-Sample-Assets", f"{KHRONOS}{m['name']}/{m['screenshot']}",
                        about["legal"][0]["artist"], about["legal"][0]["license"], 6_000_000, 0, 20)

    with ThreadPoolExecutor(8) as pool:
        yield from filter(None, pool.map(one, ask_json(KHRONOS + "model-index.json")))


def _pokemon():
    """Every Pokémon by its number, with the names it has in English and Korean."""
    names: dict[str, dict[str, str]] = {}
    for row in csv.DictReader(fetch("https://raw.githubusercontent.com/PokeAPI/pokeapi/master/data/v2/csv/pokemon_species_names.csv").decode().splitlines()):
        if row["local_language_id"] in ("3", "9"):  # Korean, English
            names.setdefault(row["pokemon_species_id"], {})[row["local_language_id"]] = row["name"]
    for e in ask_json("https://api.github.com/repos/Pokemon-3D-api/assets/git/trees/main?recursive=1", 60)["tree"]:
        m = re.fullmatch(r"models/opt/regular/(\d+)\.glb", e["path"])
        if m and m[1] in names:
            n = names[m[1]]
            yield ("Pokémon 3D API", n["9"], f"pokemon 포켓몬 {n.get('3', '')}", f"number {m[1]}", POKEMON + e["path"], "https://github.com/Pokemon-3D-api/assets",
                   artwork(m[1]), "Pokémon 3D API", "CC BY, © Pokémon", e["size"], 0, 500)


def artwork(number: str) -> str:
    return f"https://raw.githubusercontent.com/PokeAPI/sprites/master/sprites/pokemon/other/official-artwork/{number}.png"


UNDRACO = """import { NodeIO } from '@gltf-transform/core';
import { ALL_EXTENSIONS } from '@gltf-transform/extensions';
import draco3d from 'draco3dgltf';
const io = new NodeIO().registerExtensions(ALL_EXTENSIONS).registerDependencies({ 'draco3d.decoder': await draco3d.createDecoderModule() });
const doc = await io.read(process.argv[2]);
for (const e of doc.getRoot().listExtensionsUsed()) if (e.extensionName === 'KHR_draco_mesh_compression') e.dispose();
await io.write(process.argv[3], doc);
"""


def prepare_tools() -> None:
    BIN.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(io.BytesIO(fetch("https://github.com/zeux/meshoptimizer/releases/download/v1.3/gltfpack-ubuntu.zip", 60))) as z:
        z.extract("gltfpack", BIN)
    (BIN / "gltfpack").chmod(0o755)
    (BIN / "undraco.mjs").write_text(UNDRACO)
    bin_dir = Path(node()).parent
    subprocess.run([str(bin_dir / "npm"), "install", "--silent", "--prefix", str(BIN), "@gltf-transform/core@4", "@gltf-transform/extensions@4", "draco3dgltf@1"], stdin=subprocess.DEVNULL,
                   check=True, timeout=600, env={**os.environ, "PATH": f"{bin_dir}:{os.environ['PATH']}"})


def prepare() -> None:
    prepare_tools()
    part = CATALOGUE.with_suffix(".part")
    part.unlink(missing_ok=True)
    db = sqlite3.connect(part)
    db.executescript("""create table model(id integer primary key, source, name, tags, about, url, page, thumb, by, license, bytes int, faces int, likes int);
        create virtual table words using fts5(name, tags, about, content='model', content_rowid='id', tokenize='porter unicode61 remove_diacritics 2');""")
    for source in (_pokemon, _nasa, _smithsonian, _polyhaven, _khronos, _objaverse):
        before = db.total_changes
        db.executemany("insert into model(source,name,tags,about,url,page,thumb,by,license,bytes,faces,likes) values(?,?,?,?,?,?,?,?,?,?,?,?)", source())
        db.commit()
        log.info("%s: %d models", source.__name__[1:], db.total_changes - before)
    db.execute("insert into words(words) values('rebuild')")
    db.execute("insert into words(words) values('optimize')")
    db.commit()
    db.close()
    part.rename(CATALOGUE)
    shutil.rmtree(RAW)
    shutil.rmtree(FINDER / "known", ignore_errors=True)


# ---- eyes: a fast vision model looks at small pictures laid out on one numbered sheet

def sheet(pictures: list[Image.Image], columns: int, cell: int) -> bytes:
    rows = -(-len(pictures) // columns)
    board = Image.new("RGB", (columns * cell, rows * cell), "#8a8f98")
    pen = ImageDraw.Draw(board)
    for i, picture in enumerate(pictures):
        x, y = i % columns * cell, i // columns * cell
        small = ImageOps.contain(picture.convert("RGBA"), (cell - 6, cell - 6))
        board.paste(small, (x + (cell - small.width) // 2, y + (cell - small.height) // 2), small)
        pen.rectangle((x, y, x + 34, y + 26), fill="black")
        pen.text((x + 17, y + 13), str(i + 1), fill="white", anchor="mm", font=ImageFont.load_default(20))
    out = io.BytesIO()
    board.save(out, "JPEG", quality=85)
    return out.getvalue()


def ask(question: str, picture: bytes | None = None, patience: float = 5) -> dict:
    """One question to the fast model, about 0.6 s. The answer is the JSON object asked for.

    Now and then a question gets stuck for many seconds; the same question asked again comes back at once. When a model fails, the next one that stands in for it is asked."""
    end, line = time.monotonic() + patience, iter(model_choice.pool("eyes"))
    model = next(line)
    tries, again, failure = {askers.submit(_ask, question, picture, patience, model)}, False, None
    while True:
        rest = max(0, end - time.monotonic())
        done, tries = wait(tries, rest if again else min(rest, 1.6), FIRST_COMPLETED)
        for d in done:
            if not (failure := d.exception()):
                return d.result()
        if not tries:  # it has failed, not stalled
            if rest <= 0.5 or (model := next(line, None)) is None:
                raise failure or TimeoutError("the model did not answer")
            tries, again = {askers.submit(_ask, question, picture, rest, model)}, False
        elif not again and rest > 0.5:
            tries.add(askers.submit(_ask, question, picture, rest, model))
            again = True
        elif time.monotonic() >= end:
            raise TimeoutError("the model did not answer")


def _ask(question: str, picture: bytes | None, patience: float, model: str) -> dict:
    effort = EFFORT.get(provider(model), "none")
    if effort != "none":  # it thinks unseen, for longer than there is, unless it is told not to
        question += "\nDecide at once and answer without thinking it over: the first character of your answer is {."
    content: list[dict] = [{"type": "text", "text": question}]
    if picture:
        content.insert(0, {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64," + base64.b64encode(picture).decode()}})
    body = model_choice.shaped({"model": model, "max_tokens": 900, "reasoning_effort": effort, **({"temperature": 0} if effort == "none" else {}),
                                "messages": [{"role": "user", "content": content}]})
    req = urllib.request.Request(CHAT_URL, data=json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json", "Authorization": f"Bearer {API_KEY}"})
    with urllib.request.urlopen(req, timeout=patience) as r:
        said = json.load(r)["choices"][0]["message"]["content"] or ""
    return json.loads(re.search(r"\{.*\}", said, re.S)[0])


# ---- searching the catalogue

def words_of(text: str) -> list[str]:
    spaced = re.sub(r"(?<=[a-z])(?=[A-Z])", " ", unicodedata.normalize("NFKD", text))
    found = re.findall(r"\w+", "".join(c for c in spaced if not unicodedata.combining(c)).lower())
    return [re.sub(r"(?<=\w{3})s$", "", w) for w in found if w not in SMALL_WORDS]


def candidates(names: list[str], n: int) -> list[dict]:
    """Models that carry one of these names, the most fitting, best loved and lightest first."""
    db = sqlite3.connect(f"file:{CATALOGUE}?mode=ro", uri=True)
    db.row_factory = sqlite3.Row
    best: dict[int, tuple[float, dict]] = {}
    for name in names:
        want = words_of(name)
        if not want:
            continue
        for r in db.execute("""select model.*, bm25(words, 10, 3, 1) as far from words join model on model.id = words.rowid
                               where words match ? order by far - 1.5 * ln(likes + 1) limit 300""", (" ".join(f'"{w}"' for w in want),)):
            has = words_of(r["name"])
            named = sum(w in has for w in want) / len(want)
            if named < 0.5 or r["page"] in UNTRUE:
                continue
            score = 6 * named + 4 * named * len(want) / max(len(has), len(want)) + 1.1 * math.log(r["likes"] + 1) - r["bytes"] / 15e6
            if score > best.get(r["id"], (-99,))[0]:
                best[r["id"]] = (score, dict(r))
    db.close()
    return [r for _, r in sorted(best.values(), key=lambda x: -x[0])[:n]]


def also_called(name_en: str, name_ko: str) -> list[str] | None:
    """The other English names under which people file this very thing; None if nobody could say."""
    try:
        said = ask(f'Thing: "{name_en}" ({name_ko}). Answer with JSON only: {{"names": [up to 4 short English titles, 1-3 words each, under which people '
                   "publish 3D models of exactly this thing: usual name, spelling variants, the plain name without maker, model year or brackets if it stays "
                   "unmistakable. Never a broader kind, a part, or a similar thing]}", patience=2.5)
        return [n for n in said["names"] if isinstance(n, str)]
    except Exception as exc:  # noqa: BLE001  its own name is enough to go on
        log.info("no other names for %s: %s", name_en, exc)
        return None


# ---- making a model fit for the phone

class Unfit(Exception):
    """This model will never do, however often it is asked for."""


def split_glb(data: bytes) -> tuple[dict, bytes]:
    size = struct.unpack_from("<I", data, 12)[0]
    return json.loads(data[20:20 + size]), data[20 + size:]


def join_glb(tree: dict, rest: bytes) -> bytes:
    text = json.dumps(tree, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    return struct.pack("<4sIIII", b"glTF", 2, 20 + len(text) + len(rest), len(text), 0x4E4F534A) + text + rest


def bring(model: dict, folder: Path) -> Path:
    """Downloads a model as it was published; returns the file to start from."""
    if not model["url"].startswith("polyhaven:"):
        f = folder / "raw.glb"
        f.write_bytes(fetch(model["url"], 12))
        return f
    files = ask_json("https://api.polyhaven.com/files/" + model["url"].split(":")[1])["gltf"]["1k"]["gltf"]
    parts = {"raw.gltf": files["url"], **{name: v["url"] for name, v in files["include"].items()}}
    for name in parts:
        (folder / name).parent.mkdir(exist_ok=True)
    with ThreadPoolExecutor(8) as pool:
        for name, data in zip(parts, pool.map(fetch, parts.values())):
            (folder / name).write_bytes(data)
    return folder / "raw.gltf"


def lighten(raw: Path) -> bytes:
    """Meshopt geometry of at most about 300,000 triangles, WebP textures of at most 2048, one animation."""
    textures, faces = 4, 0
    if raw.suffix == ".glb":
        tree, rest = split_glb(raw.read_bytes())
        if "KHR_draco_mesh_compression" in tree.get("extensionsUsed", []):
            subprocess.run([node(), str(BIN / "undraco.mjs"), str(raw), str(raw)], stdin=subprocess.DEVNULL, check=True, timeout=20, capture_output=True)
            tree, rest = split_glb(raw.read_bytes())
        textures = len(tree.get("images", []))
        index = tree.get("accessors", [])
        faces = sum(index[p["indices"]]["count"] // 3 for m in tree.get("meshes", []) for p in m["primitives"] if "indices" in p)
        if moves := tree.get("animations"):
            calm = [a for a in moves if re.search(r"idle|stand|breath|fly|swim|hover", a.get("name", ""), re.I)]
            tree["animations"] = (calm or moves)[:1]
        for m in tree.get("materials", []):  # an old way of describing surfaces that viewers no longer read
            if old := (m.get("extensions") or {}).pop("KHR_materials_pbrSpecularGlossiness", None):
                shine = 0.4 if "specularGlossinessTexture" in old else old.get("glossinessFactor", 1)
                m["pbrMetallicRoughness"] = {"baseColorFactor": old.get("diffuseFactor", [1, 1, 1, 1]), "metallicFactor": 0, "roughnessFactor": 1 - shine,
                                             **({"baseColorTexture": old["diffuseTexture"]} if "diffuseTexture" in old else {})}
        tones = [(m.get("pbrMetallicRoughness") or {}).get("baseColorFactor", [1, 1, 1]) for m in tree.get("materials", [])]
        painted = textures or any("COLOR_0" in p["attributes"] for m in tree["meshes"] for p in m["primitives"])
        if not painted and len(tones) < 3 and all(max(t[:3]) - min(t[:3]) < 0.08 for t in tones):
            raise Unfit("bare clay")
        raw.write_bytes(join_glb(tree, rest))
    out = raw.with_name("light.glb")
    subprocess.run([str(BIN / "gltfpack"), "-i", str(raw), "-o", str(out), "-cc", "-tw", "-tj", "12", "-tq", "7", "-tl", "2048" if textures <= 5 else "1024",
                    *(["-si", f"{300_000 / faces:.3f}"] if faces > 300_000 else [])], stdin=subprocess.DEVNULL, check=True, timeout=30, capture_output=True)
    return out.read_bytes()


def turned(glb: bytes, side: list[float], pose: dict, still: bool) -> bytes:
    """The same model, standing as its movement begins, with this side to the viewer."""
    tree, rest = split_glb(glb)
    for i, place in pose.items():
        tree["nodes"][int(i)].pop("matrix", None)
        tree["nodes"][int(i)].update(place)
    if still:
        tree.pop("animations", None)
    if side != SIDES[0]:
        scene = tree["scenes"][tree.get("scene", 0)]
        tree["nodes"].append({"rotation": side, "children": scene["nodes"]})
        scene["nodes"] = [len(tree["nodes"]) - 1]
    return join_glb(tree, rest)


PAGE = """<!doctype html><script type="importmap">{"imports":{"three":"VENDOR/three.module.js","three/addons/":"VENDOR/jsm/"}}</script>
<script type="module">
import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { MeshoptDecoder } from 'three/addons/libs/meshopt_decoder.module.js';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
// The light and the lens of the stage, so that a poster and the live thing are the same picture.
const renderer = new THREE.WebGLRenderer({ alpha: true, antialias: true, preserveDrawingBuffer: true });
renderer.toneMapping = THREE.NoToneMapping;
const loader = new GLTFLoader().setMeshoptDecoder(MeshoptDecoder);
const scene = new THREE.Scene();
scene.environment = new THREE.PMREMGenerator(renderer).fromScene(new RoomEnvironment(), 0.04).texture;
const key = new THREE.DirectionalLight('#ffffff', 1.4);
key.position.set(1.5, 2.5, 3);
const turn = new THREE.Group();
scene.add(key, turn);
const camera = new THREE.PerspectiveCamera(26, 1, 0.05, 50);
camera.position.z = 1 / Math.sin(13 * Math.PI / 180);

let unit;

function reach(model, centre) {
  let r = 0;
  const p = new THREE.Vector3();
  model.updateMatrixWorld(true);
  model.traverse((o) => {
    if (!o.isMesh) return;
    o.skeleton?.update();
    const n = o.geometry.attributes.position.count;
    for (let i = 0; i < n; i += Math.max(1, Math.floor(n / 6000))) r = Math.max(r, o.getVertexPosition(i, p).applyMatrix4(o.matrixWorld).distanceTo(centre));
  });
  return r;
}
window.take = async (data) => {
  turn.traverse((o) => { // clear() alone would leave every model ever seen in the memory of the graphics card
    if (!o.isMesh) return;
    o.geometry.dispose();
    o.skeleton?.dispose();
    for (const m of [o.material].flat()) { for (const v of Object.values(m)) if (v?.isTexture) { v.source.data?.close?.(); v.dispose(); } m.dispose(); }
  });
  turn.clear();
  const g = await loader.parseAsync(Uint8Array.fromBase64(data).buffer, '');
  const model = g.scene;
  const clip = g.animations[0];
  const mixer = new THREE.AnimationMixer(model);
  if (clip) { mixer.clipAction(clip).play(); mixer.setTime(0); }
  model.updateMatrixWorld(true);
  model.traverse((o) => { if (o.isMesh && !o.geometry.attributes.normal) o.geometry.computeVertexNormals(); });
  const centre = new THREE.Box3().setFromObject(model, true).getCenter(new THREE.Vector3());
  const r = reach(model, centre);
  let far = r;
  const pose = {}; // how each part stands when the movement begins, so that nobody measures the thing in its sewing pattern
  if (clip) {
    model.traverse((o) => {
      const node = g.parser.associations.get(o)?.nodes;
      if (node !== undefined) pose[node] = { translation: o.position.toArray(), rotation: o.quaternion.toArray(), scale: o.scale.toArray() };
    });
    for (const t of [.2, .4, .6, .8]) { mixer.setTime(clip.duration * t); far = Math.max(far, reach(model, centre)); }
    mixer.setTime(0);
  }
  const size = new THREE.Box3().setFromObject(model, true).getSize(new THREE.Vector3());
  model.position.sub(centre);
  unit = new THREE.Group();
  unit.scale.setScalar(1 / r);
  unit.add(model);
  turn.add(unit);
  await renderer.compileAsync(scene, camera);
  renderer.render(scene, camera);
  return { roams: far / r, low: size.y < .9 * Math.min(size.x, size.z), pose };
};
window.show = (side, yaw, pitch, px) => {
  renderer.setSize(px, px, false);
  unit.quaternion.fromArray(side);
  turn.rotation.set(pitch, yaw, 0);
  renderer.render(scene, camera);
  renderer.getContext().finish(); // read too early, a picture lacks whatever the graphics card has not drawn yet
  return renderer.domElement.toDataURL('image/png').split(',')[1];
};
window.ready = true;
</script>"""


class Studio:
    """A browser without a window that photographs models exactly as the phone will draw them. Starts in about a second and stays."""

    def __init__(self):
        self.lock = threading.Lock()
        self.browser: subprocess.Popen | None = None
        self.home = ""
        self.link = None
        self.n = 0
        atexit.register(self.close)

    def close(self) -> None:
        if self.browser:
            with contextlib.suppress(ProcessLookupError):
                os.killpg(self.browser.pid, signal.SIGKILL)  # with all its helpers, which would go on writing into the folder
            self.browser.wait()
            for _ in range(20):
                shutil.rmtree(self.home, ignore_errors=True)
                if not os.path.exists(self.home):
                    break
                time.sleep(0.05)
        if self.link:
            self.link.close()
        self.browser = self.link = None

    def call(self, method: str, **params):
        self.n += 1
        try:
            self.link.send(json.dumps({"id": self.n, "method": method, "params": params}))
            while (said := json.loads(self.link.recv(timeout=20))).get("id") != self.n:
                pass
        except Exception:
            self.close()  # the next model gets a fresh one
            raise
        if "error" in said:
            raise RuntimeError(said["error"]["message"])
        return said["result"]

    def run(self, script: str):
        said = self.call("Runtime.evaluate", expression=script, awaitPromise=True, returnByValue=True)
        if "exceptionDetails" in said:
            raise RuntimeError(said["exceptionDetails"].get("exception", {}).get("description", "page")[:200])
        return said["result"].get("value")

    def open(self) -> None:
        if self.browser and self.browser.poll() is None:
            return
        self.close()
        try:
            self._open()
        except Exception:
            self.close()
            raise

    def _open(self) -> None:
        page = FINDER / "studio.html"
        page.write_text(PAGE.replace("VENDOR", (WEB / "vendor").as_uri()))
        home = self.home = tempfile.mkdtemp(prefix="velody-studio-")
        self.browser = subprocess.Popen(["setpriv", "--pdeathsig", "KILL",  # it must not outlive a server that is killed
                                         program("velody-chrome", ".cache/ms-playwright/chromium-*/chrome-linux64/chrome"), "--headless=new", "--remote-debugging-port=0", f"--user-data-dir={home}", "--no-first-run",
                                         "--use-angle=gl-egl", "--ignore-gpu-blocklist", "--enable-gpu-rasterization",
                                         "--allow-file-access-from-files", page.as_uri()], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        deadline = time.monotonic() + 15
        port = Path(home) / "DevToolsActivePort"
        while not port.is_file() or "\n" not in port.read_text():
            if time.monotonic() > deadline:
                raise TimeoutError("studio")
            time.sleep(0.03)
        with urllib.request.urlopen(f"http://127.0.0.1:{port.read_text().split()[0]}/json", timeout=5) as r:
            tabs = json.load(r)
        for tab in tabs:
            if tab["type"] == "page":
                self.link = connect(tab["webSocketDebuggerUrl"], max_size=None, close_timeout=1)
        while not self.run("window.ready === true"):
            if time.monotonic() > deadline:
                raise TimeoutError("studio")
            time.sleep(0.03)

    def warm(self) -> None:
        with self.lock:
            self.open()

    def shot(self, side: list[float], yaw: float, pitch: float, px: int) -> bytes:
        return base64.b64decode(self.run(f"show({side},{yaw},{pitch},{px})"))


studio = Studio()


# ---- a model for a name

def known(name_en: str, name_ko: str) -> Path:
    """Where the answer for this thing is kept. Both names count: a crane is a bird (두루미) or a machine (기중기)."""
    return FINDER / "known" / (hashlib.sha1(" ".join([*words_of(name_en), "/", *words_of(name_ko)]).encode()).hexdigest()[:16] + ".json")


def opened(data: bytes) -> Image.Image:
    """A picture from a stranger: only the usual kinds, and none that would fill the memory once unpacked."""
    picture = Image.open(io.BytesIO(data), formats=("JPEG", "PNG", "WEBP"))
    if picture.width * picture.height > 50_000_000:
        raise ValueError("too many pixels")
    return picture


def small(url: str) -> Image.Image | None:
    try:
        picture = opened(fetch(url, 2.5, 8_000_000))
        picture.draft("RGB", (480, 480))
        picture.thumbnail((480, 480))
        return picture.convert("RGBA")
    except Exception:  # noqa: BLE001  a picture that does not arrive is no candidate
        return None


def arrived(coming: list[Future], patience: float = 1.6) -> list[Image.Image | None]:
    """The small pictures that are here in time; nobody waits for the slowest server."""
    done, _ = wait(coming, patience)
    return [f.result() if f in done else None for f in coming]


def make(model: dict) -> bytes:
    with tempfile.TemporaryDirectory(prefix="velody-3d-") as folder:
        t0 = time.monotonic()
        raw = bring(model, Path(folder))
        t1 = time.monotonic()
        glb = lighten(raw)
        log.info("made %s: fetched %.1fs, lightened %.1fs, %d kB -> %d kB", model["name"], t1 - t0, time.monotonic() - t1, model["bytes"] // 1000, len(glb) // 1000)
        return glb


def same_thing(name_en: str, name_ko: str, seen: str) -> bool:
    """Whether what somebody recognised as `seen` is the wanted thing. Saying first what both are keeps the model from guessing."""
    if words_of(seen) == words_of(name_en):
        return True
    return ask(f'A: {name_en} ({name_ko}), in the usual meaning of both names together. B: {seen}. JSON only, in this order: {{"a": "what A is", "b": "what B is", '
               '"b_can_be_a": true if B is the same as A, a variety of A, a figure of the person A, or a vaguer description that fits A; false if B is another thing}'
               ).get("b_can_be_a") is True


def vet(model: dict, name_en: str, name_ko: str) -> tuple[bytes, list[float], dict] | None:
    """Brings a model and looks at it from all sides: the finished file, the side that is its face, and how it moves.

    Whoever is told what a thing should be sees just that (a destroyer passed for the king it is named after), so the
    model is asked what it sees before it hears any name."""
    glb = make(model)
    with studio.lock:
        studio.open()
        about = studio.run(f"take('{base64.b64encode(glb).decode()}')")
        sides = SIDES + TOPS if about["low"] else SIDES
        views = [Image.open(io.BytesIO(studio.shot(side, 0, 0.1, 384))) for side in sides]
    said = ask(f'One 3D model, photographed from {len(views)} directions. Judge only what you see. Answer with JSON only: '
               '{"is": "the most exact name of what it shows (species, make and model, building, person, character, dish), 1-5 words", '
               '"finished": false if it is broken, blank, bare grey clay, a skeleton, a cut-out face or lies in rubble, '
               '"likeness": 1 to 5, how close its form, detail and colours come to the real one (1: a few crude blocks, 3: clearly it, 5: like a photograph), '
               '"front": number of the picture to begin with. Animals, vehicles, buildings and furniture: '
               'on their feet, wheels or ground, face or front towards us, never from above. Instruments upright with the strings towards us; '
               'flat things such as a pizza: their top}'
               + (' Pictures 5 to 8 look down on it from above; begin with one of them only for flat things and instruments.' if about["low"] else ''),
               sheet(views, 4 if about["low"] else 2, 384))
    enough = 4 if model["source"] == "Sketchfab" else 3  # the other libraries publish nothing crude
    fits = said["finished"] is True and said["likeness"] >= enough and same_thing(name_en, name_ko, said["is"])
    log.info("looked at %s: %s, roams %.2f, %s", model["name"], said, about["roams"], "taken" if fits else "refused")
    if not fits:
        return None
    return glb, sides[said["front"] - 1 if said.get("front") in range(1, len(sides) + 1) else 0], about


def keep_solid(model: dict, name: str, glb: bytes, side: list[float], about: dict) -> dict:
    """Puts the model and its poster among the materials."""
    with studio.lock:
        studio.open()
        studio.run(f"take('{base64.b64encode(glb).decode()}')")
        poster = studio.shot(side, *POSE, 900)
    key = "3d-" + hashlib.sha1(model["url"].encode()).hexdigest()[:12]
    store(key + ".png", poster)
    store(key + ".glb", turned(glb, side, about["pose"], about["roams"] > 1.35))
    return {"key": key + ".glb", "of": name, "by": model["by"], "license": model["license"], "source": model["source"], "page": model["page"]}


def pick(models: list[dict], name_en: str, name_ko: str) -> list[dict]:
    """The one or two of these models whose small pictures and titles promise the wanted thing."""
    shown = [(m, s) for m, s in zip(models, arrived([helpers.submit(small, m["thumb"]) for m in models])) if s]
    if len(shown) < len(models) / 2:  # a few are always gone; so many missing is the network
        raise ConnectionError(f"only {len(shown)} of {len(models)} pictures came")
    if not shown:
        return []
    titles = "\n".join(f'{i}. "{m["name"]}" ({m["source"]})' for i, (m, _) in enumerate(shown, 1))
    said = ask(f"Numbered pictures of 3D models and their titles:\n{titles}\n\nWanted: a model of {name_en} ({name_ko}). "
               "A model qualifies only if it truly is this very thing, whole and alone. Not a part, a souvenir, statue, skeleton or costume of it (a person "
               "may be a statue or bust, an invented character a figure), something merely named after it, a scene around it, or another kind. "
               'Prefer the most faithful, detailed and coloured one. Answer with JSON only: {"best": [up to 2 numbers, best first]} or {"best": []} if none qualifies.', sheet([s for _, s in shown], 5, 256), 2.8)
    return [shown[i - 1][0] for i in said["best"] if isinstance(i, int) and 0 < i <= len(shown)][:2]


def search(name_en: str, name_ko: str) -> dict | None:
    """Raises if something failed on the way, so that only a true "there is none" is remembered as one."""
    t0 = time.monotonic()
    helpers.submit(studio.warm)
    calling = helpers.submit(also_called, name_en, name_ko)
    models = candidates([name_en], 20)
    chosen = pick(models, name_en, name_ko)
    if not chosen:
        others = calling.result()
        had = {m["id"] for m in models}
        chosen = pick([m for m in candidates(others or [], 20) if m["id"] not in had], name_en, name_ko)
        if not chosen and others is None:
            raise LookupError("nobody could say how else it is called")
    log.info("%s: chosen %s after %.1fs", name_en, [m["name"] for m in chosen], time.monotonic() - t0)
    thing = failure = None
    for model, vetting in [(m, helpers.submit(vet, m, name_en, name_ko)) for m in chosen]:
        try:
            if passed := vetting.result():
                thing = keep_solid(model, name_ko or name_en, *passed)
                break
        except Unfit as exc:
            log.info("model %s is unfit: %s", model["name"], exc)
        except Exception as exc:  # noqa: BLE001  the next one may be sound
            log.warning("model %s failed: %s", model["name"], repr(exc)[:160])
            failure = exc
    log.info("solid %s in %.1fs: %s", name_en, time.monotonic() - t0, thing)
    if thing is None and failure:
        raise failure
    return thing


def remember(name_en: str, name_ko: str) -> dict | None:
    thing = search(name_en, name_ko)
    note = known(name_en, name_ko)
    note.parent.mkdir(parents=True, exist_ok=True)
    part = note.with_suffix(".part")
    part.write_text(json.dumps(thing, ensure_ascii=False))
    part.rename(note)
    return thing


def solid(name_en: str, name_ko: str = "") -> dict | None:
    """A ready public 3D model of exactly this thing, light enough for the phone, with its transparent poster; or None.

    Nobody waits longer than PATIENCE: a slower search goes on by itself, and its find is there the next time."""
    note = known(name_en, name_ko)
    if note.is_file():
        thing = json.loads(note.read_text())
        if (MATERIALS / thing["key"]).is_file() if thing else time.time() - note.stat().st_mtime < 86400:
            return thing
    with search_lock:
        if note.name not in searching or searching[note.name].done():
            searching[note.name] = searches.submit(remember, name_en, name_ko)
        coming = searching[note.name]
    try:
        return coming.result(PATIENCE)
    except Exception as exc:  # noqa: BLE001  a picture will do instead
        log.warning("no solid for %s now: %s", name_en, repr(exc)[:160])
        return None


# ---- true photographs

def alike(name: str, title: str) -> bool:
    """Whether a title speaks of this name; Korean is written with and without spaces."""
    a, b = "".join(words_of(name)), "".join(words_of(title))
    return bool(a) and (a in b or bool(b) and b in a and len(b) >= 0.5 * len(a))


def lead(lang: str, name: str) -> list[dict]:
    """The picture that opens the encyclopedia article about exactly this thing."""
    ask = {"action": "query", "format": "json", "redirects": 1, "prop": "pageimages|pageprops", "piprop": "original|thumbnail", "pithumbsize": 500,
           "pilicense": "any", "ppprop": "wikibase_item|disambiguation"}
    for which in ({"titles": name}, {"generator": "search", "gsrsearch": name, "gsrlimit": 1}):
        found = ask_json(f"https://{lang}.wikipedia.org/w/api.php?" + urllib.parse.urlencode({**ask, **which}), 3).get("query") or {}
        for p in found.get("pages", {}).values():
            about = p.get("pageprops", {})
            if "missing" in p or "disambiguation" in about or "titles" not in which and not (
                    alike(name, p["title"]) and len("".join(words_of(p["title"]))) <= 2 * len("".join(words_of(name)))):
                continue
            return [{"url": p["original"]["source"], "thumb": p["thumbnail"]["source"], "title": f'lead picture of the article "{p["title"]}"',
                     "source": ENCYCLOPEDIA[lang], "item": about.get("wikibase_item")}] if "thumbnail" in p else [{"item": about.get("wikibase_item")}]
    return []


def illustrations(lang: str, name: str) -> list[dict]:
    """Pictures inside that article whose own caption carries the name."""
    listing = ask_json(f"https://{lang}.wikipedia.org/api/rest_v1/page/media-list/" + urllib.parse.quote(name.replace(" ", "_"), safe=""), 3)
    out = []
    for e in listing.get("items", []):
        said = (e.get("caption") or {}).get("text", "")
        if e["type"] == "image" and e.get("srcset") and alike(name, f"{said} {e['title']}"):
            out.append({"url": "https:" + e["srcset"][-1]["src"], "thumb": "https:" + e["srcset"][0]["src"], "title": said or e["title"], "source": ENCYCLOPEDIA[lang]})
    return out[:4]


def commons(item: str) -> list[dict]:
    """Photographs that people have marked as depicting this very entry of Wikidata."""
    q = urllib.parse.urlencode({"action": "query", "format": "json", "generator": "search", "gsrnamespace": 6, "gsrlimit": 6, "prop": "imageinfo",
                                "gsrsearch": f"haswbstatement:P180={item} filetype:bitmap filew:>900", "iiprop": "url|size", "iiurlwidth": 500})
    found = (ask_json("https://commons.wikimedia.org/w/api.php?" + q, 3).get("query") or {}).get("pages", {}).values()
    return [{"url": p["imageinfo"][0]["url"], "thumb": p["imageinfo"][0]["thumburl"], "title": p["title"][5:], "source": "Wikimedia Commons"}
            for p in sorted(found, key=lambda p: p["index"])]


def pokemon(name_en: str, name_ko: str) -> list[dict]:
    """The official artwork, for the one world that has it for everybody."""
    return [{"url": m["thumb"], "thumb": m["thumb"], "title": f"official artwork of the Pokémon {m['name']}", "source": "포켓몬 공식 일러스트"}
            for m in candidates([name_en], 3) if m["source"] == "Pokémon 3D API" and (name_ko in m["tags"].split() or "pok" in f"{name_en} {name_ko}".lower())]


def naver(query: str) -> list[dict]:
    """What Naver's picture search shows, best first."""
    page = fetch("https://search.naver.com/search.naver?" + urllib.parse.urlencode({"where": "image", "query": query}), 5).decode("utf-8", "ignore")
    read, out = json.JSONDecoder(), []
    for start in re.finditer(r'\{"type":\s*"image"', page):
        with contextlib.suppress(ValueError, KeyError):
            e = read.raw_decode(page, start.start())[0]
            out.append({"url": e["originalUrl"], "thumb": e.get("thumb332") or e["thumb"], "title": re.sub(r"<[^>]+>", "", html.unescape(e["title"])), "source": e["source"] if e.get("source") not in (None, "", "웹") else urllib.parse.urlparse(e["link"]).netloc.removeprefix("www.")})
    return out


def web(name: str, query: str = "") -> list[dict]:
    """Pictures from all over the web whose page title carries the name, asked for by it or in other words. Bing often answers this machine with pictures of something else
    (measured 2026-12-25), so it is asked only when Naver knows none."""
    with contextlib.suppress(OSError, http.client.HTTPException):
        if found := [p for p in naver(query or name) if alike(name, p["title"]) and not STOCK.search(p["source"] + urllib.parse.urlparse(p["url"]).netloc)]:
            return found[:10]
    page = fetch("https://www.bing.com/images/async?" + urllib.parse.urlencode({"q": query or name, "first": 0, "count": 35}), 5).decode("utf-8", "ignore")
    out = []
    for m in re.findall(r'class="iusc"[^>]*? m="([^"]+)"', page):
        e = json.loads(html.unescape(m))
        if alike(name, e.get("t", "")) and not STOCK.search(urllib.parse.urlparse(e["purl"]).netloc + urllib.parse.urlparse(e["murl"]).netloc):
            out.append({"url": e["murl"], "thumb": e["turl"], "title": e["t"], "source": urllib.parse.urlparse(e["purl"]).netloc.removeprefix("www.")})
    return out[:6]


def keep_photo(photo: dict) -> str | None:
    """Brings the full picture; None if it does not come or is too small to fill a screen."""
    url = photo["url"]
    if m := re.match(r"https://(?:upload|thumb)\.wikimedia\.org/(wikipedia/\w+)/(\w/\w\w)/([^/?]+)", url):  # originals can be enormous
        url = f"https://thumb.wikimedia.org/{m[1]}/thumb/{m[2]}/{m[3]}/1280px-{m[3]}" + (".png" if m[3].endswith(".svg") else "")
    for one in dict.fromkeys((url, photo["url"])):
        key = hashlib.sha1(one.encode()).hexdigest()[:12]
        for ready in (key + ".jpg", key + ".png", key + ".webp"):
            if (MATERIALS / ready).is_file():
                return ready
        with spared("a photo of the web", often=True):
            data = fetch(one, 3, 25_000_000)
            picture = opened(data)
            if max(picture.size) < 420:
                return None
            kind = {"JPEG": ".jpg", "PNG": ".png", "WEBP": ".webp"}.get(picture.format)
            if not kind or max(picture.size) > 2000 or len(data) > 2_500_000:
                picture.draft("RGB", (1920, 1920))
                picture.thumbnail((1920, 1920))
                out = io.BytesIO()
                ImageOps.exif_transpose(picture).save(out, "WEBP", quality=88)
                data, kind = out.getvalue(), ".webp"
            else:
                picture.load()  # a file that breaks off in the middle has a sound beginning
            store(key + kind, data)
            return key + kind
    return None


def twins(one: Image.Image, other: Image.Image) -> bool:
    """Whether two pictures are the same one, though framed, cut, sized or toned differently."""
    prints = []
    for picture in (one, other):
        flat = Image.new("RGBA", picture.size, "white")
        flat.alpha_composite(picture.convert("RGBA"))
        flat = flat.convert("L")
        edge = ImageChops.difference(flat, Image.new("L", flat.size, flat.getpixel((0, 0)))).point(lambda v: 255 * (v > 24)).getbbox()
        prints.append(flat.crop(edge).resize((16, 16)).tobytes())
    return len(set(prints[0])) > 1 < len(set(prints[1])) and statistics.correlation(*prints) > 0.75


def overprinted(pictures: list[Image.Image], *, product: bool = False) -> set[int]:
    """The numbers of the pictures that carry somebody's mark; too small to be read on the first sheet."""
    board = sheet(pictures, 3, 480)

    def ordinary() -> set[int]:
        said = ask('Numbered pictures. On which of them has a publisher, agency, shop or photographer laid lettering, a logo or a watermark over the picture, even a small '
                   'or pale one in a corner? Signs and writing that belong to the scene or the thing itself do not count. JSON only: {"marked": [numbers]}, or {"marked": []}.',
                   board, photo_choice.PATIENCE)
        if product and os.environ.get("VELODY_CLEF_PHOTOS_TOKEN_FILE") and (not isinstance(said["marked"], list) or not all(type(i) is int and 1 <= i <= len(pictures) for i in said["marked"])):
            raise ValueError("invalid watermark numbers")
        return {i for i in said["marked"] if isinstance(i, int)}

    return photo_choice.product_marks(board, len(pictures), ordinary) if product else ordinary()


def photos(name_en: str, name_ko: str = "", n: int = 3, free: bool = True, *, product: bool = False) -> list[dict]:
    """True pictures of exactly this thing, the one that shows it best first. Empty rather than a guess.
    `free`: without their background, unless that is part of what is shown.
    `product`: only the shopping lookup may request a second opinion on public thumbnails."""
    t0 = time.monotonic()
    asked = [helpers.submit(pokemon, name_en, name_ko)]
    for lang, name in (("en", name_en), ("ko", name_ko)):
        if name:
            asked += [helpers.submit(lead, lang, name), helpers.submit(web, name), helpers.submit(illustrations, lang, name)]
    order, item = list(asked), None
    while asked and time.monotonic() - t0 < 2.6:
        done, waiting = wait(asked, timeout=max(0, t0 + 2.6 - time.monotonic()), return_when=FIRST_COMPLETED)
        asked = list(waiting)
        for d in done:
            new = None if item or d.exception() else next((p["item"] for p in d.result() if p.get("item")), None)
            if new:
                item = new
                asked.append(helpers.submit(commons, item))
                order.insert(3, asked[-1])
    found: dict[str, dict] = {}
    for source in order:
        if not source.done() or source.exception():
            log.info("a photo source said nothing: %s", str(source.exception())[:120] if source.done() else "too slow")
            continue
        for p in source.result():
            if "url" in p:  # the same file has many addresses
                found.setdefault(urllib.parse.unquote(p["url"].split("?")[0].rsplit("/", 1)[-1]).split("px-")[-1], p)
    t1 = time.monotonic()
    few = list(found.values())[:20]
    shown = [(p, s) for p, s in zip(few, arrived([helpers.submit(small, p["thumb"]) for p in few])) if s][:16]
    if not shown:
        return []
    t2 = time.monotonic()
    titles = "\n".join(f'{i}. {p["title"][:110]} ({p["source"]})' for i, (p, _) in enumerate(shown, 1))
    try:
        said = ask(f"Numbered pictures and their captions:\n{titles}\n\nWanted: true pictures of {name_en} ({name_ko}). "
                   "Choose only pictures in which this very thing, in the usual meaning of its name, is whole, uncropped, alone, large and clear, as it really looks. "
                   "Captions tell who a person is and what a product is called. Leave out everything else, even if that leaves one picture: other things or brands "
                   "of the same name, other versions, parts and inside views, maps, plans, collages, screenshots, watermarks or lettering over the picture, "
                   f'souvenirs, sketches and outlines, fan drawings when a real or official picture is there. Under "whole" name those of them whose surroundings are part of what is '
                   'wanted: a painting or other flat artwork, a landscape, view or room, a screen, poster or logo. '
                   f'Answer with JSON only: {{"best": [up to {n + 2} numbers, best first], "whole": [numbers]}}, or {{"best": []}} if none is right.', sheet([s for _, s in shown], 4, 256), 4)
        best: list[tuple[dict, Image.Image]] = []
        for i in said["best"][:n + 2]:
            if isinstance(i, int) and 0 < i <= len(shown) and not any(twins(shown[i - 1][1], other) for _, other in best):
                best.append(shown[i - 1])
        if not best:
            return []
        whole = [shown[i - 1][0] for i in said["whole"] if isinstance(i, int) and 0 < i <= len(shown)] if isinstance(said.get("whole"), list) else []
        t3 = time.monotonic()
        coming = [helpers.submit(keep_photo, p) for p, _ in best]
    except Exception as exc:  # noqa: BLE001  unseen pictures are not shown
        log.warning("nobody could look at the photos of %s: %s", name_en, repr(exc)[:160])
        return []
    doubtful = [i for i, (p, _) in enumerate(best, 1) if p["source"] not in CLEAN]
    try:
        marked = set()
        if doubtful:
            flagged = overprinted([best[i - 1][1] for i in doubtful], product=product and doubtful[0] == 1)
            marked = {doubtful[i - 1] for i in flagged if 0 < i <= len(doubtful)}
    except Exception as exc:  # noqa: BLE001  the encyclopedia's pictures need no such look
        log.warning("nobody could look for marks on the photos of %s: %s", name_en, repr(exc)[:160])
        marked = set(doubtful)
    out: list[dict] = []
    loose: list[dict] = []
    for i, ((p, _), bringing) in enumerate(zip(best, coming), 1):
        with contextlib.suppress(TimeoutError):  # one good picture now is worth more than three later
            if i not in marked and len(out) < n and (key := bringing.result(max(0.0, t3 + 1.5 - time.monotonic()) if out else None)):
                out.append({"key": key, "of": name_ko or name_en, "source": p["source"]})
                if free and p not in whole:
                    loose.append(out[-1])
    t4 = time.monotonic()
    if (left := t0 + FREED_BY - t4) > 0:
        for photo, key in zip(loose, helpers.map(lambda photo: painter.cut(photo["key"], left), loose)):
            photo["key"] = key
    log.info("photos %s: sources %.1fs, thumbnails %.1fs, look %.1fs, full %.1fs, cut %.1fs; %d found, %d chosen, %s marked, %d kept, %d to be cut",
             name_en, t1 - t0, t2 - t1, t3 - t2, t4 - t3, time.monotonic() - t4, len(shown), len(best), sorted(marked), len(out), len(loose))
    return out


def memes(name_ko: str = "", name_en: str = "", n: int = 2, query: str = "") -> list[dict]:
    """Reaction pictures and memes of a named thing from all over the web. Empty rather than an error."""
    try:
        q = query or (f"{name_ko} 짤" if name_ko else f"{name_en} meme")
        if not q.strip() or n <= 0:
            return []
        name = name_ko or name_en
        page = fetch("https://www.bing.com/images/async?" + urllib.parse.urlencode({"q": q, "first": 0, "count": 35}), 5).decode("utf-8", "ignore")
        found: dict[str, dict] = {}
        for m in re.findall(r'class="iusc"[^>]*? m="([^"]+)"', page):
            try:
                e = json.loads(html.unescape(m))
                url, title, purl = e["murl"], e.get("t") or "", e.get("purl") or ""
                host = urllib.parse.urlparse(purl).netloc
                if not url or url in found or STOCK.search(host + urllib.parse.urlparse(url).netloc):
                    continue
                if name and not (alike(name, title) or name.lower() in title.lower() or name.lower() in url.lower()):
                    continue
                found[url] = {"url": url, "thumb": e.get("turl") or url, "title": title,
                              "source": host.removeprefix("www.") or urllib.parse.urlparse(url).netloc.removeprefix("www.")}
            except Exception:  # noqa: BLE001  a broken entry is simply not a picture
                continue
        if not found:
            return []
        tries = list(found.values())[:max(n, 8)]
        coming = [helpers.submit(keep_photo, p) for p in tries]
        wait(coming, timeout=5)
        out: list[dict] = []
        for p, bringing in zip(tries, coming):
            if len(out) >= n:
                break
            with spared("a picture of the web", often=True):
                if bringing.done() and (key := bringing.result()):
                    out.append({"key": key, "of": name_ko or name_en, "source": p["source"], "kind": "meme"})
        return out
    except Exception as exc:  # noqa: BLE001  a failed search is no pictures, never a broken song
        log.warning("no memes for %s: %s", name_ko or name_en or query, repr(exc)[:160])
        return []


if __name__ == "__main__":
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(message)s")
    if sys.argv[1:] == ["prepare"]:
        prepare()
    else:
        print(json.dumps({"solid": solid(*sys.argv[1:3]), "photos": photos(*sys.argv[1:3])}, ensure_ascii=False, indent=1))
