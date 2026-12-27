"""A thread of the app is named before it starts: one that asks whether it is still the one that is meant ends at once when it is quicker than the assignment, and she neither hears nor
speaks (a795c3e). No test sees that: it takes a few microseconds, now and then."""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
_LATE = re.compile(r"^[ \t]*(?:[\w.]+)[ \t]*=\s*Thread\((?:(?!\n[ \t]*\n).)*?\)\.(?:apply|also)[ \t]*\{[^}\n]*\bstart\(\)", re.M | re.S)


def wrong(text: str, file: str = "") -> list[str]:
    return [f"{file}:{text.count(chr(10), 0, m.start()) + 1}: the thread runs before it stands in its field: Thread(...).also {{ field = it }}.start()" for m in _LATE.finditer(text)]


if __name__ == "__main__":
    found = [w for f in sorted((ROOT / "app/src/main").rglob("*.kt")) for w in wrong(f.read_text(), str(f.relative_to(ROOT)))]
    print(*found, sep="\n", end="\n" if found else "")
    sys.exit(bool(found))
