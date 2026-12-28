"""The Rust lint table and forbidden calls, checked without running cargo.

    python3 guards/rust.py

It says which workspace's Cargo.toml differs from guards/rust-lints.toml, which crate
does not inherit the workspace lints, which workspace's clippy.toml differs from
guards/rust-clippy.toml, and which file lifts a lint for more than it needs, and what starts or releases a program of
which a crate holds a part that is not ported (velody_serve::not_yet)."""

from __future__ import annotations

import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LINTS = Path(__file__).with_name("rust-lints.toml")
CLIPPY = Path(__file__).with_name("rust-clippy.toml")
WORKSPACES = [
    ("backend/queue", "backend/queue/Cargo.toml"),
    ("backend/native", "backend/native/Cargo.toml"),
    ("backend/contracts/checker", "backend/contracts/checker/Cargo.toml"),
    ("backend/stage/core", "backend/stage/core/Cargo.toml"),
]
# Files that may lift number/place or value-dispatch lints because they only reckon.
JUSTIFIED = {
    "backend/native/velody-logic/src/lib.rs",
    "backend/native/velody-logic/src/py/",
    "backend/native/velody-logic/src/company_calendar/repeat.rs",
    "backend/native/velody-pil/src/",
    "backend/native/velody-door/src/",
    "backend/stage/core/src/",
}
# The only crate-wide unsafe lift: the WASM C ABI and the page-shared static buffer.
JUSTIFIED_UNSAFE = {"backend/stage/core/src/lib.rs", "backend/native/velody-pil/src/lib.rs"}
ALLOW = re.compile(r"#!?\[\s*allow\s*\((.*?)\)\s*\]", re.DOTALL)
# What is read out of a Python file breaks on the day that file goes. One is: every release raises the version there, and
# a copy would fall behind with the next (`backend/protocol.py`, until it is gone).
READS_PYTHON = {"backend/native/velody-gateway/src/protocol.rs"}
PYTHON = re.compile(r'include_(?:str|bytes)!\s*\(\s*"[^"]*\.py"')
LINT = re.compile(r"(?:[a-z_]+::)+([a-z_]+)")
# A call of velody_serve::not_yet: a part of a server that is declared and not ported.
NOT_YET = re.compile(r'\bnot_yet\(\s*"')
# What starts a program of the native workspace, or builds it into a release.
UNITS = ("deploy/systemd", "tools/systemd")
BUILDERS = ("tools/native/run.sh", "tools/native/build.sh", "deploy/roll.py")


def _lints_of(cargo: Path) -> dict:
    data = tomllib.loads(cargo.read_text())
    return data.get("workspace", {}).get("lints", {})


def _inherits(cargo: Path) -> bool:
    data = tomllib.loads(cargo.read_text())
    return data.get("lints", {}).get("workspace") is True


def _members(cargo: Path) -> list[Path]:
    data = tomllib.loads(cargo.read_text())
    members = data.get("workspace", {}).get("members", [])
    if not members:
        return [cargo]
    return [cargo.parent / member / "Cargo.toml" for member in members]


def _starts(root: Path, name: str) -> list[str]:
    """The units and scripts that start the program of this crate, or release what is built of it."""
    either = f"(?:{re.escape(name)}|{re.escape(name.replace('-', '_'))})"
    # A unit names it wherever it lies; `name.service` is a unit and not the program.
    in_unit = re.compile(rf"(?m)^Exec\w*=.*(?<![\w-]){either}(?![\w.-])")
    # A script: what it runs, installs or lists as released. roll.py's names of services are not programs.
    in_script = re.compile(rf"(?m)^(?![ \t]*#).*(?:run\.sh[ \t]+|target/release/(?:lib)?|backend/native/|\{{RUST\}}){either}(?![\w-])")
    found = [str(file.relative_to(root)) for folder in UNITS for file in sorted((root / folder).glob("*")) if file.is_file() and in_unit.search(file.read_text())]
    return found + [script for script in BUILDERS if (root / script).is_file() and in_script.search((root / script).read_text())]


def unported(root: Path) -> list[str]:
    """What starts or releases a program that holds, itself or in a crate it is built of, a part that is not ported."""
    crates = {manifest.parent.name: manifest for manifest in sorted((root / "backend/native").glob("*/Cargo.toml"))}
    marks = {name: sum(len(NOT_YET.findall(path.read_text())) for path in (manifest.parent / "src").rglob("*.rs")) for name, manifest in crates.items()}
    bad: set[str] = set()
    for name in crates:
        if not (where := _starts(root, name)):
            continue
        built_of, pending = set(), [name]
        while pending:
            if (crate := pending.pop()) in crates and crate not in built_of:
                built_of.add(crate)
                data = tomllib.loads(crates[crate].read_text())
                pending += [Path(one["path"]).name for one in data.get("dependencies", {}).values() if isinstance(one, dict) and "path" in one]
        bad |= {f"backend/native/{crate}: {marks[crate]} parts are not ported (velody_serve::not_yet), and {file} starts or releases {name}" for crate in built_of if marks[crate] for file in where}
    return sorted(bad)


def main() -> int:
    bad: list[str] = []
    canonical = _lints_of(LINTS)
    clippy = CLIPPY.read_text()
    for name, rel in WORKSPACES:
        root = ROOT / name
        cargo = ROOT / rel
        if not cargo.is_file():
            bad.append(f"{rel}: missing")
            continue
        actual = _lints_of(cargo)
        if actual != canonical:
            bad.append(f"{rel}: [workspace.lints] differs from guards/rust-lints.toml")
        for member in _members(cargo):
            if not _inherits(member):
                bad.append(f"{member.relative_to(ROOT)}: does not inherit workspace lints")
        clippy_file = root / "clippy.toml"
        if not clippy_file.is_file():
            bad.append(f"{clippy_file.relative_to(ROOT)}: missing")
        elif clippy_file.read_text() != clippy:
            bad.append(f"{clippy_file.relative_to(ROOT)}: differs from guards/rust-clippy.toml")
        for path in sorted(root.rglob("*.rs")):
            if "/target/" in f"/{path.relative_to(ROOT)}":
                continue
            text = path.read_text()
            relpath = str(path.relative_to(ROOT))
            if PYTHON.search(text) and relpath not in READS_PYTHON:
                bad.append(f"{relpath}: reads a Python file into the program; write what it needs in Rust")
            for match in ALLOW.finditer(text):
                body = match.group(1)
                lints = set(LINT.findall(body))
                for lint in sorted(lints):
                    if lint in {"dead_code", "too_many_arguments", "collapsible_if", "type_complexity", "should_implement_trait"}:
                        continue
                    if lint == "unsafe_code":
                        if relpath not in JUSTIFIED_UNSAFE:
                            bad.append(f"{relpath}: lifts unsafe_code for more than it needs")
                        continue
                    if not any(relpath.startswith(prefix) for prefix in JUSTIFIED):
                        bad.append(f"{relpath}: lifts {lint} for more than it needs")
    bad += unported(ROOT)
    if bad:
        print("\n".join(bad))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
