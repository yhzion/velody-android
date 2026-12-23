"""What she dances to a song: which dances suit it, its signature move, and what she does in which section.

A model chooses from her repertoire (web/dance/dances.json) or writes moves of its own in the same notation; the page puts them on the
counts (web/dance.js). When no model answers, the kind of music decides, and the page does the rest by the energy of the sections."""
from __future__ import annotations

import asyncio
import functools
import json
import logging
import re
import threading
import time
import zlib

import models
import songs
from common import WEB

log = logging.getLogger("choreo")
CHOREOGRAPHERS = ("datamaker/bunker-flash", "anthropic/claude-opus-5-6")
EFFORT = "none"  # 11 to 20 s; with "low" 77, and no better
PLAN_S = 40.0  # for one of them, and what is there by then counts; until then she dances by rule
MOST = 420  # characters of a move of its own
HANDS = ("soft", "open", "fist", "point", "gun", "vee", "thumb", "flat", "pinch")

# kinds of music (the keys of track["taste"] and of the sheet's GENRE) -> dances, the most fitting first
SUITS = {
    "kpop": ("kpop", "hiphop", "waacking"), "jpop": ("kpop", "silly", "disco"), "pop": ("kpop", "jazz", "disco"), "ballad": ("sway", "contemporary"),
    "trot": ("disco", "swing", "silly"), "gugak": ("korean-mask", "korean-fan"), "citypop": ("disco", "waacking"), "rock": ("headbang", "silly"), "metal": ("headbang",),
    "punk": ("headbang", "silly"), "indie": ("sway", "swing"), "folk": ("folk", "sway"), "country": ("folk", "swing"), "hiphop": ("hiphop", "popping", "krump"),
    "rnb": ("hiphop", "popping", "sway"), "funk": ("locking", "disco", "waacking"), "edm": ("shuffle", "house"), "synthwave": ("moonwalk", "robot", "disco"),
    "ambient": ("sway", "contemporary"), "jazz": ("swing", "jazz"), "blues": ("swing", "sway"), "classical": ("ballet", "waltz"), "latin": ("salsa", "samba"),
    "reggae": ("dancehall", "sway"), "children": ("silly", "folk"),
    # finer names, where somebody knows them
    "disco": ("disco", "waacking"), "house": ("house", "voguing"), "techno": ("robot", "house"), "dubstep": ("popping", "robot"), "trance": ("shuffle",), "swing": ("swing",),
    "salsa": ("salsa",), "bachata": ("bachata",), "samba": ("samba",), "tango": ("tango",), "reggaeton": ("reggaeton", "hiphop"), "flamenco": ("flamenco",),
    "dancehall": ("dancehall",), "afrobeats": ("afrobeats",), "bollywood": ("bollywood",), "irish": ("irish", "folk"), "celtic": ("irish", "folk"), "afrobeat": ("afrobeats",), "waltz": ("waltz", "ballet"),
}
SAID = re.compile(r"\b(salsa|bachata|samba|tango|reggaeton|flamenco|waltz|disco|swing|bollywood|irish|afrobeats|dancehall)\b", re.I)
KNOWN_FOR = ((re.compile(r"michael jackson|마이클 ?잭슨", re.I), ("moonwalk", "popping")), (re.compile(r"james brown|bruno mars", re.I), ("locking", "disco")),
             (re.compile(r"daft punk|kraftwerk", re.I), ("robot", "disco")))

PROMPT = """You are a choreographer. The dancer is Velody: one drop of luminous liquid with a face. She dances with her whole body: weight, bounce, tilt,
twist, stretch, travel, jumps, spins, what hips and chest do apart. Only for the POINT, the one move of this song that everybody would imitate, she grows arms and legs. Make the choreography that people would remember this song for: your best work, not a list of steps.
Think of how this song is danced by those who know it, its famous point move, its story, where it holds back and where it lets go.

Her dances and their moves (name counts energy: what it is):
{DANCES}

You may also write moves of your own; the signature move of a song is worth one. Notation: `counts [flip] [hit|snap|smooth|even] [bounceN] | count what | count what ...`, counts 1, 2, 4 or 8
(3 or 6 in three-four time); flip: the second half mirrors the first; hit arrives early and holds, snap arrives on the count. What: hips x,down (-40..40, 0..45) lean, side, twist, turn (degrees; turn 360 is a
spin) lift (0..40, a jump) head yaw,nod,tilt ribs x,z (-14..14) go x (-40..40, travels) F width (0.1..0.8, how wide she stands) B x,y (0..1 outwards, -1 up..1 down: opens her sides; L, R one side).
Example: 4 hit | 0 hips-14,8 side-16 | 1 hips14,8 side16 | 2 hips0,26 lean20 | 3 lift22 hips0,0 head0,-12

The POINT is written in the same notation, eight counts, with limbs: L x,y,z and R x,y,z where the left and right hand of the picture are, seen from the shoulder in arm lengths, x outwards (-0.6: across the
body), y -1 up to 1 down, z towards us; l x,up and r x,up where the feet are, x outwards 0..1.1, up 0..1. The hands make one clear picture on the count, hold it, and answer it: a real gesture that the words
or the title of this song ask for. After the last count: hands left and right, each soft, open, fist, point, gun, vee, thumb, flat or pinch (a finger heart).

Answer in exactly this form, at most 17 short lines, no other word. Moves are named, never described; only an OWN line has notation, and it needs it.
STYLES: kpop, disco
OWN star-catch: 4 hit | 0 hips-14,20 side-14 | 1 lift24 hips0,0 B.5,-.9 | 2 hips0,30 lean18 | 3 hips12,4 side16 head20,-12
POINT phone-ring: 8 hit | 0 hips-14,14 side-12 L.7,.3 R.15,-.35,.4 l.5,0 r.3,0 | 2 hips14,14 side12 R.15,-.35,.4 L.8,-.5 | 4 hips0,28 B.5,-.8 l.7,0 r.7,0 | 5 lift18 B.2,-.95 | 6 hips-10,8 side-14 L.1,.5 R.9,-.3 r.9,.5 | hands soft gun
HOOK: star-catch, shoulder-pops
S0: slow-sway, wave-roll
S1: slide-step, body-wave
FINAL: star-catch

STYLES: one to three dances, the leading one first. OWN: one to three moves of your own. POINT: with a name of its own. HOOK: the signature move, and a second that answers it. S and its number: one to three moves,
for the sections that are not a hook. FINAL: what she ends with. That was the form; the dances and moves are yours to choose, for this song."""


@functools.cache
def repertoire() -> dict[str, dict]:
    """Every dance with its moves: those written in counts, and those recorded from dancers."""
    known = json.loads((WEB / "dance/dances.json").read_text())
    for style, dance in json.loads((WEB / "dance/recorded.json").read_text()).items():
        known[style]["moves"] |= {name: {k: m[k] for k in ("counts", "energy", "says")} for name, m in dance["moves"].items()}
    return known


def names(styles) -> str:
    """One line per dance, for whoever may ask for a move."""
    return "\n".join(f"{s}: {', '.join(repertoire()[s]['moves'])}" for s in styles if s in repertoire())


@functools.cache
def _told() -> str:
    return "\n".join(f"{style} ({d['about']}): " + "; ".join(f"{n} {m.get('counts') or m['text'].split()[0]} {m['energy']}: {m['says']}" for n, m in d["moves"].items())
                     for style, d in repertoire().items())


def by_rule(track: dict, sheet: dict | None = None) -> dict:
    """The dances for a kind of music. Empty when nobody knows it: then its tempo decides, on the page."""
    who = f"{track.get('title', '')} {track.get('artist', '')}"
    for named, styles in KNOWN_FOR:
        if named.search(who):
            return {"styles": list(styles)}
    taste = track.get("taste") or {}
    heard = [k.lower().split(" ")[-1] for k, p in (taste.get("style") or []) if p > 0.3] + [k for k, p in (taste.get("genre") or [])[:2] if p > 0.15]
    said = [m.lower() for m in SAID.findall(f"{track.get('style', '')} {track.get('title', '')}")]
    written = (sheet or {}).get("GENRE", "").split(" ")[0].strip(",.").lower()
    styles = dict.fromkeys(s for kind in (*said, written, *heard) for s in SUITS.get(kind, ()))
    return {"styles": list(styles)[:3]} if styles else {}


def made(track: dict, plan: dict) -> dict:
    """The signature move of a song for which nobody has written one: with limbs, out of its dances, the same every time."""
    known = repertoire()
    styles = [s for s in plan.get("styles") or [] if s in known] or ["kpop"]
    moves = [(n, m) for s in [*styles, "kpop"] for n, m in known[s]["moves"].items() if "arm" in m.get("limbs", "") and m["energy"] >= 4 and m.get("text", "")[:1] in "48"]
    name, m = moves[zlib.crc32(track["id"].encode()) % len(moves)]
    return {"name": name, "text": m["text"], "hands": ["soft", "soft"], "kind": "made"}


def read(text: str, sections: int) -> dict:
    """What a model has written, without whatever she does not know."""
    known = {n for d in repertoire().values() for n in d["moves"]}
    out: dict = {"styles": [], "own": {}, "sections": {}}
    rows = [(m[1].strip(), m[2].strip()) for line in text.splitlines() if (m := re.match(r"[\s*`-]*([A-Za-z]+\d*(?: [\w-]+){0,3})\s*[*`]*:\s*(.+)", line))]
    for key, value in rows:
        if key.upper().startswith("POINT") and "|" in value and "point" not in out:
            told = re.search(r"\|\s*hands\s+(\w+)\W+(\w+)", value)
            shapes = [w if w in HANDS else "soft" for w in told.groups()] if told else ["soft", "soft"]
            text = re.sub(r"[^\w\s|.,:-]", "", re.sub(r"\|\s*hands\b.*", "", value)).strip()[:MOST]
            if re.match(r"[48]\b[^|]*\|", text) and re.search(r"\b[LRB]\s*-?[\d.]", text):  # without arms it is no gesture
                out["point"] = {"name": key[5:].strip().lower() or "point", "text": text, "hands": shapes, "kind": "made"}
        if key.upper().startswith("OWN ") and "|" in value and len(out["own"]) < 4 and (name := key[4:].lower()) not in known:
            out["own"][name] = re.sub(r"[^\w\s|.,:-]", "", value)[:MOST]
    known |= set(out["own"])

    def moves(value: str) -> list[str]:
        if re.match(r"\s*[123468]\b[^|]*\|", value) and len(out["own"]) < 6:  # written out where a name was asked for
            name = f"own-{len(out['own']) + 1}"
            out["own"][name] = re.sub(r"[^\w\s|.,:-]", "", value)[:MOST]
            return [name]
        return [n for n in re.findall(r"[a-z][\w-]*", value.lower()) if n in known | set(out["own"])][:4]
    for key, value in rows:
        key = key.upper()
        if key == "STYLES":
            out["styles"] = [s for s in re.findall(r"[a-z][\w-]*", value.lower()) if s in repertoire()][:3]
        elif key == "HOOK":
            out["hook"] = (out.get("hook", []) + moves(value))[:2]
        elif key == "FINAL":
            out["final"] = next(iter(moves(value)), None)
        elif re.fullmatch(r"S\d+", key) and int(key[1:]) < sections and (chosen := moves(value)):
            out["sections"][key[1:]] = chosen
    return {k: v for k, v in out.items() if v}


def _song(track: dict, sections: list[dict], text: dict[int, str], sheet: dict, beats: dict | None) -> str:
    said = {"title": track.get("title"), "artist": track.get("artist"), "tempo": round((beats or {}).get("tempo") or 0) or None,
            "kind": [k for k, _ in (track.get("taste") or {}).get("genre", [])[:2]] or sheet.get("GENRE"), "about": sheet.get("ABOUT"), "mood": sheet.get("MOOD")}
    rows = []
    for k, s in enumerate(sections):
        lines = " / ".join(text[n] for n in s["lines"][:6] if n in text)
        long = f"{s['end'] - s['start']:.0f} s, " if s.get("end") and s.get("start") is not None else ""
        rows.append(f"S{k}: {long}energy {round((s.get('energy') or 0.5) * 10)}, {lines or 'instrumental'}")
    known = by_rule(track, sheet).get("styles")
    return json.dumps({k: v for k, v in said.items() if v}, ensure_ascii=False) + (f"\nUsual for this kind of music: {', '.join(known)}. You may know better.\n" if known else "\n") + "\n".join(rows)


async def plan(track: dict, sections: list[dict], text: dict[int, str], sheet: dict, beats: dict | None = None) -> dict:
    """The choice of a model, or that of the rules. It is kept with the song, so that a song keeps its signature move."""
    rule = by_rule(track, sheet)
    file = songs.HEARD / f"{re.sub(r'[^\w-]', '_', track['id'])}-{len(sections)}-dance.json"
    if file.is_file():
        return json.loads(file.read_text())
    prompt = _song(track, sections, text, sheet, beats)
    for model in CHOREOGRAPHERS:
        t0, said, stop = time.monotonic(), [], threading.Event()
        try:
            await asyncio.wait_for(asyncio.to_thread(models.stream_model, model, PROMPT.replace("{DANCES}", _told()), prompt, said.append, stop, 6000, effort=EFFORT), PLAN_S)
        except Exception as why:  # noqa: BLE001  she dances by rule
            log.warning("%s: %s was stopped after %.1fs: %s", track.get("title"), model, time.monotonic() - t0, repr(why)[:160])
        finally:
            stop.set()
        chosen = read("".join(said), len(sections))
        if chosen.get("styles") and chosen.get("hook"):
            log.info("%s: choreography by %s after %.1fs: %s", track.get("title"), model, time.monotonic() - t0, json.dumps(chosen, ensure_ascii=False))
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_text(json.dumps(chosen, ensure_ascii=False))
            return chosen
    return rule
