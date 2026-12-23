"""The letters of a song as bodies: what a hand may write about them, and what stands there when no hand is in time.

A line is one cue, <cue layer="letters" in="..." hold="..." out="...">words</cue>. The page (web/type.js) knows how letters come, stay
and go, holds every number within its limits and keeps the words readable while they are sung; here a cue is only brought into its form,
gets the outlines of its letters, and is written by rule when nobody else has written it."""
from __future__ import annotations

import html
import re
from collections import Counter

import glyphs
from cues import MARK, TAG, attr, with_attr

MATTERS = ("paper", "ink", "neon", "clay", "metal", "water", "chalk", "glass", "print")
# What a matter does by itself when nobody has said how the letters of a song behave: quiet first, then loud.
NATURE = {"paper": ("blow", "jamo", "drop"), "ink": ("brush", "still", "ribbon"), "neon": ("still", "echo", "magnet"), "clay": ("drop", "inflate", "throw"), "metal": ("swing", "magnet", "drop"),
          "water": ("float", "melt", "merge"), "chalk": ("still", "stretch", "drop"), "glass": ("float", "drop", "shatter"), "print": ("push", "stack", "drop")}
CALM = ("float", "still", "brush", "ribbon", "swing", "melt", "echo", "blow")
ACTS = {*CALM, "drop", "stack", "push", "magnet", "throw", "shatter", "merge", "inflate", "jamo", "stretch"}
UPWARDS = {"up": "0,-.25", "none": "0,0", "left": "-.6,.1", "right": ".6,.1"}
# Korean typeface and weight, and its Latin companion, by what somebody has said about the lettering.
FACES = (
    (r"brush|calligra|ink|raw|grunge", ("East Sea Dokdo", 400), ("East Sea Dokdo", 400)),
    (r"hand|script|diary|pencil|marker", ("Nanum Pen Script", 400), ("Nanum Pen Script", 400)),
    (r"round|cute|bubbl|soft|playful|kawaii|puffy", ("Jua", 400), ("Bagel Fat One", 400)),
    (r"futur|digital|tech|pixel|cyber|geometric|sci-?fi", ("Orbit", 400), ("Unbounded", 600)),
    (r"(?<!sans.)(?<!sans)serif|elegan|editorial|classic|literar|romantic|roman\b", ("Noto Serif KR", 600), ("Playfair Display", 700)),
    (r"condens|narrow|tall|poster|bold|heavy|black|impact|block", ("Black Han Sans", 400), ("Anton", 400)),
    (r"neon|sign|retro|80s|synth", ("Do Hyeon", 400), ("Bebas Neue", 400)),
)
USUAL = ("Do Hyeon", 400), ("Bebas Neue", 400)
ANY = (("Noto Sans KR", 700), ("Noto Serif KR", 700))  # they have nearly every letter there is
OWN = re.compile(r"(size|at|turn|as|color|in|hold|out)$")
ALLOWED = re.compile(r"(id|line|place|at|until|font|weight|set|align|path|matter|color|in|hold|out)$")
SAFE = re.compile(r"[\w\s.,:;>=#()+|/-]*$")  # numbers, names and paths: nothing in a cue needs more
SMALL = set("the a an of to in on at and or is are be i you it my me we so but for with 그 이 저 수 것 난 넌 내 네 너 나 더 또 좀 다".split())


def letters_line(sheet: dict | None) -> dict[str, str]:
    """The LETTERS line of a song's sheet, {matter, gravity, acts, why}, as far as it is there."""
    text = (sheet or {}).get("LETTERS", "")
    found = {m[1].lower(): m[2].strip(" ;,") for m in re.finditer(r"(\w+)\s*=\s*(.*?)(?=\s+\w+\s*=|$)", text)}
    if found.get("matter", "").lower() not in MATTERS:
        found.pop("matter", None)
    found["acts"] = " ".join(a for a in re.findall(r"[a-z]+", found.get("acts", "").lower()) if a in ACTS)
    return found


def faces(kind: str) -> tuple[tuple[str, int], tuple[str, int]]:
    """The Korean and the Latin typeface that a description of lettering asks for."""
    return next(((korean, latin) for words, korean, latin in FACES if re.search(words, kind, re.I)), USUAL)


# ------------------------------------------------------------------ what a hand has written

def is_typed(cue: str) -> bool:
    return attr(cue, "layer") == "letters"


def typed(cue: str) -> str:
    """A hand's cue in its form: the words, <b> with what belongs to a word, <br>, and nothing else."""
    head = TAG.match(cue)
    body = re.sub(r"(?is)<(style|script|svg|figure)\b.*?</\1\s*>|</cue\s*>$", "", cue[head.end():])
    out, depth = [], 0
    for part in re.split(f"({MARK.pattern})", body, flags=re.I):
        if not part.startswith("<"):
            out.append(part)
        elif re.match(r"<br\b", part, re.I):
            out.append("<br>")
        elif re.match(r"</b\s*>", part, re.I):
            if depth:
                out.append("</b>")
                depth -= 1
        elif re.match(r"<b[\s>]", part, re.I):
            out.append(f"<b{_attributes(part, OWN)}>")
            depth += 1
    out.append("</b>" * depth)
    return f"<cue layer=\"letters\"{_attributes(head[0], ALLOWED)}>{''.join(out).strip()}</cue>"


def _attributes(tag: str, allowed: re.Pattern) -> str:
    found = re.findall(r"""([\w-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')""", tag)
    kept = {name.lower(): (a or b).strip() for name, a, b in found if allowed.match(name.lower())}
    kept |= {name: " ".join(re.sub(r"\S*[()/|+]\S*", " ", kept[name]).split()) for name in ("in", "hold", "out") if name in kept}
    return "".join(f' {name}="{value}"' for name, value in kept.items() if len(value) < 1700 and SAFE.match(value))


def ready(cue: str) -> tuple[str, dict | None]:
    """A cue as the page can use it, and the message with the shapes of its letters that has to go before it."""
    if not is_typed(cue) or attr(cue, "op") == "remove":
        return cue, None
    cue, shapes = outlines(typed(cue))
    return (cue, {"type": "data", "key": f"glyphs {attr(cue, 'id')}", "value": shapes}) if shapes else (as_text(cue), None)


def outlines(cue: str) -> tuple[str, dict | None]:
    """The cue with a typeface that can draw all of it, and those outlines; None when no typeface can."""
    text = html.unescape(MARK.sub(" ", cue))
    wanted = attr(cue, "font") or ""
    weight = int(re.sub(r"\D", "", attr(cue, "weight") or "") or 600)
    for family, w in ((wanted.split("|")[0], weight), *(ANY[::-1] if "erif" in wanted or "Batang" in wanted or "yeong" in wanted else ANY)):
        if family and (found := glyphs.letters(family, w, text)):
            return with_attr(cue, "font", found["font"]), found
    return cue, None


def as_text(cue: str) -> str:
    """The same words as text, for letters that no typeface of the stage has."""
    head = TAG.match(cue)[0]
    text = MARK.sub(lambda m: m[0] if m[0] == "<br>" else "", cue[len(head):])
    return with_attr(with_attr(f'{head}<p class="v1" style="margin:0">{text}</p></cue>', "layer", "text"), "split", "words")


# ------------------------------------------------------------------ by rule

def key_word(words: list[str], known: Counter) -> int:
    """The word that carries a line: one that comes back in the song but is no small word; else the longest."""
    def weight(k: int) -> float:
        w = re.sub(r"\W", "", words[k].lower())
        return 0 if not w or w in SMALL else min(len(w), 6) + 1.5 * min(known[w] - 1, 3) + 0.4 * k / len(words)
    return max(range(len(words)), key=weight)


def phrases(text: str) -> list[str]:
    """The words of a line. Japanese is written without spaces: there a new one begins where kana are followed by something else. As PHRASE in web/way.js, which
    has to know in how many rows a line can stand."""
    return re.sub(r"(?<=[\u3041-\u309f])(?=[\u30a1-\u30fa\u4e00-\u9fff])", " ", text).split()


def verse(n: int, text: str, sheet: dict | None, loud: float | None, *, act: str | None = None, song: dict[int, str] | None = None) -> str:
    """A line as it stands in the space of its song: in the song's one matter, its key word larger. It is there before it is sung, lights up with the
    voice and stays behind. `act`: what the description of the place
    wants its letters to do, and then they do not stay as they are."""
    law = letters_line(sheet)
    kind = " ".join(filter(None, ((sheet or {}).get("TYPE", ""), (sheet or {}).get("STYLE", ""))))
    matter = law.get("matter") or "paper"
    loud = 0.5 if loud is None else loud
    words = phrases(text)
    known = Counter(re.sub(r"\W", "", w.lower()) for t in dict.fromkeys((song or {n: text}).values()) for w in t.split())
    k = key_word(words, known)
    size = 1.35 if loud < 0.45 else 1.7 if loud < 0.75 else 2.0
    font, weight = faces(kind)[_latin(text)]
    accent = ' color="3"' if matter in ("neon", "clay", "metal", "print") else ""
    aside, deep = [], 0  # what others call in between stands small
    for w in words:
        deep += w.count("(")
        aside.append(deep > 0)
        deep = max(0, deep - w.count(")"))
    k = key_word([w if not a else "" for w, a in zip(words, aside)], known) if not all(aside) else k
    body = " ".join(f'<b size="{size}"{accent}>{html.escape(w)}</b>' if i == k and len(words) > 1 else f'<b size=".5">{html.escape(w)}</b>' if aside[i] and not all(aside) else html.escape(w) for i, w in enumerate(words))
    come = hold = out = ""
    if act:
        come = hold = out = act
        if (g := UPWARDS.get(law.get("gravity", ""))) and act not in ("still", "echo", "brush", "melt"):
            out += f" g:{g}"
    look = f'font="{font}" weight="{weight}" matter="{matter}" set="fill"' + (' color="1"' if matter == "neon" else "")
    return f'<cue layer="letters" {look} in="{come}" hold="{hold}" out="{out}">{body}</cue>'


def title(song: dict, sheet: dict | None) -> str:
    """What is sung, before anybody sings: it stands in the space like a line."""
    said = f"{song.get('title', '')} {song.get('artist', '')}"
    font, weight = faces(" ".join(filter(None, ((sheet or {}).get("TYPE", ""), (sheet or {}).get("STYLE", "")))))[_latin(said)]
    artist = f'<br><b size=".5">{html.escape(song["artist"])}</b>' if song.get("artist") else ""
    return f'<cue layer="letters" font="{font}" weight="{weight}" matter="{letters_line(sheet).get("matter") or "paper"}" set="fill" in="" hold="" out="">{html.escape(song.get("title", ""))}{artist}</cue>'


def below(korean: str) -> str:
    """The Korean of a line: quiet, under it."""
    return f'<cue layer="letters" font="Noto Sans KR" weight="500" set="even" in="" hold="" out="">{html.escape(korean)}</cue>'


def _latin(text: str) -> bool:
    return not re.search(r"[^\x00-\u024f\u2000-\u206f]", text)
