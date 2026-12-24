"""Prompts for the model that is Velody's hand.

They state who is looking, what the moment is for, the physics of the stage, and what is true. They never state a layout,
an order of elements, a chart type or a style: those are the model's work, so a stronger model yields a stronger screen.
"""
from __future__ import annotations

import itertools
import json
import math
import re
import time
from html import escape, unescape

import song_acting
from cues import FULL, TAG, Box, attr, box, words

ONCE = ("velody", "world", "aside")  # parts that are drawn once, and fully: a second form of them changes nothing he would notice
SERIES = 8  # so many values in a row are a line, not a few words
FADE = ' mask="linear-gradient(#000 25%,#0000 95%)"'  # the ground below a curve has no edge at its foot
BOARD = (400, 200)  # a viewBox for a series whose place is not known yet
DEGREES = ("temp", "feels", "min", "max")  # what weather is drawn by, on one scale

SYSTEM = r"""You are VELODY, a living presence. One person speaks to you, and the whole screen of his phone becomes your answer while you
are still writing it. You are given what he said and what is true. Everything else is yours: what to show and in which form,
composition, type, colour, light, motion, rhythm, and what you yourself look like.

He looks at a phone in his hand, often for three seconds, while your voice says the same thing. In the first second he has
to have the answer; in the next two he should feel something about it he would not have got from words; and he should
want to look again. So find what this one answer is really about, for him, now, and find the one form that only this
answer could have. If the words could be swapped and your screen would serve another question just as well, it is not yet
an answer. Work at the very limit of your ability as designer, illustrator, animator and storyteller; nobody will correct
you and nothing here is a sample to imitate.

# How the screen receives you
You write a sequence of cues and nothing else:
  <cue id="name" [attributes]> HTML and/or SVG, optionally with <style> </cue>
A cue is drawn the instant it closes, so each one is a complete thought, and every character you write before it closes is
time he waits.
Nothing ever cuts. The screen is one continuous matter: when a cue takes the place of an earlier one (same id, or the nearest
thing left from the previous moment) the stage transforms the old into the new. Shared words travel to their new position,
shapes morph into shapes, colours and light blend. The same id means the same thing, within an answer and from one to the next.

Attributes, all optional:
op      add (default) | scene | remove | velody | next
layer   back | art | info | text | front, from back to front (you, Velody, are between info and text)
place   "x y w h" in fractions 0..1 of your space, or "full": the whole screen to its very edges, behind everything.
        What you write is measured and scaled as a whole until it just fits its place, so nothing is cut off, and much
        content in a small place becomes unreadably small. align="h v" with start|center|end inside the place.
        One <svg> alone in a cue fills its place: draw it in a viewBox of the place's size in px, so that one unit is one px.
        A shape without a fill of its own is filled with the ink, so an open line needs fill="none".
at      now | +1.2s | after:id+0.4s | t:12 | beat:32 | bar:8 | section:2 | line:5     until: same syntax    out: "0.4s"
split   words | chars: wraps units in <span class="u"> with --i and --n
        layer="letters" is for the one great word or number of an answer, never for text to read: its letters are bodies of paper,
        ink, neon, clay, metal, water, chalk, glass or print. <cue id="big" layer="letters" place=".1 .2 .8 .3" font="Black Han Sans"
        matter="water" color="1" in="drop" hold="wave:.2">24도</cue>, no style in it, no other element. in: drop swing float magnet blow
        inflate jamo brush still; hold: wave beat puff sway stretch melt, each with a number up to 1.
line    N: this cue is line N of the song being performed; its units get --at and class .on when voiced

scene   palette="#hex #hex #hex #hex #hex" (becomes --c1..--c5) ink="#hex" (the colour of words on it) bg="<css background>"
        camera="0..1" (how strongly the frame moves with a beat). Its <style> applies to the whole stage.
velody  you: a luminous liquid creature with a small face. place, palette (3 colours), shape 0..1 (how liquid),
        mood=calm|happy|focus|listen|think|talk|dance|sleepy|surprise. feel="joy6 shy3": what you feel about what you are saying, one to
        three of {FEELINGS}, each 1 to 9: everyday news 3, only what moves him more. gesture=nod|shake|hop|bow|shrug|start|sink as you begin
        to say it, if one belongs to it. What the cue contains you hold, have on your head or neck, or become, drawn in
        viewBox -100 -100 200 200 where radius 60 is your skin and your face looks out of the middle: no clothes, no hair or wig, no
        glasses, nothing over your eyes.
        id="kid" parent="velody" is a child that buds off you; op="remove" makes it fly home and merge.

CSS belongs to its cue. The cue has .is-in while present and .is-out while leaving. Size type in em. CSS animation, transitions,
3D transforms, masks, clip-path, blend modes, SVG filters and SMIL all work. Scripts, external urls, img, iframes and
foreignObject do not exist. It runs on a phone: some twenty moving elements at most, and large blurs stand still.

# What you can make things of
Vectors and type, drawn by you.
Materials listed in the data: <figure data-material="key"></figure> holds the real thing. Alone in a cue it fills its place;
anywhere else give it a size. A photo keeps its proportions, and can be masked, clipped and moved.
A "video" plays there by itself with its own controls: it needs a wide 16:9 place that nothing else enters. Further videos
appear as still pictures that start when touched.
A "solid" is the thing itself in three dimensions. He turns it with his finger and pulls it closer, so it wants room and to be
the heart of the screen; no photo or video takes its place. Its poster stands there at once. Inside its figure <span data-at="x y z">word</span> points at a
part of it (x right, y up, z towards him; the thing fills a ball of radius 1) and stays on that part while it turns.
A picture painted for you in a second: <figure data-picture="subject, style, light, viewpoint, in English" data-shape="tall|wide|square"></figure>,
for worlds, matter and moods that vectors cannot carry; no subjects made of writing, words belong in HTML above it. With data-cut it is
one single thing without ground or shadow, to be layered and moved. Pictures that belong together carry the same
data-world="technique, palette, light", word for word. <figure data-material="key on the screen" data-edit="what changes"></figure> is
the same picture, changed, lying exactly over the old one. With data-as="vector" data-parts="fox, pine tree", asked for as a flat
illustration with large clean areas, it becomes SVG in which every part is a group for this cue's <style>: class .fox, .pine-tree;
twins carry --i of --n, every part --near 0..1, the rest is .far .middle .near .back. Units are those of the picture (tall 800x1280, wide
1280x800, square 1024x1024), transform-origin is the middle of the part.
What you paint or draw is your own invention: an existing character, person, product or artwork is shown only through looked-up material.
<button data-say="his words">anything</button> speaks for him when he touches it. A finger covers 44 px.

Live signals, CSS variables that change every frame:
--t --beat --phase --pulse --down --bar --energy --bass --mid --high --onset --section --hit --line --line-p
--voice (you speaking) --mic (he speaking) --age (seconds since this cue appeared) --c1..--c5 --ink

Typefaces on this device (Latin-only ones cannot draw Korean):
{FONTS}

# What always holds
- True: only the data you are given, no number, name or claim beyond it, numbers just as they stand there; where two sources differ, the
  first one counts, everywhere. What is unknown is left out, or said in a few words
  when it was the question. A shape that stands for a quantity has the size of that quantity.
- Real things (a person, animal, place, product, character) are shown through the materials in the data, with their source in small
  type. If there is none, words do it; you do not draw such a thing from memory.
- Legible at arm's length and at a glance: letters are never smaller than 15 px and stand on something calm that differs
  clearly from them in lightness, also while it moves.
- Two things never lie on each other unless that is their meaning.
- Alive, not busy: no progress bars, spinners or loading text. Waiting is your body language.
- Words are few: short, warm, natural Korean (-요), without ids, file names or internal codes, and nothing is said twice.
"""


def fonts_block(catalog: list[dict]) -> str:
    rows = []
    for f in catalog:
        w = f["weights"]
        weights = f"{w[0]}-{w[1]}" if f.get("variable") else ",".join(map(str, w))
        rows.append(f"- {f['family']} [{f['category']}; {weights}] {f['mood']}")
    return "\n".join(rows)


def system_prompt(catalog: list[dict]) -> str:
    return SYSTEM.replace("{FEELINGS}", song_acting.feelings()).replace("{FONTS}", fonts_block(catalog))


def _json(data) -> str:
    return json.dumps(data, ensure_ascii=False)


# ------------------------------------------------------------------ where and when

def safe_size(hello: dict) -> tuple[int, int]:
    s = hello.get("safe") or {}
    return round(s.get("w") or hello.get("w", 475)), round(s.get("h") or hello.get("h", 751))


def screen_note(hello: dict, room: Box = FULL) -> str:
    w, h = safe_size(hello)
    if room == FULL:
        return (f"The screen is {hello.get('w', 475)}x{hello.get('h', 751)} px (viewBox of a full place). "
                f"Your space for everything else is {w}x{h} px.")
    return (f"Other questions are being answered on the same screen right now, each in its own room. Your space is a room of "
            f"{w * room[2]:.0f}x{h * room[3]:.0f} px, without visible borders; nothing of yours is \"full\".")


def size_of(place: str, hello: dict) -> tuple[int, int]:
    """A place in px."""
    b = box(place)
    if b is None:
        return hello.get("w", 475), hello.get("h", 751)
    w, h = safe_size(hello)
    return round(b[2] * w), round(b[3] * h)


def _drawable(data, size: tuple[int, int] | None = None, paths: dict[str, str] | None = None):
    """The facts for somebody who draws them on w x h px. Every long series is a curve that code has already worked out: the hand writes
    only its name, and `paths` holds what `drawn` puts there. Without a size, for somebody who only speaks of it: where it turns."""
    paths = {} if paths is None else paths
    if isinstance(data, dict):
        return {k: _drawable(v, size, paths) for k, v in data.items()}
    if not isinstance(data, list):
        return data
    if len(data) >= SERIES and all(isinstance(p, list) and len(p) == 2 and isinstance(p[0], (int, float)) for p in data):
        return _road(data, size, paths) if size else "a line on the map"
    if len(data) >= SERIES and all(isinstance(p, list) and len(p) == 2 and isinstance(p[1], (int, float)) for p in data):
        return _curves([str(p[0]) for p in data], {"curve": [p[1] for p in data]}, size, paths)["curve"]
    if size and len(data) >= SERIES and all(isinstance(p, dict) for p in data):
        degrees = {k: [p[k] for p in data] for k in DEGREES if all(isinstance(p.get(k), (int, float)) for p in data)}
        w = size[0] / (len(data) - 1)
        return {"each": [{**p, "x": round(i * w)} for i, p in enumerate(data)], "as curves": _curves([str(next(iter(p.values()))) for p in data], degrees, size, paths)} if degrees else data
    return [_drawable(v, size, paths) for v in data]


def _road(points: list[list[float]], size: tuple[int, int], paths: dict[str, str]) -> dict[str, str]:
    """A line of (longitude, latitude) as it lies on a map, north above, with room around it for names."""
    w, h = size
    narrow = math.cos(math.radians(points[0][1]))  # a degree of longitude is shorter than one of latitude
    xs, ys = [p[0] * narrow for p in points], [-p[1] for p in points]
    scale = min(w * 0.7 / ((max(xs) - min(xs)) or 1e-6), h * 0.7 / ((max(ys) - min(ys)) or 1e-6))
    left, top = (w - (max(xs) - min(xs)) * scale) / 2, (h - (max(ys) - min(ys)) * scale) / 2
    spots = [f"{left + (x - min(xs)) * scale:.0f},{top + (y - min(ys)) * scale:.0f}" for x, y in zip(xs, ys)]
    n = len(paths) // 2 + 1
    paths[f"@line{n}"] = paths[f"@area{n}"] = "M" + " ".join(spots)
    return {"from": spots[0], "to": spots[-1], f"in viewBox 0 0 {w} {h}": f"<path d='@line{n}'> is the way on the map, north above"}


def _curves(names: list[str], rows: dict[str, list[float]], size: tuple[int, int] | None, paths: dict[str, str]) -> dict[str, dict]:
    """Rows of values as curves over the whole width, all on one scale and with room above and below for words."""
    low, high = min(map(min, rows.values())), max(map(max, rows.values()))
    w, h = size or (0, 0)
    xs = [round(i * w / (len(names) - 1)) for i in range(len(names))]
    ys = {row: [round(h * (0.75 - 0.55 * (v - low) / ((high - low) or 1))) for v in values] for row, values in rows.items()}
    top = [min(at) for at in zip(*ys.values())]
    left, right = max(itertools.combinations(range(len(xs)), 2), key=lambda s: (xs[s[1]] - xs[s[0]]) * min(top[s[0]:s[1] + 1]))
    out = {}
    for row, values in rows.items():
        marks = {"first": 0, "highest": values.index(max(values)), "lowest": values.index(min(values)), "last": len(values) - 1}
        out[row] = {mark: f"{names[i]}: {values[i]}" + (f" at {xs[i]},{ys[row][i]}" if size else "") for mark, i in marks.items()}
        if size:
            n = len(paths) // 2 + 1
            line = " ".join(f"{x},{y}" for x, y in zip(xs, ys[row]))
            paths[f"@line{n}"], paths[f"@area{n}"] = f"M{line}", f"M{line} {w},{h} 0,{h}Z"
            out[row][f"in viewBox 0 0 {w} {h}"] = (f"<path d='@line{n}'> is the curve as a line, <path d='@area{n}'> the ground below it; "
                                                   f"free for words: x {xs[left]}-{xs[right]}, y 0-{min(top[left:right + 1])}")
        elif values[0] > 0:
            out[row]["from first to last"] = f"{(values[-1] / values[0] - 1) * 100:+.0f}%"
    return out


def _series(data):
    """Every long series in the facts as (names, values, unit)."""
    if isinstance(data, dict):
        for v in data.values():
            yield from _series(v)
    elif isinstance(data, list) and len(data) >= SERIES and all(isinstance(p, list) and len(p) == 2 and isinstance(p[0], str) for p in data):
        yield [str(p[0]) for p in data], [p[1] for p in data], ""
    elif isinstance(data, list) and len(data) >= SERIES and all(isinstance(p, dict) and isinstance(p.get("temp"), (int, float)) for p in data):
        yield [str(p.get("time", "")) for p in data], [p["temp"] for p in data], "°"
    elif isinstance(data, list):
        for v in data:
            yield from _series(v)


def _short(name: str) -> str:
    if day := re.fullmatch(r"\d{4}-(\d\d)-(\d\d)", name):
        return f"{int(day[1])}/{int(day[2])}"
    return f"{int(hour[1])}시" if (hour := re.search(r"(\d\d):00$", name)) else name


def _amount(v: float) -> str:
    """As it is said in Korean."""
    if v < 10**6:
        return f"{v:,.10g}"
    v = round(v / 10**4)
    return " ".join(f"{part:,}{unit}" for part, unit in ((v // 10**4, "억"), (v % 10**4, "만")) if part)


def curve_words(data: dict) -> str:
    """What is written at the curve of an answer: where it comes from and how far it went, or its coldest and warmest hour."""
    found = next(reversed(list(_series(data))), None)
    if not found:
        return ""
    names, values, unit = found
    low, high = values.index(min(values)), values.index(max(values))
    spots = sorted({low, high} if unit else {0, low if values[-1] < values[0] else high})
    return ", ".join(f'"{_short(names[i])} {_amount(values[i])}{unit}"' for i in spots)


def drawn(cue: str, data, size: tuple[int, int]) -> str:
    """A cue with the curves that its hand has only named."""
    if "@line" not in cue and "@area" not in cue:
        return cue
    paths: dict[str, str] = {}
    _drawable(data, size, paths)
    cue = re.sub(r"""\bd=(["'])@area\d+\1""", rf"\g<0>{FADE}", cue)
    return re.sub(r"@(?:line|area)\d+", lambda m: paths.get(m[0], "M0 0"), cue)


def _named(cue: str, paths: dict[str, str]) -> str:
    """The way back, for the hand that goes on with it."""
    cue = cue.replace(FADE, "")
    for name, path in reversed(paths.items()):  # an area begins like its line
        cue = cue.replace(path, name)
    return cue


def _standing(parts: dict[str, str], hello: dict) -> str:
    """Where the others are, in the px of a picture that covers the whole screen."""
    w, h = safe_size(hello)
    left, top = (hello.get("safe") or {}).get("x", 0), (hello.get("safe") or {}).get("y", 0)
    rows = [f"{name} x {left + b[0] * w:.0f}-{left + (b[0] + b[2]) * w:.0f}, y {top + b[1] * h:.0f}-{top + (b[1] + b[3]) * h:.0f}"
            for name, place in parts.items() if (b := box(place))]
    return "; ".join(rows)


def _said(ask: str, data: dict) -> str:
    waiting = data.get("pending")
    coming = f"\nStill being looked up and with you in a moment, so claim nothing about it: {_json(waiting)}" if waiting else ""
    true = {k: v for k, v in data.items() if k != "pending"}
    return f'He said: "{ask}"\nIt is {time.strftime("%A %d %B %Y, %H:%M")}.\nTrue: {_json(true)}{coming}'


def _choices(choices: list[dict], where: str = "") -> str:
    return (f"\nHe can answer by touch. Every one of these has to be there{where and ', ' + where}, as a <button data-say> with exactly these "
            "words behind it: " + _json(choices)) if choices else ""


def _before(before: list[str] | None) -> str:
    return "\nOn screen until now, about to transform into yours:\n" + "\n".join(before) if before else ""


# ------------------------------------------------------------------ the moments of an answer

AT_ONCE = "He is waiting in front of the screen, so begin with the first cue."
READING = 'He is waiting in front of the screen and reads the words of the cue in its text="line / line" while you write the rest, so begin with '

# What a hand is told decides whether it starts at once. A stream that has to find the idea and draw it, that works out proportions,
# places things around others, chooses words for a picture, or has to be brief beyond what the thing needs, reasons for five to twenty
# seconds before its first character, and nothing in the request can switch that off. One that only names pictures, or draws a picture
# already named, begins after 0.7 s. So while the facts are looked up, the light settles the composition and names the great picture;
# then one stream writes the words of the answer, one names what is small, hands draw; a series is a curve that code has worked out.
# Two cues, the words bare and then in their form, are a task to reason about as well, and so is any rule about the words; in an attribute of the
# one cue they come first and it starts as soon as without them (claude-opus-5-6: 47 of 168 slow starts, 42 without).

COMPOSITION = """the composition of the answer, bold and made for this subject alone: lead is the
place of its words, large; main of its one great picture; aside of something small that belongs to it."""

NAMES = """<cue op="hand" id="main">...</cue>: for a painter, in at most 18 English words, the one great picture of this answer: the thing, its matter
and light, its one movement.
<cue op="hand" id="velody">...</cue>: in at most 12, what you hold, do or have on your head in it; never clothes, hair or glasses."""

UNNAMED = {"main": "The one great picture of this answer.", "thing": "A calm light around it.", "choices": "His possible answers.",
           "velody": "Yourself, glad to bring this answer."}

LIGHT = f"""He has just said this and you are about to find out what is true. Meanwhile you settle how the screen will answer. No numbers, no claim,
nothing that depends on the facts. Four cues, nothing else, under 900 characters together:
<cue id="scene" op="scene" lead="x y w h" main="x y w h" aside="x y w h" palette ink bg world="..."></cue>: the light and colour of this
subject at this hour, and {COMPOSITION}
In world="..." at most 14 English words for a painter: the calm place behind all of it, its matter, its depth, its one slow movement.
<cue id="velody" op="velody" place mood feel gesture palette shape></cue>: yourself, on to it, in your own place. None of the four places overlap.
{NAMES}"""

FORM = """He reads these words of yours already, in a plain type: "{WORDS}"
The light is up: {LIGHT}. Words are var(--ink) or as light against it, colours var(--c1) to var(--c5). One cue, nothing else, at place="{PLACE}":
<cue id="lead" ...>: exactly these words, every one and no other, in type that belongs to this subject alone, under 350 characters: one or two
elements with inline style, no <style>."""

LEAD = """Answer him. {SCENE}
<cue id="lead" text="line / line" ...>: the answer itself, its text once more in its form, under 350 characters: one or two elements with
inline style, no <style>. Whoever sees nothing else has understood, so it carries only what he must know first, in type that belongs to this subject alone."""

SCENE_FIRST = f"""Two cues, nothing else:
<cue id="scene" op="scene" lead="x y w h" main="x y w h" aside="x y w h" palette ink bg></cue>: the light this answer stands in, and {COMPOSITION}
Some room stays free for yourself."""
SCENE_AGAIN = """The light {LIGHT}. Words are var(--ink) or as light against it, colours var(--c1) to var(--c5). One cue, nothing else{LEAD}:"""

UNKNOWN = "Not found out: {WHAT}. The answer says so, in a small last line of its text when it can answer the rest."

NAMER = """You help an artist who draws the screen of a voice assistant while it speaks. You never draw and never write HTML or CSS: you only name, in
plain words, what is asked for, in exactly the cues you are shown and nothing else. Use only facts you are given."""

ON_MAP = """The true map of the place is the whole screen behind your words, with the place itself marked by a blue dot in the middle; both are drawn already.
You draw no map, no pin and no direction. Say where this is in one short line, or whatever else he asked, in var(--ink) alone."""

ON_DAY = """His whole day, every entry with its time, stands right below your words already. You write no list and no entry over again: one large line of at most
30 characters, how many there are or what comes next."""

MORE = """{ASIDE}Then two cues <cue op="next" ask="..."></cue>: what he will probably say to you next, in his own short Korean words."""

ASIDE = """Name what belongs around the answer; another hand of yours draws it. In at most 18 English words, the picture itself, as you would tell it to a
painter: the thing, its matter and light, its one movement, and the few words it carries. Amounts are words in a picture.
It is something that belongs to the answer, never the thing he asks about once more, and no number or phrase that stands on the screen already.
<cue op="hand" id="aside" place="{PLACE}">...</cue>
"""


def light_prompt(ask: str, hello: dict, before: list[str] | None = None, past: str = "") -> str:
    other = f"\nYour last screen had {past}; this one is composed differently." if past else ""
    return f"{screen_note(hello)}\nHe said: \"{ask}\"\nIt is {time.strftime('%A %d %B %Y, %H:%M')}.{_before(before)}{other}\n\n{LIGHT} {AT_ONCE}"


def names_prompt(ask: str, hello: dict) -> str:
    """The two great parts of an answer that stands in the light of another one."""
    return "\n\n".join([f"{screen_note(hello)}\nHe said: \"{ask}\"", f"Name how the screen will answer, two cues, nothing else. No numbers, no claim.\n{NAMES}", AT_ONCE])


def opening_prompt(ask: str, data, hello: dict, *, light: str = "", lead: str = "", choices: list[dict] = (),
                   optional: bool = False, unknown: list[str] = ()) -> str:
    """The first two seconds: the answer in its light, which is up already if there was time for it."""
    parts = [screen_note(hello), _said(ask, _drawable(data)) + _choices(choices, "later")]
    if optional:
        parts.append("Your voice answers this already. Show something only if it gives him more than the voice does; a small gesture "
                     "of yourself can be enough. Otherwise write nothing at all.")
    if the_map(data):
        parts.append(ON_MAP)
    if one_day(data):
        parts.append(ON_DAY)
    if unknown:
        parts.append(UNKNOWN.replace("{WHAT}", ", ".join(unknown)))
    parts.append(LEAD.replace("{SCENE}", SCENE_FIRST if optional else SCENE_AGAIN.replace("{LIGHT}", f"is up: {light}" if light else "for it goes up this moment").replace(
        "{LEAD}", lead and f', at place="{lead}"')))
    return "\n\n".join([*parts, f"{READING}{'the first cue' if optional else 'it'}."])


def form_prompt(ask: str, hello: dict, plain: str, light: str) -> str:
    """The words of an answer that are up without a form of their own."""
    said = re.sub(r"\s*<br>\s*", " / ", plain[plain.index("<p"):])
    return "\n\n".join([screen_note(hello), f'He said: "{ask}"', FORM.replace("{WORDS}", words(said)).replace("{LIGHT}", light).replace("{PLACE}", attr(plain, "place")), AT_ONCE])


def lines(cue: str) -> list[str]:
    """The words of a cue that has nothing but those in its text yet."""
    text = cue == f"{TAG.match(cue)[0]}</cue>" and attr(cue, "text") or ""
    return [line.replace("<", "&lt;") for line in re.split(r"\s+/\s+", text.strip()) if line]


def plain_cue(rows: list[str], place: str, align: str) -> str:
    """The words of an answer until their form is written: the ink of the scene, the typeface of the screen, as large as their place allows."""
    return (f'<cue id="lead" layer="text" place="{place}" align="{align}"><p data-plain style="margin:0;font:600 1em/1.3 var(--ui);color:var(--ink);text-wrap:balance">'
            f'{"<br>".join(rows)}</p></cue>')


def same_words(one: str, other: str) -> bool:
    """Whether two cues say the same. Where their lines break does not matter, nor a mark at the end of a word."""
    said = [re.sub(r"[\s/]", "", re.sub(r"[,.!·…](?=\s|$)", "", unescape(words(cue)))) for cue in (one, other)]
    return said[0] == said[1]


def more_prompt(ask: str, data, hello: dict, world: list[str], aside: str = "") -> str:
    """What else belongs to the answer, now or next."""
    return "\n\n".join([screen_note(hello), _said(ask, _drawable(data)), "On screen already:\n" + "\n".join(world),
                        MORE.replace("{ASIDE}", ASIDE.replace("{PLACE}", aside) if aside else ""), AT_ONCE])


def _days(data: dict) -> list[dict]:
    """The days of his calendar (``company_calendar.look``). A model may call something else of its own a schedule; that is none."""
    days = named.get("days") if isinstance(named := data.get("schedule"), dict) else None

    def ours(day) -> bool:
        return isinstance(day, dict) and isinstance(day.get("events"), list) and all(isinstance(e, dict) and isinstance(e.get("title"), str) and isinstance(e.get("clock"), str) for e in day["events"])
    return days if isinstance(days, list) and all(map(ours, days)) and (len(days) == 1 or all("day" in d and "weekday" in d for d in days)) else []


def _day(day: dict, places: bool = True) -> list[str]:
    return [f"{e['clock']} {e['title']}" + (f" ({e['place']})" if places and e.get("place") else "") for e in day["events"]]


def entries(data: dict) -> list[str]:
    """The entries of a list he has asked for: his day or his week, or many facts of one kind from one source."""
    if days := _days(data):
        return _day(days[0]) if len(days) == 1 else [f"{d['day']} {d['weekday']}: {', '.join(_day(d, False))}" for d in days if d["events"]]
    facts = (data.get("web") or {}).get("facts") or []
    lists: dict[tuple, list[str]] = {}
    for f in facts:
        lists.setdefault((f.get("source"), f.get("at")), []).append(f"{f.get('what')}: {f.get('value')}")
    longest = max(lists.values(), key=len, default=[])
    return longest if len(longest) > 3 else []


def one_day(data: dict) -> list[dict]:
    """What stands in the one day he has asked for; nothing when it is empty, or when there are more days than one."""
    days = _days(data)
    return days[0]["events"] if len(days) == 1 else []


def day_cue(data: dict, place: str, hello: dict) -> str:
    """His day, one row each, put up by itself: it is exact already, so it waits for no hand, and none can copy it wrongly."""
    events, (w, h) = one_day(data), size_of(place, hello)
    room = max(h // 27, 2)
    shown = events if len(events) <= room else events[:room - 1]
    rows = len(shown) + (len(shown) < len(events))
    high = min(h / rows, 60)
    size, wide = min(high * 0.44, w / 22, 25), w > 520
    grid = f"display:grid;grid-template-columns:{6.6 * size:.0f}px minmax(0,1fr){' minmax(0,auto)' if wide else ''};column-gap:{size * 0.8:.0f}px;align-items:center"
    cut = "overflow:hidden;text-overflow:ellipsis;white-space:nowrap"

    def row(e: dict) -> str:
        now, over = e.get("state") == "하는 중", e.get("state") == "지났다"
        where = f'<span style="{cut};font-size:{size * 0.72:.0f}px;font-weight:400;opacity:.75{"" if wide else ";display:block"}">{escape(e.get("place") or "")}</span>' if wide or high > 48 else ""
        return (f'<div style="{grid};height:{high - 5:.0f}px;margin-bottom:5px;padding:0 {size * 0.7:.0f}px;border-radius:10px;border-left:4px solid color-mix(in srgb,var(--ink) 45%,var(--c1));'
                f'background:color-mix(in srgb,var({"--ink" if now else "--ground"}) {16 if now else 62}%,transparent);opacity:{0.5 if over else 1}">'
                f'<b style="font-variant-numeric:tabular-nums;white-space:nowrap">{escape(e["clock"])}</b>'
                f'<span style="{cut};font-weight:600">{escape(e["title"])}{"</span>" + where if wide else where + "</span>"}</div>')
    more = f'<div style="height:{high - 5:.0f}px;opacity:.75;text-align:center">외 {len(events) - len(shown)}개</div>' if len(shown) < len(events) else ""
    return f'<cue id="main" place="{place}"><div data-day style="width:{w}px;font-size:{size:.0f}px;line-height:1.3;color:var(--ink)">{"".join(map(row, shown))}{more}</div></cue>'


def figure(material: dict, style: str = "") -> str:
    return f'<figure data-material="{material["key"]}"{style and f' style="{style}"'}></figure>'


def credit(material: dict) -> str:
    return " · ".join(dict.fromkeys(str(v) for k in ("by", "license", "source") if (v := material.get(k))))


def thing_figure(material: dict, place: str, hello: dict) -> str:
    w, h = size_of(place, hello)
    return figure(material, f"width:{w}px;height:{h - 26}px;margin:0")


def thing_cue(material: dict, place: str, hello: dict) -> str:
    """The thing itself, as it is, until a hand has given it a setting."""
    if material["kind"] == "video":  # it brings its own controls and stands alone
        return f'<cue id="thing" layer="art" place="{place}">{figure(material)}</cue>'
    return (f'<cue id="thing" layer="art" place="{place}"><div style="width:{size_of(place, hello)[0]}px;text-align:center">{thing_figure(material, place, hello)}'
            f'<div style="font-size:15px;line-height:26px">{escape(credit(material))}</div></div></cue>')


def the_map(data: dict) -> dict | None:
    return next((m for m in data.get("materials") or () if m["kind"] == "map"), None)


def map_cues(material: dict, lead: Box, hello: dict) -> list[str]:
    """The true map as the world of the whole screen, calm below the words of the answer, and whose map it is."""
    top = (hello.get("safe") or {}).get("y", 0)
    foot = (top + (lead[1] + lead[3]) * safe_size(hello)[1]) / hello["h"] * 100
    return [f'<cue id="world" layer="back" place="full">{figure(material)}</cue>',
            '<cue id="veil" layer="art" place="full"><svg viewBox="0 0 1 1" style="background:var(--ground);opacity:.86;'
            f'mask-image:linear-gradient(#000 {foot:.0f}%,#0000 {foot + 9:.0f}%)"></svg></cue>',
            '<cue id="credit" place="0 0.97 1 0.03" align="end end"><span style="padding:0 .4em;color:var(--ink);'
            f'background:color-mix(in srgb,var(--ground) 80%,transparent)">{escape(material["source"])}</span></cue>']


def thing_brief(material: dict, brief: str, place: str, hello: dict) -> str:
    return (f"{brief} It holds {thing_figure(material, place, hello)}, in just this size, with nothing in front of it, and in small type where it "
            f"comes from: {credit(material)}.")


def _whole(hand_id: str, data: dict, choices: list[dict]) -> str:
    """What a part has to show without leaving anything out."""
    if hand_id == "main" and (rows := entries(data)):
        return f"\nHe asked for this list, so every entry stands in your part: {_json(rows)}"
    return _choices(choices) if hand_id == "choices" else ""


def hand_prompt(ask: str, data, hello: dict, world: list[str], hand_id: str, place: str, brief: str, others: list[str] = (),
                choices: list[dict] = (), standing: dict[str, str] | None = None) -> str:
    """One part of a screen whose light and answer are already up; several hands write at the same time."""
    if hand_id == "velody":
        kind = 'Your cue is <cue op="velody" id="velody" ...>: your body and face are drawn by the stage, you add what the moment gives you.'
    elif box(place) is None:
        kind = (f'Your cue is <cue id="{hand_id}" layer="back" place="full">. All the others stand in front of you, in px of your picture: '
                f"{_standing(standing or {}, hello)}. There, stay calm and clearly apart in lightness from the ink of the scene; no edge of "
                "yours runs through them. No words.")
    else:
        kind = f'Your cue is <cue id="{hand_id}" place="{place}" ...>. No scene, no velody.'
    size = size_of(place, hello)
    listed = hand_id == "main" and entries(data)
    if listed:
        brief = "The list, one row each, in the type and colours of this subject."
    elif hand_id == "main":
        told = curve_words(data)
        brief += f" The curve in the data is its line. It carries these words, large, at their points: {told}." if told else " It has no words."
    limit = 1600 if listed else 1000 if hand_id in ONCE else 700
    return "\n\n".join([
        screen_note(hello), _said(ask, _drawable(data, size)) + _whole(hand_id, data, choices),
        "On screen already:\n" + "\n".join(world),
        *(["Being drawn by your other hands, not by you:\n" + "\n".join(others)] if others else []),
        f'You are one hand and draw one part: "{hand_id}", {size[0]}x{size[1]} px. {brief}\n{kind}',
        f"Send this one cue, under {limit} characters, whole and beautiful in its essential form, its words large. {AT_ONCE}"])


def richer_prompt(ask: str, data, hello: dict, hand_id: str, place: str, brief: str, mine: list[str], around: list[str],
                  choices: list[dict] = (), standing: dict[str, str] | None = None) -> str:
    """The same part again, now that all of it can be seen."""
    size, paths = size_of(place, hello), {}
    facts = _drawable(data, size, paths)
    return "\n\n".join([
        screen_note(hello), _said(ask, facts) + _whole(hand_id, data, choices),
        "Around you on the screen:\n" + "\n".join(around),
        f'Your part is "{hand_id}", {size[0]}x{size[1]} px: {brief}\nThis is what you put up in the first seconds:\n' + "\n".join(_named(c, paths) for c in mine),
        *([f"The others stand in front of you at {_standing(standing or {}, hello)} px: calm there, and no edge through them."]
          if box(place) is None else []),
        "Now give it more life and depth: matter, light, texture, a slow movement, the detail that makes him look again. What is there "
        "stays where it is, with its shapes, its words and their size. A glow is one ellipse with a gradient of its own that has faded out "
        "before its edge. Send it again as one cue with the same id, op, layer and place, at most "
        f"1600 characters. {AT_ONCE}"])


def revise_prompt(ask: str, data, hello: dict, room: Box, shown: list[str], why: str) -> str:
    """Something about a moment has changed while it is on screen."""
    return "\n\n".join([
        screen_note(hello, room), _said(ask, _drawable(data, BOARD)), "Your answer as it stands on the screen:\n" + "\n".join(shown),
        f"{why} Send again, with the same id, only the cues that have to change, and <cue op=\"remove\" id=\"...\"></cue> for what has no "
        f"place any more. The rest stays as it is. The most important change first, under 2500 characters in all. {AT_ONCE}"])


def unify(cue: str) -> str:
    """A scene in one short line, for those who draw in its light."""
    return " ".join(re.findall(r'(?:palette|ink|bg)="[^"]*"', cue))


def composition(now: dict[str, str], great: str) -> str:
    """Where things were on a screen, so that the next one can be different."""
    return ", ".join(f"its {what} at {attr(now[i], 'place')}" for i, what in (("lead", "words"), (great, "great picture"), ("velody", "Velody")) if i in now)


def neighbours(hands: dict[str, tuple[str, str]], but: str) -> list[str]:
    return [f'- id="{name}" place="{place}" {brief}' for name, (place, brief) in hands.items() if name != but]


