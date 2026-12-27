"""The services as they are installed: a unit that stands in two places is the same in both, what it starts is there, and what fails is started again."""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def wrong(root: Path) -> list[str]:
    said, seen = [], {}
    for file in sorted([*root.glob("deploy/systemd/*"), *root.glob("tools/systemd/*")]):
        text, at = file.read_text(), str(file.relative_to(root))
        if (first := seen.setdefault(file.name, (at, text)))[1] != text:
            said.append(f"{at} is not the same as {first[0]}: which one runs depends on who installed it last")
        for name in re.findall(r"velody-android/([\w./-]+\.(?:py|sh|mjs|js))", text):
            if not (root / name).is_file():
                said.append(f"{at} starts {name}, which is not there")
        if file.suffix == ".timer" and not (file.with_suffix(".service")).is_file():
            said.append(f"{at} has no service")
        if file.suffix == ".service" and "Type=oneshot" not in text and not re.search(r"^Restart=(always|on-failure)", text, re.M):
            said.append(f"{at} is not started again when it falls")
    return said


if __name__ == "__main__":
    found = wrong(ROOT)
    print(*found, sep="\n", end="\n" if found else "")
    sys.exit(bool(found))
