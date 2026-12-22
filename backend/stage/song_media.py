"""Media beats of a song: the planner's picks, their collectors in parallel, and the 3D-first cues that show them."""
from __future__ import annotations

import html
import logging
import math
import re
import time
from collections.abc import Iterable
from dataclasses import dataclass
from pathlib import Path

import common
import cues
import finder
import painter
import solids

log = logging.getLogger("song_media")

KINDS = {"photo", "meme", "picture", "film", "cutout", "solid"}
EFFECTS = {"cutin", "punch", "fullbleed", "split", "sticker", "portal"}
SHAPES = {"tall", "wide", "square"}
KEY = re.compile(r"^[\w.-]+$")
POLL = 0.1


@dataclass
class Beat:
    line: int
    kind: str
    name: str = ""
    en: str = ""
    query: str = ""
    prompt: str = ""
    motion: str = ""
    shape: str = "tall"
    effect: str = "cutin"
    place: str = ""
    caption: str = ""
    on: str = ""
    raw: str = ""


@dataclass
class Asset:
    key: str
    kind: str
    source: str = ""
    of: str = ""
    film: str = ""


def _place_box(place: str | None) -> tuple[float, float, float, float] | None:
    """The box of a "x y w h" place in fractions, or None unless it is four finite fractions inside the screen."""
    if not place:
        return None
    parts = re.split(r"[\s,]+", place.strip())
    if len(parts) != 4:
        return None
    try:
        x, y, w, h = (float(v) for v in parts)
    except ValueError:
        return None
    if not all(math.isfinite(v) and 0.0 <= v <= 1.0 for v in (x, y, w, h)):
        return None
    if w <= 0.0 or h <= 0.0 or x + w > 1.0 + 1e-6 or y + h > 1.0 + 1e-6:
        return None
    return x, y, w, h


def parse_beat(cue: str, text: dict[int, str] | None = None) -> Beat | None:
    """One `<cue op="media" ...>` line of the planner as a beat, or None if it is not a usable one."""
    try:
        raw = cue.strip()
        if not re.match(r"<cue\b", raw, re.I):
            return None
        op = cues.attr(raw, "op")
        if op is not None and op.strip() != "media":
            return None
        line_s = (cues.attr(raw, "line") or "").strip()
        if not re.fullmatch(r"\d+", line_s):
            return None
        line = int(line_s)
        if text is not None and line not in text:
            return None
        kind = (cues.attr(raw, "kind") or "").strip()
        if kind not in KINDS:
            return None
        shape = (cues.attr(raw, "shape") or "tall").strip() or "tall"
        if shape not in SHAPES:
            return None
        effect = (cues.attr(raw, "effect") or "cutin").strip() or "cutin"
        if effect not in EFFECTS:
            return None
        place = html.unescape(cues.attr(raw, "place") or "").strip()
        if _place_box(place) is None:
            place = ""
        name = html.unescape(cues.attr(raw, "name") or "").strip()
        en = html.unescape(cues.attr(raw, "en") or "").strip()
        query = html.unescape(cues.attr(raw, "query") or "").strip()
        prompt = html.unescape(cues.attr(raw, "prompt") or "").strip()
        motion = html.unescape(cues.attr(raw, "motion") or "").strip()
        caption = html.unescape(cues.attr(raw, "caption") or "").strip()[:30]
        on = html.unescape(cues.attr(raw, "on") or "").strip()
        if on != "velody":
            on = ""
        if kind in {"photo", "meme"} and not (name or en or query):
            return None
        if kind == "solid" and not (name or en or query or prompt):
            return None
        if kind in {"picture", "cutout", "film"} and not prompt:
            return None
        if kind == "film" and not motion:
            return None
        return Beat(line=line, kind=kind, name=name, en=en, query=query, prompt=prompt, motion=motion,
                    shape=shape, effect=effect, place=place, caption=caption, on=on, raw=raw)
    except Exception:  # noqa: BLE001  an unreadable line is never a beat
        return None


def parse_beats(cues: Iterable[str], text: dict[int, str] | None = None) -> list[Beat]:
    """Every valid beat in these planner lines, in order."""
    out: list[Beat] = []
    for one in cues:
        beat = parse_beat(one, text)
        if beat is not None:
            out.append(beat)
    return out


# ------------------------------------------------------------------ collectors


def _key_ok(key: object) -> bool:
    return isinstance(key, str) and bool(KEY.fullmatch(key))


def _existing(results: Iterable[dict] | None) -> dict | None:
    for item in results or ():
        if not isinstance(item, dict):
            continue
        key = item.get("key")
        if _key_ok(key) and (common.MATERIALS / key).is_file():
            return item
    return None


def _wait(paths: tuple[Path, ...], deadline: float) -> bool:
    """Waits for every file to be there, polling briefly; False once the deadline has passed."""
    while True:
        if all(path.is_file() for path in paths):
            return True
        if time.monotonic() >= deadline:
            return False
        time.sleep(POLL)


def _attr(text: str, name: str) -> str:
    m = re.search(rf'\b{re.escape(name)}="([^"]*)"', text or "")
    return html.unescape(m[1]) if m else ""


def collect(beat: Beat, timeout: float = 45.0) -> Asset | None:
    """Brings the asset of a beat from the internet, the painter or the 3D maker; None if it does not arrive in time."""
    try:
        deadline = time.monotonic() + max(0.0, float(timeout))
        if beat.kind == "photo":
            found = _existing(finder.photos(beat.en or beat.name, beat.name, 1))
            if found is None:
                return None
            return Asset(key=found["key"], kind="photo", source=found.get("source", ""), of=found.get("of", ""))
        if beat.kind == "meme":
            found = None
            if beat.query or beat.name:
                found = _existing(finder.memes(beat.name, beat.en, 1, query=beat.query))
            if found is not None:
                return Asset(key=found["key"], kind="meme", source=found.get("source", ""), of=found.get("of", ""))
            found = _existing(finder.photos(beat.en or beat.name, beat.name, 1))
            if found is None:
                return None
            return Asset(key=found["key"], kind="photo", source=found.get("source", ""), of=found.get("of", ""))
        if beat.kind in {"picture", "cutout"}:
            if not beat.prompt:
                return None
            key = painter.picture(beat.prompt, beat.shape, None, cut=(beat.kind == "cutout"))
            if not _key_ok(key) or not _wait((common.MATERIALS / key,), deadline):
                return None
            return Asset(key=key, kind=beat.kind)
        if beat.kind == "film":
            if not beat.prompt or not beat.motion:
                return None
            raw = (f'<figure data-picture="{html.escape(beat.prompt, quote=True)}" data-shape="{html.escape(beat.shape, quote=True)}"'
                   f' data-motion="{html.escape(beat.motion, quote=True)}"></figure>')
            ordered = painter.order_pictures(raw)
            picture_key = _attr(ordered, "data-material")
            film_key = _attr(ordered, "data-film")
            if not _key_ok(picture_key) or not _wait((common.MATERIALS / picture_key,), deadline):
                return None
            if not _key_ok(film_key):
                film_key = ""
            if film_key:
                painter.job(common.MATERIALS / film_key)  # the film needs its still already on disk
                if _wait((common.MATERIALS / film_key,), deadline):
                    return Asset(key=picture_key, kind="film", film=film_key)
            return Asset(key=picture_key, kind="film", film="")
        if beat.kind == "solid":
            generated = bool(beat.prompt)
            source = of = ""
            if generated:
                photo_key = painter.picture(beat.prompt, beat.shape, None, cut=True)
                if not _key_ok(photo_key) or not _wait((common.MATERIALS / photo_key,), deadline):
                    return None
            else:
                found = _existing(finder.photos(beat.en or beat.name, beat.name, 1))
                if found is None:
                    return None
                photo_key = found["key"]
                source, of = found.get("source", ""), found.get("of", "")
            glb_key = solids.order(photo_key)
            if _key_ok(glb_key):
                poster = Path(glb_key).stem + ".png"
                if _wait((common.MATERIALS / glb_key, common.MATERIALS / poster), deadline):
                    return Asset(key=glb_key, kind="solid", source=source, of=of)
            if (common.MATERIALS / photo_key).is_file():
                return Asset(key=photo_key, kind="cutout" if generated else "photo")
            return None
    except Exception as exc:  # noqa: BLE001  collecting never stops the song
        log.warning("media %s for line %s failed: %s", beat.kind, beat.line, str(exc)[:200])
        return None
    return None


# ------------------------------------------------------------------ place


def _candidates(bw: float, bh: float) -> list[tuple[float, float, float, float]]:
    margin = 0.04
    room_x, room_y = max(0.0, 1.0 - 2 * margin - bw), max(0.0, 1.0 - 2 * margin - bh)
    out: list[tuple[float, float, float, float]] = []
    for fx in (0.0, 0.25, 0.5, 0.75, 1.0):
        x = min(max(margin + fx * room_x, 0.0), max(0.0, 1.0 - bw))
        for fy in (0.0, 0.25, 0.5, 0.75, 1.0):
            y = min(max(margin + fy * room_y, 0.0), max(0.0, 1.0 - bh))
            out.append((round(x, 4), round(y, 4), round(bw, 4), round(bh, 4)))
    return out


def choose_place(beat: Beat, line_place: str, hello: dict, anchor: str = "") -> str:
    """A spot for the media that keeps clear of the lyric's box (explicit place and fullbleed are kept)."""
    if beat.on == "velody":
        if _place_box(beat.place):
            return beat.place.strip()
        if _place_box(anchor) or cues.box(anchor):
            return anchor.strip()
        if _place_box(line_place) or cues.box(line_place):
            return line_place.strip()
        return "full"
    if _place_box(beat.place):
        return beat.place.strip()
    if beat.effect == "fullbleed":
        return "full"
    hello = hello or {}
    try:
        w = float(hello.get("w", 475) or 475)
    except (TypeError, ValueError):
        w = 475.0
    try:
        h = float(hello.get("h", 751) or 751)
    except (TypeError, ValueError):
        h = 751.0
    wide = w > h
    bw, bh = {"cutin": (0.42, 0.32), "punch": (0.5, 0.42), "sticker": (0.38, 0.38),
              "split": (0.5, 0.55), "portal": (0.5, 0.5)}.get(beat.effect, (0.42, 0.32))
    lyric = cues.box(line_place)
    lx, ly, lw, lh = lyric if lyric else (0.0, 0.0, 1.0, 1.0)
    lyric_area = lw * lh
    best: tuple | None = None
    best_box = (0.04, 0.04, bw, bh)
    for _ in range(4):
        for b in _candidates(bw, bh):
            ox = min(b[0] + b[2], lx + lw) - max(b[0], lx)
            oy = min(b[1] + b[3], ly + lh) - max(b[1], ly)
            overlap = max(0.0, ox) * max(0.0, oy)
            dx = max(0.0, max(b[0] - (lx + lw), lx - (b[0] + b[2])))
            dy = max(0.0, max(b[1] - (ly + lh), ly - (b[1] + b[3])))
            cx, cy = b[0] + b[2] / 2 - (lx + lw / 2), b[1] + b[3] / 2 - (ly + lh / 2)
            score = (1 if overlap > 0.5 * lyric_area else 0, round(overlap, 6),
                     -(dx if wide else dy), -(dy if wide else dx), -(cx * cx + cy * cy), round(b[0] + b[1], 4))
            if best is None or score < best:
                best, best_box = score, b
        if best is not None and best[0] == 0:
            break
        bw, bh = max(0.18, bw * 0.82), max(0.18, bh * 0.82)
    return cues.spot(best_box)


# ------------------------------------------------------------------ cue


_CSS: dict[str, tuple[str, ...]] = {
    "cutin": (
        ".m{position:relative;width:100%;height:100%;perspective: 900px; transform-style: preserve-3d;"
        "transform:scale(calc(1 + var(--pulse, 0) * .035)) rotate(calc(var(--bass, 0) * -.8deg + var(--energy, 0) * .4deg))}",
        ".m figure{position:absolute;inset:0;margin:0;width:100%;height:100%;border:5px solid #fff;border-radius:20px;overflow:hidden;"
        "box-shadow:0 18px 40px #000c;transform:rotateY(-8deg) rotateX(4deg) translateZ(30px);animation:m-cutin .25s cubic-bezier(.2,1.5,.35,1) both}",
        ".m .cap{position:absolute;left:6%;bottom:6%;max-width:88%;padding:6px 14px;border-radius:999px;background:#ffe500;color:#111;"
        "font-weight:700;font-size:clamp(15px,4.2vw,30px);line-height:1.2;letter-spacing:0;box-shadow:0 4px 12px #0008;transform:rotate(-3deg);"
        "animation:m-cutin-cap .22s .08s ease-out both}",
        "@keyframes m-cutin{from{opacity:0;transform:rotateY(-8deg) rotateX(4deg) translateZ(30px) scale(.55) rotate(-8deg)}"
        "to{opacity:1;transform:rotateY(-8deg) rotateX(4deg) translateZ(30px) scale(1) rotate(0deg)}}",
        "@keyframes m-cutin-cap{from{opacity:0;translate:0 18px}to{opacity:1;translate:0 0}}",
    ),
    "punch": (
        ".m{position:relative;width:100%;height:100%;perspective: 900px; transform-style: preserve-3d;"
        "transform:scale(calc(1 + var(--pulse, 0) * .06)) rotate(calc((var(--bass, 0) - var(--energy, 0)) * 1.2deg))}",
        ".m figure{position:absolute;inset:0;margin:0;width:100%;height:100%;border-radius:10px;overflow:hidden;"
        "box-shadow:0 12px 34px #000c;transform:rotateY(4deg) rotateX(-2deg) translateZ(18px);animation:m-punch .3s cubic-bezier(.15,.9,.2,1) both}",
        ".m .cap{position:absolute;left:0;right:0;bottom:2%;padding:0 4%;text-align:center;font-weight:700;font-size:clamp(22px,6vw,46px);"
        "line-height:1.1;color:#fff;letter-spacing:0;text-shadow:0 3px 0 #000,0 0 18px #000;animation:m-punch-cap .28s ease-out both}",
        "@keyframes m-punch{from{opacity:.3;transform:rotateY(4deg) rotateX(-2deg) translateZ(18px) scale(1.3) rotate(-3deg)}"
        "to{opacity:1;transform:rotateY(4deg) rotateX(-2deg) translateZ(18px) scale(1) rotate(0deg)}}",
        "@keyframes m-punch-cap{from{opacity:0;transform:scale(1.6)}to{opacity:1;transform:scale(1)}}",
    ),
    "fullbleed": (
        ".m{position:relative;width:100%;height:100%;perspective: 900px; transform-style: preserve-3d;"
        "transform:scale(calc(1 + var(--pulse, 0) * .03)) rotate(calc(var(--bass, 0) * .6deg))}",
        ".m figure{position:absolute;inset:0;margin:0;width:100%;height:100%;overflow:hidden;"
        "transform:rotateY(-3deg) rotateX(1deg) translateZ(12px);animation:m-full .3s ease-out both}",
        ".m figure img{object-fit: cover !important}",
        ".m figure video{object-fit: cover !important}",
        ".m .cap{position:absolute;left:8%;bottom:7%;max-width:84%;padding:6px 14px;border-radius:8px;background:#000c;color:#fff;"
        "font-weight:700;font-size:clamp(16px,4.4vw,32px);line-height:1.2;letter-spacing:0;animation:m-full-cap .25s .06s ease-out both}",
        "@keyframes m-full{from{opacity:0;transform:rotateY(-3deg) rotateX(1deg) translateZ(12px) scale(1.12)}"
        "to{opacity:1;transform:rotateY(-3deg) rotateX(1deg) translateZ(12px) scale(1)}}",
        "@keyframes m-full-cap{from{opacity:0;translate:0 14px}to{opacity:1;translate:0 0}}",
    ),
    "split": (
        ".m{position:relative;width:100%;height:100%;perspective: 900px; transform-style: preserve-3d;"
        "transform:scale(calc(1 + var(--pulse, 0) * .035)) rotate(calc(var(--bass, 0) * -.6deg + var(--energy, 0) * 1.1deg))}",
        ".m figure{position:absolute;inset:0;margin:0;width:100%;height:100%;border:3px solid #fff;border-radius:16px;overflow:hidden;"
        "background:#000;box-shadow:0 12px 30px #0009;transform:rotateY(6deg) rotateX(-2deg) translateZ(20px);animation:m-split .3s ease-out both}",
        ".m .cap{position:absolute;left:0;right:0;bottom:4%;padding:0 6%;text-align:center;font-weight:700;font-size:clamp(15px,4vw,28px);"
        "line-height:1.2;letter-spacing:0;color:#fff;text-shadow:0 2px 8px #000;animation:m-split-cap .25s .05s ease-out both}",
        "@keyframes m-split{from{opacity:0;transform:rotateY(6deg) rotateX(-2deg) translateZ(20px) translateX(-10%)}"
        "to{opacity:1;transform:rotateY(6deg) rotateX(-2deg) translateZ(20px) translateX(0)}}",
        "@keyframes m-split-cap{from{opacity:0;translate:0 10px}to{opacity:1;translate:0 0}}",
    ),
    "sticker": (
        ".m{position:relative;width:100%;height:100%;perspective: 900px; transform-style: preserve-3d;"
        "transform:scale(calc(1 + var(--pulse, 0) * .05)) rotate(calc((var(--bass, 0) + var(--energy, 0)) * 1.6deg))}",
        ".m figure{position:absolute;inset:0;margin:0;width:100%;height:100%;border:0;background:none;overflow:visible;"
        "filter:drop-shadow(0 12px 16px #000a);transform:rotateY(-6deg) rotateX(3deg) translateZ(40px);animation:m-sticker 3s ease-in-out infinite alternate}",
        ".m figure img{object-fit: contain}",
        ".m .cap{position:absolute;left:6%;bottom:4%;padding:5px 12px;border-radius:999px;background:#fff;color:#111;font-weight:700;"
        "font-size:clamp(14px,4vw,28px);line-height:1.2;letter-spacing:0;box-shadow:0 4px 10px #0007;transform:rotate(-4deg);"
        "animation:m-sticker-cap .24s ease-out both}",
        "@keyframes m-sticker{from{transform:rotateY(-6deg) rotateX(3deg) translateZ(40px) translateY(-3%) rotate(-3deg)}"
        "to{transform:rotateY(6deg) rotateX(-2deg) translateZ(40px) translateY(3%) rotate(3deg)}}",
        "@keyframes m-sticker-cap{from{opacity:0;scale:.8}to{opacity:1;scale:1}}",
    ),
    "portal": (
        ".m{position:relative;width:100%;height:100%;perspective: 900px; transform-style: preserve-3d;"
        "transform:scale(calc(1 + var(--pulse, 0) * .04)) rotate(calc(var(--bass, 0) * 1deg))}",
        ".m figure{position:absolute;inset:0;margin:0;width:100%;height:100%;border-radius:16px;overflow:hidden;"
        "box-shadow:0 16px 40px #000b;transform-origin:50% 50%;transform:rotateY(-10deg) rotateX(4deg) translateZ(24px);"
        "animation:m-portal 4s ease-in-out infinite alternate}",
        ".m .cap{position:absolute;left:8%;bottom:6%;padding:6px 14px;border-radius:10px;background:#000b;color:#fff;font-weight:700;"
        "font-size:clamp(15px,4vw,30px);line-height:1.2;letter-spacing:0;animation:m-portal-cap .3s ease-out both}",
        "@keyframes m-portal{from{transform:rotateY(-18deg) rotateX(6deg) translateZ(10px)}"
        "to{transform:rotateY(18deg) rotateX(-6deg) translateZ(30px)}}",
        "@keyframes m-portal-cap{from{opacity:0;translate:0 12px}to{opacity:1;translate:0 0}}",
    ),
}


def _css(effect: str, solid: bool) -> str:
    if solid:
        extra = ""
        if effect == "fullbleed":
            extra = ".m figure img{object-fit: cover !important}.m figure video{object-fit: cover}"
        elif effect == "sticker":
            extra = ".m figure img{object-fit: contain}"
        return (
            ".m{position:relative;width:100%;height:100%;perspective: 900px; transform-style: preserve-3d;"
            "transform:scale(calc(1 + var(--pulse, 0) * .045)) rotate(calc(var(--bass, 0) * -.8deg + var(--energy, 0) * .5deg));"
            "animation:m-solid .28s ease-out both}"
            ".m figure{position:absolute;inset:0;margin:0;width:100%;height:100%}" + extra +
            ".m .cap{position:absolute;left:6%;bottom:6%;max-width:88%;padding:6px 14px;border-radius:999px;background:#ffe500;color:#111;"
            "font-weight:700;font-size:clamp(15px,4.2vw,30px);line-height:1.2;letter-spacing:0;box-shadow:0 4px 12px #0008;"
            "animation:m-solid-cap .22s .08s ease-out both}"
            "@keyframes m-solid{from{opacity:0;scale:.88}to{opacity:1;scale:1}}"
            "@keyframes m-solid-cap{from{opacity:0;translate:0 14px}to{opacity:1;translate:0 0}}"
        )
    return "".join(_CSS.get(effect, _CSS["cutin"]))


def build_cue(beat: Beat, asset: Asset, *, start: float, until: float, place: str, cue_id: str, layer: str = "info") -> str:
    """The stage cue for a collected asset, in the spirit of a film recap: 3D stage, fast effect, short caption."""
    if not _key_ok(asset.key):
        raise ValueError(f"bad material key: {asset.key!r}")
    if asset.film and not _key_ok(asset.film):
        raise ValueError(f"bad film key: {asset.film!r}")
    if not _key_ok(cue_id):
        raise ValueError(f"bad cue id: {cue_id!r}")
    if not re.fullmatch(r"[\w-]+", layer or ""):
        raise ValueError(f"bad layer: {layer!r}")
    solid = asset.key.endswith(".glb")
    caption = beat.caption.strip()
    cap = f'<div class="cap">{html.escape(caption)}</div>' if caption else ""
    figure = f'<figure data-material="{html.escape(asset.key)}"' + (
        f' data-film="{html.escape(asset.film)}"' if asset.film else "") + "></figure>"
    css = _css(beat.effect, solid)
    return (
        f'<cue id="{html.escape(cue_id)}" layer="{html.escape(layer)}" place="{html.escape(place.strip(), quote=True)}"'
        f' at="t:{start:.2f}" until="t:{until:.2f}" out="0.18s">'
        f'<style>{css}</style><div class="m">{figure}{cap}</div></cue>'
    )
