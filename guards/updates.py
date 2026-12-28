"""Use the English changelog's structure for both GitHub and the Korean update card."""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def _unique(pairs: list[tuple[str, str]]) -> dict[str, str]:
    notes = dict(pairs)
    if len(notes) != len(pairs):
        raise ValueError("duplicate translation key in updates.ko.json")
    return notes


def bind(changelog: str, translations: str) -> tuple[dict[str, str], str]:
    """Return the checked translations and the Korean log built from those same entries."""
    notes = json.loads(translations, object_pairs_hook=_unique)
    if not isinstance(notes, dict):
        raise ValueError("expected an object in updates.ko.json")
    selected = False
    used = set()
    rows = []
    for line in changelog.splitlines():
        if line.startswith("## ["):
            selected = True
        if selected and line.strip() and not line.startswith(("## [", "### ")):
            key = line.lstrip().removeprefix("- ").strip()
            if not key or key in used:
                raise ValueError(f"empty or duplicate update in CHANGELOG.md: {key[:80]}")
            prefix = line[: line.index(key)]
            text = notes.get(key)
            if not isinstance(text, str) or not re.search("[가-힣]", text) or text != text.strip() or len(text.splitlines()) != 1 or re.search(r"[\x00\ud800-\udfff]", text):
                raise ValueError(f"missing or invalid Korean update: {key[:80]}")
            used.add(key)
            line = prefix + text
        rows.append(line)
    if extra := notes.keys() - used:
        raise ValueError(f"unused Korean update: {min(extra)[:80]}")
    return notes, "\n".join(rows) + "\n"


def korean(changelog: str, translations: str) -> str:
    return bind(changelog, translations)[1]


def localized() -> str:
    return korean((ROOT / "CHANGELOG.md").read_text(), Path(__file__).with_name("updates.ko.json").read_text())


def section(log: str, version: str) -> str:
    parts = re.findall(rf"^## \[{re.escape(version)}\][^\n]*(?:\n|\Z)(.*?)(?=^## \[|\Z)", log, re.M | re.S)
    if len(parts) != 1 or not re.search(r"^\s*- \S", parts[0], re.M):
        raise ValueError(f"expected exactly one nonempty release for {version}")
    return parts[0].strip()


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[2] not in ("en", "ko"):
        sys.exit("usage: updates.py VERSION en|ko")
    print(section(localized() if sys.argv[2] == "ko" else (ROOT / "CHANGELOG.md").read_text(), sys.argv[1]))
