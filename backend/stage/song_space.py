"""The place in which a song is staged as one take: what it is made of, how it is lit, and what waits along the way through it.

A model writes it once for the whole song, in short lines of a small notation, out of a store of things and places that everybody knows (song_stock.py); every line
is checked by itself, so that a bad one costs nothing but itself. Until it is there, or when nobody writes one, the same description is made by rule from what is known of the song. The page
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

import atmosphere
import models
import song_stock as stock
import surfaces
import tile_index
import type_direction

log = logging.getLogger("song_space")
KINDS = ("plaster stone concrete marble wood metal glass cloth brick tile asphalt sand leaf snow lacquer light paper water windows ice rust glitter grass stripes checker planks velvet squares led dots feather plastic").split()
PARTS = ("block post cone ball dome arch ring stair sheet rope gable tree rock crystal disc tube tuft leafs bell bottle cup drop wheel figure umbrella shade horn bulb coil truss row keys dart beam "
         "heart star moon cloud bolt crown wing hand flame fish bird butterfly gear arrow guitar car wave whale cat sail ridge").split()
AIRS = "dust rain snow ash petals leaves sparks bubbles none".split()
MOVES = "walk glide low rise sink high fly push still orbit".split()
HOWS = "one ring both left right over scatter far cross".split()
BOARDS = "stand wall hang wrap float door scatter shadow road".split()  # how a line can stand in the place
LINKS = "into out onto lift under".split()  # how one scene leads into the next, see web/way.js; while it tilts there is nothing to be seen but the ground
SHAPES = "round square arch keyhole".split()
LIVELY = "turning swinging floating beating toppling rising growing shrinking".split()
DEEDS = "on push before behind above inside".split()  # what Velody does with the great thing of a scene, see web/way.js
ACTS = "drop stack push swing float magnet blow throw shatter melt merge ribbon inflate jamo brush stretch echo".split()
REST_S = 2.6  # without a word, for the world to turn over or the camera to turn round
CRAMPED_S = 16.0  # a scene that is shorter has no room for two openings
LEAST_S = 11.0  # a scene that is shorter has no time to be understood
WRITER_S = 150.0  # for the journey, and again for the scenes: a careful model needs 85 s for the first; what takes longer comes too late for most of a song
SIDE_BY_SIDE = 8  # scenes that are written at once: a provider that is asked for more turns every call away for a while
SPARE = "anthropic/claude-sonnet-5-6"  # writes what the chosen model could not
MOST_FORMS, MOST_PARTS, MOST_SETS = 20, 14, 10
SMALL = 0.02
LIGHT_BEHIND = {"neon": 0.27, "paper": 0.12, "print": 0.12, "metal": 0.06}  # a third of the light that thin letters of this matter have in the picture

JOURNEY = """You direct a music video that is one single take: a camera that never cuts travels through a chain of scenes from the first bar to the last. The lyrics stand in the scenes as things.
Velody, a small drop of luminous liquid with a face, is who we follow. A program builds every scene from your line, out of a store of places, things and lights. You choose, combine and give the meaning.

What makes such a take great:
- Who sees one still of a scene can say at once where this is and what the great thing in it is, and who hears the line that is sung there understands why it is that thing. So take the hero from the words of
  that scene: its strongest picture, not its general feeling. Never explain, never decorate.
- One witty idea in every scene, that a child would understand and be surprised by: an everyday thing as large as a house, a thing in a place where it does not belong, a thing that does what the words say. The hero belongs to the line, the place to the story.
- One story with one rule: somebody wants something, it gets harder, it turns once, late, and the last scene answers the first. A place may come back changed. Three to six places in a song, never the same in two scenes that follow each other.
- Verses hold back, hooks burst with light. Two scenes that follow each other never have the same light.
- Velody causes what happens to the hero, is caught in it, rides it or hides behind it.
- Block her route and the camera as a single movement. Give her a mark to perform on, then a reason to leave it. Set the words beside her, never make her dodge the words. Keep the same physical size and fixed lens; move the eye for perspective.
- One impossible turn can pay off a promise made earlier. Use STUNT only when the story earns it. Leave quiet scenes alone. Invent a new setting and action for this performer, never borrow a character, shot or level.
- The way out of a scene is an idea, too: a thing of this scene is or holds the next world.

PLACES:
{PLACES}
THINGS: {THINGS}
LIGHTS, by day: {DAY}. By night: {NIGHT}
LINKS, how the camera flies into the next scene:
into THING: through its opening, and the next scene is inside. THING is one of {HOLES}
out THING: it draws back through an opening: all of this scene was inside THING, which stands in the next scene. The same things
onto THING: it lands on THING, and the next scene is a whole world on top of it. THING is one of {TOPS}
lift THING: it rises, and all of this scene was a small world on top of THING, which stands in the next scene. The same things
under: it rolls over through the floor, and the mirror image is the next scene
Only links that are possible after that scene, never the same twice in a row, as many different ones as the song allows.

Answer in English, exactly in this form, no other text:
RULE: the one rule of this world, under 15 words
WORLD: where all of this is, under 15 words
STUFF: wood, brick, velvet       (only an example: exactly three words, what walls, trims and cloth of this song are made of, unlike any other song; out of {STUFF})
COLOURS: S0-S5 #shade #light #second; S6-S8 #shade #light #second       (two chapters, three at most; when they are settled below, copy them)
then one line for every scene that is listed:
S0: PLACE one of the places | LIGHT one of the lights | HERO thing | WITH thing, thing | IDEA what one sees and what it means here, under 22 words, with the number of its line | SHE act L3 | LINK kind thing | STUNT kind accent
STUNT is optional. Kind: pixel (trapped inside a two-dimensional city, break free), flight (soar and glide), fall (hang in space, accelerate down and catch the air), reef (an underwater performance), or still. Accent: 25-75 percent into the scene. Put flight and fall in the open, reef on a reef. Do not repeat the same trick.
HERO: one thing of the store, by its name; add a move when the words tell one: turning, swinging, floating, beating, toppling, rising, growing, shrinking. No hero twice in a song.
WITH: one or two more things of the store that belong to these words and stand along the way. SHE: on, push, before, behind, above or inside, and the number of the line. The last scene has no link."""

SCENE = """You dress one scene of a music video that is one single take in real 3D space. A program builds it from your lines; the camera walks through it at 1.6 m over the ground, about 2 m in a second. The lyrics
stand in it by themselves, so do Velody and the way. The place, its light and its colours stand already; you give it what makes it THIS scene of THIS song: the hero, and things that come out of the words.
Who sees one still must be able to name the place and the hero. ONE great thing carries the idea. Few other things, each with a reason in the words, repeated along the way with order. Never strew small things.

THINGS of the store, take them by name wherever they fit: {THINGS}

Write only lines of this form, in this order, no other text:
IDEA: the director's idea in your words, under 25 words
MOVE: one of {MOVES}      choose ONE long motivated move. Approach a gesture on a dolly, track a journey, arc around a discovery, or hold still to build tension. Use a fixed lens. Carry the motion through the doorway. No restless changes or beat-by-beat zooms. The performer has her mark; the words must leave it clear.
STUNT: kind accent       preserve the director's choice. If none is planned, use still unless this is the moment for one original transformation: pixel (a retro flat world breaks open), flight (a long glide), fall (a suspended breath then free fall), reef (a buoyant underwater dance). Accent is a percentage from 25 to 75. Avoid busy lines or a doorway. Example: STUNT: flight 55
WEATHER: kind shape direction force intent peak      outdoors only. Direct a physical force that carries the emotional turn of these words, not decoration. A quiet passage may need still. Do not repeat the same effect from scene to scene. Use WEATHER: still if none is needed.
        kind and shape: rain (mist, threads, sheets), snow (powder, flakes, flurry), wind (leaves, petals, dust), sun (honey, shafts, glint; daylight only), cloud (veil, banks, storm).
        destination relative to the opening view, NOT the source: left (right to left), right (left to right), towards (the lens), away (the horizon), cross (diagonally right). For sun, specify where it appears. force: 0-100. intent: build (gather pressure), reveal (clear the view), sweep (a gust) or linger (sustained). peak: percent into the scene, 15-85, when the change matters most. Example: WEATHER: rain threads left 42 reveal 65
TEXTURE floor: name       choose the exact material or motif that tells the idea. Use the library name if it fits. If the pattern is missing, do NOT substitute a different one: the painter makes it from your new name (2 to 5 lowercase English words joined by hyphens). Never ask for lettering, people or pictures of objects. Keep terrain natural: no wood or masonry over snow, grass or sand. Use plain to keep the original, always for water, glass or lights.
TEXTURE body: name        optional. Only name a distinctive detail central to this scene. Likewise for TEXTURE trim or TEXTURE cloth on separate lines. Omit the rest; they already have natural surfaces.
HERO: thing move L12       a thing of the store or your own FORM; everyday things are made as large as a house by themselves. move is one of turning, swinging, floating, beating, toppling, rising, growing, shrinking; with a line's number it
        begins when that line is sung
SET: thing how every 12 distance 5; thing how every 9 distance 6 toppling L12       1 to 3 more things, both numbers in metres, the move and its line only when they tell something. how is one of both, left, right (rows along the way), over (across the way: one goes through or under it), ring (around the hero), far (on the horizon)
        Use cross at most once, only when crossing a prop is part of the story. She steps around a tall narrow object, or jumps a short low one, once between two marks. Example: SET: suitcase cross x0.3. Do not put writing or moving objects on her path.
FORM name: part; part; part       only when the store has nothing for the idea, 1 at most, of 4 to 12 parts, so that its outline is recognised by everybody
        a part is: kind role x y z width height depth [turn degrees] [tilt degrees]
        x to the right, y up to its foot (every part stands on its foot, also ball and ring), z to the front; the form stands on y 0 and faces z, in metres. kind is one of {PARTS}
        role is what it is made of: body, trim, dark, cloth, accent (the strongest colour), pale (nearly white), lamp and neon (shine), screen, metal, glass, leaf, water, stripe
        arch, ring, wheel and all outlines (heart, star, hand, car ...) stand upright and face z; disc is a flat round slab, with turn 90 tilt 90 it faces z; tube lies on its side; cone stands on its wide end; figure is a person in a coat
WORDS: 2 or 3 of {BOARDS}       how the lines stand: stand (free letters on the ground), wall (painted on a wall, for one line of the whole song that is worth it), hang (high in the air), wrap (around a pillar), float (over water), door (in a gate one
        goes through), scatter (letters at all depths that are the line from one single point only), shadow (a tangle of letters throws the line on a wall), road (painted on the ground; only with rise, high, fly)
SHE: act [L12]; act [L14]       1 to 3 things Velody does with the hero, by line number or, without one, while nobody sings: on (sits on top of it), push (leans against its side), before (stands in front of it),
        behind (looks out from behind it), above (floats over it), inside (in the middle of it)
L12: board act       optional, for at most 2 lines, by number: how it stands and what its letters do when sung, one of {ACTS}. Only where the words tell it."""
SCENERY = {q.split()[0] for place in stock.PLACES.values() for q in (*place["set"].split("; "), *place["extra"], *place["back"].split())}
STUFF = "plaster stone concrete marble wood metal cloth brick tile lacquer paper ice rust glitter stripes checker planks velvet dots feather plastic".split()
_things = ", ".join(n for n, (_, words) in stock.THINGS.items() if words or n not in SCENERY)
JOURNEY = (JOURNEY.replace("{PLACES}", "\n".join(f"{n}: {q['is']}" for n, q in stock.PLACES.items())).replace("{THINGS}", _things).replace("{HOLES}", ", ".join(stock.HOLES)).replace("{TOPS}", ", ".join(stock.TOPS)).replace("{STUFF}", ", ".join(STUFF))
           .replace("{DAY}", "; ".join(f"{n} ({q['is']})" for n, q in stock.LIGHTS.items() if q["day"])).replace("{NIGHT}", "; ".join(f"{n} ({q['is']})" for n, q in stock.LIGHTS.items() if not q["day"])))
SCENE = SCENE.replace("{THINGS}", _things).replace("{PARTS}", ", ".join(PARTS)).replace("{MOVES}", ", ".join(MOVES)).replace("{BOARDS}", ", ".join(BOARDS)).replace("{ACTS}", ", ".join(ACTS))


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
    for it. `links`: how the camera can go over into the next: the world turns over only while nobody sings."""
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
        one["links"] = ["into", "onto", *(["under"] if rests[0] >= REST_S else []), *(["out"] if rests[0] >= REST_S else []), *(["lift"] if max(rests) >= REST_S else [])]
    return out


SHEET = "PALETTE INK COLOURS IDEA ABOUT STORY PLAY SIGNS PLACES SPACE LIGHT SHAPE THINGS MOOD NEVER TAKEN STYLE".split()


def journey_prompt(song: str, scenes: list[dict], text: dict[int, str], sheet: dict[str, str], seen: dict | None, past: list[str], wishes: str = "", looks: list[dict] | None = None) -> str:
    """What the director gets: the song, its world, what its official video does with light, and its scenes with their lines. `seen`: see song_concept.course."""
    rows = [song]
    if sheet:
        rows += ["What is known of its world:", *(f"{k}: {sheet[k]}" for k in SHEET if k in sheet), "It is a new work of this release: its colours, never a scene that is TAKEN."]
    if seen:
        rows += [f"Its official video, scene by scene ({seen['times']}). Take its mood from there, its light, colours, weight, rhythm and above all where it turns; never its people, its sets or its shots:",
                     *(f"S{k}: {seen['scenes'][k]}" for k in range(len(scenes)) if k in seen["scenes"]), *([f"TURN: {seen['turn']}"] if seen.get("turn") else [])]
    if looks:
        rows.append("COLOURS is settled, copy it: " + "; ".join(f"S{a}-S{z} {c['shade']} {c['light']} {c['other']} ({'by day' if c['day'] else 'by night'})" for a, z, c in _spans(looks)))
    if past:
        rows.append("The last songs were these journeys; this one is another in rule, world and links:\n- " + "\n- ".join(past))
    if wishes:
        rows.append(wishes)
    rows.append("The scenes of the take:")
    for k, s in enumerate(scenes):
        rows.append(f"S{k}{' (hook)' if s['hook'] else ''}, {s['end'] - s['t']:.0f} s, energy {round(s['energy'] * 10)}{', possible links ' + ', '.join(s['links']) if s.get('links') else ''}: " + (" / ".join(f"{n}: {text[n]}" for n in s["lines"] if n in text) or "nobody sings"))
    return "\n".join(rows)


def _spans(looks: list[dict]) -> list[tuple[int, int, dict]]:
    """The chapters: from which scene to which the look is the same."""
    starts = [k for k, look in enumerate(looks) if not k or look != looks[k - 1]]
    return [(a, z - 1, looks[a]) for a, z in zip(starts, [*starts[1:], len(looks)])]


def _word_parts(text: str) -> list[str]:
    return re.findall(r"[a-z][a-z-]*", text.lower())


FIELDS = "PLACE LIGHT HERO WITH IDEA SHE LINK STUNT".split()
STUNTS = {
    'pixel': r'\b(?:pixels?|arcade|8-bit|side-scroller)\b|픽셀|오락실|도트 게임',
    'fall': r'\b(?:free ?fall(?:ing)?|plunge|skydiving)\b|자유\s*낙하|추락|뛰어내',
    'flight': r'\b(?:flying|soar|wings?|glide)\b|날아|날개|활공|비행',
    'reef': r'\b(?:underwater|coral|deep sea|seabed|jellyfish)\b|물속|바닷속|산호|심해|해저',
}


def _stunt(value: str) -> dict:
    cue = re.fullmatch(r'(pixel|flight|fall|reef|still)(?:\s+(\d{1,3})%?)?', value.strip().lower())
    return {'stunt': cue[1], 'accent': max(25, min(75, int(cue[2] or 50))) / 100} if cue else {}


def _moment(words: str, place: str, energy: float) -> dict:
    kind = next((k for k, pattern in STUNTS.items() if re.search(pattern, words, re.I)), None)
    if not kind:
        kind = {'reef': 'reef', 'sky': 'flight'}.get(place)
    return {'stunt': kind, 'accent': 0.42 if energy > 0.65 else 0.61} if kind else {}


def read_journey(text: str, scenes: list[dict]) -> dict | None:
    """{rule, world, stuff, scenes: [{told, link, thing, place, light, hero, with, she, look}]}, or None when it is no journey."""
    count = len(scenes)
    out: dict = {"scenes": [{"told": "", "link": None, "thing": ""} for _ in range(count)]}
    for name in ("RULE", "WORLD", "STUFF", "COLOURS"):
        if m := re.search(rf"^\W*{name}\W*:\s*(.+)$", text, re.M):
            out[name.lower()] = m[1].strip()[:600]
    for m in re.finditer(r"^\W*S(\d+)\W*:\s*(.+(?:\n(?!\W*S\d+\W*:).+)*)", text, re.M):
        if (k := int(m[1])) >= count:
            continue
        told = re.sub(r"\s*\n\s*", " ", m[2]).strip()[:900]
        said = {}
        for n, one in enumerate(told.split("|")):  # with its name, or, when somebody leaves the names out, by its place in the row
            q = re.match(rf"[\s*]*({'|'.join(FIELDS)})\b[\s*:]*(.*)", one)
            usual = "LINK" if re.match(rf"\s*({'|'.join(LINKS)})\b", one) and n > 4 else FIELDS[min(n, len(FIELDS) - 1)]
            said.setdefault(q[1] if q else usual, (q[2] if q else one).strip(" .*"))
        kind, _, thing = said.get("LINK", "").replace(":", " ").partition(" ")
        moves = next((w for w in re.findall(r"[a-z]+", said.get("HERO", "").lower()) if w in LIVELY), None)
        lines = [int(n) for n in re.findall(r"\bL(?:INE)?\s?(\d+)", f"{said.get('HERO', '')} {said.get('SHE', '')} {said.get('IDEA', '')}", re.I)]
        out["scenes"][k] = {"told": told, "link": kind.lower() if kind.lower() in LINKS else None, "thing": _word(re.sub(r"(?i)^(the|a|an)\s+", "", thing.strip()))[:30], "place": next((w for w in _word_parts(said.get("PLACE", "")) if w in stock.PLACES), ""), "light": next((w for w in _word_parts(said.get("LIGHT", "")) if w in stock.LIGHTS), ""),
                              "hero": _word(re.sub(rf"\b({'|'.join(LIVELY)}|L\d+|x[\d.]+)\b", "", said.get("HERO", ""))), "moves": moves, "at": lines[0] if lines else None, "with": [_word(w) for w in said.get("WITH", "").split(",") if w.strip()], "idea": said.get("IDEA", "")[:300],
                              "she": [q for q in DEEDS if re.search(rf"\b{q}\b", said.get("SHE", ""))][:1]}
        out['scenes'][k].update(_stunt(said.get('STUNT', '')))
    for m in re.finditer(r"S(\d+)(?:\s*[-\u2013]\s*S?(\d+))?\W*?(#[0-9a-fA-F]{6})\W+(#[0-9a-fA-F]{6})(?:\W+(#[0-9a-fA-F]{6}))?", out.get("colours", "")):
        for q in out["scenes"][int(m[1]): int(m[2] or m[1]) + 1]:
            q["look"] = {"shade": m[3].lower(), "light": m[4].lower(), "other": (m[5] or m[4]).lower()}
    if sum(bool(q["told"]) for q in out["scenes"]) < max(1, count * 0.7):
        return None
    used: list[str] = []
    for k, q in enumerate(out["scenes"][:-1]):  # never the same twice in a row, and the world does not turn over while somebody sings
        able = scenes[k].get("links") or LINKS
        if q["link"] not in able or used[-1:] == [q["link"]]:
            q["link"] = next((kind for kind in able[k % len(able):] + able if kind not in ((used or [None])[-1], out["scenes"][k + 1]["link"])), able[0])
        used.append(q["link"])
        fit = stock.HOLES if q["link"] in ("into", "out") else tuple(stock.TOPS) if q["link"] in ("onto", "lift") else ()
        if fit and not (thing := stock.called(q["thing"], fit)):
            thing = next((name for name in (q.get("hero"), out["scenes"][k + 1].get("hero"), *q.get("with", ())) if name in fit), fit[(k * 5 + count) % len(fit)])
        q["thing"] = thing if fit else "opening"
    out["scenes"][-1]["link"] = None
    return out


def scene_prompt(journey: dict, k: int, one: dict, text: dict[int, str], wishes: str, library: str, matters: dict) -> str:
    """What the hand gets that dresses scene k: the journey in short, its own part of it and what comes before and after."""
    told = [q["told"] for q in journey["scenes"]]
    rows = [f"{name.upper()}: {journey[name]}" for name in ("rule", "world") if name in journey]
    rows.append('Surfaces: ' + ', '.join(f"{role} is {matters[role]['kind']}" for role in surfaces.ROLES))
    rows.append(f"Texture library (use only the names, not the descriptions in parentheses): {library}")
    place = journey['scenes'][k].get('place')
    if place in stock.PLACES:
        rows.append(f"Location: {stock.PLACES[place]['is']} ({'indoors: no weather' if place in INDOORS else 'outdoors'}).")
    if k:
        rows.append(f"The scene before: {told[k - 1]}")
    rows += [f"YOUR SCENE, S{k}, {one['end'] - one['t']:.0f} s, energy {round(one['energy'] * 10)} of 10{', the hook: the largest and brightest of all' if one['hook'] else ''}: {told[k]}",
             "Its lines: " + (" / ".join(f"{n}: {text[n]}" for n in one["lines"] if n in text) or "nobody sings")]
    if k + 1 < len(told):
        rows.append(f"The scene after it: {told[k + 1][:300]}")
    rows.append("Heroes of the other scenes, which are not yours: " + ", ".join(dict.fromkeys(q["hero"] for q in journey["scenes"] if q.get("hero") and q is not journey["scenes"][k])))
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


def _sets(text: str, forms: dict) -> list[dict]:
    out = []
    for one in text.split(";"):
        words = one.replace(",", " ").split()
        name = next((_word(w) for w in words if _word(w) in forms or _word(w) in stock.THINGS), None)
        how = next((w.lower() for w in words if w.lower() in HOWS), None)
        if not name or not how:
            continue
        n = [float(w) for w in words if NUMBER.fullmatch(w) and float(w) >= 0]
        size = next((float(w[1:]) for w in words if re.fullmatch(r"x\d*\.?\d+", w)), 1.0)
        every, off = (_named(one, "every", 0, 80, 0), _named(one, "distance", 0, 90, 0)) if "every" in one or "distance" in one else (n[0] if n else 0, n[1] if len(n) > 1 else 0)
        out.append({"form": name, "how": how, "every": min(80.0, every), "off": min(90.0, off), "size": min(3.0, max(0.3, size)), **({"moves": moves} if (moves := next((w for w in words if w in LIVELY), None)) else {}), **({"at": int(m[1])} if (m := re.search(r"\bL(\d+)\b", one)) else {})})
    return out


def read_scene(text: str) -> dict:
    """What somebody has written about one scene, whatever is missing left out: what it is called in the store or was drawn for it, and what happens there."""
    plan: dict = {"forms": {}, "lines": {}}
    rows = _rows(text)
    for key, name, value in rows:  # the forms first: the others call them by name
        if key == "FORM" and name and len(plan["forms"]) < 2:
            made = [p for one in value.split(";")[:MOST_PARTS] if (p := part(one, _ROLES))]
            if len(made) > 2:
                plan["forms"][_word(name)] = _centred(made)
    for key, name, value in rows:
        low = value.lower()
        if key == "IDEA":
            plan["idea"] = value[:300]
        elif key == 'STUNT':
            plan.update(_stunt(low))
        elif key == 'WEATHER' and (weather := atmosphere.read(low)):
            plan['weather'] = weather
        elif key == "TEXTURE" and name.lower() in surfaces.ROLES and surfaces.NAME.fullmatch(low):
            plan.setdefault("patterns", {})[name.lower()] = low
        elif key == "MOVE":
            plan["move"] = next((w for w in re.findall(r"[a-z]+", low) if w in MOVES), "glide")
        elif key == "HERO":
            if found := _thing_in(low, plan["forms"]):
                moves, at = next((w for w in re.findall(r"[a-z]+", low) if w in LIVELY), None), re.search(r"\bl(\d+)\b", low)
                plan["hero"] = {"form": found, **({"moves": moves} if moves else {}), **({"at": int(at[1])} if at else {})}
        elif key == "SET":
            plan["set"] = [*plan.get("set", []), *(q for q in _sets(value, plan["forms"]) if q["how"] != "one")][:3]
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


_ROLES = {name: {"kind": name} for name in stock.ROLES.values()}


def _thing_in(text: str, own: dict) -> str | None:
    """The first thing that a text names: a form drawn for the scene, or one of the store."""
    words = [_word(w) for w in re.split(r"[\s,;]+", text) if _word(w)]
    return next((w for w in words if w in own or w in stock.THINGS), None) or stock.called(" ".join(w for w in words if w not in LIVELY and not re.fullmatch(r"[xl]?\d+", w)))


def _ink(ink: str, low: str, palette: list[str]) -> str:
    """The colour of the lettering in front of this horizon: that of the song, or in a bright place the darkest of its palette."""
    if light_of(low) > 0.2:
        return ink if light_of(ink) < 0.05 else _towards(min(palette, key=light_of), dark=True)
    return ink if light_of(ink) > 0.45 else "#f6f2ea"


def _rows(text: str) -> list[tuple[str, str, str]]:
    return [(m[1], (m[2] or "").strip(), m[3].strip()) for line in text.splitlines() if (m := re.match(r"[\s*`#-]*([A-Z]+\d*)[ \t]*([\w -]*?)[*`]*\s*:\s*(.+)$", line))]


# ------------------------------------------------------------------ colour and light

MOODS = {  # what in the words about a scene calls for a light
    "noon": r"daylight|\bnoon|blue sky|hard sun|open sky|한낮", "golden": r"golden|amber|sunset|late sun|warm glow|노을", "dawn": r"dawn|mist|haz|soft|morning|diffuse|아침|새벽", "white": r"white|studio|sterile|flash|high-key|creamy",
    "dusk": r"dusk|twilight|evening|orange|저녁", "moon": r"moon|starr?y?|night|blue|달|별|밤", "lamps": r"lamp|candle|interior|dim|warm|등불", "neon": r"neon|magenta|marquee|purple|violet|네온", "stage": r"stage|spots?\b|spotlight|beam|backlight|무대",
    "fire": r"\bfire|\bburn|blaze|ember|flare|불", "storm": r"\brain|storm|overcast|\bcold|grey|tears?\b|비가|눈물|울"}
LOUD = {"golden": 1, "noon": 1, "white": 0.6, "neon": 1, "stage": 1, "fire": 1}
INDOORS = "theatre ballroom room library school concert club tunnel studio tabletop toybox circuit".split()


def _chroma(color: str) -> float:
    _, l, sat = _hls(color)
    return sat * (1 - abs(2 * l - 1))


def looks_of(scenes: list[dict], seen: dict | None, sheet: dict[str, str], palette: list[str], seed: bytes) -> list[dict]:
    """The colours of every scene, {shade, light, other, day}, the same within a chapter: those that its official video shows there when its course is known, else those of the sheet."""
    looks = _looks_by_video(scenes, seen, palette, sheet) or _looks_by_sheet(scenes, sheet, palette, seed)
    shines = re.search(r"matter=\W*neon", sheet.get("LETTERS", ""))  # letters of light need the night
    return [{**look, "day": look["day"] and not shines} for look in looks]


def _looks_by_video(scenes: list[dict], seen: dict | None, palette: list[str], sheet: dict[str, str]) -> list[dict] | None:
    """The chapters of the course of a video. None when too little of it is known."""
    rows = [(seen or {}).get("scenes", {}).get(k, "") for k in range(len(scenes))]
    shown = [["#" + c.lower() for c in re.findall(r"\b[0-9a-fA-F]{6}\b", row)] for row in rows]
    if sum(map(bool, shown)) < 0.7 * len(scenes) or len(scenes) > 2 and len(set(rows)) == 1:  # a video in which nothing ever changes was only a glimpse of one
        return None
    known = [k for k, colors in enumerate(shown) if colors]
    nearest = [min(known, key=lambda j: abs(j - k)) for k in range(len(scenes))]  # a scene of which nothing was seen stands in the colours beside it
    rows, shown = [rows[k] for k in nearest], [shown[k] for k in nearest]

    def share(c: str, i: int) -> float:  # how much a colour says about its scene: the ruling one, which comes first, most; dull orange is skin
        h, l, sat = _hls(c)
        return sat * min(1.0, 4 * l, 4 * (1 - l)) * (5 if i == 0 else 1) * (0.4 if 0.02 < h < 0.12 and sat < 0.62 else 1)
    marks, brights = [], []
    night = 0.35 if re.search(r"midnight|black sky", sheet.get("LIGHT", "")) else 0.04
    for colors, row in zip(shown, rows):  # how much of every hue
        weight = [0.02] * 12
        for i, c in enumerate(colors):
            weight[int(_hls(c)[0] * 12 + 0.5) % 12] += share(c, i)
        marks.append([v / sum(weight) for v in weight])
        bright = sum(_hls(c)[1] for c in colors[:2]) / max(1, len(colors[:2])) - 0.5
        brights.append(bright + 0.16 * len(re.findall(r"daylight|\bsun|bright|high-key|creamy|airy", row)) - 0.12 * len(re.findall(r"dark|night|deep|dim\b|black|shadow", row)))
    days = [b > night for b in brights]

    def spread(a: int, z: int) -> float:  # how little the scenes a to z - 1 have in common
        mean = [sum(m[i] for m in marks[a:z]) / (z - a) for i in range(12)]
        near = [[(v[i - 1] + 2 * v[i] + v[(i + 1) % 12]) / 4 for i in range(12)] for v in (mean, *marks[a:z])]
        day = sum(days[a:z]) / (z - a)
        return sum(sum(abs(x - y) for x, y in zip(near[0], v)) / 2 + 0.9 * abs(day - d) for v, d in zip(near[1:], days[a:z]))
    n = len(scenes)
    best = min(((sum(spread(a, z) for a, z in zip(cut, cut[1:])) + 0.45 * len(cut), cut) for cut in [[0, n], *([0, a, n] for a in range(2, n - 1)), *([0, a, z, n] for a in range(2, n - 3) for z in range(a + 2, n - 1))]), key=lambda q: q[0])[1]
    out = []
    for a, z in zip(best, best[1:]):
        colors = [(c, share(c, i)) for row in shown[a:z] for i, c in enumerate(row)]
        first = max(colors, key=lambda q: sum(w for c, w in colors if _apart(_hls(c)[0], _hls(q[0])[0]) < 0.07) + 0.3 * q[1])[0]
        rest = [(c, w) for c, w in [*colors, *((c, _chroma(c)) for c in palette)] if _apart(_hls(c)[0], _hls(first)[0]) > 0.11 and w > 0.12]
        other = max(rest, key=lambda q: sum(w for c, w in rest if _apart(_hls(c)[0], _hls(q[0])[0]) < 0.07) + 0.3 * q[1])[0] if rest else _against(first)
        dark = min((c for c, _ in colors), key=light_of)
        out += [{"shade": dark if _chroma(dark) > 0.1 else first, "light": first, "other": other, "day": sum(brights[a:z]) / (z - a) > night}] * (z - a)
    return out


def _against(color: str) -> str:
    """A quiet hue from the other side of the circle, for a song that has only one: without it nothing stands out from anything."""
    h, _, _ = _hls(color)
    return _hue(h + 0.52, 0.45, 0.4)


def _looks_by_sheet(scenes: list[dict], sheet: dict[str, str], palette: list[str], seed: bytes) -> list[dict]:
    """Two chapters of the sheet's colours. The light becomes another once, late, and with it the hue that rules and the hour of the day."""
    told = " ".join(sheet.get(k, "") for k in ("LIGHT", "COLOURS"))
    night = len(re.findall(r"night|midnight|dark|neon|dusk|black|moon|dim", told, re.I))
    bright = len(re.findall(r"noon|\bday|morning|overcast|dawn|bright|white|sun|pastel", told, re.I))
    day = bright > night if night + bright else bool(seed[3] % 2)
    main = next((c for c in palette if _chroma(c) > 0.07 or day and _hls(c)[1] > 0.6), palette[-1])  # the first that has a hue
    strong = sorted(palette, key=_chroma, reverse=True)
    other = next((c for c in strong if c != main and (_apart(_hls(c)[0], _hls(main)[0]) > 0.07 or _hls(main)[2] < 0.15) and _chroma(c) > 0.12), None) or _against(main)
    third = next((c for c in strong if c not in (main, other)), main)
    dark = min(palette, key=light_of)
    turn = next((k for k, s in enumerate(scenes) if k > 1 and s["t"] > 0.6 * scenes[-1]["end"]), len(scenes))
    first, second = {"shade": dark, "light": main, "other": other, "day": day}, {"shade": other, "light": third if _chroma(third) > 0.2 and third not in (main, other) else other, "other": other if _chroma(third) > 0.2 and third not in (main, other) else main, "day": not day}
    return [first if k < turn else second for k in range(len(scenes))]


def _mood(wanted: str, look: dict, one: dict, place: str, words: str, used: list[str], seed: int) -> str:
    """The light of a scene: what is wanted when it is of this hour of the day, else what its words, its place and its loudness call for; never that of the scene before."""
    if wanted in stock.LIGHTS and stock.LIGHTS[wanted]["day"] == look["day"] and wanted not in used[-1:]:
        return wanted

    def worth(name: str) -> float:
        out = 0.9 * min(2, len(re.findall(MOODS[name], words, re.I))) + (1.2 if (name in LOUD) == (one["hook"] or one["energy"] > 0.7) else 0) - 0.8 * used.count(name) - (9 if name in used[-1:] else 0)
        out += {"stage": 1.5 if place in ("concert", "theatre", "club") else -1.5, "white": 2 if place == "studio" else -1.2, "fire": 1.2 if place in ("bunker", "desert") else -0.8, "storm": -3 if place in INDOORS else -0.3, "moon": -2 if place in INDOORS else 0.4, "lamps": 0.8 if place in INDOORS else 0}.get(name, 0)
        return out + ((seed * 7 + len(name) * 31) % 10) / 20
    return max((n for n, q in stock.LIGHTS.items() if q["day"] == look["day"]), key=worth)


NATURAL = {"leaf": ("#4f8a3a", 0.55), "grass": ("#8a9a4a", 0.5), "water": ("#2f7fa8", 0.45), "trim": ("#a5713f", 0.35), "pale": ("#f2ede2", 0.65), "dark": ("#24262e", 0.5), "metal": ("#c9c6bd", 0.6), "feather": ("#f4f1ea", 0.6), "rust": ("#9a5530", 0.6), "lamp": ("#ffe2b0", 0.45)}  # role -> its colour in daylight, and how much of that is left
FLOORS = {"sand": ("#d8bd8c", 0.5), "snow": ("#eef3f8", 0.6), "grass": ("#7d9148", 0.5), "water": ("#2a6f94", 0.45), "planks": ("#94683e", 0.45), "asphalt": ("#4a4d55", 0.6), "concrete": ("#8c8c8c", 0.5), "stone": ("#9a948a", 0.45), "tile": ("#c8c4ba", 0.4), "checker": ("#e6e2d8", 0.5)}


def _mixed(color: str, own: str, much: float, light: float) -> str:
    """A colour with so much of another in it, as light as is wanted."""
    h, _, sat = _hls("#" + "".join(f"{round(int(color[i: i + 2], 16) * (1 - much) + int(own[i: i + 2], 16) * much):02x}" for i in (1, 3, 5)))
    return _hue(h, light, sat)


def _dressed(plan: dict, look: dict, stuff: list[str], hook: bool) -> dict:
    """The sky, the light and the matters of a scene in the colours of its chapter. In a hook the two hues of the chapter change places."""
    mood, place = stock.LIGHTS[plan["mood"]], stock.PLACES[plan["place"]]
    day, hues = mood["day"], [look["shade"], look["light"], look["other"]]
    if hook and plan["mood"] != "fire" and min(_chroma(hues[1]), _chroma(hues[2])) > 0.2:
        hues[1:] = hues[:0:-1]
    if not day and (0.03 < _hls(hues[0])[0] < 0.17 or _chroma(hues[0]) < 0.12 and _hls(hues[0])[2] > 0.1):  # a dark orange is brown: such a night has the other hue, or it is blue behind the warm lamps
        hues[0] = next((c for c in hues[1:] if not 0.0 < _hls(c)[0] < 0.17 and _chroma(c) > 0.2), "#2a3a78")

    def tone(which: int, l: float, most: float) -> str:
        h, _, sat = _hls(hues[which])
        return _hue(h, l, min(most, sat * 1.35))
    lamp = mood.get("lamp", 1.0)
    a, b, d = stuff
    roles = {
        "body": (a, tone(2, 0.6, 0.42) if day else tone(1, 0.42, 0.24)), "trim": (b, tone(1, 0.5, 0.6) if day else tone(2, 0.44, 0.55)), "dark": ("lacquer", tone(0, 0.2 if day else 0.13, 0.35)), "cloth": (d, tone(1, 0.46, 0.75) if day else tone(1, 0.42, 0.7)),
        "accent": ("lacquer", tone(2, 0.52, 0.9)), "pale": ("paper", tone(1, 0.86, 0.4) if day else tone(1, 0.82, 0.3)), "lamp": ("light", tone(1, 0.8, 0.9)), "neon": ("light", tone(2, 0.6, 0.95)), "facade": ("windows", tone(0, 0.5, 0.35) if day else tone(0, 0.17, 0.4)),
        "leaf": ("leaf", tone(2, 0.46, 0.55) if day else tone(2, 0.38, 0.45)), "grass": ("grass", tone(1, 0.56, 0.5) if day else tone(1, 0.34, 0.45)), "metal": ("metal", tone(1, 0.76, 0.2)), "glass": ("glass", tone(1, 0.74, 0.5)), "screen": ("led", tone(2, 0.6, 0.95)),
        "flame": ("light", "#ff8a1e"), "stripe": ("stripes", tone(2, 0.5, 0.85)), "feather": ("feather", tone(1, 0.9, 0.3)), "glitter": ("glitter", tone(1, 0.76, 0.5)), "rust": ("rust", tone(2, 0.4, 0.5)), "water": ("water", tone(1, 0.5, 0.6) if day else tone(1, 0.34, 0.6))}
    for name, (own, much) in NATURAL.items():  # a tree stays a tree in every chapter
        roles[name] = (roles[name][0], _mixed(roles[name][1], own, much, _hls(roles[name][1])[1]))
    glow = {"lamp": 0.55 if day else 2.1 * lamp, "neon": 0.5 if day else 1.8 * lamp, "screen": 0.6 if day else 1.7, "flame": 0.9 if day else 1.25}
    kind, wet, relief = place["ground"]
    floor = {"sand": (0.7, 0.4), "snow": (0.93, 0.7), "grass": (0.58, 0.32), "water": (0.45, 0.24), "stone": (0.66, 0.34), "planks": (0.56, 0.34), "dots": (0.62, 0.36), "tile": (0.72, 0.34), "checker": (0.7, 0.5), "squares": (0.6, 0.5), "lacquer": (0.62, 0.16)}.get(kind, (0.6, 0.26))
    wet = 1.0 if plan["mood"] == "storm" and place["is"] != "a floor of clouds in the open sky" and plan["place"] not in INDOORS and kind not in ("snow", "grass", "sand") else wet * (0.6 if day else 1)
    top, low, sun = (tone(*mood[k]) for k in ("top", "low", "sun"))
    if not day and 0.09 < _hls(low)[0] < 0.22:  # a dark yellow is olive: it stays in the lamps, and the sky is of the shade
        low = tone(0, *mood["low"][1:])
    plan |= {"sky": {"top": top, "low": low, "stars": mood.get("stars", 0.0) if plan["place"] not in INDOORS else 0.0, "clouds": mood["clouds"] if plan["place"] not in INDOORS else 0.0, "disc": mood.get("disc", False) and plan["place"] not in INDOORS},
             "light": {"color": sun, **{k: mood[k] for k in ("from", "height", "strong", "fill")}}, "haze": mood["haze"], "air": mood.get("air", "dust") if plan["place"] not in INDOORS else "dust",
             "matters": {name: {"kind": k, "color": c, "glow": round(glow.get(name, 0), 2), "shine": 0} for name, (k, c) in roles.items()}, "ground": {"matter": "floor", "wet": round(wet, 2), "relief": relief}}
    plan["matters"]["floor"] = {"kind": kind, "color": tone(1 if kind not in ("asphalt", "concrete") else 0, floor[0 if day else 1] * (0.8 if plan["mood"] == "white" else 1), 0.3), "glow": 0.9 if kind == "squares" else 0, "shine": 0}
    if kind in FLOORS:
        m = plan["matters"]["floor"]
        m["color"] = _mixed(m["color"], *FLOORS[kind], _hls(m["color"])[1])
    if place.get("sea"):
        plan["ground"]["sea"] = "water"
    if plan["place"] == "snow":
        plan["air"] = "snow"
    elif plan["place"] == "blossom-lane":
        plan["air"] = "petals"
    return plan


def whole(plan: dict, ink: str, palette: list[str], look: dict, stuff: list[str], one: dict, seed: int = 0) -> dict:
    """One scene as the page can use it, from its place, its light, its hero and what stands along the way."""
    if plan.get('stunt') == 'reef':
        plan['place'] = 'reef'
    elif plan.get('stunt') in ('flight', 'fall') and plan['place'] in INDOORS:
        plan['place'] = 'sky'
    plan = _dressed(plan, look, stuff, one["hook"])
    atmosphere.light(plan, stock.LIGHTS[plan['mood']]['day'], plan['place'] in INDOORS, seed)
    if plan['place'] == 'reef':
        plan.pop('atmosphere', None)
        plan.update(air='bubbles', haze=0.64)
        plan['sky'].update(top='#4ecbc3', low='#092955', stars=0, clouds=0, disc=False)
        plan['light'].update(color='#b4ffef', height=72, strong=0.89, fill=0.72)
        plan['matters']['floor'].update(color='#486f86')
        plan['matters']['accent'].update(color='#fc7867', glow=0.32)
        plan['matters']['trim'].update(color='#197e91')
        plan['matters']['grass'].update(color='#199689')
        plan['words'] = ['float', 'hang']
    place = stock.PLACES[plan["place"]]
    hero = plan.pop("hero")
    own = [{"every": 0, "off": 0, "size": 1.0, **q} for q in plan.get("set", []) if q["form"] != hero["form"]]
    around = _sets("; ".join([place["set"], *([place["extra"][seed % len(place["extra"])]] if place["extra"] else [])]), {})
    sets = [{"form": hero["form"], "how": "one", "every": 0, "off": 0, "size": 1.0, **{k: v for k, v in hero.items() if k != "form"}}, *own, *(q for q in around if q["form"] not in {hero["form"], *(o["form"] for o in own)})][:MOST_SETS]
    plan["forms"] = {**{q["form"]: stock.thing(q["form"]) for q in sets if q["form"] in stock.THINGS}, **plan.get("forms", {})}
    plan["set"] = [q for q in sets if q["form"] in plan["forms"]]
    plan["forms"] |= {name: stock.thing(name) for name in place["back"].split()}
    plan["back"] = {"forms": [{"form": name, "size": 1.0} for name in place["back"].split()], "off": 19 if plan["place"] in INDOORS else 33, "close": plan["place"] in INDOORS}
    high, wide = _measure(plan["forms"][hero["form"]])
    if hero["form"] not in (*stock.ALONE, *place["back"].split()):  # what the scene is about stands on its horizon, too, larger than anything
        plan["back"]["giant"] = {"form": hero["form"], "size": round(min(21 / high, 13 / wide) * (0.62 if plan["back"]["close"] else 1), 2)}
    plan["set"][0]["size"] = size = round(min((11 + 5 * one["energy"]) / high, 9.5 / wide), 2)  # what carries the idea is seen from afar
    if hero["form"] not in stock.ALONE:  # and smaller ones of its kind line the way, so that wherever one looks one knows what the scene is about
        plan["set"].insert(1, {"form": hero["form"], "how": "both", "every": round(max(13.0, wide * size), 1), "off": 0, "size": round(max(0.3, size * 0.32), 2), **({"moves": hero["moves"]} if hero.get("moves") == "toppling" else {})})
    for q in own:
        high, wide = _measure(plan["forms"][q["form"]])
        if high < 1.6 and q["how"] not in ("over", "cross"):
            q["size"] = max(q["size"], round(min(2.2 / high, 2.0 / wide), 2))
    plan |= {"move": plan.get("move", "glide"), "words": plan.get("words") or place["words"].split(), "ink": _ink(ink, plan["sky"]["low"], palette), "palette": palette, "lines": plan.get("lines", {})}
    h, l, sat = _hls(plan["sky"]["low"])
    while not stock.LIGHTS[plan["mood"]]["day"] and light_of(plan["sky"]["low"]) > 0.085:  # light letters need depth behind them
        l *= 0.95
        plan["sky"]["low"] = _hue(h, l, sat)
    while light_of(plan["sky"]["low"]) < 0.03:  # nor is it a black hole
        l += 0.01
        plan["sky"]["low"] = _hue(h, l, sat)
    dark = light_of(plan["ink"]) > 0.3
    letters = plan.pop("letters", "")
    plan["behind"] = LIGHT_BEHIND.get(letters, 0.09) if dark else -0.22  # how light it may be behind the line that is sung, or must be at least
    plan["matters"]["board"] = {"kind": "plaster", "color": _towards(plan["sky"]["low"], dark=True) if dark else _hue(_hls(plan["matters"]["pale"]["color"])[0], 0.74, min(0.3, _hls(plan["matters"]["pale"]["color"])[2])), "glow": 0, "shine": 0}
    plan["board"] = "board"
    return plan


def _measure(parts: list[dict]) -> tuple[float, float]:
    """How high and how wide to either side a form is, without the light that comes out of it."""
    solid = [p for p in parts if p["kind"] not in ("hole", "beam", "rope")] or parts
    return max(0.2, *(p["y"] + p["h"] for p in solid)), max(0.2, *(max(abs(p["x"]) + p["w"] / 2, abs(p["z"]) + min(p["d"], p["w"]) / 2) for p in solid))


def chain(kept: list[dict], coming: list[tuple[dict, dict, dict]]) -> list[dict]:
    """The scenes of a song, linked: the thing through which one leaves a scene stands in it, or in the next one if one comes out of it. `kept`: the first of them as
    they are, which stay so, also in how the last of them is left. `coming`: (its time and energy, what the journey says of it, what was written about it)."""
    out = list(kept)
    for one, told, plan in coming:
        scene = {**{key: one[key] for key in ("t", "end", "hook", "energy")}, **copy.deepcopy(plan), "link": told["link"], "way": told["thing"], "thing": None, "entry": None, "told": told["told"]}
        if scene.get('stunt') in (None, 'still') or (out and scene['stunt'] == out[-1].get('stunt')):
            scene.pop('stunt', None)
            scene.pop('accent', None)
        if out and out[-1]["link"] in ("out", "lift"):
            scene["entry"] = (_opened if out[-1]["link"] == "out" else _flat)(scene, out[-1]["way"], "entry")
        if scene["link"] in ("into", "onto"):
            scene["thing"] = (_opened if scene["link"] == "into" else _flat)(scene, scene["way"], "exit")
        if len(out) and out[-1]["link"] == "onto":
            _under_the_sky_of(scene, out[-1])
        _dry(scene, [q["ground"]["wet"] for q in out[-2:]])
        surfaces.dress(scene)
        out.append(scene)
    return out


def _dry(scene: dict, before: list[float]) -> None:
    """A floor that mirrors doubles every word that stands on it, so it is something special: water has it, and what one leaves through its surface, and else no scene
    in which there was one just `before`."""
    ground = scene["ground"]
    matter = scene["matters"][ground["matter"]]
    if matter["kind"] == "water" or scene["link"] == "under" or scene.get('atmosphere', {}).get('kind') == 'rain' or ground["wet"] > 0.6 and max(before, default=0) < 0.3:
        return
    ground["wet"] = 0.0
    if matter["kind"] == "lacquer":  # this one mirrors by itself
        matter["kind"] = "concrete"


def _under_the_sky_of(scene: dict, before: dict) -> None:
    """What lies on a thing of the scene before has that scene's sky above it, so it has its light and its colours, too. It keeps what its own floor is made of."""
    floor = dict(scene["matters"]["floor"])
    if stock.LIGHTS[scene["mood"]]["day"] != stock.LIGHTS[before["mood"]]["day"]:
        floor["color"] = before["matters"]["floor"]["color"]
        if not stock.LIGHTS[before['mood']]['day'] and scene.get('atmosphere', {}).get('kind') == 'sun':
            del scene['atmosphere']
    scene |= copy.deepcopy({key: before[key] for key in ("sky", "light", "haze", "ink", "mood")}) | {"matters": {**copy.deepcopy(before["matters"]), "floor": floor}}


def _turned(links: list[dict], looks: list[dict], scenes: list[dict]) -> None:
    """Where the colours turn the camera does not land on a thing: the old sky would stay above the new chapter. And a short scene is not both come into out of a
    thing and left through one: the two openings would be before the camera at once. It turns over or rises instead, which needs no more rest."""
    for q, now, after in zip(links, looks, looks[1:]):
        if q["link"] == "onto" and now != after:
            q |= {"link": "into", "thing": stock.called(q["thing"], stock.HOLES) or "door"}
    for k in range(1, len(links)):
        if links[k - 1]["link"] == "out" and links[k]["link"] == "into" and scenes[k]["end"] - scenes[k]["t"] < CRAMPED_S:
            links[k - 1] |= {"link": "lift", "thing": next(iter(stock.TOPS))} if k > 1 and links[k - 2]["link"] == "under" else {"link": "under", "thing": "opening"}


def _opened(scene: dict, name: str, where: str) -> str:
    """The thing of a link with its opening, beside whatever of its kind stands in the scene already."""
    name = stock.called(name, stock.HOLES) or "door"
    scene["forms"][f"{name}-{where}"] = stock.thing(name)
    return f"{name}-{where}"


def _flat(scene: dict, name: str, where: str) -> str:
    """The thing of a link with a level upper side on which there is room for a world, at the height of a table."""
    name = stock.called(name, stock.TOPS) or "table"
    y, r = stock.TOPS[name]
    up = max(0.0, 0.7 - y)
    parts = [{**p, "y": p["y"] + up} for p in stock.thing(name) if p["y"] + p["h"] <= y + 0.01 and p["kind"] != "hole"]
    foot = [_part("disc", "trim", 0, 0, 0, r, 0.06, r), _part("post", "trim", 0, 0.06, 0, r * 0.3, up - 0.06, r * 0.3)] if up > 0.1 else []
    scene["forms"][f"{name}-{where}"] = [*foot, *parts, _part("disc", "pale", 0, y + up, 0, 2 * r, 0.02, 2 * r)]
    return f"{name}-{where}"


def _hls(color: str) -> tuple[float, float, float]:
    return colorsys.rgb_to_hls(*(int(color[i: i + 2], 16) / 255 for i in (1, 3, 5)))


def _apart(a: float, b: float) -> float:
    """How far two hues are from each other, 0 to 0.5."""
    return abs((a - b + 0.5) % 1 - 0.5)


def _part(kind: str, matter: str, x: float, y: float, z: float, w: float, h: float, d: float) -> dict:
    return {"kind": kind, "matter": matter, "x": x, "y": y, "z": z, "w": w, "h": h, "d": d, "turn": 0, "tilt": 0}


def _towards(color: str, dark: bool) -> str:
    """The same hue, dark or light enough to write on."""
    h, l, s = colorsys.rgb_to_hls(*(int(color[i: i + 2], 16) / 255 for i in (1, 3, 5)))
    return "#" + "".join(f"{round(v * 255):02x}" for v in colorsys.hls_to_rgb(h, min(max(l, 0.17), 0.24) if dark else max(l, 0.86), min(s, 0.35)))


# ------------------------------------------------------------------ by rule

KINDS_OF_MUSIC = {  # places when no word of the song names one
    "ballad": "room shore snow", "folk": "field forest lake", "trot": "market fair theatre", "gugak": "palace lake forest", "carol": "snow room street", "classical": "ballroom theatre sky", "worship": "sky ballroom field", "hiphop": "bunker rooftop tunnel", "rnb": "room rooftop club", "edm": "club space circuit",
    "kpop": "concert street toybox", "pop": "street club sky", "jpop": "station school sky", "citypop": "rooftop street shore", "synthwave": "tunnel space street", "rock": "concert bunker desert", "metal": "bunker tunnel concert", "punk": "bunker street concert", "indie": "room field station", "jazz": "theatre rooftop street", "blues": "station theatre room",
    "children": "toybox forest tabletop", "latin": "market shore club", "country": "field desert station", "ambient": "lake space forest", "soundtrack": "sky shore palace", "funk": "club fair street", "reggae": "shore field market"}


def _call(pattern: str, words: str) -> int:
    return len(re.findall(pattern, words, re.I)) if pattern else 0


def _hero(words: str, everywhere: str, place: str, used: list[str], seed: int) -> str:
    """The thing that the words of a scene name, rather one that the rest of the song does not name; else one that belongs to the place."""
    called = {}
    for name, (parts, pattern) in stock.THINGS.items():
        if (n := _call(pattern, words)) and name not in used and _measure(stock.thing(name))[0] > 0.8:
            called[name] = min(n, 3) / max(1, _call(pattern, everywhere)) ** 0.6 + 0.1 * (name in stock.PLACES[place]["heroes"])
    if called:
        return max(called, key=called.get)
    own = [n for n in stock.PLACES[place]["heroes"].split() if n not in used] or [n for n in stock.THINGS if n not in used and n not in SCENERY]
    return own[seed % len(own)]


def _song_places(track: dict, text: dict[int, str], sheet: dict[str, str], genre: str | None, seed: bytes) -> list[str]:
    """Up to six places of a song, those first that its sheet and its words name."""
    told, said = " ".join(sheet.get(k, "") for k in ("PLACES", "STORY", "SPACE", "THINGS")), f"{track.get('title', '')} " + " ".join(text.values())
    worth = {name: 3 * min(3, _call(q["calls"], told)) + min(6, _call(q["calls"], said)) for name, q in stock.PLACES.items()}
    usual = KINDS_OF_MUSIC.get(genre or "", "").split() or [list(stock.PLACES)[(seed[0] + 7 * k) % len(stock.PLACES)] for k in range(3)]
    found = [n for n in sorted(worth, key=worth.get, reverse=True) if worth[n] > 1][:4]
    return list(dict.fromkeys([*found, *usual]))[:6]


def by_rule(track: dict, scenes: list[dict], sheet: dict[str, str], genre: str | None, text: dict[int, str]) -> tuple[dict, list[dict]]:
    """The journey and its scenes for a song that nobody has described: places and things chosen by its words and its music, in its colours, and never quite the same twice."""
    seed = hashlib.sha1(f"{track.get('title')}{track.get('artist')}".encode()).digest()
    ink, palette = colours(sheet, seed)
    looks = looks_of(scenes, None, sheet, palette, seed)
    places = _song_places(track, text, sheet, genre, seed)
    everywhere = " ".join(text.values())
    out, journey, heroes, moods, been = [], {"scenes": []}, [], [], []
    for k, one in enumerate(scenes):
        words = " ".join(text.get(n, "") for n in one["lines"])
        place = max((p for p in places if p not in been[-1:]), key=lambda p: 1.5 * min(2, _call(stock.PLACES[p]["calls"], words)) - 1.3 * been.count(p) - 0.2 * places.index(p))
        hero = _hero(words, everywhere, place, heroes, seed[k % 20])
        mood = _mood("", looks[k], one, place, words, moods, seed[(k + 3) % 20])
        been.append(place), heroes.append(hero), moods.append(mood)
        links = one.get("links") or LINKS
        before = journey["scenes"][-1]["link"] if journey["scenes"] else None
        link = next((kind for kind in [*links[(seed[7] + k) % len(links):], *links] if kind != before), links[0]) if k + 1 < len(scenes) else None
        fit = stock.HOLES if link in ("into", "out") else tuple(stock.TOPS)
        journey["scenes"].append({"link": link, "thing": fit[(seed[(k + 9) % 20] + k) % len(fit)] if link else "", "told": ""})
        stands = stock.PLACES[place]["words"].split()
        plan = {"place": place, "mood": mood, "letters": _letters(sheet), "hero": {"form": hero, **({"moves": stock.LIVES[hero]} if hero in stock.LIVES else {})}, "words": [*stands[k % len(stands):], *stands[:k % len(stands)]], "she": [{"act": DEEDS[(seed[8] + k) % len(DEEDS)]}],
                "move": "rise" if one["hook"] and k > len(scenes) / 2 else ("glide", "walk", "low", "push", "sink")[(seed[9] + k) % 5]}
        plan.update(_moment(words or track.get('title', ''), place, one['energy']))
        if not plan.get('stunt') and re.search(r'뛰어넘|\b(?:jump over|leap over|hurdle)\b', words, re.I):
            plan['set'] = _sets('suitcase cross x0.3' if hero != 'suitcase' else 'books cross x0.4', {})
        plan['weather'] = atmosphere.theme(f"{words} {track.get('title', '')} {sheet.get('LIGHT', '')}", seed[(k + 13) % 20], one['energy'])
        out.append(whole(plan, ink, palette, looks[k], stuff_of("", genre, seed), one, seed[(k + 5) % 20]))
    _turned(journey["scenes"], looks, scenes)
    return journey, out


def _letters(sheet: dict[str, str]) -> str:
    """What the letters of a song are made of."""
    return type_direction.letters_line(sheet).get("matter", "paper")


def stuff_of(said: str, genre: str | None, seed: bytes) -> list[str]:
    """What the walls, the trims and the cloth of a song are made of: as somebody said, or as its music is."""
    styles = list(stock.STYLES.values())
    usual = stock.STYLES.get(genre or "", styles[seed[12] % len(styles)]).split()
    said = [w for w in re.findall(r"[a-z]+", said.lower()) if w in STUFF]
    said = said if len(said) < 5 else []  # who names them all has chosen none
    return [*said[:3], *usual[len(said):]]


def _from_journey(journey: dict, scenes: list[dict], text: dict[int, str], looks: list[dict], seed: bytes) -> list[dict]:
    """The scenes as the director's own line already tells them, before anybody has dressed them."""
    out, heroes, moods, been = [], [], [], []
    everywhere, wanted = " ".join(text.values()), [stock.called(q.get("hero", "")) for q in journey["scenes"]]
    for k, (one, told) in enumerate(zip(scenes, journey["scenes"])):
        words = " ".join(text.get(n, "") for n in one["lines"])
        places = [told.get("place"), *KINDS_OF_MUSIC["pop"].split()]
        place = next((p for p in places if p in stock.PLACES and p not in been[-1:]), "street")
        hero = wanted[k] if wanted[k] and wanted[k] not in heroes and (stock.THINGS[wanted[k]][1] or wanted[k] not in SCENERY) else _hero(f"{told.get('hero', '')} {words}", everywhere, place, [*heroes, *(w for w in wanted[k + 1:] if w)], seed[k % 20])
        mood = _mood(told.get("light", ""), looks[k], one, place, f"{told['told']} {words}", moods, seed[(k + 3) % 20])
        been.append(place), heroes.append(hero), moods.append(mood)
        beside = [n for w in told.get("with", []) if (n := stock.called(w)) and n != hero][:2]
        moves = told.get("moves") or stock.LIVES.get(hero)
        out.append({"place": place, "mood": mood, "hero": {"form": hero, **({"moves": moves} if moves else {}), **({"at": told["at"]} if moves and told.get("at") is not None else {})}, "idea": told.get("idea", ""),
                    "set": [{"form": n, "how": ("left", "right")[(i + k) % 2], "every": 12.0 + 3 * i, "off": round(_measure(stock.thing(n))[1] + 3.2, 1), "size": 1.0} for i, n in enumerate(beside)],
                    "she": [{"act": q, **({"at": told["at"]} if told.get("at") is not None else {})} for q in told.get("she", [])] or [{"act": DEEDS[(seed[8] + k) % len(DEEDS)]}],
                    "move": "rise" if one["hook"] and k % 2 else ("glide", "walk", "push", "low", "sink")[(seed[9] + k) % 5]})
        if 'stunt' in told:
            out[-1].update(stunt=told['stunt'], accent=told['accent'])
        else:
            out[-1].update(_moment(f"{words} {told.get('idea', '')}", place, one['energy']))
        out[-1]['weather'] = atmosphere.theme(f"{words} {told['told']}", seed[(k + 13) % 20], one['energy'])
    return out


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
    """The journey of a song with all of its scenes from number `first` on as the director tells them, and then again with every one that somebody has dressed
    more richly, side by side: (journey, {number: scene}). `ask`: who asks a model, see write()."""
    ask, stop = ask or write, threading.Event()
    seed = hashlib.sha1(about.encode()).digest()
    looks = looks_of(scenes, seen, sheet, palette, seed)
    settled = bool(seen or sheet.get("PALETTE")) and not wishes
    question = journey_prompt(about, scenes, text, sheet, seen, past, wishes, looks if settled else None)
    genre = sheet.get("GENRE", "").split(" ")[0].lower()
    places, writing = asyncio.Semaphore(SIDE_BY_SIDE), []

    async def one(k: int) -> tuple[int, dict | None]:
        async with places:  # in the order in which they are asked for: the next scene first
            try:
                prompt = scene_prompt(journey, k, scenes[k], text, wishes, library, made[k]['matters'])
                return k, read_scene(await asyncio.to_thread(ask, SCENE, prompt, model, stop))
            except Exception as why:  # noqa: BLE001  it stays as the director told it
                log.warning("scene %d was not dressed by %s: %s", k, model, str(why)[:160])
                return k, None

    try:
        async with asyncio.timeout(WRITER_S) as limit:
            journey = None
            for hand in (model, SPARE):
                try:
                    journey = read_journey(await asyncio.to_thread(ask, JOURNEY, question, hand, stop), scenes)
                except Exception as why:  # noqa: BLE001  whatever it is, the next one may do it
                    log.warning("no journey by %s: %s", hand, str(why)[:160])
                if journey:
                    break
            if not journey:
                return
            if not settled:
                looks = [{**look, **q["look"], "day": stock.LIGHTS.get(q.get("light"), look)["day"]} if q.get("look") else look for look, q in zip(looks, journey["scenes"])]
            _turned(journey["scenes"], looks, scenes)
            stuff, told = stuff_of(journey.get("stuff", ""), genre, seed), _from_journey(journey, scenes, text, looks, seed)

            def made_of(k: int, plan: dict) -> dict:
                return whole({**copy.deepcopy(plan), "letters": _letters(sheet)}, ink, palette, looks[k], stuff, scenes[k], seed[(k + 5) % 20])
            made = {k: made_of(k, told[k]) for k in range(first, len(scenes))}
            yield journey, made
            library = await asyncio.to_thread(tile_index.catalogue, ' '.join(q['told'] for q in journey['scenes']))
            limit.reschedule(asyncio.get_running_loop().time() + WRITER_S)
            writing += [asyncio.create_task(one(k)) for k in range(first, len(scenes))]
            for work in asyncio.as_completed(writing):
                k, more = await work
                if more:
                    others = {q["hero"]["form"] for i, q in enumerate(told) if i != k}
                    if more.get("hero", {}).get("form") in others:
                        del more["hero"]
                    if journey['scenes'][k].get('stunt'):
                        more.pop('stunt', None)
                        more.pop('accent', None)
                    told[k] = {**told[k], **{key: value for key, value in more.items() if value}}
                    made[k] = made_of(k, told[k])
                    yield journey, made
    except TimeoutError:
        log.warning("the place of the song is not finished in time")
    finally:
        stop.set()
        for task in writing:
            task.cancel()
