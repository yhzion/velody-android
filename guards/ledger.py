"""The ledger of what has gone wrong in Velody (``incidents/*.toml``), and whether something stands before each of it.

    python3 guards/ledger.py            is it whole: every "Fixed" of the changelog has its entry, and every guard that is named is there
    python3 guards/ledger.py --table    what kinds of failures there were, and what stops them

An entry:

    [[incident]]
    fixed = "1.1.3"                     # the version that repaired it, or the commit where the changelog says nothing
    says = "배경 그림이 다시"              # words of its line in the changelog, enough to find that one line; none when it has none
    cause = "a name was left behind when films were removed; every order to the painter raised a NameError"
    kind = "dead-name"                  # KINDS below
    guards = ["ruff:F821", "test:test_stage_pictures.OrderTest.test_an_order_reaches_the_painter"]
    [incident.replant]                  # the failure, put back: prove.py does so and sees the guards go red
    file = "backend/stage/painter.py"
    old = '{**MODELS, **graph}'
    new = '{**MODELS, **reel, **graph}'

Without a guard an entry says why there is none: ``unguarded = "..."``. At least FLOOR of all must have one. Guards that cannot be proven say why: ``unproven = "..."``. A line under
"Fixed" that tells of no failure says so: ``no_failure = "..."``; it is not counted.

A guard is general when it would have stopped the failure without knowing it: every guard but a test, and the tests in ``test_guard_*.py``."""

from __future__ import annotations

import ast
import re
import sys
import tomllib
from collections import Counter
from functools import cache
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HERE = Path(__file__).resolve().parent
FLOOR = 0.90

KINDS = {
    "dead-name": "a name, a file or an address that is not there any more",
    "silent": "it failed and nobody heard of it, or it told of a success that was none",
    "order": "two things at once: one overtook the other, was lost between them, or came twice",
    "stuck": "a state that is not left again, or something that waits for ever",
    "lost-state": "what was known is gone after a restart, a reconnection or a new page",
    "unbounded": "memory, disk, time or money without an end to it",
    "layout": "on the screen something lies over something else, cannot be pressed, or is not seen",
    "picture": "what is drawn is wrong: its place, its size, its colour or how it moves",
    "slow": "it came too late, or cost frames",
    "outside": "a service, a device or a file from outside was not as it was thought to be",
    "model-words": "what a model wrote was believed, or refused, wrongly",
    "meaning": "his words were taken for something else",
    "consent": "something was done without his leave, or was not done with it",
    "leak": "something private or secret went where it does not belong",
    "sound": "the microphone, the loudspeaker or the way between them",
    "release": "a version, a build or its delivery",
    "flaky": "a test that failed for no fault of the code",
}


def incidents() -> list[dict]:
    found = []
    for file in sorted((HERE / "incidents").glob("*.toml")):
        for nth, one in enumerate(tomllib.loads(file.read_text())["incident"], 1):
            found.append({**one, "at": f"{file.stem}#{nth}"})
    return found


def fixes(changelog: str) -> list[tuple[str, str]]:
    """(version, line) of everything that stands under a "Fixed" of the changelog."""
    version = section = ""
    found = []
    for line in changelog.splitlines():
        if m := re.match(r"## \[(.+?)\]", line):
            version, section = m[1], ""
        elif line.startswith("### "):
            section = line[4:].strip()
        elif section == "Fixed" and re.match(r"\s*- ", line):
            found.append((version, line.strip()[2:]))
    return found


@cache
def _python_tests() -> set[str]:
    """module.Class.test of the backend, by reading and without importing."""
    found = set()
    for file in (ROOT / "backend/tests").glob("test_*.py"):
        for node in ast.parse(file.read_text()).body:
            if isinstance(node, ast.ClassDef):
                found |= {f"{file.stem}.{node.name}.{f.name}" for f in node.body if isinstance(f, ast.FunctionDef | ast.AsyncFunctionDef) and f.name.startswith("test_")}
    return found


@cache
def _kotlin_tests() -> set[str]:
    """Class.test of the app."""
    found = set()
    for file in (ROOT / "app/src/test").rglob("*.kt"):
        text = file.read_text()
        found |= {f"{file.stem}.{a or b}" for a, b in re.findall(r"@Test\b[^{=]*?fun\s+(?:`([^`]+)`|(\w+))\s*\(", text)}
    return found


@cache
def _rules() -> set[str]:
    import rules
    return {r.name for r in rules.RULES}


def exists(guard: str) -> bool:
    """Whether what is named as a guard is there."""
    kind, _, name = guard.partition(":")
    match kind:
        case "test":
            return name in _python_tests()
        case "app":
            return name in _kotlin_tests()
        case "rule":
            return name in _rules()
        case "ruff":
            chosen = tomllib.loads((ROOT / "ruff.toml").read_text())["lint"]["select"]
            return any(name.startswith(one) for one in chosen)
        case "types":
            return bool(re.fullmatch(r"report\w+", name))
        case "script":  # a check of the page's scripts
            return bool(re.fullmatch(r"TS\d+", name))
        case "lint":  # Android's
            return bool(re.fullmatch(r"[A-Z]\w+", name))
        case "check":
            return (HERE / f"{name}.py").is_file()
    return False


def wrong(entries: list[dict], changelog: str) -> list[str]:
    said = []
    lines = fixes(changelog)
    met: Counter = Counter()
    for one in entries:
        at = one["at"]
        if words := one.get("says"):
            here = [n for n, (version, line) in enumerate(lines) if one["fixed"] in (version, "Unreleased") and words in line]  # what was entered before its release has got a version since
            here = [n for n in here if lines[n][1] == words] or here  # one line may hold the whole of another
            if len(here) != 1:
                said.append(f"{at}: {len(here)} lines under Fixed of {one['fixed']} hold {words!r}; it must be one")
            met.update(here)
        if one.get("no_failure"):
            continue
        if one.get("kind") not in KINDS:
            said.append(f"{at}: kind is none of {', '.join(KINDS)}")
        if not one.get("cause"):
            said.append(f"{at}: says no cause")
        if bool(one.get("guards")) == bool(one.get("unguarded")):
            said.append(f"{at}: needs either guards or a reason why there is none (unguarded)")
        if one.get("guards") and bool(one.get("replant")) == bool(one.get("unproven")):
            said.append(f"{at}: needs either a replant, for prove.py, or a reason why it cannot be put back (unproven)")
        said += [f"{at}: there is no guard {g}" for g in one.get("guards", []) if not exists(g)]
    said += [f"CHANGELOG.md [{version}] Fixed: {line[:90]!r} has no entry in guards/incidents. What would have stopped it? See guards/README.md"
             for n, (version, line) in enumerate(lines) if not met[n]]
    entries = [e for e in entries if not e.get("no_failure")]
    if entries and (share := sum(bool(e.get("guards")) for e in entries) / len(entries)) < FLOOR:
        said.append(f"only {share:.0%} of what has gone wrong has a guard; it must be {FLOOR:.0%}")
    return said


def general(guard: str) -> bool:
    return not guard.startswith(("test:", "app:")) or guard.startswith("test:test_guard_")


def table(entries: list[dict]) -> str:
    rows, told = [], sum(bool(e.get("no_failure")) for e in entries)
    entries = [e for e in entries if not e.get("no_failure")]
    for kind, what in KINDS.items():
        of = [e for e in entries if e["kind"] == kind]
        by = Counter(g.partition(":")[0] for e in of for g in {g.partition(":")[0] + ":" for g in e.get("guards", [])})
        rows.append(f"{kind:12} {len(of):4} {sum(bool(e.get('guards')) for e in of):4}  {', '.join(f'{k} {n}' for k, n in by.most_common()):40} {what}")
    has = sum(bool(e.get("guards")) for e in entries)
    count = max(1, len(entries))
    proven, wide = sum(bool(e.get("replant")) for e in entries), sum(any(map(general, e.get("guards", []))) for e in entries)
    return "\n".join(["kind          all  guarded", *rows, f"{'':12} {len(entries):4} {has:4}  {has / count:.1%} guarded; {proven / count:.1%} can be put back (prove.py); {wide / count:.1%} are seen by a general guard;"
                      f" {told} lines tell of no failure"])


if __name__ == "__main__":
    sys.path.insert(0, str(HERE))
    if "--table" in sys.argv:
        print(table(incidents()))
        sys.exit()
    from updates import localized

    found = wrong(incidents(), localized())
    print(*found, sep="\n", end="\n" if found else "")
    sys.exit(bool(found))
