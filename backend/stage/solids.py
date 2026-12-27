"""The thing in a picture, cut free from what is behind it, becomes the thing itself in three dimensions.

A service of its own does it: a second painter (ComfyUI, 127.0.0.1:8189, velody-solids) with Pixal3D (MIT, TencentARC, on the TRELLIS.2 parts). It was
chosen on 2026-12-26 on four searched photographs against TRELLIS.2: Pixal3D stood as the photograph saw it, while TRELLIS.2 made a pink Pokémon black.
Pixal3D is not better in all: a dark grey car came out bluish and patchy. One thing takes 30 to 70 s and 12 GB of a card, which is given back after it. BiRefNet cuts the thing free.
The page shows the cut-out at once and lets it take shape when the thing has arrived (web/solids.js). Without the service the picture stays flat.

Pictures of real people are never made into anything.

    python3 backend/stage/solids.py     fetches the models, once (tools/solids/install.sh)"""
from __future__ import annotations

import hashlib
import io
import json
import logging
import os
import subprocess
import tempfile
import threading
import time
import urllib.request
from concurrent.futures import Future, ThreadPoolExecutor
from pathlib import Path

from PIL import Image, ImageOps

import finder
import painter
from common import MATERIALS

log = logging.getLogger("solids")
URL = "http://127.0.0.1:8189"
HOUSE = Path.home() / ".local/share/velody/solids"  # the service's own folders: models, in, out
RECIPE = "pixal3d-1"  # part of every key: a better way of making makes everything anew
TAKES_S = 400
WIDEST = 1024

PIXAL, TRELLIS = ("Comfy-Org/Pixal3D", "18e1dedea2294d98e81a74897e6e760fb268ac07"), ("Comfy-Org/TRELLIS.2", "430a9d09b2416687018c8fe8edced2ad4858a439")
# What the service needs: folder of ComfyUI -> (repository, revision, file)
MODELS = {
    f"background_removal/{painter.CUTTER}": ("Comfy-Org/BiRefNet", "884af709e9b795d89dafbf97f29c8d6a2386f5c6", f"background_removal/{painter.CUTTER}"),
    "diffusion_models/pixal3d_int8_convrot.safetensors": (*PIXAL, "diffusion_models/pixal3d_int8_convrot.safetensors"),
    "clip_vision/dino_v3_L_naf_fp32.safetensors": (*PIXAL, "clip_vision/dino_v3_L_naf_fp32.safetensors"),
    "vae/trellis_2_shape_vae_bf16.safetensors": (*TRELLIS, "vae/trellis_2_shape_vae_bf16.safetensors"),
    "vae/trellis_2_texture_vae_bf16.safetensors": (*TRELLIS, "vae/trellis_2_texture_vae_bf16.safetensors"),
    "geometry_estimation/moge_2_vitl_normal_fp16.safetensors": ("Comfy-Org/MoGe", "1484985258ba7ef45c314144fcf0e90924ffbf44",
                                                                "geometry_estimation/moge_2_vitl_normal_fp16.safetensors"),
}

PERSON = ('Does this picture show a real human being, living or dead: a photograph, painting or portrait of an actual person, the face, the body or a '
          'large part of it? Statues, figurines, dolls, mannequins and invented or cartoon characters are not. JSON only: {"person": true} or {"person": false}')



class Person(Exception):
    """A real person is in the picture."""


maker = ThreadPoolExecutor(1, "solids")  # one at a time: it takes a good part of a card
making: dict[str, Future] = {}  # file name -> the work that produces it, while it is under way
lock = threading.Lock()


def node(kind: str, **inputs) -> dict:
    return {"class_type": kind, "inputs": inputs}


def cutting(picture: str, name: str) -> dict:
    return {"photo": node("LoadImage", image=picture),
            "scissors": node("LoadBackgroundRemovalModel", bg_removal_name=painter.CUTTER),
            "thing": node("RemoveBackground", bg_removal_model=["scissors", 0], image=["photo", 0], resolution=1024),
            "rest": node("InvertMask", mask=["thing", 0]),
            "alone": node("JoinImageWithAlpha", image=["photo", 0], alpha=["rest", 0]),
            "out": node("SaveImage", images=["alone", 0], filename_prefix=name)}


def shaping(picture: str, name: str) -> dict:
    """ComfyUI's own template for Pixal3D, with a mesh and textures light enough for a phone. `picture` is the cut-out."""
    def sample(model: str, after: str, latent: list, seed: int, steps: int, cfg: float, scheduler: str = "normal") -> dict:
        return node("KSampler", model=[model, 0], positive=[after, 0], negative=[after, 1], latent_image=latent, seed=seed, steps=steps,
                    cfg=cfg, sampler_name="euler", scheduler=scheduler, denoise=1.0)
    return {
        "unet": node("UNETLoader", unet_name="pixal3d_int8_convrot.safetensors", weight_dtype="default"),
        "clip": node("CLIPVisionLoader", clip_name="dino_v3_L_naf_fp32.safetensors"),
        "shape_vae": node("VAELoader", vae_name="trellis_2_shape_vae_bf16.safetensors"),
        "skin_vae": node("VAELoader", vae_name="trellis_2_texture_vae_bf16.safetensors"),
        "photo": node("LoadImage", image=picture),
        "mask": node("InvertMask", mask=["photo", 1]),  # what the cut-out left
        "crop": node("ImageCropToMask", images=["photo", 0], masks=["mask", 0], width=1024, height=1024, pad_factor=1.1, grow_mask=0, background="#000000"),
        # the camera of the photograph, which this model lines the thing up with
        "lens": node("LoadMoGeModel", model_name="moge_2_vitl_normal_fp16.safetensors"),
        "geometry": node("MoGeInference", moge_model=["lens", 0], image=["crop", 0], resolution_level=9, fov_x_degrees=0, batch_size=4,
                         force_projection=True, apply_mask=True, refine_steps=3),
        "fov": node("MoGeGeometryToFOV", moge_geometry=["geometry", 0], axis="horizontal", unit="degrees"),
        "seen": node("Pixal3DConditioning", clip_vision_model=["clip", 0], image=["crop", 0], camera_angle_x=["fov", 0]),
        "space_late": node("CFGOverride", model=["unet", 0], cfg=1.0, start_percent=0.667, end_percent=1.0),
        "space_calm": node("RescaleCFG", model=["space_late", 0], multiplier=0.7),
        "space_model": node("ModelSamplingSD3", model=["space_calm", 0], shift=5.0),
        "empty": node("EmptyTrellis2LatentStructure", batch_size=1),
        "space": sample("space_model", "seen", ["empty", 0], 56, 12, 7.5),
        "voxel": node("VaeDecodeStructureTrellis2", samples=["space", 0], vae=["shape_vae", 0], resolution="32"),
        "coarse": node("Trellis2ShapeStage", positive=["seen", 0], negative=["seen", 1], voxel=["voxel", 0]),
        "shape_late": node("CFGOverride", model=["unet", 0], cfg=1.0, start_percent=0.769, end_percent=1.0),
        "shape_model": node("RescaleCFG", model=["shape_late", 0], multiplier=0.5),
        "rough": sample("shape_model", "coarse", ["coarse", 2], 42, 20, 7.5),
        "fine": node("Trellis2UpsampleStage", positive=["coarse", 0], negative=["coarse", 1], shape_latent=["rough", 0], vae=["shape_vae", 0],
                     target_resolution=1536),
        "shape": sample("shape_model", "fine", ["fine", 2], 42, 12, 7.5, "simple"),
        "mesh": node("VaeDecodeShapeTrellis", samples=["shape", 0], vae=["shape_vae", 0]),
        "skin": node("Trellis2TextureStage", positive=["fine", 0], negative=["fine", 1], shape_latent=["shape", 0]),
        "paint": sample("unet", "skin", ["skin", 2], 43, 12, 1.0),
        "colours": node("VaeDecodeTextureTrellis", samples=["paint", 0], vae=["skin_vae", 0], shape_subdivides=["mesh", 1]),
        "whole": node("RemeshMesh", mesh=["mesh", 0], resolution=768, sign_mode="solid", **{"sign_mode.fill": 20.0, "sign_mode.qef": False},
                      band=1.0, project_back=0.0, fix_poles=False, smooth_iters=20, drop_small_components=0.01, precluster_max_verts=20_000_000),
        "few": node("DecimateMesh", mesh=["whole", 0], target_face_count=100_000, placement_mode="midpoint"),
        "smooth": node("MeshSmoothNormals", mesh=["few", 0], crease_angle=180.0),
        "unfolded": node("UnwrapMesh", mesh=["smooth", 0], segmenter="pec", resolution=2048, padding=1, weld_distance=0.0002),
        "baked": node("BakeTextureFromVoxel", mesh=["unfolded", 0], voxel_colors=["colours", 0], texture_size=2048, reference_mesh=["mesh", 0]),
        "bumps": node("BakeNormalMapFromMesh", low_poly=["unfolded", 0], high_poly=["whole", 0], resolution=2048, cage_distance=0.05,
                      ignore_backfaces=True),
        "painted": node("ApplyTextureToMesh", mesh=["unfolded", 0], base_color=["baked", 0], metallic=["baked", 1], roughness=["baked", 2],
                        normal_map=["bumps", 0]),
        "soft": node("MeshSmoothNormals", mesh=["painted", 0], crease_angle=180.0),
        "solid": node("SaveGLB", mesh=["soft", 0], filename_prefix=name),
    }


def call(path: str, body: dict | None = None, timeout: float = 15):
    request = urllib.request.Request(URL + path, data=json.dumps(body).encode() if body else None, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(request, timeout=timeout) as r:
        answer = r.read()
    return json.loads(answer) if answer else None


def run(graph: dict) -> Path:
    """Has the service make what the graph says, and returns the one file it gave."""
    pid = call("/prompt", {"prompt": graph})["prompt_id"]
    end = time.monotonic() + TAKES_S
    while not (done := call(f"/history/{pid}").get(pid)):
        if time.monotonic() > end:
            call("/interrupt", {"prompt_id": pid})
            raise TimeoutError("the 3D maker")
        time.sleep(0.3)
    if done["status"]["status_str"] != "success":
        raise RuntimeError(str(done["status"]["messages"][-1])[:300])
    said = next(v for out in done["outputs"].values() for kind, v in out.items() if kind in ("images", "3d"))[0]
    return HOUSE / "out" / said.get("subfolder", "") / said["filename"]


def person(photo: Path) -> bool | None:
    """Whether a real person is in the picture; None when nobody can say."""
    with Image.open(photo) as im:
        small = ImageOps.exif_transpose(im).convert("RGB")
    small.thumbnail((640, 640))
    out = io.BytesIO()
    small.save(out, "JPEG", quality=85)
    try:
        seen = finder.ask(PERSON, out.getvalue()).get("person")
    except Exception as exc:  # noqa: BLE001  what nobody has looked at is not made
        log.warning("nobody could look at %s: %s", photo.name, repr(exc)[:160])
        return None
    return seen if isinstance(seen, bool) else None


def order(source: str) -> str | None:
    """Starts making the thing in the picture `source` of the materials and returns the key of the 3D file to come; its flat
    cut-out, `<key without .glb>.png`, comes within seconds. None: it is not made. Raises Person for a picture of a real one."""
    photo = MATERIALS / source
    if not photo.is_file():
        return None
    stem = "3d-" + hashlib.sha1(RECIPE.encode() + photo.read_bytes()).hexdigest()[:12]
    key, names = stem + ".glb", (stem + ".png", stem + ".glb")
    with lock:
        if key in making:
            return key
    if all((MATERIALS / name).is_file() for name in names):
        return key
    try:
        call("/system_stats", timeout=2)
    except (OSError, ValueError) as exc:
        log.warning("no 3D maker: %s", str(exc)[:120])
        return None
    if (seen := person(photo)) is not False:
        log.info("%s is not made into 3D: %s", source, "a person" if seen else "nobody could tell")
        if seen:
            raise Person(source)
        return None
    with lock:
        if key not in making:
            poster, thing = making[names[0]], making[key] = Future(), Future()
            maker.submit(make, photo, stem, poster, thing)
    return key


def job(path: Path) -> Future | None:
    """The work that will produce this file (a thing or its flat picture), if it is under way."""
    return making.get(path.name)


def cut_out(photo: Path, given: Path, name: str) -> Image.Image:
    """The thing alone, trimmed to its size. A picture that is cut out already is taken as it is."""
    with Image.open(photo) as im:
        picture = ImageOps.exif_transpose(im).convert("RGBA")
    picture.thumbnail((2 * WIDEST, 2 * WIDEST))
    if sum(picture.getchannel("A").histogram()[:16]) < 0.05 * picture.width * picture.height:
        picture.save(given)
        raw = run(cutting(given.name, name))
        try:
            with Image.open(raw) as im:
                picture = im.convert("RGBA")
        finally:
            raw.unlink(missing_ok=True)
        clean = painter.lift  # the soft edges of our own cut still carry the background's colour
    else:
        clean = lambda im: im.crop(im.getchannel("A").point(lambda a: 255 * (a > 12)).getbbox())  # noqa: E731  as he sees it
    alpha = picture.getchannel("A")
    if sum(alpha.histogram()[128:]) < 0.005 * picture.width * picture.height:
        raise ValueError("there is no thing to cut out")
    picture = clean(picture)
    picture.thumbnail((WIDEST, WIDEST))
    return picture


def make(photo: Path, stem: str, poster: Future, thing: Future) -> None:
    t0 = time.monotonic()
    name = f"{stem}-{time.time_ns()}"
    given = HOUSE / "in" / f"{name}.png"
    try:
        given.parent.mkdir(parents=True, exist_ok=True)
        picture = cut_out(photo, given, name)
        flat = io.BytesIO()
        picture.save(flat, "PNG")
        finder.store(stem + ".png", flat.getvalue())
        poster.set_result(None)
        picture.save(given)
        raw = run(shaping(given.name, name))
        try:
            with tempfile.TemporaryDirectory(prefix="velody-3d-") as folder:
                light = Path(folder) / "raw.glb"
                light.write_bytes(raw.read_bytes())
                tree, rest = finder.split_glb(finder.lighten(light))
        finally:
            raw.unlink(missing_ok=True)
        tree["asset"]["extras"] = {"pose": [0, 0]}  # yaw and pitch from which the photograph saw it (web/solids.js); the graph stays at home
        glb = finder.join_glb(tree, rest)
        finder.store(stem + ".glb", glb)
        failed = None
    except Exception as exc:  # noqa: BLE001  the picture stays flat
        failed = exc
    given.unlink(missing_ok=True)
    try:
        call("/free", {"unload_models": True, "free_memory": True})  # the card has other work
    except (OSError, ValueError):
        pass
    with lock:  # before anybody hears of the end, so that whoever asks again then starts anew
        making.pop(stem + ".png", None)
        making.pop(stem + ".glb", None)
    if failed:
        log.warning("%s from %s failed: %s", stem, photo.name, str(failed)[:200])
        for future in (poster, thing):
            if not future.done():
                future.set_exception(failed)
    else:
        log.info("%s from %s after %.1fs, %.1f MB", stem, photo.name, time.monotonic() - t0, len(glb) / 1e6)
        thing.set_result(None)


def fetch() -> None:
    """Downloads the pinned models and hangs them where the service looks."""
    for place, (repo, revision, file) in MODELS.items():
        said = subprocess.run(["uvx", "--from", "huggingface_hub", "hf", "download", repo, "--revision", revision, file], stdin=subprocess.DEVNULL, check=True,
                              capture_output=True, text=True, timeout=7200).stdout.strip().splitlines()[-1].removeprefix("path=")
        link = HOUSE / "models" / place
        link.parent.mkdir(parents=True, exist_ok=True)
        link.unlink(missing_ok=True)
        os.symlink(said, link)
        print(f"{place} <- {repo}@{revision[:8]}")


if __name__ == "__main__":
    fetch()
