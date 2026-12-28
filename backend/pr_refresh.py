"""Brings ``main`` into the branch of an open pull request when nothing but the version number, the change log and the ledger of failures collide.

Every change of the app raises the version and writes on top of ``CHANGELOG.md``, so applying one leaves every other open
pull request in conflict. That needs no model: main's files are taken, the branch gets the next version and its own entries
go on top; what it has added to ``guards/incidents`` goes to the end there, under the new version. Anything else that collides is left to the implementer, and nothing is pushed.

    python3 backend/pr_refresh.py BRANCH [BRANCH ...]
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
import tempfile
from datetime import date
from importlib.util import module_from_spec, spec_from_file_location
from pathlib import Path

# Script and package callers must load the coordinator's guard, never one from the PR or the working directory.
ROOT = Path(__file__).resolve().parents[1]
_spec = spec_from_file_location("updates", ROOT / "guards/updates.py")
if _spec is None or _spec.loader is None:
    raise ImportError("Cannot load the coordinator's release note guard")
updates = module_from_spec(_spec)
_spec.loader.exec_module(updates)

LOG = "CHANGELOG.md"
NOTES = "guards/updates.ko.json"
VERSIONED = {"gradle.properties": ("VELODY_VERSION_NAME", "VELODY_VERSION_CODE"), "backend/protocol.py": ("SERVER_VERSION",)}
_HUNK = re.compile(r"^<<<<<<< [^\n]*\n(.*?)^(?:\|\|\|\|\|\|\| [^\n]*\n.*?^)?=======\n(.*?)^>>>>>>> [^\n]*\n", re.M | re.S)
_SECTION = re.compile(r"^(?=## \[)", re.M)
INCIDENTS = "guards/incidents"
_ENTRY = re.compile(r"^(?=\[\[incident\]\]$)", re.M)


class Unfit(Exception):
    """More collides than this can settle."""


def _git(where, *args: str, check: bool = True) -> str:
    done = subprocess.run(["git", "-C", str(where), *args], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=300)
    if check and done.returncode:
        raise Unfit(f"git {args[0]}: {(done.stderr or done.stdout).strip()[-200:]}")
    return done.stdout


def _main_side(text: str, keys: tuple[str, ...]) -> str:
    """``text`` with main's side of every conflict, provided that nothing but version lines stands in them."""

    def take(hunk: re.Match) -> str:
        for line in (hunk[1] + hunk[2]).splitlines():
            if line.strip() and not re.fullmatch(rf'(?:{"|".join(keys)})[ \t]*=[ \t]*(?:"[\d.]+"|[\d.]+)', line):
                raise Unfit(f"more than the version collides: {line.strip()[:80]}")
        return hunk[2]

    resolved = _HUNK.sub(take, text)
    if re.search(r"^(?:<{7}|>{7}|={7})", resolved, re.M):
        raise Unfit("unresolved conflict in a version file")
    return resolved


def _sections(text: str) -> dict[str, str]:
    """Heading to body, of each version of a change log."""
    return {part.split("\n", 1)[0].split(" - ")[0]: part.split("\n", 1)[1] for part in _SECTION.split(text)[1:] if "\n" in part}


def change_log(base: str, ours: str, main: str, version: str, day: str) -> str:
    """main's log with what the branch wrote since ``base`` under ``version`` on top."""
    before, said = _sections(base), set(main.splitlines())
    new: dict[str, list[str]] = {}  # "### Changed" to the entries under it
    for heading, body in _sections(ours).items():
        old = set(before.get(heading, "").splitlines())
        kind = "### Changed"
        for line in body.splitlines():
            if line.startswith("### "):
                kind = line.strip()
            elif line.strip() and line not in old and line not in said:
                new.setdefault(kind, []).append(line)
    if not new:
        return main
    entry = f"## [{version}] - {day}\n\n" + "".join(f"{kind}\n\n" + "\n".join(lines) + "\n\n" for kind, lines in new.items())
    first = re.search(r"^## \[\d", main, re.M)
    at = first.start() if first else len(main)
    return main[:at] + entry + main[at:]


def ledger(base: str, ours: str, main: str, merged: str | None, was: str, version: str) -> str:
    """A file of the ledger with the entries the branch has added under ``version`` instead of ``was``. ``merged``: what git made of it, None when it collides."""
    old, now = ([part.strip() for part in _ENTRY.split(text)] for text in (base, ours))
    added = [part for part in now if part and part not in old and part not in main]
    new = [re.sub(rf'^fixed = "{re.escape(was)}"$', f'fixed = "{version}"', part, flags=re.M) for part in added]
    if merged is None:
        if set(old) - {""} - set(now):
            raise Unfit("older entries of the ledger collide")
        return "\n\n".join(part for part in (main.strip("\n"), *new) if part) + "\n"
    for before, after in zip(added, new, strict=True):
        merged = merged.replace(before, after)
    return merged


def _version(properties: str) -> str:
    names = re.findall(r"^VELODY_VERSION_NAME=(.*)$", properties, re.M)
    if len(names) != 1 or not re.fullmatch(r"\d+\.\d+\.\d+", names[0]):
        raise Unfit("expected one version in gradle.properties")
    return names[0]


def _next(main_properties: str) -> tuple[str, str, int]:
    current = _version(main_properties)
    prefix, patch = current.rsplit(".", 1)
    codes = re.findall(r"^VELODY_VERSION_CODE=(.*)$", main_properties, re.M)
    if len(codes) != 1 or not codes[0].isdecimal():
        raise Unfit("expected one version code on main")
    return current, f"{prefix}.{int(patch) + 1}", int(codes[0]) + 1


def _release(tree: Path, at: str, version: str) -> tuple[str, dict[str, str]]:
    """Check the committed pair before renumbering or combining entries can hide bad input."""
    try:
        log = _git(tree, "show", f"{at}:{LOG}")
        first = re.search(r"^## \[(\d[^\]\n]*)\]", log, re.M)
        if not first or first[1] != version:
            raise Unfit(f"expected {version} first in {LOG}")
        notes, translated = updates.bind(log, _git(tree, "show", f"{at}:{NOTES}"))
        updates.section(log, version)
        updates.section(translated, version)
        return log, notes
    except (ValueError, RecursionError) as why:
        raise Unfit(f"{at}: {LOG} and {NOTES}: {why}") from why


def _check(tree: Path, main: str, head: str) -> None:
    """Having main as a parent is not evidence that this PR still has the next release."""
    _, version, code = _next(_git(tree, "show", f"{main}:gradle.properties"))
    properties = _git(tree, "show", f"{head}:gradle.properties")
    if (
        re.findall(r"^VELODY_VERSION_NAME=(.*)$", properties, re.M) != [version]
        or re.findall(r"^VELODY_VERSION_CODE=(.*)$", properties, re.M) != [str(code)]
        or re.findall(r"^SERVER_VERSION[ \t]*=.*$", _git(tree, "show", f"{head}:backend/protocol.py"), re.M) != [f'SERVER_VERSION = "{version}"']
    ):
        raise Unfit(f"expected {version} (code {code}) in gradle.properties and backend/protocol.py")
    _release(tree, head, version)


def _resolve(tree: Path, branch_head: str, main_head: str, day: str) -> str:
    colliding = set(_git(tree, "diff", "--name-only", "--diff-filter=U").split())
    base = _git(tree, "merge-base", branch_head, main_head).strip()
    ledgers = [name for name in _git(tree, "diff", "--name-only", "--diff-filter=AM", base, branch_head, "--", INCIDENTS).split() if name.endswith(".toml")]
    if other := colliding - {LOG, NOTES, *VERSIONED, *ledgers}:
        raise Unfit("code collides: " + ", ".join(sorted(other)))
    current, version, code = _next(_git(tree, "show", f"{main_head}:gradle.properties"))
    lines = {"VELODY_VERSION_NAME": f"VELODY_VERSION_NAME={version}", "VELODY_VERSION_CODE": f"VELODY_VERSION_CODE={code}", "SERVER_VERSION": f'SERVER_VERSION = "{version}"'}
    for name, keys in VERSIONED.items():
        path = tree / name
        original = path.read_text(encoding="utf-8")
        if name in colliding and not _HUNK.search(original):
            raise Unfit(f"not a version-only conflict: {name}")
        text = _main_side(original, keys)
        for key in keys:
            text = re.sub(rf'^{key}[ \t]*=[ \t]*(?:"[\d.]+"|[\d.]+)$', lines[key], text, flags=re.M)
        path.write_text(text, encoding="utf-8")
    was = _version(_git(tree, "show", f"{branch_head}:gradle.properties"))
    for name in ledgers:
        then, ours, main = (_git(tree, "show", f"{at}:{name}", check=False) for at in (base, branch_head, main_head))
        text = ledger(then, ours, main, None if name in colliding else (tree / name).read_text(encoding="utf-8"), was, version)
        (tree / name).write_text(text, encoding="utf-8")
    base_log, before = _release(tree, base, _version(_git(tree, "show", f"{base}:gradle.properties")))
    branch_log, ours = _release(tree, branch_head, was)
    main_log, main = _release(tree, main_head, current)
    if any(key in main and key not in before for key in ours):
        raise Unfit("the same update was added on both branches")
    log = change_log(base_log, branch_log, main_log, version, day)
    (tree / LOG).write_text(log, encoding="utf-8")
    if NOTES in colliding:
        if any(ours.get(key) != value or main.get(key) != value for key, value in before.items()):
            raise Unfit("Korean update text conflicts")
        (tree / NOTES).write_text(json.dumps(main | ours, ensure_ascii=False, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        _git(tree, "add", NOTES)
    _git(tree, "add", LOG, *VERSIONED, *ledgers)
    return version


def refresh(checkout, branch: str, day: str | None = None, *, expected_head: str | None = None) -> str | None:
    """Merges main into ``branch`` on the remote, in a worktree of its own that is thrown away; returns the commit that is its head now,
    or None when main is in it already. ``Unfit`` on a changed head, stale version or code conflict; nothing is pushed."""

    def tips() -> list[str]:
        _git(checkout, "fetch", "-q", "origin", "main", branch)
        return _git(checkout, "rev-parse", "origin/main", f"origin/{branch}").split()

    main, head = tips()
    if expected_head is not None and head != expected_head:
        raise Unfit("the pull request head changed")
    if _git(checkout, "merge-base", head, main).strip() == main:
        _check(checkout, main, head)
        if tips() != [main, head]:
            raise Unfit("main or the pull request changed during refresh")
        return None
    with tempfile.TemporaryDirectory(prefix="velody-refresh-") as folder:
        tree = Path(folder) / "tree"
        _git(checkout, "worktree", "add", "-q", "--detach", str(tree), head)
        try:
            _git(tree, "-c", "rerere.enabled=false", "merge", "--no-commit", "--no-ff", main, check=False)
            if _git(tree, "rev-parse", "--verify", "MERGE_HEAD").strip() != main:
                raise Unfit("main was not merged")
            version = _resolve(tree, head, main, day or date.today().isoformat())
            _git(tree, "commit", "-q", "-m", f"Merge main: Velody {version}")
            _check(tree, main, "HEAD")
            if tips() != [main, head]:
                raise Unfit("main or the pull request changed during refresh")
            _git(tree, "push", "-q", "origin", f"HEAD:refs/heads/{branch}")
            return _git(tree, "rev-parse", "HEAD").strip()
        finally:
            _git(checkout, "worktree", "remove", "--force", str(tree), check=False)


if __name__ == "__main__":
    failed = False
    for branch in sys.argv[1:]:
        try:
            print(f"{branch}: {refresh(ROOT, branch) or 'has main already'}", flush=True)
        except Unfit as why:
            failed = True
            print(f"{branch}: LEFT, {why}", flush=True)
    sys.exit(failed)
