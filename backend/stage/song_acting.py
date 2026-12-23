"""What whoever stages a song has to know to dress Velody and let her act: the names of her wardrobe and feelings, and how a costume is found.
The names are read from the page's own files, so that a prompt never offers what the page does not have."""
from __future__ import annotations

import functools
import re

import models
from common import WEB

INSIDE = {"fringe", "bun", "bob", "scrunchie", "hood"}  # parts of a hairdo or of the hoodie, never asked for by themselves

COSTUME = """Her costume is an idea about this song, not decoration. Say the title aloud and ask what else goes by that name: a garment, a brand, a thing one
wears or holds, a job, a person. If there is such a second meaning, she wears it: that is the joke a fan smiles at, and it is on her in the first
seconds. Otherwise take it from the genre and its street, the words, the video, the artist. It is one whole outfit, hair, clothes and one
accessory with character, and holds to the last line; it changes only where the story turns. What a line names that can be worn, held or done,
she has on that very word; a metaphor stays a metaphor where the thing itself would be silly."""


def _ways(body: str) -> list[str]:
    """The names in front of the values of an object, one level deep."""
    depth, out, quote = 0, [], ""
    for token in re.finditer(r"\\.|['\"`{}\[\]()]|\b([a-z][a-z0-9]*):(?=\s*[\[{'\"`a-z])", body):
        t = token[0]
        if quote:
            quote = "" if t == quote else quote
        elif t in "'\"`":
            quote = t
        elif t in "{[(":
            depth += 1
        elif t in "}])":
            depth -= 1
            if not depth:
                break
        elif token[1] and depth == 1:
            out.append(token[1])
    return out


def _object(text: str, name: str) -> str:
    return text.split(f"export const {name} = {{", 1)[1].split("\n};", 1)[0]


NAMESAKES = """For each word or phrase in a song title: which garment, accessory, brand of clothing, object, food, job or character is also called that? At most
25 English words in all, the wearable ones first; "none" if there is none."""


def namesakes(title: str, artist: str, model: str = models.FALLBACKS[0]) -> str:
    """The other things that go by the title of a song, for her costume; "" when there are none. Asked by itself, a quick model knows them in half a
    second; in the middle of a long task it does not think of them. Blocking."""
    said = models.complete(model, NAMESAKES, f'"{title}" by {artist}', 120).strip().replace("\n", " ")
    kept = [part.strip() for part in re.split(r"(?<=[.;])\s+", said) if not re.search(r"\bnone\b|—\s*none", part, re.I)]
    return " ".join(kept)[:240]


@functools.cache
def names() -> str:
    """Everything she can wear or hold, one line: `cap:front|side|back beanie:pompom|long scarf ...`; the first way is the usual one."""
    text = (WEB / "wardrobe.js").read_text()
    necklaces = _ways("{" + text.split("const NECKLACES = {", 1)[1])
    out = []
    for kind, key in (("HAIR", "ways"), ("PIECES", "art")):
        for name, body in re.findall(r"^  ([a-z][a-z0-9]*): (\{.*?)(?=^  [a-z][a-z0-9]*: \{|\Z)", _object(text, kind), re.M | re.S):
            if kind == "PIECES" and name in INSIDE:
                continue
            m = re.search(rf"\b{key}: (?=[{{N])", body)
            ways = [] if not m else necklaces if body[m.end()] == "N" else _ways(body[m.end():])
            out.append(name + (":" + "|".join(ways) if ways else ""))
    return " ".join(out)


@functools.cache
def feelings() -> str:
    text = (WEB / "face.js").read_text()
    return " ".join(re.findall(r"^  ([a-z]+): \{ at:", _object(text, "EMOTIONS"), re.M))
