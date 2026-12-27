"""The version stands in three places and is counted in a fourth, and a phone takes an update only when the count has grown (46b700b)."""

from __future__ import annotations

import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def _git(*args: str) -> str:
    done = subprocess.run(["git", *args], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30)
    return done.stdout if done.returncode == 0 else ""


def version_of(properties: str) -> tuple[str, int]:
    return re.findall(r"^VELODY_VERSION_NAME=(\S+)", properties, re.M)[0], int(re.findall(r"^VELODY_VERSION_CODE=(\d+)", properties, re.M)[0])


def _key(name: str) -> tuple[int, ...]:
    return tuple(int(n) for n in re.findall(r"\d+", name)[:3])


def wrong(properties: str, protocol: str, changelog: str, released: dict[str, int]) -> list[str]:
    """``released``: the count of every version that is out."""
    name, code = version_of(properties)
    said = []
    if (server := re.findall(r'^SERVER_VERSION = "(.+?)"', protocol, re.M)) != [name]:
        said.append(f"gradle.properties says {name} and backend/protocol.py {server}")
    versions = re.findall(r"^## \[(\d.*?)\]", changelog, re.M)
    if not versions or versions[0] != name:
        said.append(f"the newest version of CHANGELOG.md is {versions[:1]}, not {name}: he would read the news of another version")
    elif not re.search(rf"^## \[{re.escape(name)}\][^\n]*\n+###.*?\n+\s*- \S", changelog, re.M | re.S):
        said.append(f"CHANGELOG.md says nothing under {name}: the update card would be empty")
    if twice := {v for v in versions if versions.count(v) > 1}:
        said.append(f"CHANGELOG.md has {', '.join(sorted(twice))} twice")
    if name in released:
        if released[name] != code:
            said.append(f"{name} is out with the count {released[name]}, not {code}")
    elif released:
        last = max(released, key=_key)
        if _key(name) <= _key(last):
            said.append(f"{name} is not newer than {last}, which is out")
        if code <= max(released.values()):
            said.append(f"the count {code} is not above {max(released.values())}: a phone that has {last} would not take it")
    return said


def released() -> dict[str, int]:
    found = {}
    for tag in _git("tag", "--list", "v*", "--sort=-v:refname").split()[:5]:
        if properties := _git("show", f"{tag}:gradle.properties"):
            name, code = version_of(properties)
            found[name] = code
    return found


if __name__ == "__main__":
    out = released()
    if not out and os.environ.get("CI"):
        sys.exit("the tags are not here, so nobody knows which versions are out: fetch them first")
    found = wrong(*((ROOT / f).read_text() for f in ("gradle.properties", "backend/protocol.py", "CHANGELOG.md")), out)
    print(*found, sep="\n", end="\n" if found else "")
    sys.exit(bool(found))
