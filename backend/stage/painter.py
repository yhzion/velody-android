"""Pictures painted on demand, cut out and changed, by the resident image model."""

from __future__ import annotations

import hashlib
import html
import json
import logging
import os
import re
import shutil
import subprocess
import time
import urllib.request
from concurrent.futures import Future, ThreadPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image, ImageOps

from common import DATA, MATERIALS, NAS_TEXTURES, TILES, texture_directory

log = logging.getLogger("painter")
PAINTER = "http://127.0.0.1:8188"
PAINTED = Path.home() / ".local/share/velody/images"
PAINTER_INPUT = Path.home() / "llms/comfyui/input"
SURVEYOR = [str(Path.home() / "llms/comfyui/.venv/bin/python"), str(Path(__file__).with_name("depth.py"))]
SHAPES = {"tall": (800, 1280), "wide": (1280, 800), "square": (1024, 1024)}
CUT_SHAPES = {"tall": (400, 640), "wide": (640, 400), "square": (512, 512)}
PICTURE_AREA = 800 * 1280

# What the image model needs to hear every time, so that nobody who describes a picture has to know it.
WHOLE = ", rich in detail, filling the whole frame from edge to edge, purely visual, without any lettering, captions or logos"
ALONE = ", one single subject, whole and uncropped with free space around it, isolated on a seamless plain mid-grey background, even light, no cast shadow, no ground"
SAME = " Everything else stays exactly in place: the same composition, the same camera."

# With pieces of a release before his eyes. They steer him only together with the words for their look, and those have to come first.
RELEASE = (
    "{look}. Another picture of the same release as the reference pictures: the same artwork, graphic treatment, film, colours, light and material, but"
    " another subject and another composition: {words}. Purely visual, no lettering, no logo, nobody from the reference pictures"
)
EDGES = ". The image fills the whole frame from edge to edge, no paper border, no margin, no lettering, no logo"
ARTWORK = DATA / "heard"  # where song_concept.py keeps them

FIGURE = re.compile(r'<figure\b(?:[^>"]|"[^"]*")*>', re.I)
painting: dict[str, Future] = {}
painters = ThreadPoolExecutor(2)
surveyors = ThreadPoolExecutor(1, "depth")  # there is one process, and it is asked one thing at a time
surveying: subprocess.Popen | None = None


def node(kind: str, **inputs) -> dict:
    return {"class_type": kind, "inputs": inputs}


MODELS = {
    "klein": node("UNETLoader", unet_name="flux-2-klein-4b-nvfp4.safetensors", weight_dtype="default"),
    "reader": node("CLIPLoader", clip_name="qwen_3_4b_fp4_flux2.safetensors", type="flux2"),
    "lens": node("VAELoader", vae_name="flux2-vae.safetensors"),
    "scissors": node("LoadBackgroundRemovalModel", bg_removal_name="birefnet_v2_dis5k_bf16.safetensors"),
}


def painter(path: str, body: dict | None = None, patience: float = 15) -> dict | None:
    req = urllib.request.Request(PAINTER + path, data=json.dumps(body).encode() if body else None, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=patience) as r:
        answer = r.read()
    return json.loads(answer) if answer else None


def order(graph: dict, front: bool, patience: float = 15) -> str:
    return painter("/prompt", {"front": front, "prompt": {**MODELS, **graph}}, patience)["prompt_id"]


def result(pid: str, patience: float = 15) -> dict | None:
    """The outputs of a job of the painter, or None while it is not finished."""
    if not (done := painter(f"/history/{pid}", patience=patience).get(pid)):
        return None
    if done["status"]["status_str"] != "success":
        raise RuntimeError(str(done["status"]["messages"][-1])[:300])
    return done["outputs"]


def develop(pid: str, limit: float) -> dict:
    end = time.monotonic() + limit
    while (outputs := result(pid, min(15.0, max(0.1, end - time.monotonic())))) is None:
        if time.monotonic() > end:
            raise TimeoutError("painter")
        time.sleep(0.04)
    return outputs


def warm() -> None:
    """Reads every model into memory when the server starts, behind the pictures, so that a picture ordered in that moment
    does not wait for them."""
    for name in MODELS:
        painters.submit(lambda name=name: develop(order({"look": node("PreviewAny", source=[name, 0])}, front=False), 120))


def sized(source: Path, area: int) -> tuple[int, int]:
    """The size with this many pixels and the proportions of the source, in the steps the models can draw."""
    with Image.open(source) as im:
        w, h = ImageOps.exif_transpose(im).size
    scale = (area / (w * h)) ** 0.5
    return round(w * scale / 16) * 16, round(h * scale / 16) * 16


def seed(key: str) -> int:
    return int(hashlib.sha1(key.encode()).hexdigest()[:12], 16)


# ------------------------------------------------------------------ pictures


def paint_like(key: str, prompt: str, size: tuple[int, int], artwork: tuple[str, ...], plain: str) -> None:
    """A new picture in the look of these; from the plain words alone when that does not work."""
    try:
        if gone := [name for name in artwork if not (ARTWORK / name).is_file()]:
            raise FileNotFoundError(", ".join(gone))
        paint(key, prompt, size, artwork=artwork)
    except Exception as why:  # noqa: BLE001  gone from the disk, or refused by the painter
        log.warning("%s is painted without its artwork: %s", key, str(why)[:160])
        paint(key, plain, size)


def paint(key: str, prompt: str, size: tuple[int, int] | None, source: str | None = None, cut: bool = False, artwork: tuple[str, ...] = (), *, tile=None, finish=None) -> None:
    """One picture from the resident NVFP4 model: from words alone, with others as references, or an existing picture changed by them.
    `finish` has the last hand in it, and may refuse it."""
    t0 = time.monotonic()
    shown: list[Path] = []
    graph = {"text": node("CLIPTextEncode", text=prompt, clip=["reader", 0])}
    guide = ["text", 0]
    if source:
        if source in painting:
            painting[source].result(60)
        size = sized(MATERIALS / source, PICTURE_AREA)
        shown.append(PAINTER_INPUT / f"edit-{key}")
        shutil.copyfile(MATERIALS / source, shown[0])
        graph |= {
            "source": node("LoadImage", image=shown[0].name),
            "fitted": node("ImageScale", image=["source", 0], upscale_method="lanczos", width=size[0], height=size[1], crop="disabled"),
            "seen": node("VAEEncode", pixels=["fitted", 0], vae=["lens", 0]),
            "guide": node("ReferenceLatent", conditioning=guide, latent=["seen", 0]),
        }
        guide = ["guide", 0]
    for n, name in enumerate(artwork):
        shown.append(PAINTER_INPUT / f"like{n}-{key}{Path(name).suffix}")
        shutil.copyfile(ARTWORK / name, shown[-1])
        graph |= {
            f"piece{n}": node("LoadImage", image=shown[-1].name),
            f"seen{n}": node("VAEEncode", pixels=[f"piece{n}", 0], vae=["lens", 0]),
            f"guide{n}": node("ReferenceLatent", conditioning=guide, latent=[f"seen{n}", 0]),
        }
        guide = [f"guide{n}", 0]
    w, h = size
    graph |= {
        "none": node("ConditioningZeroOut", conditioning=guide),
        "canvas": node("EmptyFlux2LatentImage", width=w, height=h, batch_size=1),
        "steps": node("Flux2Scheduler", steps=4, width=w, height=h),
        "sampler": node("KSamplerSelect", sampler_name="euler"),
        "noise": node("RandomNoise", noise_seed=seed(key)),
        "guider": node("CFGGuider", model=["klein", 0], positive=guide, negative=["none", 0], cfg=1.0),
        "run": node("SamplerCustomAdvanced", noise=["noise", 0], guider=["guider", 0], sampler=["sampler", 0], sigmas=["steps", 0], latent_image=["canvas", 0]),
        "picture": node("VAEDecode", samples=["run", 0], vae=["lens", 0]),
    }
    result = ["picture", 0]
    if cut:
        graph |= {
            "thing": node("RemoveBackground", bg_removal_model=["scissors", 0], image=result, resolution=1024),
            "rest": node("InvertMask", mask=["thing", 0]),
            "alone": node("JoinImageWithAlpha", image=result, alpha=["rest", 0]),
        }
        result = ["alone", 0]
    # SaveImage can otherwise return the name of a temporary PNG removed by an earlier order.
    graph["out"] = node("SaveImage", images=result, filename_prefix=f"{key}-{time.time_ns()}")
    try:
        raw = PAINTED / develop(order(graph, front=tile is None), 60)["out"]["images"][0]["filename"]
    finally:
        for f in shown:
            f.unlink(missing_ok=True)
    try:
        with Image.open(raw) as im:
            image = lift(im) if cut else im.convert("RGB")
            if work := tile or finish:
                image = work(image)
            if tile:
                publish_tile(key, image)
            else:
                part = MATERIALS / f"{key}.part"
                try:
                    image.save(part, "WEBP", quality=88)
                    part.replace(MATERIALS / key)
                finally:
                    part.unlink(missing_ok=True)
    finally:
        raw.unlink(missing_ok=True)
    log.info("painted %s in %.1fs: %s", key, time.monotonic() - t0, prompt[:80])


def publish_tile(key: str, image: Image.Image) -> None:
    if not NAS_TEXTURES:
        part = TILES / f"{key}.part"
        try:
            image.save(part, "WEBP", quality=92)
            part.replace(TILES / key)
        finally:
            part.unlink(missing_ok=True)
        return
    if Path(key).name != key or not key.startswith("tile-") or not key.endswith(".webp"):
        raise ValueError("invalid tile key")
    part = f".{key}.{time.time_ns()}.part"
    with texture_directory(TILES) as folder:
        fd = os.open(part, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600, dir_fd=folder)
        try:
            with os.fdopen(fd, "wb") as stream:
                image.save(stream, "WEBP", quality=92)
                stream.flush()
                os.fsync(stream.fileno())
            os.replace(part, key, src_dir_fd=folder, dst_dir_fd=folder)
        except BaseException:
            os.unlink(part, dir_fd=folder)
            raise


def lift(im: Image.Image) -> Image.Image:
    """The cut-out thing without the grey that its soft edges took from the background, trimmed to its own size."""
    px = np.asarray(im, dtype=np.float32)
    colour, alpha = px[..., :3], px[..., 3:] / 255
    ground = np.median(colour[alpha[..., 0] < 0.01], axis=0) if (alpha < 0.01).any() else 0
    pure = np.where(alpha > 0.05, (colour - (1 - alpha) * ground) / np.maximum(alpha, 0.05), colour)
    out = Image.fromarray(np.concatenate([pure.clip(0, 255), alpha * 255], axis=2).astype(np.uint8), "RGBA")
    return out.crop(out.getchannel("A").point(lambda a: 255 * (a > 12)).getbbox())


CUT_S = 4.0  # seconds a true photo may take to lose its background; after that it is shown as it is
# The general BiRefNet (Comfy-Org/BiRefNet @ 884af709, background_removal/birefnet.safetensors). The scissors of the painted things are made
# for thin structures and cut the flat middle out of a printed package (measured 2026-12-26).
CUTTER = "birefnet.safetensors"


def cut(photo: str, patience: float = CUT_S) -> str:
    """The key of a true photo with its background taken away and nothing else changed: no pixel of the thing is painted anew. The photo's
    own key when there is nothing to take away or the painter cannot do it, for the photo as it is beats none."""
    key = named("cut-real", photo)
    if (MATERIALS / key).is_file():
        return key
    shown, raw, part = PAINTER_INPUT / f"{time.time_ns()}-{photo}", None, MATERIALS / f"{key}.{time.time_ns()}.part"
    try:
        with Image.open(MATERIALS / photo) as im:
            if im.has_transparency_data and im.convert("RGBA").getchannel("A").getextrema()[0] == 0:
                return photo  # whoever published it has cut it out already
        shutil.copyfile(MATERIALS / photo, shown)
        graph = {
            "source": node("LoadImage", image=shown.name),
            "shears": node("LoadBackgroundRemovalModel", bg_removal_name=CUTTER),
            "thing": node("RemoveBackground", bg_removal_model=["shears", 0], image=["source", 0], resolution=1024),
            "rest": node("InvertMask", mask=["thing", 0]),
            "alone": node("JoinImageWithAlpha", image=["source", 0], alpha=["rest", 0]),
            "out": node("SaveImage", images=["alone", 0], filename_prefix=f"{key}-{time.time_ns()}"),
        }
        raw = PAINTED / develop(order(graph, front=True, patience=patience), patience)["out"]["images"][0]["filename"]
        with Image.open(raw) as im:
            alpha = im.getchannel("A")
            share = alpha.point(lambda a: 255 * (a > 128)).histogram()[255] / (im.width * im.height)
            if not 0.03 < share < 0.97:  # no thing was found, or nothing around it
                return photo
            im.crop(alpha.point(lambda a: 255 * (a > 12)).getbbox()).save(part, "WEBP", quality=90, exact=True)  # with the photo under it, for whoever has it changed (edit)
        part.replace(MATERIALS / key)
        return key
    except Exception as why:  # noqa: BLE001  the painter is away or busy
        log.warning("%s keeps its background: %s", photo, str(why)[:160])
        return photo
    finally:
        shown.unlink(missing_ok=True)
        part.unlink(missing_ok=True)
        if raw:
            raw.unlink(missing_ok=True)


def ask(key: str, *work, by=None) -> str:
    if (key not in painting or painting[key].done()) and not (MATERIALS / key).is_file():
        painting[key] = painters.submit(by or paint, key, *work)
    return key


def named(kind: str, *what) -> str:
    return f"{kind}-{hashlib.sha1('|'.join(map(str, what)).encode()).hexdigest()[:12]}.webp"


def picture(words: str, shape: str = "tall", world: str | None = None, cut: bool = False, artwork: tuple[str, ...] = ()) -> str:
    """Starts painting what the words describe and returns the key of the file to come. With `artwork`, files of a release, it becomes one
    more piece of it if `world` tells their look, and otherwise takes only their colours."""
    prompt = f"{words.rstrip(' .')}. {world.rstrip(' .')}" if world else words.rstrip(" .")
    prompt += ALONE if cut else WHOLE
    if artwork and not cut:
        like = RELEASE.format(look=world.rstrip(" ."), words=words.rstrip(" .")) if world else words.rstrip(" .") + EDGES
        return ask(named("pic", shape, like, *artwork), like, SHAPES[shape], artwork, prompt, by=paint_like)
    return ask(named("cut" if cut else "pic", shape, prompt), prompt, (CUT_SHAPES if cut else SHAPES)[shape], None, cut)


def edit(key: str, instruction: str) -> str:
    """Starts changing a picture or photo as told, with its composition kept, and returns the key of the new one."""
    return ask(named("pic", key, instruction), instruction.rstrip(" .") + "." + SAME, None, key)


# ------------------------------------------------------------------ cues


def order_pictures(cue: str, paint: bool = True, change: bool = True) -> str:
    """Starts the work behind every described or changed picture and leaves its key in the cue; the stage waits for the file.
    Without `paint` a described picture is left out; without `change` nothing is changed or redrawn either: what is there stays as it is."""

    def one(m: re.Match) -> str:
        tag = m[0]
        said = {k.lower(): html.unescape(v).strip() for k, v in re.findall(r'\sdata-([\w-]+)="([^"]*)"', tag)}
        if not change or not paint and said.get("picture"):
            return re.sub(r'\sdata-(?:picture|edit|world|artwork|motion|cut|as|parts)\b(?!-)(?:="[^"]*")?', "", tag)
        cut = bool(re.search(r"\sdata-cut\b(?!-)", tag))
        if said.get("picture"):
            shape = said.get("shape")
            key = picture(said["picture"], shape if shape in SHAPES else "tall", said.get("world"), cut, tuple(re.findall(r"[0-9a-f]{12}-(?:art\d|tone)\.png", said.get("artwork", ""))))
        elif said.get("edit") and re.fullmatch(r"[\w-]+\.(webp|jpe?g|png)", said.get("material", "")):
            cut, key = False, edit(said["material"], said["edit"])
        else:
            return tag if "motion" not in said else re.sub(r'\sdata-motion\b(?!-)(?:="[^"]*")?', "", tag)
        tag = re.sub(r'\sdata-(?:picture|edit|material|world|artwork|motion|cut)\b(?!-)(?:="[^"]*")?', "", tag)
        return tag[:7] + f' data-material="{key}"' + tag[7:]

    return FIGURE.sub(one, cue)


# ------------------------------------------------------------------ depth


def survey(key: str, source: str) -> None:
    """Makes the depth map of a picture, once that is painted (see depth.py)."""
    global surveying
    if source in painting:
        painting[source].result(60)
    t0 = time.monotonic()
    if surveying is None or surveying.poll() is not None:
        surveying = subprocess.Popen(
            SURVEYOR, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, env={**os.environ, "CUDA_VISIBLE_DEVICES": "", "HF_HUB_OFFLINE": "1"}
        )
    surveying.stdin.write(json.dumps([str(MATERIALS / source), str(MATERIALS / key)]) + "\n")
    surveying.stdin.flush()
    if (said := surveying.stdout.readline()) != "\n":
        raise RuntimeError(said.strip() or "the depth process is gone")
    log.info("depth of %s in %.1fs", source, time.monotonic() - t0)


def job(f: Path) -> Future | None:
    """The work that will produce this file, or None when nothing is under way for it. A depth map is begun when it is first asked for."""
    if m := re.fullmatch(r"(pic-\w+)\.depth\.webp", f.name):
        source = f"{m[1]}.webp"
        if source in painting or (MATERIALS / source).is_file():
            if (f.name not in painting or painting[f.name].done()) and not f.is_file():
                painting[f.name] = surveyors.submit(survey, f.name, source)
    return painting.get(f.name)
