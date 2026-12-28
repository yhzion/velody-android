#!/usr/bin/env python3
"""What `main` has changed in Python since it was ported: `python3 tools/native/drift.py [REVISION, default origin/main]`.

`backend/native/ported.toml` names, for each module, the commit its Rust was made from and the functions that are ported: `functions`
are held by the kept cases of velody-door, `outside` (what asks something of the outside) in a sealed made-up world. A function
counts as changed when its own code, or anything of its module that it uses (another function, a table, a pattern), reads otherwise
now; comments, docstrings and layout do not count. One line for each, exit 1 when there is one: its cases come first, then its Rust.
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


def main() -> int:
    now, bad = (sys.argv[1:] or ["origin/main"])[0], 0
    for module, entry in tomllib.loads((ROOT / "backend/native/ported.toml").read_text()).items():
        file = entry.get("file", f"backend/{module}.py")
        old, new = (parts(source(revision, file)) for revision in (entry["from"], now))
        for name in entry["functions"] + entry.get("outside", []):
            before, after = reached(name, old), reached(name, new)
            if not before:
                print(f"{file}: {name} is not in {entry['from']}")
            elif changed := sorted(part for part in before.keys() | after.keys() if before.get(part) != after.get(part)):
                print(f"{file}: {name}: {', '.join(changed)}")
            else:
                continue
            bad += 1
    print(f"{bad} ported functions differ in {now}")
    return bool(bad)


if __name__ == "__main__":
    sys.exit(main())
