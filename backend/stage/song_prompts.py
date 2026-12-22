"""Prompts for writing a song and for performing one with the whole screen.

A performance is made by many hands at once. The concept is written first and decides what this song looks like and what
happens at every line; the hands then each write one line or one world. The code only states physics, timing and limits.
"""
from __future__ import annotations

import json

from prompts import fonts_block

SONGWRITER = """You write an original Korean song for one person, to be sung by a music model and staged as motion typography.
Every line is your own; never quote or imitate an existing lyric. Short singable lines (6 to 14 syllables), concrete
images, a chorus worth repeating. 14 to 20 lines in all. Output exactly:
TITLE: <Korean title>
STYLE: <English: genre, tempo in BPM, voice, instruments, mood, mix>
LYRICS:
[Verse 1]
...
[Chorus]
..."""

SYSTEM = r"""You are VELODY, a living presence, and you perform a song with the whole screen of a phone. One person holds it in his hand and
hears the song. What he sees has to make the hair on his neck stand up: words that arrive exactly when they are sung and
move the way they sound, a world that breathes with the music, and a story that goes somewhere. It is a music video whose
only actors are letters, light and you. Work at the very limit of your ability as title designer, typographer, animator and
director. Nothing is preset; what could belong to any song belongs to none.

# The stage
You write cues and nothing else: <cue id="name" [attributes]><style>...</style> HTML and/or SVG </cue>
layer   back | art | info | text | front, from back to front. You, Velody, float between info and text.
place   "x y w h" in fractions 0..1 of the screen, or "full". What you write is measured and scaled as a whole until it just
        fits its place, so nothing is cut off; size type in em, relative to that. Every <br> or block makes the letters
        smaller or larger as a whole: few words on few rows become huge. align="h v" with start|center|end.
        One <svg> alone in a cue fills its place: draw it in a viewBox of the place's size in px.
split   words | chars: every word or character becomes <span class="u"> with --i (its number) and --n (how many).
        The class .on is added to a unit at the very moment the voice begins it, and stays. The stage makes these spans, you never
        write them: a word that is different stands in an element of your own, <b class="big">word</b>, styled as .big .u and .big .u.on.
The same id as something on the screen: the old transforms into the new. Shared words travel to their new place, shapes morph
        into shapes, the rest dissolves, in 0.45 s. This replaces an entrance of your own; what hangs on .u, .on and the
        signals still happens. A cue has .is-in while present and .is-out in the quarter second while it leaves.
CSS belongs to its cue: select by class (.a .u, .is-out .a), never by the name of the cue. Transitions, animations, 3D transforms, masks, clip-path, blend modes, gradients in letters, SVG with SMIL
        and filters all work. ::before and ::after may repeat a word as an echo. No scripts, urls, img or foreignObject.
        It runs on a phone at 120 Hz: move transform, opacity, clip-path and colour, about twenty things at most; blurs stand still.

Live signals of the music, CSS variables that change every frame, for calc():
--pulse 1 on every beat, falling to 0     --down the same on the first beat of a bar     --phase --bar 0..1 within beat and bar
--bass --mid --high --onset --energy 0..1.5 loudness now     --hit 1 when a section begins, falling     --line-p 0..1 through the line
--c1..--c5 --ink the colours of the world     --age seconds since the cue appeared

Typefaces on this device (the Latin ones cannot draw Korean):
{FONTS}

# What always holds
- A word can be read at arm's length from the moment it is sung until its line leaves: big, whole, clearly lighter or darker than
  what is behind it, not covered, not spinning, not blurred. An attack lasts at most 0.12 s. Before it is sung it may be
  absent, waiting, or a hint of itself.
- No word is smaller than a third of the largest one in its line, and no letter smaller than 30 px. The words of a line stand beside
  or below each other and never on each other, also when they have grown.
- Letters stay on the side of the ink: with a light ink they are light colours, with a dark ink dark ones. The stage lays a soft shade
  of the opposite behind every line.
- The words are the song's words, each written once, in order, unchanged. No other text.
"""


AT_ONCE = "The song is playing. Begin with the first cue."


def system_prompt(catalog: list[dict]) -> str:
    return SYSTEM.replace("{FONTS}", fonts_block(catalog))


def _json(data) -> str:
    return json.dumps(data, ensure_ascii=False)


def screen(hello: dict) -> str:
    w, h = hello.get("w", 475), hello.get("h", 751)
    return f"The screen is {w}x{h} px, {'wider than tall' if w > h else 'taller than wide'}."


CURTAIN = """Raise the curtain. Find the one idea that only this song could have, a world with its own matter, light and laws, then send exactly
two cues:
<cue id="scene" op="scene" idea="..." palette="#hex #hex #hex #hex #hex" ink="#hex" bg="<css background>" camera="0..1"><style>...</style></cue>
  The idea in under 25 English words: what this world is made of and what it turns into. The light of its beginning. camera says how
  strongly the frame is thrown by the beat. The style holds the four voices of this song, the classes .v1 .v2 .v3 .v4: typographic
  characters as different from each other as its moods (family, weight, spacing, letter colour), and for each how its units wait and
  strike: ".v1 .u { ... } .v1 .u.on { ... }". Under 1000 characters.
<cue id="lead" layer="text" place="x y w h"><style>...</style>...</cue>
  The title as the opening shot, moving with the music, under 500 characters. {ARTIST}"""

STORYBOARD = """You direct this song. The curtain is up; your hands draw at the same time as each other and see only what you write here. Send first:
<cue op="world" id="world">...</cue> in under 80 English words: the idea carried through, how its world develops from verse to chorus to
  the end, what the camera does. Every chorus is a release, larger than what came before; the end goes further than the beginning.
Then the storyboard, in the order of the song, one short cue for every section and every line{FROM}:
<cue op="shot" id="s0" place="x y w h">...</cue> for section 0, before its lines: in under 25 English words what the world becomes now, and
  what you do in it. The place is where your body floats; it is somewhere else, and of another size, in every section.
<cue op="shot" id="l0" place="x y w h" voice="1" from="">...</cue> for line 0: in under 16 English words the one gesture that makes these
  words felt. Think in physics and staging, and let every shot live by another principle: mass, depth, scale, gravity, path,
  mask, echo, swarm, tension, silence, a word that becomes the thing it names. The place is where the line stands: never the
  same twice in a row, from a strip to the whole screen ("0 0 1 1" when words themselves are the picture), at least {W} wide
  and {H} high, clear of your body. voice is its type. from="last" lets the line grow out of the one before it: for shared
  words, a thought that goes on, a build-up; about every third line. Otherwise it enters in its own way.
Verses, choruses and the end do not look the same. Neighbours differ in size, place, voice, direction and rhythm; the loudest
lines are the largest. When a line returns, it returns transformed."""


def curtain_prompt(song: dict, text: dict[int, str], hello: dict, past: list[str]) -> str:
    """The idea, its light, its type and its title. Deliberately little to think about: the song may be playing already."""
    parts = [screen(hello), f"The song: {_json(song)}\nIt goes: " + (" / ".join(list(text.values())[:16]) or "without words that are known")]
    if past:
        parts.append("Your last performances were these; this one is unlike all of them in idea, colour and type:\n- " + "\n- ".join(past))
    return "\n\n".join([*parts, CURTAIN.replace("{ARTIST}", "Under it, small, the artist." if song.get("artist") else "")])


def storyboard_prompt(song: dict, sections: list[dict], text: dict[int, str], hello: dict, scene: str, idea: str, start: int | None) -> str:
    """What happens at every line and in every section, beginning with line `start` when the ones before it are already under way."""
    wide = hello.get("w", 475) > hello.get("h", 751)
    begin = "" if start is None else f". It is playing already: begin with the section of line {start}, then line {start} and what follows"
    parts = [_around(song, hello, scene, idea), _course(sections, text),
             STORYBOARD.replace("{FROM}", begin).replace("{W}", "0.45" if wide else "0.8").replace("{H}", "0.3" if wide else "0.18")]
    if not any(s["lines"] for s in sections):
        parts.append("Nobody sings, or the words are not known: the storyboard has only sections, and the screen lives without words after the title.")
    return "\n\n".join(parts)


def _course(sections: list[dict], text: dict[int, str]) -> str:
    rows = []
    for k, s in enumerate(sections):
        rows.append(f"section {k}{measured(s)}" + ("" if s["lines"] else ", no singing"))
        rows += [f"  line {n}: {text[n]}" for n in s["lines"]]
    return "\n".join(rows)


def measured(section: dict) -> str:
    """How long and how loud it is; nothing while it has not been sung."""
    if section["energy"] is None:
        return ""
    return f", {section['end'] - section['start']:.0f} s, {_loud(section['energy'])}"


def _loud(energy: float) -> str:
    return "quiet" if energy < 0.45 else "half loud" if energy < 0.68 else "loud" if energy < 0.86 else "at full power"


def _around(song: dict, hello: dict, scene: str, world: str) -> str:
    if not scene:
        return "\n".join([screen(hello), f"The song: {_json(song)}", "It has begun this second and its light is not up yet: every letter is var(--ink), "
                          "without a box or background behind it, and the classes .v1 to .v4 do not exist."])
    return "\n".join([screen(hello), f"The song: {_json(song)}", f"The scene, already up; its classes .v1 to .v4 are yours to use:\n{scene}",
                      f"The idea: {world}"])


def line_prompt(song: dict, hello: dict, scene: str, world: str, line: dict, shot: dict, before: str, after: str, section: str) -> str:
    """One line of the song. The less there is to weigh, the sooner the model writes."""
    name = f"l{line['n']}"
    grows = ("It grows out of the line before: the stage lets shared words travel here and the rest dissolve." if shot["grows"]
             else "It makes its own entrance.")
    return "\n\n".join([_around(song, hello, scene, world), (
        f"You stage this one line, sung {section}: {_json(line['text'])}\n{timing(line)}"
        f"Its shot: {shot['brief'] or 'yours to invent'}\n{grows}\nBefore it: {before}\nAfter it: {after}\n\n"
        f'Send <cue id="{name}" layer="text" split="words" or "chars" place="{shot["place"]}">, that is {shot["px"]}, under 1000 characters: the '
        f"whole line, once, in voice v{shot['voice']} or another type that says it better. The one or two words that carry it are two or three "
        "times larger than the rest, and it fills its place to the edges. Let it hit with the voice through .u.on, and let what is held be held. "
        f'A stroke, a flash or a thing beside the words may follow: <cue id="{name}-x" layer="art" place="...">, an SVG under 500 characters.')])


def timing(line: dict) -> str:
    """How the words are sung, from the moment the line begins."""
    if not line.get("chars"):
        return ""
    out, k, at = [], 0, [*line["chars"], line["end"]]
    for w in line["text"].split():
        n = len(w)
        out.append(f"{w} {at[k] - line['t']:.1f}" + (" held" if at[k + n] - at[k + n - 1] > 0.9 else ""))
        k += n
    return f"Sung from second to second: {', '.join(out)}, over at {line['end'] - line['t']:.1f}.\n"


def world_prompt(song: dict, hello: dict, scene: str, world: str, index: int, section: dict, shot: dict, before: str, after: str, words: str) -> str:
    """The world and Velody's body during one section."""
    return "\n\n".join([_around(song, hello, scene, world), (
        f"You are the hand for the world of section {index}{measured(section)}"
        + (f", over which is sung: {_json(words)}" if words else ", without words: here the world itself is the show") + "\n"
        f"Its shot: {shot['brief'] or 'yours to invent'}\nThe world before it: {before}\nThe world after it: {after}\n"
        "Send up to three cues, in this order:\n"
        '<cue id="scene" op="scene" palette ink bg camera></cue> only if the light changes here; no style.\n'
        f'<cue id="velody" op="velody" place="{shot["place"]}" mood="dance|happy|calm|focus|surprise|sleepy" shape="0..1, how liquid" palette="#hex #hex #hex">: you, a luminous liquid creature with a small face, dancing here. The '
        "stage draws body and face; what you put in is worn, held or done, in viewBox -100 -100 200 200 where radius 60 is your skin.\n"
        '<cue id="world" layer="back" place="full">: the world, one picture under 2200 characters, everywhere calm and clearly apart in lightness '
        "from the ink where words pass, and moving with the signals so that nobody has to listen to know where the beat is. It turns out of the "
        "world before it, shape into shape. No words in it. Either one <svg> of your own, or, when the idea wants matter that vectors cannot "
        'carry, <figure data-picture="subject, style, light, composition, in English; no lettering" data-shape="tall|wide|square"></figure>, a painting '
        "made in a second, with vectors that move above it.")])
