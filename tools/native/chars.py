#!/usr/bin/env python3
"""Writes `backend/native/velody-logic/src/py/chars.rs`: what this Python's `str` methods say of every
character, where Rust's own tables or their Unicode version say something else.
python3 tools/native/chars.py [--check]"""

from __future__ import annotations

import sys
import unicodedata
from pathlib import Path

AT = Path(__file__).resolve().parents[2] / "backend/native/velody-logic/src/py/chars.rs"


def scalars():
    for span in (range(0xD800), range(0xE000, sys.maxunicode + 1)):
        yield from map(chr, span)


def ranges(name: str, about: str, holds) -> str:
    runs: list[list[int]] = []
    for c in scalars():
        if not holds(c):
            continue
        n = ord(c)
        if runs and runs[-1][1] == n - 1:
            runs[-1][1] = n
        else:
            runs.append([n, n])
    return f"/// {about}\n#[rustfmt::skip]\npub(super) const {name}: &[(u32, u32)] = &[\n{lines([f'(0x{a:x}, 0x{b:x})' for a, b in runs])}];\n"


def lines(parts: list[str], most: int = 8) -> str:
    return "".join("    " + ", ".join(parts[i : i + most]) + ",\n" for i in range(0, len(parts), most))


def folded() -> str:
    """`casefold` where it is not `lower`."""
    odd = [(ord(c), c.casefold()) for c in scalars() if c.casefold() != c.lower()]
    parts = [f'(0x{n:x}, "{"".join(f"\\u{{{ord(x):x}}}" for x in s)}")' for n, s in odd]
    return f"/// `casefold` of the characters where it is not `lower`.\n#[rustfmt::skip]\npub(super) const FOLDED: &[(u32, &str)] = &[\n{lines(parts, 6)}];\n"


def ends_word(c: str) -> bool:
    return (c + "Σ").lower().endswith("ς")


def scripts() -> str:
    """The first word of a letter's name; it holds until the next entry, for letters only."""
    runs: list[tuple[int, str]] = []
    for c in filter(str.isalpha, scalars()):
        word = unicodedata.name(c, "").split(" ")[0]
        if not runs or runs[-1][1] != word:
            runs.append((ord(c), word))
    parts = [f'(0x{n:x}, "{word}")' for n, word in runs]
    return f"/// The first word of a letter's name, from here to the next entry. Asked for letters only.\n#[rustfmt::skip]\npub(super) const SCRIPTS: &[(u32, &str)] = &[\n{lines(parts, 6)}];\n"


def kana() -> str:
    """The last word of the names of U+3040 to U+30FF: the sound of the letter."""
    parts = [f'"{unicodedata.name(chr(n), "").rpartition(" ")[2].lower()}"' for n in range(0x3040, 0x3100)]
    return f"/// The last word of the name of each character from U+3040 to U+30FF: the sound of a kana.\n#[rustfmt::skip]\npub(super) const KANA: [&str; {len(parts)}] = [\n{lines(parts, 16)}];\n"


def text() -> str:
    head = (
        f"//! What Python {sys.version_info.major}.{sys.version_info.minor} (Unicode {unicodedata.unidata_version}) says of a character.\n//! Made by `tools/native/chars.py`; not written by hand.\n\n"
    )
    return head + "\n".join(
        [
            ranges("DECIMAL", "`isdecimal`: each run holds the digits 0 to 9, once or several times.", str.isdecimal),
            ranges("DIGIT", "`isdigit`.", str.isdigit),
            ranges("ALPHA", "`isalpha`.", str.isalpha),
            ranges("ALNUM", "`isalnum`.", str.isalnum),
            ranges("PRINTABLE", "`isprintable`.", str.isprintable),
            ranges("CASED", "A letter with a case, for the last sigma of a word.", ends_word),
            ranges("PASSED_OVER", "Not looked at when the last sigma of a word is sought.", lambda c: not ends_word(c) and ("a" + c + "Σ").lower().endswith("ς")),
            ranges("LOWER", "Only characters whose lowercase differs in this Python.", lambda c: c.lower() != c),
            ranges("UPPER", "Only characters whose uppercase differs in this Python.", lambda c: c.upper() != c),
            folded(),
            scripts(),
            kana(),
        ]
    )


if __name__ == "__main__":
    new = text()
    if "--check" in sys.argv:
        raise SystemExit(0 if AT.read_text() == new else f"{AT} is not what this Python makes")
    AT.write_text(new)
