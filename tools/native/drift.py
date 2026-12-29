#!/usr/bin/env python3
"""Where the Python has gone on since it was ported: `python3 tools/native/drift.py [REVISION, default origin/main]`.

`backend/native/ported.toml` names, for each module, the commit its Rust was made from and the functions that are ported: `functions`
are held by the kept cases of velody-door, `outside` (what asks something of the outside) in a sealed made-up world. `served.toml` beside
it names in the same way what is held by played courses of the servers. A function
counts as changed when its own code, or anything of its module that it uses (another function, a table, a pattern), reads otherwise
now; comments, docstrings and layout do not count. Looked at are the commit it was ported from against this branch, and what
REVISION has that this branch does not. One line for each, exit 1 when there is one: its cases come first, then its Rust.
"""
import ast
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def source(revision: str, file: str) -> str:
    done = subprocess.run(["git", "show", f"{revision}:{file}"], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30)
    return done.stdout if not done.returncode else ""


def told(node: ast.AST) -> str:
    """The code without its docstrings."""
    for one in ast.walk(node):
        body = getattr(one, "body", None)
        if isinstance(one, ast.FunctionDef | ast.AsyncFunctionDef | ast.ClassDef) and body and isinstance(body[0], ast.Expr) and isinstance(body[0].value, ast.Constant):
            one.body = body[1:] or [ast.Pass()]
    return ast.dump(node)


def parts(text: str) -> dict[str, tuple[str, set[str]]]:
    """Name (``Class.method`` too) -> its code and the names it uses."""
    found: dict[str, tuple[str, set[str]]] = {}

    def keep(name: str, node: ast.AST) -> None:
        used = {n.id for n in ast.walk(node) if isinstance(n, ast.Name)} | {n.attr for n in ast.walk(node) if isinstance(n, ast.Attribute) and isinstance(n.value, ast.Name) and n.value.id == "self"}
        code, before = told(node), found.get(name, ("", set()))
        found[name] = (before[0] + code, before[1] | used)

    for node in ast.parse(text).body:
        if isinstance(node, ast.FunctionDef | ast.AsyncFunctionDef):
            keep(node.name, node)
        elif isinstance(node, ast.ClassDef):
            for inner in node.body:
                if isinstance(inner, ast.FunctionDef | ast.AsyncFunctionDef):
                    keep(f"{node.name}.{inner.name}", inner)
            keep(node.name, ast.ClassDef(node.name, node.bases, node.keywords, [n for n in node.body if not isinstance(n, ast.FunctionDef | ast.AsyncFunctionDef)] or [ast.Pass()], node.decorator_list, []))
        else:
            for name in {n.id for n in ast.walk(node) if isinstance(n, ast.Name) and isinstance(n.ctx, ast.Store)}:
                keep(name, node)
    return found


def reached(name: str, among: dict[str, tuple[str, set[str]]]) -> dict[str, str]:
    """The code of ``name`` and of everything of the module that it uses."""
    own, seen, ahead = name.rpartition(".")[0], {}, [name]
    while ahead:
        one = ahead.pop()
        if one in seen or one not in among:
            continue
        seen[one], used = among[one]
        ahead += [n for word in used for n in (word, f"{own}.{word}") if n in among]
    return seen


def git(*args: str) -> str:
    return subprocess.run(["git", *args], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30, check=True).stdout.strip()


def retirement(file: str, anchor: str) -> str:
    """The last version before deletion must still be the one compared to Rust, even if the old function names did not change."""

    if git("ls-tree", "HEAD", "--", file):
        return "retired file is still in HEAD"
    removed = git("log", "-1", "--full-history", "--format=%H", "--no-renames", "--diff-filter=D", "HEAD", "--", file)
    if not removed:
        return "no deletion in history"
    if git("rev-parse", "--verify", f"{anchor}:{file}") != git("rev-parse", "--verify", f"{removed}^:{file}"):
        return f"the file changed before removal after {anchor}"
    return ""


def removed_functions(file: str, anchors: dict[str, str], names: list[str], current: dict, original: dict) -> list[str]:
    """For each retired function find the last change that removed it, even if other parts of the file have since changed."""
    errors = []
    pending = set(anchors)
    for name in sorted(anchors):
        if name not in names:
            errors.append(f"{name}: no such ported function")
        elif name in current:
            errors.append(f"{name}: retired function is still present")
        else:
            continue
        pending.remove(name)
    if not pending:
        return errors
    for change in git("log", "--full-history", "--no-merges", "--topo-order", "--format=%H", "--no-renames", "HEAD", "--", file).splitlines():
        parents = git("rev-list", "-1", "--parents", change).split()[1:]
        if not parents:
            continue
        parent = parents[0]
        previous, after = parts(source(parent, file)), parts(source(change, file))
        for name in sorted(pending.intersection(previous) - after.keys()):
            if parent != anchors[name]:
                errors.append(f"{name}: removal parent differs from {anchors[name]}")
            elif reached(name, previous) != reached(name, original):
                errors.append(f"{name}: changed before removal")
            pending.remove(name)
        if not pending:
            break
    return errors + [f"{name}: no removal in history" for name in sorted(pending)]


def main() -> int:
    now, bad = (sys.argv[1:] or ["origin/main"])[0], 0
    base = subprocess.run(["git", "merge-base", now, "HEAD"], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=30, check=True).stdout.strip()
    ported, served = (tomllib.loads((ROOT / "backend/native" / name).read_text()) for name in ("ported.toml", "served.toml"))
    held = [(entry.get("file", f"backend/{module}.py"), entry) for module, entry in ported.items()] + list(served.items())
    for file, entry in held:
        here = entry.get("retired", "HEAD")
        if "retired" in entry and (reason := retirement(file, here)):
            print(f"{file}: {reason}")
            bad += 1
        steps = [[parts(source(revision, file)) for revision in step] for step in ((entry["from"], here), (base, now))]
        names = entry["functions"] + entry.get("outside", [])
        retired = entry.get("retired_functions", {})
        if retired and "retired" not in entry and not git("ls-tree", "HEAD", "--", file):
            print(f"{file}: partial retirement requires a live module")
            bad += 1
        for reason in removed_functions(file, retired, names, steps[0][1], steps[0][0]):
            print(f"{file}: {reason}")
            bad += 1
        for name in names:
            if not reached(name, steps[0][0]):
                print(f"{file}: {name} is not in {entry['from']}")
                bad += 1
                continue
            for where, (old, new) in zip(("here", now), steps, strict=True):
                if where == "here" and name in retired:
                    continue  # compared at its removal parent above; upstream still counts
                before, after = reached(name, old), reached(name, new)
                if changed := sorted(part for part in before.keys() | after.keys() if before.get(part) != after.get(part)):
                    print(f"{file}: {name}, {where}: {', '.join(changed)}")
                    bad += 1
    print(f"{bad} changes of ported functions")
    return bool(bad)


if __name__ == "__main__":
    sys.exit(main())
