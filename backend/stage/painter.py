"""Pictures painted on demand, cut out, changed and brought to life, by the resident image and video models."""
from __future__ import annotations

import hashlib
import html
import json
import logging
import re
import shutil
import subprocess
import time
import urllib.request
from concurrent.futures import Future, ThreadPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image, ImageOps

from common import MATERIALS

log = logging.getLogger("painter")
PAINTER = "http://127.0.0.1:8188"
PAINTED = Path.home() / ".local/share/velody/images"
PAINTER_INPUT = Path.home() / "llms/comfyui/input"
SHAPES = {"tall": (800, 1280), "wide": (1280, 800), "square": (1024, 1024)}
CUT_SHAPES = {"tall": (400, 640), "wide": (640, 400), "square": (512, 512)}
PICTURE_AREA, FILM_AREA = 800 * 1280, 480 * 768

# What the image model needs to hear every time, so that nobody who describes a picture has to know it.
WHOLE = ", rich in detail, filling the whole frame from edge to edge, purely visual, without any lettering, captions or logos"
ALONE = (", one single subject, whole and uncropped with free space around it, isolated on a seamless plain mid-grey background,"
         " even light, no cast shadow, no ground")
SAME = " Everything else stays exactly in place: the same composition, the same camera."
STILL_CAMERA = " The camera is locked off on a tripod and never moves; framing and background stay exactly the same."

FILM_FRAMES, FILM_STEPS = 49, 4
FILM_FPS = 24  # twice the frames of the model's 16 a second, so everything moves at three quarters of its speed
TURN = 7  # frames in which the end of a film is carried into its beginning
PARTS = 7  # a film is finished in this many short pieces, because a picture has to wait for the piece in hand

FIGURE = re.compile(r'<figure\b(?:[^>"]|"[^"]*")*>', re.I)
MOTION: dict[str, tuple[str, str]] = {}  # film -> (the picture it starts from, what moves)
painting: dict[str, Future] = {}
painters = ThreadPoolExecutor(2)
filmers = ThreadPoolExecutor(1)
drawing: set[str] = set()  # pictures being painted; a film makes way for them at once
scene = 0  # counts how often the person has moved on; films of an earlier scene are not wanted any more


def node(kind: str, **inputs) -> dict:
    return {"class_type": kind, "inputs": inputs}


WAN = "Wan2.2-I2V-A14B-Moe-Distill-Lightx2v-{}-nvfp4.safetensors"
MODELS = {
    "klein": node("UNETLoader", unet_name="flux-2-klein-4b-nvfp4.safetensors", weight_dtype="default"),
    "reader": node("CLIPLoader", clip_name="qwen_3_4b_fp4_flux2.safetensors", type="flux2"),
    "lens": node("VAELoader", vae_name="flux2-vae.safetensors"),
    "scissors": node("LoadBackgroundRemovalModel", bg_removal_name="birefnet_v2_dis5k_bf16.safetensors"),
    "wan0": node("UNETLoader", unet_name=WAN.format("high"), weight_dtype="default"),
    "wan1": node("UNETLoader", unet_name=WAN.format("low"), weight_dtype="default"),
    "wan-reader": node("CLIPLoader", clip_name="umt5_xxl_int8_convrot.safetensors", type="wan"),
    "wan-lens": node("VAELoader", vae_name="wan_2.1_vae.safetensors"),
    "between": node("FrameInterpolationModelLoader", model_name="rife_v4.26.safetensors"),
}
reel: dict = {}  # the film being made. Everything a job names stays in the painter's memory, so every job names it all


def painter(path: str, body: dict | None = None) -> dict | None:
    req = urllib.request.Request(PAINTER + path, data=json.dumps(body).encode() if body else None,
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=15) as r:
        answer = r.read()
    return json.loads(answer) if answer else None


def order(graph: dict, front: bool) -> str:
    return painter("/prompt", {"front": front, "prompt": {**MODELS, **reel, **graph}})["prompt_id"]


def result(pid: str) -> dict | None:
    """The outputs of a job of the painter, or None while it is not finished."""
    if not (done := painter(f"/history/{pid}").get(pid)):
        return None
    if done["status"]["status_str"] != "success":
        raise RuntimeError(str(done["status"]["messages"][-1])[:300])
    return done["outputs"]


def develop(pid: str, limit: float) -> dict:
    t0 = time.monotonic()
    while (outputs := result(pid)) is None:
        if time.monotonic() - t0 > limit:
            raise TimeoutError("painter")
        time.sleep(0.04)
    return outputs


def warm() -> None:
    """Reads every model into memory when the server starts. Reading a film model cannot be interrupted, and a picture
    ordered in that moment would wait for seconds."""
    for name in MODELS:
        filmers.submit(lambda name=name: develop(order({"look": node("PreviewAny", source=[name, 0])}, front=False), 120))


def sized(source: Path, area: int) -> tuple[int, int]:
    """The size with this many pixels and the proportions of the source, in the steps the models can draw."""
    with Image.open(source) as im:
        w, h = ImageOps.exif_transpose(im).size
    scale = (area / (w * h)) ** 0.5
    return round(w * scale / 16) * 16, round(h * scale / 16) * 16


def seed(key: str) -> int:
    return int(hashlib.sha1(key.encode()).hexdigest()[:12], 16)


# ------------------------------------------------------------------ pictures


def paint(key: str, prompt: str, size: tuple[int, int] | None, source: str | None = None, cut: bool = False) -> None:
    """One picture from the resident NVFP4 model: from words alone, or an existing picture changed by them."""
    t0 = time.monotonic()
    graph = {"text": node("CLIPTextEncode", text=prompt, clip=["reader", 0])}
    guide = ["text", 0]
    if source:
        if source in painting:
            painting[source].result(60)
        size = sized(MATERIALS / source, PICTURE_AREA)
        shown = PAINTER_INPUT / f"edit-{key}"
        shutil.copyfile(MATERIALS / source, shown)
        graph |= {"source": node("LoadImage", image=shown.name),
                  "fitted": node("ImageScale", image=["source", 0], upscale_method="lanczos", width=size[0], height=size[1], crop="disabled"),
                  "seen": node("VAEEncode", pixels=["fitted", 0], vae=["lens", 0]),
                  "guide": node("ReferenceLatent", conditioning=guide, latent=["seen", 0])}
        guide = ["guide", 0]
    w, h = size
    graph |= {
        "none": node("ConditioningZeroOut", conditioning=guide),
        "canvas": node("EmptyFlux2LatentImage", width=w, height=h, batch_size=1),
        "steps": node("Flux2Scheduler", steps=4, width=w, height=h),
        "sampler": node("KSamplerSelect", sampler_name="euler"),
        "noise": node("RandomNoise", noise_seed=seed(key)),
        "guider": node("CFGGuider", model=["klein", 0], positive=guide, negative=["none", 0], cfg=1.0),
        "run": node("SamplerCustomAdvanced", noise=["noise", 0], guider=["guider", 0], sampler=["sampler", 0], sigmas=["steps", 0],
                    latent_image=["canvas", 0]),
        "picture": node("VAEDecode", samples=["run", 0], vae=["lens", 0])}
    result = ["picture", 0]
    if cut:
        graph |= {"thing": node("RemoveBackground", bg_removal_model=["scissors", 0], image=result, resolution=1024),
                  "rest": node("InvertMask", mask=["thing", 0]),
                  "alone": node("JoinImageWithAlpha", image=result, alpha=["rest", 0])}
        result = ["alone", 0]
    graph["out"] = node("SaveImage", images=result, filename_prefix=key)
    try:
        raw = PAINTED / develop(order(graph, front=True), 60)["out"]["images"][0]["filename"]
    finally:
        (PAINTER_INPUT / f"edit-{key}").unlink(missing_ok=True)
    part = MATERIALS / f"{key}.part"
    im = Image.open(raw)
    (lift(im) if cut else im.convert("RGB")).save(part, "WEBP", quality=88)
    part.rename(MATERIALS / key)
    raw.unlink()
    log.info("painted %s in %.1fs: %s", key, time.monotonic() - t0, prompt[:80])


def lift(im: Image.Image) -> Image.Image:
    """The cut-out thing without the grey that its soft edges took from the background, trimmed to its own size."""
    px = np.asarray(im, dtype=np.float32)
    colour, alpha = px[..., :3], px[..., 3:] / 255
    ground = np.median(colour[alpha[..., 0] < 0.01], axis=0) if (alpha < 0.01).any() else 0
    pure = np.where(alpha > 0.05, (colour - (1 - alpha) * ground) / np.maximum(alpha, 0.05), colour)
    out = Image.fromarray(np.concatenate([pure.clip(0, 255), alpha * 255], axis=2).astype(np.uint8), "RGBA")
    return out.crop(out.getchannel("A").point(lambda a: 255 * (a > 12)).getbbox())


def ask(key: str, *work) -> str:
    if (key not in painting or painting[key].done()) and not (MATERIALS / key).is_file():
        drawing.add(key)
        painting[key] = painters.submit(paint, key, *work)
        painting[key].add_done_callback(lambda _: drawing.discard(key))
    return key


def named(kind: str, *what) -> str:
    return f"{kind}-{hashlib.sha1('|'.join(map(str, what)).encode()).hexdigest()[:12]}.webp"


def picture(words: str, shape: str = "tall", world: str | None = None, cut: bool = False) -> str:
    """Starts painting what the words describe and returns the key of the file to come."""
    prompt = f"{words.rstrip(' .')}. {world.rstrip(' .')}" if world else words.rstrip(" .")
    prompt += ALONE if cut else WHOLE
    return ask(named("cut" if cut else "pic", shape, prompt), prompt, (CUT_SHAPES if cut else SHAPES)[shape], None, cut)


def edit(key: str, instruction: str) -> str:
    """Starts changing a picture or photo as told, with its composition kept, and returns the key of the new one."""
    return ask(named("pic", key, instruction), instruction.rstrip(" .") + "." + SAME, None, key)


# ------------------------------------------------------------------ films


def expose(graph: dict, asked_in: int) -> dict:
    """One step of a film. It gives the painter up the moment a picture is wanted and is taken again afterwards."""
    while True:
        while drawing and scene == asked_in:
            time.sleep(0.04)
        if scene != asked_in:
            raise InterruptedError("the person has moved on")
        pid, t0 = order(graph, front=False), time.monotonic()
        while not drawing and scene == asked_in:
            if (outputs := result(pid)) is not None:
                return outputs
            if time.monotonic() - t0 > 120:
                raise TimeoutError("painter")
            time.sleep(0.04)
        painter("/queue", {"delete": [pid]})
        painter("/interrupt", {"prompt_id": pid})


def film(key: str, asked_in: int) -> None:
    """Brings a picture to life as an endless loop, step by step."""
    global reel
    still, motion = MOTION[key]
    if still in painting:
        painting[still].result(60)
    t0 = time.monotonic()
    w, h = sized(MATERIALS / still, FILM_AREA)
    start = PAINTER_INPUT / f"film-{key}{Path(still).suffix}"
    if reel and (given_up := reel["f-still"]["inputs"]["image"]) != start.name:  # its own has to stay for going on
        (PAINTER_INPUT / given_up).unlink(missing_ok=True)
    shutil.copyfile(MATERIALS / still, start)
    graph = {
        "f-still": node("LoadImage", image=start.name),
        "f-fitted": node("ImageScale", image=["f-still", 0], upscale_method="lanczos", width=w, height=h, crop="disabled"),
        "f-text": node("CLIPTextEncode", text=motion.rstrip(" .") + "." + STILL_CAMERA, clip=["wan-reader", 0]),
        "f-none": node("ConditioningZeroOut", conditioning=["f-text", 0]),
        "f-start": node("WanImageToVideo", positive=["f-text", 0], negative=["f-none", 0], vae=["wan-lens", 0], width=w, height=h,
                        length=FILM_FRAMES, batch_size=1, start_image=["f-fitted", 0]),
        "f-model0": node("ModelSamplingSD3", model=["wan0", 0], shift=5.0),
        "f-model1": node("ModelSamplingSD3", model=["wan1", 0], shift=5.0)}
    latent = ["f-start", 2]
    for i in range(FILM_STEPS):
        graph[f"f-step{i}"] = node(
            "KSamplerAdvanced", model=[f"f-model{int(i >= FILM_STEPS // 2)}", 0], add_noise="disable" if i else "enable",
            noise_seed=seed(key), steps=FILM_STEPS, cfg=1.0, sampler_name="euler", scheduler="simple", positive=["f-start", 0],
            negative=["f-start", 1], latent_image=latent, start_at_step=i, end_at_step=i + 1,
            return_with_leftover_noise="disable" if i == FILM_STEPS - 1 else "enable")
        latent = [f"f-step{i}", 0]
    graph["f-frames"] = node("VAEDecode", samples=latent, vae=["wan-lens", 0])
    reel = graph | endless(["f-frames", 0])
    for name in ("f-start", *(f"f-step{i}" for i in range(FILM_STEPS)), "f-frames"):
        expose({"look": node("PreviewAny", source=[name, 0])}, asked_in)
    raws = []
    for i in range(PARTS):
        # nearly lossless: at the usual quality every joint shows as a small pulse
        outputs = expose({"video": node("CreateVideo", images=[f"f-part{i}", 0], fps=float(FILM_FPS)),
                          "out": node("SaveVideo", video=["video", 0], filename_prefix=key, format="mp4",
                                      **{"codec": "h264", "codec.encoding": "re-encode", "codec.encoding.crf": 4.0})}, asked_in)
        raws.append(PAINTED / outputs["out"]["images"][0]["filename"])
    reel = {}
    start.unlink()
    part = MATERIALS / f"{key}.part"
    subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-f", "concat", "-safe", "0", "-protocol_whitelist", "file,pipe", "-i", "pipe:0",
                    "-an", "-c:v", "libvpx-vp9", "-crf", "27", "-b:v", "0", "-deadline", "realtime", "-cpu-used", "5", "-row-mt", "1", "-threads", "8", "-f", "webm", str(part)],
                   input="".join(f"file 'file:{raw}'\n" for raw in raws), text=True, check=True, timeout=60)
    part.rename(MATERIALS / key)
    for raw in PAINTED.glob(f"{key}_*"):  # also the pieces that were written just before a picture interrupted them
        raw.unlink()
    log.info("filmed %s in %.1fs: %s", key, time.monotonic() - t0, motion[:80])


def endless(frames: list) -> dict:
    """Closes a film without a turn or a ghost: optical flow carries each of its last frames a little further into one of
    its first, so time always runs forwards. Then twice the frames, across the seam as well."""
    def some(first: int, count: int) -> dict:
        return node("ImageFromBatch", image=frames, batch_index=first, length=count)

    graph = {"f-middle": some(TURN, FILM_FRAMES - 2 * TURN), "f-first": some(TURN, 1)}
    film_so_far = ["f-middle", 0]
    for i in range(TURN):
        graph |= {f"f-end{i}": some(FILM_FRAMES - TURN + i, 1), f"f-begin{i}": some(i, 1),
                  f"f-pair{i}": node("ImageBatch", image1=[f"f-end{i}", 0], image2=[f"f-begin{i}", 0]),
                  f"f-flow{i}": node("FrameInterpolate", interp_model=["between", 0], images=[f"f-pair{i}", 0], multiplier=TURN + 1),
                  f"f-turn{i}": node("ImageFromBatch", image=[f"f-flow{i}", 0], batch_index=i + 1, length=1),
                  f"f-film{i}": node("ImageBatch", image1=film_so_far, image2=[f"f-turn{i}", 0])}
        film_so_far = [f"f-film{i}", 0]
    graph["f-ring"] = node("ImageBatch", image1=film_so_far, image2=["f-first", 0])
    pairs = (FILM_FRAMES - TURN) // PARTS
    for i in range(PARTS):
        graph |= {f"f-few{i}": node("ImageFromBatch", image=["f-ring", 0], batch_index=i * pairs, length=pairs + 1),
                  f"f-smooth{i}": node("FrameInterpolate", interp_model=["between", 0], images=[f"f-few{i}", 0], multiplier=2),
                  f"f-part{i}": node("ImageFromBatch", image=[f"f-smooth{i}", 0], batch_index=0, length=2 * pairs)}
    return graph


def stop_filming() -> None:
    """The person has moved on: the painter must be free for the next pictures. A film that is asked for again goes on
    from the last step it had reached."""
    global scene
    scene += 1


# ------------------------------------------------------------------ cues


def order_pictures(cue: str) -> str:
    """Starts the work behind every described or changed picture and leaves its key in the cue; the stage waits for the file."""
    def one(m: re.Match) -> str:
        tag = m[0]
        said = {k.lower(): html.unescape(v).strip() for k, v in re.findall(r'\sdata-([\w-]+)="([^"]*)"', tag)}
        cut = bool(re.search(r'\sdata-cut\b(?!-)', tag))
        if said.get("picture"):
            shape = said.get("shape")
            key = picture(said["picture"], shape if shape in SHAPES else "tall", said.get("world"), cut)
        elif said.get("edit") and re.fullmatch(r"[\w-]+\.(webp|jpe?g|png)", said.get("material", "")):
            cut, key = False, edit(said["material"], said["edit"])
        else:
            return tag
        film_key = ""
        if said.get("motion") and not cut:  # filmed when the stage first asks for it, so prepared answers cost nothing
            film_key = named("pic", key, said["motion"]).replace(".webp", ".webm")
            MOTION[film_key] = (key, said["motion"])
        tag = re.sub(r'\sdata-(?:picture|edit|material|world|motion|cut)\b(?!-)(?:="[^"]*")?', "", tag)
        return tag[:7] + f' data-material="{key}"' + (f' data-film="{film_key}"' if film_key else "") + tag[7:]
    return FIGURE.sub(one, cue)


def job(f: Path) -> Future | None:
    """The work that will produce this file, started now if it is a film that nobody has asked for yet."""
    work = painting.get(f.name)
    if f.name in MOTION and not f.is_file() and (work is None or work.done()):
        work = painting[f.name] = filmers.submit(film, f.name, scene)
    return work
