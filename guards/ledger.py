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
The Rust half of an entry stands beside the Python half, in ``[incident.rust]``:
``guards`` and ``replant`` as above, for the ported code. While both stand both are
asked; when the Python file goes, the Rust half carries the entry. Rust guards are
``clippy:<lint>`` and ``rustc:<lint or E-number>`` (the lint denied by the replanted crate's
workspace, the number a well-formed ``E`` code), ``cargo:<crate>::<test path>``
(``keep::tests::a_name`` in the library, ``running_jobs::a_name`` in ``tests/``),
and ``check:rust`` (``guards/rust.py``). A Rust entry counts toward the floor on
its own once there are ten of them.

A guard is general when it would have stopped the failure without knowing it: lint rules and checks, and tests in ``test_guard_*.py`` or a Rust file or module named ``guard_*``.

"""

from __future__ import annotations

import ast
import re
import sys
import tomllib
from bisect import bisect_left
from collections import Counter
from dataclasses import dataclass
from functools import cache
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HERE = Path(__file__).resolve().parent
FLOOR = 0.90
RUST_HISTORY = frozenset(f"faults-{group}-{i:02}" for group, count in (("queue", 91), ("rest", 35)) for i in range(1, count + 1))
RUST_REQUIRED = 114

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


def rust_history() -> list[dict]:
    return tomllib.loads((HERE / "rust-faults.toml").read_text())["fault"]


def _backend_product_file(file: Path) -> bool:
    if not file.parts or file.parts[0] != "backend" or ".." in file.parts or "tests" in file.parts[1:-1]:
        return False
    path = ROOT / file
    return path.is_file() and path.resolve() == path


def history_errors(history: list[dict], entries: list[dict]) -> list[str]:
    """The original cohort is fixed even when a component or its check is retired."""
    errors = []
    kinds: dict[str, str] = {}
    for fault in history:
        key = fault.get("id")
        if not isinstance(key, str) or key not in RUST_HISTORY or key in kinds:
            errors.append(f"duplicate or unexpected historical ID: {key}")
            continue
        kinds[key] = fault.get("kind", "")
        if (
            fault.get("kind") not in KINDS
            or fault.get("family") not in {"clippy", "rule", "general-test", "targeted-test"}
            or not all(isinstance(fault.get(field), str) and fault[field].strip() for field in ("title", "invariant"))
        ):
            errors.append(f"{key}: missing title, failure kind, check family or invariant")
    errors.extend(f"missing historical ID: {key}" for key in sorted(RUST_HISTORY - kinds.keys()))
    linked = set()
    recipes: list[tuple[str, frozenset[str], Edits]] = []
    for entry in entries:
        key = entry.get("id")
        if key is None:
            if entry["at"].startswith("rust") and is_rust(entry):
                errors.append(f"{entry['at']}: missing Rust incident ID")
            continue
        if key in linked:
            errors.append(f"{entry['at']}: duplicate incident ID {key}")
        linked.add(key)
        if key in RUST_HISTORY:
            if not is_rust(entry) or entry.get("no_failure"):
                errors.append(f"{entry['at']}: {key} must identify a Rust failure")
            if key in kinds and entry.get("kind") != kinds[key]:
                errors.append(f"{entry['at']}: {key} kind must be {kinds[key]!r} as in rust-faults.toml")
            moved = other_half(entry, ROOT)
            for items, guards in ((rust_replants(entry), frozenset(rust_guards(entry))), (moved["replant"], frozenset(moved["guards"]))):
                errors.extend(
                    f"{entry['at']}: {key} replant must name an existing file under backend/ outside tests/: {item['file']}" for item in items if not _backend_product_file(Path(item["file"]))
                )
                if not items:
                    continue
                edits = _edits(items)
                for other, other_guards, seen in recipes:
                    if key == other:
                        continue  # already reported as a duplicate ID
                    if edits.changes == seen.changes or (edits.result and edits.result == seen.result):
                        errors.append(f"{key} and {other} have the same normalized replant")
                    elif guards & other_guards and (edits.changes < seen.changes or seen.changes < edits.changes):
                        larger, smaller = (key, other) if edits.changes > seen.changes else (other, key)
                        errors.append(f"{larger} contains the complete replant of {smaller} with the same guard")
                    elif guards & other_guards and (edits.places == seen.places or edits.quoted == seen.quoted):
                        errors.append(f"{key} and {other} change the same place under the same guard")
                recipes.append((key, guards, edits))
        elif is_rust(entry) and not re.fullmatch(r"rust-later-[a-z0-9-]+", key):
            errors.append(f"{entry['at']}: unknown Rust incident ID {key}")
    return errors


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


def rust_guard(guard: str) -> bool:
    return guard.startswith(("clippy:", "rustc:", "cargo:")) or guard == "check:rust"


def rust_guards(one: dict) -> list[str]:
    return [*(g for g in one.get("guards", []) if rust_guard(g)), *one.get("rust", {}).get("guards", [])]


def replants(half: dict) -> list[dict]:
    found = half.get("replant") or []
    return found if isinstance(found, list) else [found]


def rust_replants(one: dict) -> list[dict]:
    if "rust" not in one and rust_guards(one) and all(map(rust_guard, one.get("guards", []))):
        return replants(one)
    return replants(one.get("rust", {}))


def is_rust(one: dict) -> bool:
    return "rust" in one or bool(rust_guards(one))


def other_half(one: dict, root: Path) -> dict:
    guards = [g for g in one.get("guards", []) if not rust_guard(g)]
    items = [] if "rust" not in one and is_rust(one) and not guards else replants(one)
    if is_rust(one) and items and not any((root / r["file"]).is_file() for r in items):
        return {**one, "guards": [], "replant": []}  # the port took its place
    return {**one, "guards": guards, "replant": items}


@dataclass(frozen=True)
class Crate:
    directory: Path
    workspace: Path
    manifest: dict
    lints: dict

    def denied(self, tool: str) -> set[str]:
        return {name for name, level in self.lints.get(tool, {}).items() if (level.get("level") if isinstance(level, dict) else level) in ("deny", "forbid")}


@cache
def crates(root: Path) -> dict[str, Crate]:
    manifests = {}
    for folder, children, files in (root / "backend").walk():
        children[:] = [d for d in children if d != "target" and not d.startswith(".")]
        if "Cargo.toml" in files:
            manifests[folder] = tomllib.loads((folder / "Cargo.toml").read_text())
    found = {}
    for folder, manifest in manifests.items():
        package = manifest.get("package", {})
        if not (name := package.get("name")):
            continue
        if "workspace" in package:
            workspace = (folder / package["workspace"]).resolve()
        else:
            workspace = next((parent for parent in (folder, *folder.parents) if "workspace" in manifests.get(parent, {})), folder)
            if folder != workspace and any(folder in workspace.glob(pattern) for pattern in manifests[workspace]["workspace"].get("exclude", [])):
                workspace = folder
        lints = manifest.get("lints", {})
        if lints.get("workspace") is True:
            lints = manifests[workspace]["workspace"].get("lints", {})
        found[name] = Crate(folder, workspace, manifest, lints)
    return found


def replant_crates(root: Path, items: list[dict]) -> dict[str, Crate]:
    files = [(root / r["file"]).resolve() for r in items]
    found = {}
    for file in files:
        packages = crates(root)
        owners = {name: c for name, c in packages.items() if file.is_relative_to(c.directory)}
        if owners:
            name = max(owners, key=lambda n: len(owners[n].directory.parts))
            found[name] = owners[name]
        if file.name == "Cargo.toml" or not owners:
            found.update((name, c) for name, c in packages.items() if file.parent == c.workspace)
    return found


# Skip Rust literals and comments before looking at braces or attributes. Lifetimes are not char literals.
_TOKEN = re.compile(
    r'(?P<comment>//[^\n]*|/\*)|(?P<raw>(?:br|cr|r)(?P<hashes>\#*)")|'
    r'"(?:\\.|[^"\\])*"|\'(?:\\(?:u\{[0-9a-fA-F_]+\}|x[0-9a-fA-F]{2}|.)|[^\'\\\n])\'|'
    r"(?:r\#)?[^\W\d]\w*|::|[^\s]",
    re.S,
)
_BLOCK_COMMENT = re.compile(r"/\*|\*/")


def _tokens(text: str) -> list[str]:
    return [word for _, word in _spans(text)]


def _spans(text: str, rust: bool = True) -> list[tuple[int, str]]:
    """The words of a source and where they begin, without spaces; those of Rust also without comments."""
    if not rust:
        return [(match.start(), match[0]) for match in re.finditer(r"\w+|[^\w\s]", text)]
    found: list[tuple[int, str]] = []
    i = 0
    while match := _TOKEN.search(text, i):
        word, i = match[0], match.end()
        if word == "/*":
            depth = 1
            while depth and (end := _BLOCK_COMMENT.search(text, i)):
                depth += 1 if end[0] == "/*" else -1
                i = end.end()
            if depth:
                break
        elif match["comment"]:
            continue
        elif match["raw"] is not None:
            close = '"' + match["hashes"]
            end = text.find(close, i)
            if end < 0:
                break
            i = end + len(close)
            found.append((match.start(), text[match.start() : i]))
        else:
            found.append((match.start(), word))
    return found


@dataclass(frozen=True)
class Edits:
    changes: frozenset[tuple]  # (file, place, words out, words in): however much of what stays the same is quoted around it
    places: frozenset[tuple]  # (file, place, words out)
    quoted: frozenset[tuple]  # (file, the old text as it is written down)
    result: frozenset[tuple]  # (file, digest of all its words afterwards): the same fault in one piece or in several


def _edits(items: list[dict]) -> Edits:
    files: dict[str, tuple[str, list[int], list[str]]] = {}
    edits: set[tuple] = set()
    quoted: set[tuple] = set()
    parts: dict[str, list[tuple[int, int, list[str]]]] = {}
    for item in items:
        file = item["file"]
        rust = file.endswith(".rs")
        gone, come = ([word for _, word in _spans(item[side], rust)] for side in ("old", "new"))
        if file not in files:
            path = ROOT / file
            text = path.read_text(encoding="utf-8") if path.is_file() else ""
            spans = _spans(text, rust)
            files[file] = text, [at for at, _ in spans], [word for _, word in spans]
        text, starts, words = files[file]
        quoted.add((file, tuple(gone)))
        if text.count(item["old"]) != 1:  # `stale` tells of it
            edits.add((file, -1, tuple(gone), tuple(come)))
            continue
        at = text.index(item["old"])
        first, last = bisect_left(starts, at), bisect_left(starts, at + len(item["old"]))
        parts.setdefault(file, []).append((first, last, come))
        after = words[:first] + come + words[last:]
        while first < min(len(words), len(after)) and words[first] == after[first]:
            first += 1
        same = 0
        while same < min(len(words), len(after)) - first and words[-1 - same] == after[-1 - same]:
            same += 1
        edits.add((file, first, tuple(words[first : len(words) - same]), tuple(after[first : len(after) - same])))
    results = set()
    for file, spliced in parts.items():
        words = list(files[file][2])
        for first, last, come in sorted(spliced, key=lambda part: part[:2], reverse=True):
            words[first:last] = come
        results.add((file, hash(tuple(words))))
    return Edits(frozenset(edits), frozenset(edit[:3] for edit in edits), frozenset(quoted), frozenset(results))


@dataclass(frozen=True)
class RustTest:
    kind: str  # Cargo target: lib, bin or test
    target: str
    exact: str  # libtest name (without the integration target prefix)
    general: bool


def _module_tests(file: Path, modules: Path, prefix: tuple[str, ...], seen: frozenset[Path] = frozenset()):
    """Walk module declarations from a Cargo target, not loose .rs files."""
    if not file.is_file() or file.resolve() in seen:
        return
    seen = seen | {file.resolve()}
    words = _tokens(file.read_text())
    ends, stack = {}, []
    for i, word in enumerate(words):
        if word in ("(", "[", "{"):
            stack.append(i)
        elif word in (")", "]", "}") and stack:
            ends[stack.pop()] = i

    def walk(start: int, stop: int, folder: Path, path: tuple[str, ...]):
        i, attrs = start, []
        while i < stop:
            word = words[i]
            if word == "#" and words[i + 1 : i + 2] == ["["] and i + 1 in ends:
                end = ends[i + 1]
                attrs.append(words[i + 2 : end])
                i = end + 1
                continue
            if word in ("mod", "fn") and i + 2 < stop:
                name, after = words[i + 1].removeprefix("r#"), words[i + 2]
                if word == "fn" and any(a == ["test"] or (a[:3] == ["tokio", "::", "test"] and (len(a) == 3 or a[3] == "(")) for a in attrs):
                    yield (*path, name), any(part.startswith("guard_") for part in (*path, file.stem))
                if word == "mod" and after in (";", "{"):
                    override = next((a[2].strip('"') for a in attrs if a[:2] == ["path", "="] and len(a) == 3), None)
                    if after == "{" and i + 2 in ends:
                        end = ends[i + 2]
                        yield from walk(i + 3, end, folder / (override or name), (*path, name))
                        i = end
                    elif after == ";":
                        base = file.parent if path == prefix else folder
                        child = base / override if override else folder / f"{name}.rs"
                        if not override and not child.is_file():
                            child = folder / name / "mod.rs"
                        yield from _module_tests(child, child.parent if override or child.name == "mod.rs" else folder / name, (*path, name), seen)
                attrs = []
            elif word in (";", "{"):
                attrs = []
            i = ends.get(i, i) + 1

    yield from walk(0, len(words), modules, prefix)


@cache
def rust_tests(root: Path, crate_name: str) -> dict[str, list[RustTest]]:
    if (crate := crates(root).get(crate_name)) is None:
        return {}
    folder, manifest = crate.directory, crate.manifest
    package = manifest["package"]
    lib = manifest.get("lib", {})
    targets = [("lib", lib.get("name", crate_name.replace("-", "_")), folder / lib.get("path", "src/lib.rs"))] if lib.get("test", True) and lib.get("harness", True) else []
    for kind, auto, directory in (("bin", "autobins", "src/bin"), ("test", "autotests", "tests")):
        explicit = manifest.get(kind, [])
        candidates = {}
        if package.get(auto, True):
            candidates.update((p.stem, p) for p in (folder / directory).glob("*.rs"))
            candidates.update((p.parent.name, p) for p in (folder / directory).glob("*/main.rs"))
            if kind == "bin" and (folder / "src/main.rs").is_file():
                candidates[crate_name] = folder / "src/main.rs"
        for target in explicit:
            name = target["name"]
            if not target.get("test", True) or not target.get("harness", True):
                candidates.pop(name, None)
            elif "path" in target:
                candidates[name] = folder / target["path"]
        targets.extend((kind, name, path) for name, path in candidates.items())
    found: dict[str, list[RustTest]] = {}
    for kind, target, file in targets:
        for parts, general_test in _module_tests(file, file.parent, ()):
            exact = "::".join(parts)
            name = f"{target}::{exact}" if kind == "test" else exact
            test = RustTest(kind, target, exact, general_test or target.startswith("guard_"))
            if test not in found.setdefault(name, []):
                found[name].append(test)
    return found


def exists(guard: str, one: dict | None = None, root: Path | None = None) -> bool:
    """Whether what is named as a guard is there."""
    root = root or ROOT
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
            return (root / "guards" / f"{name}.py").is_file()
        case "clippy" | "rustc":
            if kind == "rustc" and re.fullmatch(r"E\d{4}", name):
                return True  # an error number is proven by rustc, not enabled in a lint table
            items = rust_replants(one) if one is not None else []
            scope = replant_crates(root, items) if items else crates(root)
            return any(name in c.denied("rust" if kind == "rustc" else kind) for c in scope.values())
        case "cargo":
            crate, _, rest = name.partition("::")
            return bool(rest) and len(rust_tests(root, crate).get(rest, [])) == 1
    return False


def coverage(one: dict) -> tuple[list[str], list[str]]:
    other, rust = other_half(one, ROOT)["guards"], rust_guards(one)
    return [g for g in other if exists(g)], [g for g in rust if rust_guard(g) and exists(g, one)]


def _rust_guard_errors(one: dict, guards: list[str]) -> list[str]:
    half = one.get("rust", one)
    if any(half.get(reason) or one.get(reason) for reason in ("unproven", "unguarded")):
        return []
    at = one["at"]
    errors = []
    if len(guards) > 1 and any(g.startswith(("clippy:", "rustc:")) for g in guards):
        errors.append(f"{at}: a compiler error or lint must be the only Rust guard; the build stops there")
    marker = half.get("marker")
    if any(g.startswith("cargo:") or g == "check:rust" for g in guards) and not (isinstance(marker, str) and marker.strip()):
        errors.append(f"{at}: cargo: and check:rust guards need a non-empty marker")
    return errors


def stale(entries: list[dict]) -> list[str]:
    """Replants whose old text no longer stands exactly once in its file: seen here at once, and not after the long proof."""
    texts: dict[str, str] = {}
    errors = []
    for one in entries:
        for item in [*other_half(one, ROOT)["replant"], *rust_replants(one)] if one.get("replant") or one.get("rust") else []:
            path = ROOT / item["file"]
            text = texts.setdefault(item["file"], path.read_text(encoding="utf-8") if path.is_file() else "")
            if (times := text.count(item["old"])) != 1:
                errors.append(f"{one['at']}: the old text of its replant stands {times} times in {item['file']}, not once: {item['old'].strip().splitlines()[0][:80]}")
    return errors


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
        other = other_half(one, ROOT)
        old, rust = other["guards"], rust_guards(one)
        said.extend(_rust_guard_errors(one, rust))
        if not (old or rust or one.get("unguarded") or one.get("rust", {}).get("unguarded")):
            said.append(f"{at}: needs either guards or a reason why there is none (unguarded)")
        for guards, items, unproven, label in ((old, replants(other), one.get("unproven"), ""), (rust, rust_replants(one), one.get("rust", {}).get("unproven") or one.get("unproven"), "Rust ")):
            if guards and not (items or unproven):
                said.append(f"{at}: needs either a {label}replant, for prove.py, or a reason why it cannot be put back (unproven)")
        said += [f"{at}: there is no guard {g}" for g in old if not exists(g)]
        said += [f"{at}: there is no Rust guard {g}" for g in rust if not rust_guard(g) or not exists(g, one)]
    said += [
        f"CHANGELOG.md [{version}] Fixed: {line[:90]!r} has no entry in guards/incidents. What would have stopped it? See guards/README.md" for n, (version, line) in enumerate(lines) if not met[n]
    ]
    entries = [e for e in entries if not e.get("no_failure")]
    counted = [(e, *coverage(e)) for e in entries]
    if entries and (share := sum(bool(old or rust) for _, old, rust in counted) / len(entries)) < FLOOR:
        said.append(f"only {share:.0%} of what has gone wrong has a guard; it must be {FLOOR:.0%}")
    # Where the rule that broke has moved to Python, and the Rust half says so, the guard stands there.
    rust = [guards or (old if e.get("rust", {}).get("unguarded") else []) for e, old, guards in counted if is_rust(e)]
    if len(rust) >= 10 and (share := sum(map(bool, rust)) / len(rust)) < FLOOR:
        said.append(f"only {share:.0%} of the Rust failures have a guard where their rule lives; it must be {FLOOR:.0%}")
    return said


def general(guard: str) -> bool:
    if guard.startswith("cargo:"):
        crate, _, name = guard.removeprefix("cargo:").partition("::")
        return any(test.general for test in rust_tests(ROOT, crate).get(name, []))
    if guard.startswith("rustc:"):
        return not re.fullmatch(r"E\d{4}", guard.removeprefix("rustc:"))
    return not guard.startswith(("test:", "app:")) or guard.startswith("test:test_guard_")


def table(entries: list[dict]) -> str:
    rows, told = [], sum(bool(e.get("no_failure")) for e in entries)
    counted = [(e, *coverage(e)) for e in entries if not e.get("no_failure")]
    for kind, what in KINDS.items():
        of = [(e, old, rust) for e, old, rust in counted if e["kind"] == kind]
        by = Counter(k for _, old, rust in of for k in {g.partition(":")[0] for g in old + rust})
        rows.append(
            f"{kind:12} {len(of):4} {sum(bool(old or rust) for _, old, rust in of):4}"
            f" {sum(is_rust(e) for e, _, _ in of):4} {sum(bool(rust) for _, _, rust in of):4}"
            f"  {', '.join(f'{k} {n}' for k, n in sorted(by.items())):40} {what}"
        )
    has = sum(bool(old or rust) for _, old, rust in counted)
    count = max(1, len(counted))
    proven = sum(bool(replants(other_half(e, ROOT)) or rust_replants(e)) for e, _, _ in counted)
    wide = sum(any(map(general, old + rust)) for _, old, rust in counted)
    rust = [guards for e, _, guards in counted if is_rust(e)]
    rust_wide = sum(any(map(general, guards)) for guards in rust)
    return "\n".join(
        [
            "kind          all  guarded rust rust-guarded",
            *rows,
            f"{'':12} {len(counted):4} {has:4} {len(rust):4} {sum(map(bool, rust)):4}  {has / count:.1%} guarded;"
            f" {proven / count:.1%} have replay recipes; {wide / count:.1%} name a general guard;"
            f" {rust_wide} of {len(rust)} Rust failures name a general Rust guard; {told} lines tell of no failure",
            f"Rust history: {sum(bool(guards) and e.get('id') in RUST_HISTORY for e, _, guards in counted)} of {len(RUST_HISTORY)} have a registered Rust guard."
            f" Availability is not detection. prove.py --judge says how many of them are stopped; {RUST_REQUIRED} must be.",
        ]
    )


RUST_MOVED = "in Python"  # the fault was found in Rust; the rule it broke lives in Python now and is proven there
RUST_CATEGORIES = ("compiler", "lint", "shared", "general-test", "targeted-test", RUST_MOVED, "unproven")
RUST_GENERAL = frozenset({"lint", "shared", "general-test"})


def rust_category(guard: str) -> str:
    """Classify a Rust guard, not the failure that happened to reach it."""
    if guard.startswith("rustc:") and not general(guard):
        return "compiler"
    if guard.startswith(("rustc:", "clippy:")):
        return "lint"
    if guard == "check:rust":
        return "shared"
    return "general-test" if general(guard) else "targeted-test"


def rust_proof_table(counts: dict[str, int], gaps: list[str]) -> str:
    total = len(RUST_HISTORY)
    caught = total - len(gaps)
    moved = counts.get(RUST_MOVED, 0)
    general_only = sum(counts.get(category, 0) for category in RUST_GENERAL)
    return "\n".join(
        [
            f"Rust proof: {caught} of {total} historical failures caught ({RUST_REQUIRED} required): {caught - moved} in Rust, {moved} where the rule lives in Python now",
            f"General Rust checks alone: {general_only} of {total} (excluding compiler E-numbers and targeted tests)",
            "",
            f"{'Category':<15} IDs",
            *(f"{category:<15} {counts.get(category, 0):3}" for category in RUST_CATEGORIES),
            "",
            "Unproven historical IDs:",
            *(gaps or ["none"]),
        ]
    )


if __name__ == "__main__":
    sys.path.insert(0, str(HERE))
    entries = incidents()
    found = history_errors(rust_history(), entries) + stale(entries)
    if "--table" in sys.argv:
        if not found:
            print(table(entries))
    else:
        from updates import localized

        found.extend(wrong(entries, localized()))
    print(*found, sep="\n", end="\n" if found else "")
    sys.exit(bool(found))
