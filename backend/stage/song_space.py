"""The place in which a song is staged as one take: what it is made of, how it is lit, and what waits along the way through it.

A model writes it once for the whole song, in short lines of a small notation; every line is checked by itself, so that a bad one costs nothing
but itself. Until it is there, or when nobody writes one, the same description is made by rule from what is known of the song. The page
(web/take.js) builds the place from it, lays the camera's way through it and finds a place for every line that is sung."""
from __future__ import annotations

import asyncio
import colorsys
import copy
import hashlib
import json
import logging
import re
import threading
import time
from collections import Counter
from collections.abc import AsyncIterator

import models

log = logging.getLogger("song_space")
KINDS = ("plaster stone concrete marble wood metal glass cloth brick tile asphalt sand leaf snow lacquer light paper water windows ice rust glitter grass").split()
PARTS = ("block post cone ball dome arch ring stair sheet rope gable tree rock crystal disc tube tuft leafs bell bottle cup drop wheel figure").split()
AIRS = "dust rain snow ash petals leaves sparks bubbles none".split()
LONG = 5  # scenes may be of one colour
MOVES = "walk glide low rise sink high fly push still".split()
HOWS = "one ring both left right over scatter far".split()
BOARDS = "stand wall hang wrap float door scatter shadow road".split()  # how a line can stand in the place
LINKS = "into out onto lift under tilt".split()  # how one scene leads into the next, see web/way.js
SHAPES = "round square arch keyhole".split()
LIVELY = "turning swinging floating beating toppling rising growing shrinking".split()
DEEDS = "on push before behind above inside".split()  # what Velody does with the great thing of a scene, see web/way.js
ACTS = "drop stack push swing float magnet blow throw shatter melt merge ribbon inflate jamo brush stretch echo".split()
REST_S = 2.6  # without a word, for the world to turn over or the camera to turn round
LEAST_S = 11.0  # a scene that is shorter has no time to be understood
WRITER_S = 150.0  # for the journey, and again for the scenes: a careful model needs 85 s for the first; what takes longer comes too late for most of a song
SIDE_BY_SIDE = 8  # scenes that are written at once: a provider that is asked for more turns every call away for a while
SPARE = "anthropic/claude-sonnet-5-6"  # writes what the chosen model could not
MOST_FORMS, MOST_PARTS, MOST_SETS = 14, 14, 6
SMALL = 0.02

JOURNEY = """You direct a music video that is one single take: a camera that never cuts travels through a chain of scenes from the first bar to the last. The lyrics stand in the
scenes as things. Velody, a small drop of luminous liquid with a face, is who we follow. Others will build every scene from your words out of simple solid forms with
real light, so think in things, scale, light and movement, never in effects.

What makes such a take great:
- The world has ONE RULE of its own, stated by the first scene, kept strictly, and its consequence is the climax. Time and scale are material. Things are built and heavy, not decoration.
- Near and far change roles in one movement. We see her react before we see what she sees. A small human detail carries the large picture. Light has a source inside the scene.
- Two chapters of colour in a song, three at most, each ruled by one hue in shade and light. The change of colour is THE turn of the story and comes once, so it must not come early. When the course of the
  official video is given, its chapters are yours: the same ruling hues, turning at the same scene. Inside a chapter only the amount of light changes: verses hold back, hooks burst with light. Mass, repetition and symmetry, and one thing that breaks them. Cloth, water, leaves move as one body.
- Every scene has one witty idea that only a camera in space can tell, and that comes out of what its lines say here: something is first seen as one thing and turns out to be another, by scale, viewpoint, gravity, inside and outside, reflection or shadow. Say it in one plain sentence that a child would understand and be surprised by.
- Velody is never a bystander: in every scene she causes what happens to the great thing, is caught in it, rides it, hides behind it or is surprised by it.
- The way out of a scene is an idea, too: a thing of this scene is or holds the next world. It lands on an accent and means something. The last scene answers the first.

The links the camera can fly, each a real movement through space:
into THING: a small thing in this scene has an opening (an eye, a keyhole, a bell, a cup, a window, the hole of a letter); the camera goes through it and is in the next scene, whose measure is that small
out THING: the camera draws back through an opening and all of this scene was inside THING, a small thing that stands in the NEXT scene
onto THING: THING has a flat round or square upper side (a table, a drum, a coin, a record, a cake); the camera lands on it, and the next scene is a whole world on top of it
lift THING: the camera rises, and all of this scene was a small world on the upper side of THING, which stands in the NEXT scene
under: the floor is a surface; the camera rolls over through it, and what looked like the mirror image is the next scene, upside down until one is there
tilt: the wall ahead becomes the ground; gravity turns by a quarter, and one walks on along it
Never the same kind twice in a row, only what is possible after that scene, and as many different kinds as the song allows.

Answer in English, exactly in this form, no other text. First two journeys that are quite different in rule and world, in four lines each, then the bolder one that tells THIS song better, worked out:
A RULE: ...   A WORLD: ...   A IMAGE: ...   A END: ...
B RULE: ...   B WORLD: ...   B IMAGE: ...   B END: ...
CHOSEN: A or B, and why in one line
RULE: the one rule of this world
WORLD: where all of this is, the matter it is made of, with era
COLOURS: S0-S5 #shade #light; S6-S8 #shade #light; why it turns there       (every scene is in one chapter)
IMAGE: the one image people will remember, and in which scene
END: what the last picture says that the first did not
then for every scene that is listed, one line each:
S0: SEEN first ... TURNS OUT ... | LINE how that comes from its words, by number | HERO the one great thing that carries it, with its size in metres | SHE what Velody does with the hero, and at which line | LINK kind THING: what becomes what, and why here
The last scene has no link. Under 60 words for a scene."""

SCENE = """You build one scene of a music video that is one single take in real 3D space. A program makes it from your description, in metres, out of simple parts of matter, with real light,
shade, haze and reflections; the camera walks through it at 1.6 m over the ground, for as long as the scene lasts, about 2 m in a second. The lyrics stand in it by themselves, so do Velody and the way.
The director's words are your brief: his idea must be understood at first sight. Compose like a film: ONE great thing that carries the idea (the hero), beside which the way leads; near things that pass close by,
in a row or as gates, to give rhythm and depth; one simple great silhouette far away. Few forms, each well built, repeated with order. Never strew small things on a plain. A lit frame: strong light
from one side with long shadows, or lamps in the dark that light walls and floor; never a black hole, never everything in one tone: the hero stands out by light or colour.
One hue may rule, but the frame needs its whole scale: something close to black, something close to white, and the hue in between. So low stays deep (at night darker than #2a2a2a in weight), most matters are
either clearly darker or clearly lighter than it, and lamps or lit panes bring the light.
Give things real sizes (a door 2.1, a table .75, a column 7, a house 9, a tree 8), or on purpose wrong ones where the idea is about scale, and then one ordinary thing beside it that shows the scale.
Build things from several parts so that they are recognised by their outline: a clock has a rim, numbers' ticks and two hands; a piano has keys, legs and a lid.

Write only lines of this form, in this order, no other text:
IDEA: the director's idea in your words, under 25 words
MOVE: one of {MOVES}      (orbit goes round the hero, push goes straight to it, rise and sink change height)
SKY: top #hex low #hex stars 0..1 clouds 0..1 [disc]       low is the colour of horizon and haze and fills much of the frame; disc shows sun or moon
LIGHT: #hex from 0..360 height 5..80 strong 0..1.5 fill 0..1       from: 0 ahead of the camera (against the light), 90 from the right, 180 behind it; fill: how light the shade is, .3 to .6
HAZE: 0..1
AIR: {AIRS}
MATTER name: kind #hex [glow 0..4] [shine 0..1]       4 to 7 of them; kind is one of {KINDS}
        light shines by itself (glow 1 to 3) and lights what is near; glass is clear; windows is a facade with lit windows
GROUND: name wet 0..1 relief 0..1       a matter from above; wet 0 is usual: only where water or a mirror is the idea of this scene is it more; relief: hills beside the way
BOARD: name       the matter of walls on which lines are written, clearly {TONE} than the lettering
FORM name: part; part; part       3 to 5 forms of 3 to 12 parts
        a part is: kind matter x y z width height depth [turn degrees] [tilt degrees] [leaf matter]
        x to the right, y up to its foot (every part stands on its foot, also ball and ring), z to the front; the form stands on y 0 and faces z. kind is one of {PARTS}
        arch and ring stand upright and one can go through them; sheet is hanging cloth; gable is a roof; rope sags between two ends; tree takes "leaf matter" for its crown; leafs is a bush;
        tuft is grass; tube lies on its side; disc is a flat round slab; crystal is a tall six-sided stone; cone stands on its wide end; bell also makes lamps, skirts and hanging coats; cup is open above, a bowl
        when it is flat; drop is a tear with its point up; wheel stands upright, with spokes;
        figure is a person in a long coat, 1.8 high and .7 wide: people are only ever this, dark against haze or light, never built of cones and balls
SET: form how [every m] [distance m] [xsize] [turning|swinging|floating|beating|toppling|rising|growing|shrinking] [L12]; ...       2 to 4 in all. toppling: they fall like dominoes, one after the other; rising: they come out of
        the ground; growing, shrinking: over ten seconds, from or to a fifth of the size you give; with a line's number it begins when that line is sung. how is one of
        one (the hero, once; do this first), ring (around the hero), both, left, right (rows along the way), over (across the way: one goes through or under it), far (on the horizon)
WORDS: 2 or 3 of {BOARDS}       how the lines stand: stand (free letters on the ground), wall (painted on a wall, for one line of the whole song that is worth it), hang (high in the air), wrap (around a pillar), float (over water), door (in a gate one
        goes through), scatter (letters at all depths that are the line from one single point only), shadow (a tangle of letters throws the line on a wall), road (painted on the ground; only with rise, high, fly)
SHE: act [L12]; act [L14]       1 to 3 things Velody does with the hero, by line number or, without one, while nobody sings: on (sits on top of it), push (leans against its side), before (tiny in front of it),
        behind (looks out from behind it), above (floats over it), inside (in the middle of it)
L12: board act       optional, for at most 2 lines, by number: how it stands and what its letters do when sung, one of {ACTS}. Only where the words tell it."""
SCENE = (SCENE.replace("{AIRS}", " | ".join(AIRS)).replace("{KINDS}", ", ".join(KINDS)).replace("{PARTS}", ", ".join(PARTS)).replace("{MOVES}", ", ".join(MOVES))
         .replace("{BOARDS}", ", ".join(BOARDS)).replace("{ACTS}", ", ".join(ACTS)))
DOOR = """a part "hole round|square|arch|keyhole x y z width height" is the opening through which the camera goes: put it on the front of the thing, its foot between .4 and 1.6 m high, .15 to 1.6 m wide, no wider than
        the thing, and let nothing of the thing stand before it. The thing itself is worth being looked at from near: a clear outline, a rim around the opening."""
FLAT = """its highest part is flat and level (disc or block), .3 to 3 m wide, between .5 and 1.3 m high, and nothing stands on it: there is a whole world on it."""


# ------------------------------------------------------------------ the course of a song

def hooks(sections: list[dict], text: dict[int, str]) -> set[int]:
    """The sections in which the song says what it always comes back to: most of their words come again elsewhere. Without words, the loudest."""
    def tight(n: int) -> str:
        return re.sub(r"\(.*?\)|\W", "", text.get(n, "").lower())
    where: dict[str, set[int]] = {}
    for k, s in enumerate(sections):
        for n in s["lines"]:
            if len(tight(n)) > 3:
                where.setdefault(tight(n), set()).add(k)
    worth = {}
    for k, s in enumerate(sections):
        own = {tight(n) for n in s["lines"]} & where.keys()
        again = sum(len(where[t]) - 1 for t in own if len(where[t]) > 1)
        if own and again >= 0.5 * len(own):
            worth[k] = again / len(own) + 1.2 * (s.get("energy") or 0.5)
    if not worth:
        loud = [(s.get("energy") or 0.5, k) for k, s in enumerate(sections) if k]
        return {k for e, k in loud if e >= max(loud)[0] - 0.05} if loud else {0}
    best = max(worth.values())
    return {k for k, w in worth.items() if w >= best * 0.72}


def scenes_of(sections: list[dict], text: dict[int, str], lyrics: list[dict]) -> list[dict]:
    """The scenes of the take: {t, end, hook, energy, lines, sections, links}, energy from 0 to 1 within this song. A section is one, unless it is too short
    for it. `links`: how the camera can go over into the next: the world turns over, or the camera turns round, only while nobody sings."""
    known = [s["energy"] for s in sections if s.get("energy") is not None]
    low, high = (min(known), max(known)) if known else (0, 1)
    middle = hooks(sections, text)
    out: list[dict] = []
    for k, s in enumerate(sections):
        if s["start"] is None:
            continue
        end = s["end"] or s["start"] + 20
        loud = 0.5 if s.get("energy") is None or high - low < 0.05 else (s["energy"] - low) / (high - low)
        one = {"t": round(s["start"], 2), "end": round(end, 2), "hook": k in middle, "energy": round(loud, 2), "lines": list(s["lines"]), "sections": [k]}
        last = out[-1] if out else None
        if last and (last["end"] - last["t"] < LEAST_S or one["end"] - one["t"] < LEAST_S * (0.6 if one["hook"] != last["hook"] else 1)):
            a, b = last["end"] - last["t"], one["end"] - one["t"]
            last |= {"end": one["end"], "hook": last["hook"] or one["hook"], "energy": round((last["energy"] * a + loud * b) / (a + b), 2), "lines": last["lines"] + one["lines"], "sections": last["sections"] + [k]}
        else:
            out.append(one)
    sung = {l["n"]: (l["t"], (l.get("chars") or [l.get("end") or l["t"] + 3])[-1]) for l in lyrics if l.get("t") is not None}
    for one, after in zip(out, out[1:]):
        last = max((sung[n][1] for n in one["lines"] if n in sung), default=one["end"] - 9)
        rows = [sung[n] for n in after["lines"] if n in sung]
        rests = [b - a for a, b in zip([max(last, one["end"] - 2.5), *(end for _, end in rows)], [*(start for start, _ in rows), after["end"] - 3])]
        one["links"] = ["into", "onto", *(["under", "tilt"] if rests[0] >= REST_S else []), *(["out"] if rests[0] >= REST_S else []), *(["lift"] if max(rests) >= REST_S else [])]
    return out


SHEET = "PALETTE INK COLOURS IDEA ABOUT STORY PLAY SIGNS PLACES SPACE LIGHT SHAPE THINGS MOOD NEVER TAKEN STYLE".split()


def journey_prompt(song: str, scenes: list[dict], text: dict[int, str], sheet: dict[str, str], seen: dict | None, past: list[str], wishes: str = "") -> str:
    """What the director gets: the song, its world, what its official video does with light, and its scenes with their lines. `seen`: see song_concept.course."""
    rows = [song]
    if sheet:
        rows += ["What is known of its world:", *(f"{k}: {sheet[k]}" for k in SHEET if k in sheet), "It is a new work of this release: its colours, never a scene that is TAKEN."]
    if seen:
        rows += [f"Its official video, scene by scene ({seen['times']}). Take its mood from there, its light, colours, weight, rhythm and above all where it turns; never its people, its sets or its shots:",
                 *(["COLOURS is settled by it, write it so: " + "; ".join(f"S{a}-S{z} {c['shade']} {c['light']}" for a, z, c in _spans(seen["chapters"], len(scenes)))] if seen.get("chapters") else []),
                 *(f"S{k}: {seen['scenes'][k]}" for k in range(len(scenes)) if k in seen["scenes"]), *([f"TURN: {seen['turn']}"] if seen.get("turn") else [])]
    if past:
        rows.append("The last songs were these journeys; this one is another in rule, world and links:\n- " + "\n- ".join(past))
    if wishes:
        rows.append(wishes)
    rows.append("The scenes of the take:")
    for k, s in enumerate(scenes):
        rows.append(f"S{k}{' (hook)' if s['hook'] else ''}, {s['end'] - s['t']:.0f} s, energy {round(s['energy'] * 10)}{', possible links ' + ', '.join(s['links']) if s.get('links') else ''}: " + (" / ".join(f"{n}: {text[n]}" for n in s["lines"] if n in text) or "nobody sings"))
    return "\n".join(rows)


def _spans(chapters: list[dict], count: int) -> list[tuple[int, int, dict]]:
    return [(c["from"], (after["from"] if after else count) - 1, c) for c, after in zip(chapters, [*chapters[1:], None])]


def read_journey(text: str, scenes: list[dict]) -> dict | None:
    """{rule, world, colours, image, end, scenes: [{told, link, thing}]}, or None when it is no journey."""
    count = len(scenes)
    at = text.find("CHOSEN")
    text = text[max(0, at):]
    out: dict = {"scenes": [{"told": "", "link": None, "thing": ""} for _ in range(count)]}
    for name in ("RULE", "WORLD", "COLOURS", "IMAGE", "END"):
        if m := re.search(rf"^\W*{name}\W*:\s*(.+)$", text, re.M):
            out[name.lower()] = m[1].strip()[:600]
    for m in re.finditer(r"^\W*S(\d+)\W*:\s*(.+(?:\n(?!\W*S\d+\W*:).+)*)", text, re.M):
        if (k := int(m[1])) < count:
            told = re.sub(r"\s*\n\s*", " ", m[2]).strip()[:900]
            link = re.search(r"LINK\W+(\w+)\s*([^:|]*)", told)
            kind = link[1].lower() if link else ""
            out["scenes"][k] = {"told": told, "link": kind if kind in LINKS else None, "thing": _word(re.sub(r"(?i)^(the|a|an)\s+", "", link[2].strip()))[:30] if link else ""}
    for m in re.finditer(r"S(\d+)(?:\s*[-\u2013]\s*S?(\d+))?\W*?(#[0-9a-fA-F]{6})\W+(#[0-9a-fA-F]{6})", out.get("colours", "")):
        for s in out["scenes"][int(m[1]): int(m[2] or m[1]) + 1]:
            s["chapter"] = (m[3].lower(), m[4].lower())
    known = sum(bool(s["told"]) for s in out["scenes"])
    if known < max(1, count * 0.7):
        return None
    used: list[str] = []
    for k, s in enumerate(out["scenes"][:-1]):  # never the same twice in a row, and the world does not turn over while somebody sings
        able = scenes[k].get("links") or LINKS
        if s["link"] not in able or used[-1:] == [s["link"]]:
            s["link"] = next((kind for kind in able[k % len(able):] + able if kind not in ((used or [None])[-1], out["scenes"][k + 1]["link"])), able[0])
        used.append(s["link"])
        s["thing"] = s["thing"] or "opening"
    out["scenes"][-1]["link"] = None
    return out


def turn(journey: dict, scenes: list[dict], palette: list[str]) -> None:
    """Nobody wants to look at one colour for three minutes: a song that is of one hue from its first scenes on turns once, at a hook where there is one, into the
    richest hue of its palette that is another."""
    told = journey["scenes"]
    if len(told) <= LONG or not all(s.get("chapter") for s in told):
        return
    of = [_hls(s["chapter"][1]) for s in told]
    if of[2][2] < 0.2 or any(_apart(c[0], of[2][0]) > 0.09 or c[2] < 0.2 for c in of[3:]):
        return
    if other := [c for c in map(_hls, palette) if c[2] > 0.25 and _apart(c[0], of[2][0]) > 0.09]:
        hue, _, sat = max(other, key=lambda c: c[2] * (1 - abs(2 * c[1] - 1)))
        at = next((k for k in range(4, len(told) - 1) if scenes[k]["hook"]), len(told) // 2)
        for s in told[at:]:
            s["chapter"] = (_hue(hue, 0.1, min(sat, 0.6)), _hue(hue, 0.42, min(sat, 0.7)))


def scene_prompt(journey: dict, k: int, one: dict, text: dict[int, str], ink: str, palette: list[str], wishes: str = "") -> str:
    """What the hand gets that builds scene k: the whole journey in short, its own part of it, and the things of the links that it has to make."""
    here, before = journey["scenes"][k], journey["scenes"][k - 1] if k else None
    rows = [f"{name.upper()}: {journey[name]}" for name in ("rule", "world", "colours", "image") if name in journey]
    rows += [f"The palette of the song: {' '.join(palette)}; its lettering is {ink}, so keep a calm part of the picture clearly {'darker' if light_of(ink) > 0.3 else 'lighter'}."]
    if chapter := here.get("chapter"):
        rows.append(f"The colour of this chapter rules sky, ground and most matters: shade {chapter[0]}, light {chapter[1]}. At most one small thing has another colour, and it means something.")
    if before:
        rows.append(f"The scene before: {before['told']}")
    rows += [f"YOUR SCENE, S{k}, {one['end'] - one['t']:.0f} s, energy {round(one['energy'] * 10)} of 10{', the hook: the largest and brightest of all' if one['hook'] else ''}: {here['told']}",
             "Its lines: " + (" / ".join(f"{n}: {text[n]}" for n in one["lines"] if n in text) or "nobody sings")]
    if k + 1 < len(journey["scenes"]):
        rows.append(f"The scene after it: {journey['scenes'][k + 1]['told'][:300]}")
    if here["link"] in ("into", "onto"):
        rows.append(f"You also make FORM {here['thing']}, through which one leaves this scene; do not put it into SET, the program places it. " + ("In it " + DOOR if here["link"] == "into" else "On it: " + FLAT))
    if before and before["link"] in ("out", "lift"):
        rows.append(f"You also make FORM {before['thing']}, out of which one has just come: the whole scene before was {'inside' if before['link'] == 'out' else 'on top of'} it. Do not put it into SET. " + ("In it " + DOOR if before["link"] == "out" else "On it: " + FLAT))
    if here["link"] == "under":
        rows.append("The floor is the surface through which one leaves: a dark, wet, shining ground.")
    if wishes:
        rows.append(wishes)
    return "\n".join(rows)


# ------------------------------------------------------------------ reading a description

NUMBER = re.compile(r"-?\d*\.?\d+")
HEX = re.compile(r"#[0-9a-fA-F]{6}\b")


def _named(text: str, name: str, low: float, high: float, usual: float) -> float:
    m = re.search(rf"\b{name}\s*[:=]?\s*(-?\d*\.?\d+)", text)
    return min(high, max(low, float(m[1]))) if m else usual


def _word(text: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")


def light_of(color: str) -> float:
    return sum(k * (int(color[i: i + 2], 16) / 255) ** 2.2 for k, i in ((0.2126, 1), (0.7152, 3), (0.0722, 5)))


def part(text: str, matters: dict) -> dict | None:
    """One part of a form: kind matter x y z w h d, then what turns it."""
    words = re.sub(r"(?i)\b(?:x|y|z|w|h|d|width|height|depth)\s*[=:]?\s*(?=-?\.?\d)", " ", text.replace(",", " ")).split()  # some name the numbers
    if len(words) < 5 or (kind := words[0].lower()) not in (*PARTS, "hole"):
        return None
    if kind == "hole":  # has no matter: nothing is there, or the next scene
        words.insert(1, "")
        matter = ""
    elif not (matter := _matter(words[1], matters)):
        return None
    n = []
    for w in words[2:]:
        if not NUMBER.fullmatch(w):
            break
        n.append(float(w))
    if len(n) < 4:
        return None
    turn, tilt = ([*n[6:8], 0.0, 0.0][:2]) if len(n) > 6 else (0.0, 0.0)
    tilt = min(90.0, max(-90.0, tilt))
    n = (n + [n[3]] * 8)[:6] if len(n) >= 6 else [*n[:3], n[3], n[4] if len(n) > 4 else n[3], n[3]]
    x, y, z = (min(40.0, max(-40.0, v)) for v in n[:3])
    w, h, d = (min(60.0, max(SMALL, abs(v))) for v in n[3:])
    out = {"kind": kind, "matter": matter, "x": x, "y": y, "z": z, "w": w, "h": h, "d": d, "turn": _named(text, "turn", -360, 360, turn), "tilt": _named(text, "tilt", -90, 90, tilt)}
    if kind == "hole":
        out["shape"] = next((w for w in words if w.lower() in SHAPES), "round")
    if (m := re.search(r"\bleaf\s+([\w-]+)", text)) and (leaf := _matter(m[1], matters)):
        out["leaf"] = leaf
    return out


def _matter(word: str, matters: dict) -> str | None:
    """The matter somebody means: by its name, or the first of that kind."""
    return next((n for n in matters if n == _word(word)), None) or next((n for n, m in matters.items() if m["kind"] == word.lower() or word.lower() in n), None)


def _centred(parts: list[dict]) -> list[dict]:
    """A form stands on its own foot, wherever its author has drawn it."""
    for axis, long in (("x", "w"), ("z", "d")):
        middle = (min(p[axis] - p[long] / 2 for p in parts) + max(p[axis] + p[long] / 2 for p in parts)) / 2
        for p in parts:
            p[axis] = round(p[axis] - middle, 3)
    low = min(p["y"] for p in parts)
    for p in parts if low < -4 else ():
        p["y"] -= low
    return parts


def _sets(text: str, forms: dict, ring: bool = False) -> list[dict]:
    out = []
    for one in text.split(";"):
        words = one.replace(",", " ").split()
        name = next((_word(w) for w in words if _word(w) in forms), None)
        how = next((w.lower() for w in words if w.lower() in HOWS), None)
        if not name or not how:
            continue
        n = [float(w) for w in words if NUMBER.fullmatch(w) and float(w) >= 0]
        size = next((float(w[1:]) for w in words if re.fullmatch(r"x\d*\.?\d+", w)), 1.0)
        every, off = (_named(one, "every", 0, 80, 0), _named(one, "distance", 0, 90, 0)) if "every" in one or "distance" in one else (n[1] if len(n) > 1 else 0, n[0] if n else 0) if ring else (n[0] if n else 0, n[1] if len(n) > 1 else 0)
        out.append({"form": name, "how": how, "every": min(80.0, every), "off": min(90.0, off), "size": min(3.0, max(0.3, size)), **({"moves": moves} if (moves := next((w for w in words if w in LIVELY), None)) else {}), **({"at": int(m[1])} if (m := re.search(r"\bL(\d+)\b", one)) else {})})
    return out[:MOST_SETS]


def read_scene(text: str) -> dict:
    """What somebody has written about one scene, as the page can use it, whatever is missing left out."""
    plan: dict = {"matters": {}, "forms": {}, "lines": {}}
    for key, name, value in _rows(text):
        colors = [c.lower() for c in HEX.findall(value)]
        low = value.lower()
        if key in ("IDEA", "SEEN", "PLACE"):
            plan[key.lower()] = value[:300]
        elif key == "SKY" and len(colors) > 1:
            plan["sky"] = {"top": colors[0], "low": colors[1], "stars": _named(low, "stars", 0, 1, 0), "clouds": _named(low, "clouds", 0, 1, 0), "disc": bool(re.search(r"\b(disc|sun|moon)\b", low))}
        elif key == "LIGHT" and colors:
            plan["light"] = {"color": colors[0], "from": _named(low, "from", -360, 720, 40), "height": _named(low, "height", 5, 85, 35), "strong": _named(low, "strong", 0, 1.5, 0.6), "fill": _named(low, "fill", 0, 1, 0.3)}
        elif key == "HAZE" and (m := NUMBER.search(value)):
            plan["haze"] = min(1.0, max(0.03, float(m[0])))
        elif key == "AIR":
            plan["air"] = next((a for a in AIRS if a in low), "dust")
        elif key == "MATTER" and name and colors and len(plan["matters"]) < 12:
            kind = next((k for k in re.findall(r"[a-z]+", low) if k in KINDS), "plaster")
            plan["matters"][_word(name)] = {"kind": kind, "color": colors[0], "glow": _named(low, "glow", 0, 4, 1.6 if kind == "light" else 0), "shine": _named(low, "shine", 0, 1, 0)}
        elif key == "GROUND":
            plan["ground"] = {"matter": next((m for w in value.split() if (m := _matter(w, plan["matters"]))), ""), "wet": _named(low, "wet", 0, 1, 0), "relief": _named(low, "relief", 0, 1, 0)}
        elif key == "BOARD":
            plan["board"] = next((m for w in re.findall(r"[\w-]+", value) if (m := _matter(w, plan["matters"]))), "")
        elif key == "FORM" and name and len(plan["forms"]) < MOST_FORMS:
            if made := [p for one in value.split(";")[:MOST_PARTS] if (p := part(one, plan["matters"]))]:
                plan["forms"][_word(name)] = _centred(made)
        elif key == "MOVE":
            plan["move"] = next((w for w in re.findall(r"[a-z]+", low) if w in MOVES), "glide")
        elif key == "SET":
            plan["set"] = [*plan.get("set", []), *_sets(value, plan["forms"])][:MOST_SETS]
        elif key == "SHE":
            plan["she"] = [{"act": m[1], **({"at": int(m[2])} if m[2] else {})} for m in re.finditer(rf"\b({'|'.join(DEEDS)})\b[^;]*?(?:\bL(\d+)|;|$)", value)][:4]
        elif key == "WORDS":
            plan["words"] = [w for w in re.findall(r"[a-z]+", low) if w in BOARDS]
        elif re.fullmatch(r"L\d+", key):
            words = re.findall(r"[a-z]+", low)
            said = {"on": next((w for w in words if w in BOARDS), None), "act": next((w for w in words if w in ACTS), None)}
            if any(said.values()) and len(plan["lines"]) < 6:
                plan["lines"][str(int(key[1:]))] = {k: v for k, v in said.items() if v}
    return plan


def _ink(ink: str, low: str, palette: list[str]) -> str:
    """The colour of the lettering in front of this horizon: that of the song, or in a bright place the darkest of its palette."""
    if abs(light_of(ink) - light_of(low)) > 0.4 or light_of(low) < 0.2 and light_of(ink) > 0.35:
        return ink
    return _towards(min(palette, key=light_of), dark=True) if light_of(low) > 0.2 else "#f6f2ea"


def _rows(text: str) -> list[tuple[str, str, str]]:
    return [(m[1], (m[2] or "").strip(), m[3].strip()) for line in text.splitlines() if (m := re.match(r"[\s*`#-]*([A-Z]+\d*)[ \t]*([\w -]*?)[*`]*\s*:\s*(.+)$", line))]


def whole(plan: dict, ink: str, palette: list[str]) -> dict | None:
    """One scene with what it lacks filled in; None when too little of it is there to be a place."""
    if not plan["forms"] or len(plan["matters"]) < 2:
        return None
    plan["set"] = plan.get("set") or [{"form": f, "how": h, "every": 0, "off": 0, "size": 1.0} for f, h in zip(plan["forms"], ("one", "both", "far"))]
    by = sorted(palette, key=light_of)
    plan.setdefault("sky", {"top": by[0], "low": by[1], "stars": 0, "clouds": 0.2, "disc": False})
    plan.setdefault("light", {"color": by[-1], "from": 40, "height": 35, "strong": 0.6, "fill": 0.35})
    plan |= {"haze": plan.get("haze", 0.35), "air": plan.get("air", "dust"), "move": plan.get("move", "glide"), "words": plan.get("words") or ["stand"], "ink": _ink(ink, plan["sky"]["low"], palette), "palette": palette}
    if light_of(ink) > 0.4:  # light letters need depth behind them
        for name, most in (("low", 0.055), ("top", 0.03)):
            while light_of(plan["sky"][name]) > most:
                h, l, sat = _hls(plan["sky"][name])
                plan["sky"][name] = _hue(h, l * 0.93, sat)
    if plan.get("ground", {}).get("matter") not in plan["matters"]:
        dark = min(plan["matters"], key=lambda n: light_of(plan["matters"][n]["color"]) + 9 * (plan["matters"][n]["kind"] in ("light", "leaf", "windows", "cloth")))
        plan["ground"] = {**{"wet": 0.0, "relief": 0.0}, **plan.get("ground", {}), "matter": dark}
    for name, m in plan["matters"].items():
        if m["kind"] not in ("light", "glass", "water") and light_of(m["color"]) < 0.012:  # so dark that no light shows its form
            h, _, sat = colorsys.rgb_to_hls(*(int(m["color"][i: i + 2], 16) / 255 for i in (1, 3, 5)))
            m["color"] = _hue(h, 0.13, min(sat, 0.5))
    if plan.get("board") not in plan["matters"] or abs(light_of(plan["matters"][plan["board"]]["color"]) - light_of(plan["ink"])) < 0.25 or plan["matters"][plan["board"]]["kind"] in ("light", "windows", "leaf", "water", "grass"):
        plan["matters"]["board"] = {"kind": "plaster", "color": _towards(plan["sky"]["low"], dark=light_of(plan["ink"]) > 0.3), "glow": 0, "shine": 0}
        plan["board"] = "board"
    return plan


def chain(kept: list[dict], coming: list[tuple[dict, dict, dict]]) -> list[dict]:
    """The scenes of a song, linked: the thing through which one leaves a scene stands in it, or in the next one if one comes out of it. `kept`: the first of them as
    they are, which stay so, also in how the last of them is left. `coming`: (its time and energy, what the journey says of it, what was written about it)."""
    out = list(kept)
    for one, told, plan in coming:
        scene = {**{key: one[key] for key in ("t", "end", "hook", "energy")}, **copy.deepcopy(plan), "link": told["link"], "way": told["thing"], "thing": None, "entry": None, "told": told["told"]}
        if out and out[-1]["link"] in ("out", "lift"):
            scene["entry"] = (_opened if out[-1]["link"] == "out" else _flat)(scene, out[-1]["way"])
        if scene["link"] in ("into", "onto"):
            scene["thing"] = (_opened if scene["link"] == "into" else _flat)(scene, scene["way"])
        placed = {scene["thing"], scene["entry"]}
        scene["set"] = [s for s in scene["set"] if s["form"] not in placed] or scene["set"]
        _dry(scene, [q["ground"]["wet"] for q in out[-2:]])
        _mend(scene, told.get("chapter"), {q["form"] for before in out[-3:] for q in before["set"] if q["how"] == "one"})
        out.append(scene)
    return out


def _bulk(parts: list[dict], matter: str) -> float:
    """How much of a form is seen of one matter, in square metres."""
    return sum(max(p["w"], p["d"]) * p["h"] for p in parts if p["matter"] == matter or p.get("leaf") == matter)


def _dry(scene: dict, before: list[float]) -> None:
    """A floor that mirrors is something special: water has it, and what one leaves through its surface, and else no scene in which there was one just `before`."""
    ground = scene["ground"]
    matter = scene["matters"][ground["matter"]]
    if matter["kind"] == "water" or scene["link"] == "under" or ground["wet"] > 0.6 and max(before, default=0) < 0.3:
        return
    ground["wet"] = 0.0
    matter["shine"] = min(matter.get("shine", 0), 0.2)
    if matter["kind"] in ("lacquer", "glass", "tile", "marble"):
        matter["kind"] = "stone"


def _mend(scene: dict, chapter: tuple | None, seen: set[str]) -> None:
    """What a scene must be, whoever has written it: in the colour of its chapter but for its smallest thing, lit, and round one great thing, which is another than in the
    scenes just before (`seen`)."""
    matters, forms, sky = scene["matters"], scene["forms"], scene["sky"]
    if chapter:
        shade, light = map(_hls, chapter)

        def far(color: str) -> bool:
            h, l, sat = _hls(color)
            return sat > 0.15 and 0.04 < l < 0.96 and min(_apart(h, shade[0]), _apart(h, light[0])) > 0.09

        def into(color: str) -> str:
            _, l, sat = _hls(color)
            return _hue(light[0], l, min(sat, max(0.3, light[2])))
        for name in ("top", "low"):
            sky[name] = into(sky[name]) if far(sky[name]) else sky[name]
        if far(scene["light"]["color"]):
            scene["light"]["color"] = into(scene["light"]["color"])
        other = sorted((n for n, m in matters.items() if far(m["color"])), key=lambda n: (n in (scene["ground"]["matter"], scene["board"]), sum(_bulk(parts, n) for parts in forms.values())))
        for name in other if other and other[0] in (scene["ground"]["matter"], scene["board"]) else other[1:]:
            matters[name]["color"] = into(matters[name]["color"])
    h, l, sat = _hls(sky["low"])
    while light_of(sky["low"]) < 0.018 and l < 0.5:  # a black hole behind everything
        l += 0.02
        sky["low"] = _hue(h, l, sat)
    scene["light"] |= {"strong": max(0.8, scene["light"]["strong"]), "fill": max(0.35, scene["light"]["fill"])}
    size = {name: max(p["y"] + p["h"] for p in parts) * max(max(p["w"], p["d"]) for p in parts) ** 0.5 for name, parts in forms.items() if name not in (scene["thing"], scene["entry"])}
    hero = next((q for q in scene["set"] if q["how"] == "one"), None)
    rest = [q for q in scene["set"] if q is not hero and q["form"] in size and q["form"] not in seen]
    if rest and (not hero or hero["form"] in seen):
        best = max(rest, key=lambda q: size[q["form"]])
        scene["set"] = [{**best, "how": "one", "every": 0, "off": 0}, *(q for q in scene["set"] if q is not best and q is not hero), *([{**hero, "how": "far"}] if hero else [])]
    for q in scene["set"]:
        if q["how"] == "one" and q["form"] in forms and (high := max(p["y"] + p["h"] for p in forms[q["form"]])) * q["size"] < 4:
            q["size"] = min(12.0, 5.0 / max(high, 0.3))  # what carries the idea is seen from afar


def _hls(color: str) -> tuple[float, float, float]:
    return colorsys.rgb_to_hls(*(int(color[i: i + 2], 16) / 255 for i in (1, 3, 5)))


def _apart(a: float, b: float) -> float:
    """How far two hues are from each other, 0 to 0.5."""
    return abs((a - b + 0.5) % 1 - 0.5)


def _named_form(scene: dict, name: str) -> str | None:
    """The form that somebody means, by its name or a part of it."""
    words = set(name.split("-"))
    return name if name in scene["forms"] else max((f for f in scene["forms"] if words & set(f.split("-"))), key=lambda f: len(words & set(f.split("-"))), default=None)


def _fine(scene: dict) -> str:
    """A matter for the rim of something: metal before anything else."""
    return min(scene["matters"], key=lambda n: ("metal", "marble", "wood", "lacquer", "stone").index(k) if (k := scene["matters"][n]["kind"]) in ("metal", "marble", "wood", "lacquer", "stone") else 9)


def _opened(scene: dict, name: str) -> str:
    """The thing of a link with its opening: where the hand has not made one the thing gets it, and where there is no such thing a plain ring stands there."""
    form = _named_form(scene, name)
    if not form:
        m = _fine(scene)
        scene["forms"][name] = [_part("ring", m, 0, 0.5, 0, 2, 2, 0.18), _part("disc", m, 0, 0, 0, 1.4, 0.14, 1), _part("block", m, 0, 0.1, 0, 0.3, 0.5, 0.3), {**_part("hole", "", 0, 0.68, 0, 1.64, 1.64, 0.1), "shape": "round"}]
        return name
    parts = scene["forms"][form]
    if hole := next((p for p in parts if p["kind"] == "hole"), None):
        hole["w"], hole["h"] = max(0.08, min(2.4, hole["w"])), max(0.08, min(2.6, hole["h"]))
        hole["y"] = max(0.02, min(2.4, hole["y"]))
        front = max((p["z"] + p["d"] / 2 for p in parts if p["kind"] not in ("hole", "ring", "arch") and abs(p["x"] - hole["x"]) < (p["w"] + hole["w"]) / 2 - 0.02 and p["y"] < hole["y"] + hole["h"] * 0.9 and p["y"] + p["h"] > hole["y"] + hole["h"] * 0.1), default=hole["z"])
        hole["z"] = max(hole["z"], front + 0.01)  # nothing of the thing is before it
        return form
    solid = [p for p in parts if p["kind"] not in ("rope", "sheet")] or parts
    high = max(p["y"] + p["h"] for p in solid)
    w = max(0.12, min(1.4, 0.55 * max(p["w"] for p in solid), 0.6 * high))
    foot = max(0.05, min(1.5, high / 2) - w / 2)
    front = max(p["z"] + p["d"] / 2 for p in solid)
    parts += [_part("ring", _fine(scene), 0, foot - w * 0.09, front + 0.03, w * 1.18, w * 1.18, max(0.04, w * 0.1)), {**_part("hole", "", 0, foot, front + 0.05, w, w, 0.1), "shape": "round"}]
    return form


def _flat(scene: dict, name: str) -> str:
    """The thing of a link with a level upper side; one that has none gets it, one that is not there is a round table."""
    form = _named_form(scene, name)
    if not form:
        m = _fine(scene)
        scene["forms"][name] = [_part("disc", m, 0, 0, 0, 0.7, 0.08, 0.7), _part("post", m, 0, 0.08, 0, 0.14, 0.7, 0.14), _part("disc", m, 0, 0.78, 0, 1.3, 0.07, 1.3)]
        return name
    parts = scene["forms"][form]
    top = max(parts, key=lambda p: p["y"] + p["h"])
    if top["kind"] not in ("disc", "block", "post") or min(top["w"], top["d"]) < 0.25 or top["tilt"]:
        wide = max(0.5, min(3.0, max(p["w"] for p in parts)))
        parts.append(_part("disc", _fine(scene), 0, round(top["y"] + top["h"], 3), 0, wide, 0.06, wide))
    return form


def _part(kind: str, matter: str, x: float, y: float, z: float, w: float, h: float, d: float) -> dict:
    return {"kind": kind, "matter": matter, "x": x, "y": y, "z": z, "w": w, "h": h, "d": d, "turn": 0, "tilt": 0}


def _towards(color: str, dark: bool) -> str:
    """The same hue, dark or light enough to write on."""
    h, l, s = colorsys.rgb_to_hls(*(int(color[i: i + 2], 16) / 255 for i in (1, 3, 5)))
    return "#" + "".join(f"{round(v * 255):02x}" for v in colorsys.hls_to_rgb(h, min(max(l, 0.17), 0.24) if dark else max(l, 0.86), min(s, 0.35)))


# ------------------------------------------------------------------ by rule

# What the words of a sheet or a song may call for, and what stands there then. The letters are matters by their role, see _matters().
PIECES = {
    "column": "block b 0 0 0 1.3 .4 1.3; post a 0 .4 0 .85 7 .85; block b 0 7.4 0 1.4 .4 1.4", "gate": "block a -3.4 0 0 .9 6.4 .9; block a 3.4 0 0 .9 6.4 .9; block b 0 6.4 0 8.6 .7 1.3",
    "arch": "arch a 0 0 0 7.5 7 1.1", "hoop": "ring l 0 .2 0 7 7 .16", "lamp": "post c 0 0 0 .14 4.2 .14; ball l 0 4.1 0 .5 .5 .5", "lantern": "rope c 0 3.4 0 .05 1.6 .03; ball l 0 2.6 0 .7 .9 .7",
    "house": "block a 0 0 0 8 5.5 7; gable c 0 5.5 0 9 3 8; block l -1.8 1.2 3.52 1.1 1.4 .06; block l 1.9 1.2 3.52 1.1 1.4 .06; block c 0 0 3.52 1.1 2.1 .1",
    "tower": "block w 0 0 0 11 34 11; block c 0 34 0 5 3 5", "block": "block w 0 0 0 16 19 10; block c 3 19 1 3 2.4 3", "shop": "block a 0 0 0 7 4.4 5; block l 0 .5 2.52 5.4 2.1 .06; block b 0 3 3 7.2 .16 1.4",
    "pole": "post c 0 0 0 .22 8 .22; block c 0 7.2 0 1.8 .12 .12; rope c 0 5.9 9 .05 1.2 .03", "pine": "post c 0 0 0 .3 2 .3; cone f 0 1.4 0 3.4 4 3.4; cone f 0 3.6 0 2.6 3.4 2.6; cone f 0 5.6 0 1.7 2.8 1.7",
    "tree": "tree c 0 0 0 6 8 6 leaf f", "bare": "tree c 0 0 0 5 7 5", "bush": "leafs f 0 0 0 2 1.3 2", "grass": "tuft g 0 0 0 1.1 .7 1.1; tuft g .7 0 .5 .8 .5 .8", "rock": "rock a 0 0 0 2.6 1.7 2.2; rock a 1.5 0 .7 1.2 .8 1",
    "hill": "rock a 0 -3 0 60 17 36", "crystal": "crystal b 0 0 0 1 3.8 1; crystal b .8 0 .3 .7 2.3 .7 tilt -14; crystal b -.7 0 .2 .6 1.9 .6 tilt 16", "curtain": "tube c 0 6.4 0 5 .12 .12; sheet d 0 .1 0 4.8 6.3 .5",
    "stairs": "stair a 0 0 0 5 3.4 6; block a 0 0 -5 5 3.4 4; block b -2.7 0 0 .4 4.2 6.2; block b 2.7 0 0 .4 4.2 6.2", "bench": "block b 0 .42 0 1.8 .08 .5; block c -.7 0 0 .1 .42 .4; block c .7 0 0 .1 .42 .4; block b 0 .7 -.22 1.8 .35 .06",
    "boat": "disc b 0 -.2 0 1.6 .5 4.6; block c 0 .3 0 1.5 .1 .3; post c 0 .3 .3 .09 4 .09", "pier": "post c -1.1 -.4 0 .2 1.9 .2; post c 1.1 -.4 0 .2 1.9 .2", "speaker": "block c 0 0 0 1.5 2.2 1.1; disc b 0 .75 .55 1 .06 1; block l 0 2.05 .56 1.2 .04 .03",
    "screen": "block c 0 1.6 0 5.4 3.2 .3; block l 0 1.75 .17 5.1 2.9 .02; post c -2 0 0 .2 1.6 .2; post c 2 0 0 .2 1.6 .2", "beam": "tube l 0 5.6 0 9 .09 .09", "book": "block b 0 0 0 1.2 .3 1.7 turn 8; block a 0 .3 0 1.1 .22 1.6 turn -14; block d 0 .52 0 1 .26 1.5 turn 21",
    "monolith": "block b 0 0 0 2.6 9 1", "ball": "ball b 0 0 0 2.4 2.4 2.4", "fence": "block c 0 .5 0 3 .08 .06; block c 0 1 0 3 .08 .06; block c -1.4 0 0 .1 1.2 .1; block c 0 0 0 .1 1.2 .1; block c 1.4 0 0 .1 1.2 .1",
    "dome": "dome a 0 6.4 0 9 4 9; post a -3.6 0 0 .7 6.5 .7; post a 3.6 0 0 .7 6.5 .7; post a 0 0 -3.6 .7 6.5 .7; post a 0 0 3.6 .7 6.5 .7", "sun": "ball l 0 3 0 5 5 5", "moon": "ball l 0 5 0 4.2 4.2 4.2; disc b 0 0 0 7 .3 7",
    "fountain": "disc a 0 0 0 7 .6 7; post a 0 .6 0 .8 2.2 .8; disc a 0 2.8 0 3 .25 3; ball l 0 3.05 0 .9 .9 .9", "great-tree": "tree c 0 0 0 11 13 11 leaf f; rock a 2 0 1 2 .9 1.6", "chandelier": "ring l 0 6 0 4 .4 .1 tilt 90; rope c 0 6.5 0 .05 5 .04; ball l -1.8 6 0 .4 .5 .4; ball l 1.8 6 0 .4 .5 .4; ball l 0 5.7 1.6 .4 .5 .4",
    "stage": "disc b 0 0 0 8 .5 8; ring l 0 .5 0 7 7 .18; ring l 0 1 0 5.6 6 .1 turn 60", "stones": "crystal b 0 0 0 1.6 7 1.6; crystal b 1.8 0 .6 1.1 4.4 1.1 tilt -12; crystal b -1.6 0 .7 1 3.6 1 tilt 14; crystal b .4 0 -1.6 1.2 5 1.2 tilt 6",
}
PLACES = (  # words of the sheet or the song -> rows, over the way, scattered, far, the middle; ground, relief, wet, the way lines stand
    (r"sea|ocean|shore|beach|island|wave|바다|해변|파도|섬", ("pier", "grass"), ("gate",), ("rock", "boat"), ("hill",), ("moon", "sun"), ("sand", 0.25, 0.35), ("float", "stand", "wall")),
    (r"snow|winter|christmas|icy|겨울|눈이|눈꽃|크리스마스", ("pine", "lamp"), ("arch",), ("pine", "bare", "rock"), ("hill", "pine"), ("great-tree", "fountain"), ("snow", 0.5, 0), ("stand", "hang", "wall")),
    (r"forest|wood|garden|spring|flower|blossom|tree|숲|꽃|봄|나무|정원", ("tree", "bush"), ("arch",), ("tree", "grass", "rock"), ("hill",), ("great-tree",), ("grass", 0.55, 0), ("stand", "hang", "wrap")),
    (r"desert|canyon|dust|western|사막", ("rock", "monolith"), ("arch",), ("rock", "bush"), ("hill",), ("stones", "monolith"), ("sand", 0.8, 0), ("stand", "wall")),
    (r"hanok|palace|temple|joseon|gugak|한옥|궁|달빛", ("column", "lantern"), ("gate",), ("pine", "rock"), ("hill",), ("moon", "dome"), ("stone", 0.3, 0.1), ("hang", "stand", "wall")),
    (r"ballroom|hall|theat|opera|stage|castle|museum|church|chapel|cathedral|무대|교회", ("column", "curtain"), ("arch", "chandelier"), ("bench",), ("column",), ("stage", "chandelier"), ("lacquer", 0, 0.8), ("stand", "hang", "wall")),
    (r"street|city|tokyo|seoul|neon|night drive|highway|club|parking|downtown|rooftop|도시|거리|밤|서울|네온", ("lamp", "shop", "pole"), ("beam", "gate"), ("fence", "bench"), ("tower", "block"), ("screen", "stage"), ("asphalt", 0, 0.75), ("wall", "stand", "hang")),
    (r"school|room|home|house|village|kitchen|letter|bed|집|방|편지|학교|동네|골목", ("house", "lamp"), ("arch",), ("fence", "tree", "bench"), ("house", "hill"), ("great-tree", "fountain"), ("stone", 0.25, 0.1), ("wall", "stand", "hang")),
    (r"space|star|galaxy|planet|cosmic|universe|cyber|futur|별|우주|은하", ("monolith", "crystal"), ("hoop",), ("rock", "ball"), ("hill", "tower"), ("stones", "sun"), ("lacquer", 0.3, 0.7), ("float", "stand", "wrap")),
)
KINDS_OF_MUSIC = {  # when no word of the song names a place
    "ballad": 7, "folk": 2, "trot": 6, "gugak": 4, "carol": 1, "classical": 5, "worship": 5, "hiphop": 6, "rnb": 6, "edm": 8, "kpop": 8, "pop": 6, "jpop": 7, "citypop": 6, "synthwave": 6, "rock": 3, "metal": 3, "punk": 6, "indie": 0,
    "jazz": 5, "blues": 6, "children": 2, "latin": 0, "country": 3, "ambient": 0, "soundtrack": 5, "funk": 6, "reggae": 0}


def _matters(palette: list[str], ink: str, ground: str, night: bool) -> dict:
    """Roles: a the walls and stones, b what is finer, c thin and dark, d cloth, l lamps, f leaves, g grass, w facades."""
    by = sorted(palette, key=light_of)
    strong = max(palette, key=lambda c: (lambda h, l, s: s * (1 - abs(2 * l - 1)))(*colorsys.rgb_to_hls(*(int(c[i: i + 2], 16) / 255 for i in (1, 3, 5)))))
    lamp = _tint(strong, 0.72 if night else 0.62, 0.85)
    wall = _tint(by[1], 0.2 if night else 0.62, 0.3)
    floor = {"sand": _tint(by[-2], 0.62, 0.35), "snow": "#e8eef4", "grass": "#5c7a3c", "stone": _tint(by[1], 0.4, 0.15)}.get(ground, _tint(by[0], 0.09, 0.25))
    return {"a": {"kind": "stone" if ground in ("stone", "grass", "sand", "snow") else "concrete", "color": wall}, "b": {"kind": "marble" if ground == "lacquer" else "wood", "color": _tint(by[2], 0.3 if night else 0.5, 0.4)},
            "c": {"kind": "metal" if night else "wood", "color": _tint(by[0], 0.16, 0.25)}, "d": {"kind": "cloth", "color": _tint(strong, 0.34, 0.6)}, "l": {"kind": "light", "color": lamp, "glow": 2.2 if night else 1.2},
            "f": {"kind": "leaf", "color": "#dfe9ee" if ground == "snow" else _tint(strong, 0.5, 0.5) if ground == "grass" and night else "#56743a"}, "g": {"kind": "grass", "color": "#7f9150"},
            "w": {"kind": "windows", "color": _tint(by[0], 0.12, 0.25)}, "ground": {"kind": ground, "color": floor}, "board": {"kind": "plaster", "color": _towards(by[0] if light_of(ink) > 0.3 else by[-1], dark=light_of(ink) > 0.3)}}


def _tint(color: str, light: float, most: float) -> str:
    h, _, s = colorsys.rgb_to_hls(*(int(color[i: i + 2], 16) / 255 for i in (1, 3, 5)))
    return "#" + "".join(f"{round(v * 255):02x}" for v in colorsys.hls_to_rgb(h, light, min(s, most)))


def by_rule(track: dict, scenes: list[dict], sheet: dict[str, str], genre: str | None, text: dict[int, str]) -> tuple[dict, list[dict]]:
    """The journey and its scenes for a song that nobody has described: places chosen by its words and its music, in its colours, and never quite the same twice."""
    seed = hashlib.sha1(f"{track.get('title')}{track.get('artist')}".encode()).digest()
    told = " ".join(sheet.get(k, "") for k in ("PLACES", "OPENING", "SPACE", "LIGHT"))
    words = Counter()
    for weight, said in ((3, told), (1, f"{track.get('title', '')} " + " ".join(text.values()))):
        for k, (pattern, *_) in enumerate(PLACES):
            words[k] += weight * len(re.findall(pattern, said, re.I))
    usual = KINDS_OF_MUSIC.get(genre or "", seed[0] % len(PLACES))
    found = [k for k, n in words.most_common() if n]
    places = list(dict.fromkeys([*found[:2], usual, (usual + 1 + seed[10] % 7) % len(PLACES), (usual + 4) % len(PLACES)]))[:3]
    ink, palette = colours(sheet, seed)
    night = light_of(ink) > 0.4
    by = sorted(palette, key=light_of)
    rich = sorted(palette, key=lambda c: (lambda h, l, sat: -sat * (1 - abs(2 * l - 1)))(*_hls(c)))
    turn = next((k for k, s in enumerate(scenes) if s["t"] > 0.62 * scenes[-1]["end"]), len(scenes))  # the light becomes another once, late
    heroes = list(dict.fromkeys(name for n in places for name in PLACES[n][5])) + ["great-tree", "stones", "fountain", "stage", "moon", "dome"]
    heroes = list(dict.fromkeys(heroes[seed[11] % 2:] + heroes[:1]))
    out, journey = [], {"scenes": []}
    for k, one in enumerate(scenes):
        _, rows, over, _, far, _, (ground, relief, wet), stands = PLACES[places[k % len(places)]]
        strong = rich[k >= turn]
        hero = heroes[k % len(heroes)]
        near, gate, away = rows[(seed[4] + k) % len(rows)], over[(seed[5] + k) % len(over)], far[(seed[6] + k) % len(far)]
        matters = _matters([*palette[:4], strong], ink, ground, night)
        forms = {name: [p for part_ in PIECES[name].split(";") if (p := part(part_.strip(), matters))] for name in {hero, near, gate, away}}
        sets = [{"form": hero, "how": "one"}, {"form": near, "how": "ring" if one["hook"] else "both", "off": 21 if one["hook"] else 0}, {"form": away, "how": "far", "every": 14, "off": 40}]
        if near != gate and (k % 2 == 0 or one["energy"] > 0.7):
            sets.append({"form": gate, "how": "over", "every": 10 + seed[k % 20] % 6})
        links = one.get("links") or LINKS
        before = journey["scenes"][-1]["link"] if journey["scenes"] else None
        link = next((kind for kind in [*links[(seed[7] + k) % len(links):], *links] if kind != before), links[0]) if k + 1 < len(scenes) else None
        journey["scenes"].append({"link": link, "thing": ("ring", "table")[link in ("onto", "lift")] if link else "", "told": ""})
        sky = {"top": _tint(by[0], 0.05 if night else 0.45, 0.6), "low": _tint(strong, 0.15 if night else 0.8, 0.45), "stars": 0.5 if night and k % 2 else 0, "clouds": 0.2 + seed[(2 + k) % 20] / 640, "disc": (seed[3] + k) % 3 == 0}
        plan = {"matters": matters, "forms": forms, "sky": sky, "lines": {}, "board": "board", "ground": {"matter": "ground", "wet": wet, "relief": relief},
                "light": {"color": _tint(strong, 0.8, 0.4), "from": (40 + (seed[5] + 97 * k) % 110) * (1 if (seed[6] + k) % 2 else -1), "height": 20 + seed[(7 + k) % 20] % 25, "strong": 0.9 if night else 1.2, "fill": 0.4},
                "haze": 0.35, "air": {"snow": "snow", "grass": "petals"}.get(ground, "dust"), "set": [{"every": 0, "off": 0, "size": 1.0, **q} for q in sets],
                "move": "rise" if one["hook"] and k > len(scenes) / 2 else ("glide", "walk", "low", "push", "sink")[(seed[9] + k) % 5],
                "words": [w for w in (*stands[k % len(stands):], *stands[:k % len(stands)])], "she": [{"act": DEEDS[(seed[8] + k) % len(DEEDS)]}]}
        out.append(whole(plan, ink, palette))
    return journey, out


def colours(sheet: dict[str, str], seed: bytes) -> tuple[str, list[str]]:
    """The ink and the five colours of a song: those of its sheet, else of a hue of its own."""
    h = seed[1] / 255
    palette = [c.lower() for c in sheet.get("PALETTE", "").split()] or [_hue(h, 0.12, 0.4), _hue(h, 0.3, 0.45), _hue(h + 0.08, 0.55, 0.5), _hue(h + 0.5, 0.6, 0.6), _hue(h, 0.86, 0.3)]
    return sheet.get("INK", "#f4f1ea").lower(), palette


def _hue(h: float, l: float, s: float) -> str:
    return "#" + "".join(f"{round(v * 255):02x}" for v in colorsys.hls_to_rgb(h % 1, l, s))


# ------------------------------------------------------------------ asking for one

def write(system: str, question: str, model: str, stop: threading.Event) -> str:
    """One model at it, and those that stand in for it; blocking. Without an effort: the chosen model thinks three minutes with one, and writes no better."""
    t0 = time.monotonic()
    said = models.complete(model, system, question, 14000, effort="none", stop=stop)
    if not said.strip():
        raise ValueError(f"{model} said nothing")
    log.info("written by %s in %.1fs, %d characters", model, time.monotonic() - t0, len(said))
    return said


async def described(about: str, scenes: list[dict], text: dict[int, str], sheet: dict[str, str], ink: str, palette: list[str], *, seen: dict | None, past: list[str], wishes: str, model: str,
                    first: int = 0, ask=None) -> AsyncIterator[tuple[dict, dict[int, dict]]]:
    """The journey of a song, and then more and more of its scenes from number `first` on, written side by side: (journey, {number: scene}) with every one that
    comes. What nobody can write is not among them. `ask`: who asks a model, see write()."""
    ask, stop = ask or write, threading.Event()
    system, question = system_of(ink), journey_prompt(about, scenes, text, sheet, seen, past, wishes)

    places, writing = asyncio.Semaphore(SIDE_BY_SIDE), []

    async def one(k: int) -> tuple[int, dict | None]:
        async with places:  # in the order in which they are asked for: the next scene first
            return await by_hands(k)

    async def by_hands(k: int) -> tuple[int, dict | None]:
        for hand in (model, SPARE):
            try:
                said = await asyncio.to_thread(ask, system, scene_prompt(journey, k, scenes[k], text, ink, palette, wishes), hand, stop)
                if plan := whole(read_scene(said), ink, palette):
                    return k, plan
                log.warning("scene %d by %s is no place: %s", k, hand, said[:120])
            except Exception as why:  # noqa: BLE001  whatever it is, the next one may do it
                log.warning("scene %d was not written by %s: %s", k, hand, str(why)[:160])
        return k, None

    try:
        async with asyncio.timeout(WRITER_S) as limit:
            journey = None
            for hand in (model, SPARE):
                try:
                    journey = read_journey(await asyncio.to_thread(ask, JOURNEY, question, hand, stop), scenes)
                except Exception as why:  # noqa: BLE001
                    log.warning("no journey by %s: %s", hand, str(why)[:160])
                if journey:
                    break
            if not journey:
                return
            for a, z, chapter in _spans((seen or {}).get("chapters") or [], len(scenes)):  # measured, so nobody has to remember it
                for told in journey["scenes"][a: z + 1]:
                    told["chapter"] = (chapter["shade"], chapter["light"])
            turn(journey, scenes, palette)
            limit.reschedule(asyncio.get_running_loop().time() + WRITER_S)
            made: dict[int, dict] = {}
            writing += [asyncio.create_task(one(k)) for k in range(first, len(scenes))]
            for work in asyncio.as_completed(writing):
                k, plan = await work
                if plan:
                    made[k] = plan
                    yield journey, made
    except TimeoutError:
        log.warning("the place of the song is not finished in time")
    finally:
        stop.set()
        for task in writing:
            task.cancel()


def system_of(ink: str) -> str:
    return SCENE.replace("{TONE}", "darker" if light_of(ink) > 0.3 else "lighter")

