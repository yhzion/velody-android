"""Load the Rust module built from the sources beside this file; as a script, print the source ID."""

import hashlib
import importlib.util
import os
import re
import shutil
import sys
import tomllib
from pathlib import Path
from types import ModuleType
from typing import Any, Protocol, cast

HERE = Path(__file__).resolve().parent
EMBEDS = re.compile(rb'\binclude_(?:str|bytes)!\(\s*"([^"]+)"')


def path_crates(crate: Path) -> set[Path]:
    """The package and its transitive local build inputs, excluding dev dependencies."""
    seen: set[Path] = set()
    pending = [crate]
    while pending:
        at = pending.pop()
        if at in seen:
            continue
        seen.add(at)
        manifest = at / "Cargo.toml"
        if not manifest.is_file() or any(p.is_symlink() for p in (manifest, *manifest.parents) if not crate.is_relative_to(p)):
            continue
        data = tomllib.loads(manifest.read_text(encoding="utf-8"))
        for table in (data, *data.get("target", {}).values()):
            for kind in ("dependencies", "build-dependencies"):
                pending.extend(Path(os.path.normpath(at / value["path"])) for value in table.get(kind, {}).values() if isinstance(value, dict) and "path" in value)
    return seen


def id_of(folder: Path) -> str:
    """Hash paths and contents of workspace manifests, crate sources and the files they embed, without following symlinks."""
    workspace = folder / "Cargo.toml"
    files = [workspace, folder / "Cargo.lock", folder / "rust-toolchain.toml"]
    crates: set[Path] = set()
    if not workspace.is_symlink() and workspace.is_file():
        data = tomllib.loads(workspace.read_text(encoding="utf-8"))
        if "package" in data:
            crates = path_crates(folder)
        else:
            crates = {folder / member for member in data["workspace"]["members"]}
    for crate in crates:
        if any(parent.is_symlink() or parent.name == "target" for parent in (crate, *crate.parents) if not folder.is_relative_to(parent)):
            continue
        files.append(crate / "Cargo.toml")
        src = crate / "src"
        if not src.is_symlink():
            for directory, children, names in src.walk(follow_symlinks=False):
                children[:] = [child for child in children if child != "target"]
                files.extend(directory / name for name in names if name.endswith(".rs"))

    digest = hashlib.sha256()
    sources = {path for path in files if not path.is_symlink() and path.is_file()}
    for source in [path for path in sources if path.suffix == ".rs"]:
        embedded = (Path(os.path.normpath(source.parent / os.fsdecode(name))) for name in EMBEDS.findall(source.read_bytes()))
        sources.update(path for path in embedded if not path.is_symlink() and path.is_file())
    for path in sorted(sources, key=lambda path: os.fsencode(os.path.relpath(path, folder))):
        if path.is_relative_to(folder):
            digest.update(os.fsencode(path.relative_to(folder)))
        else:
            digest.update(os.fsencode(os.path.relpath(path, folder)))
        digest.update(b"\0")
        digest.update(path.read_bytes())
        digest.update(b"\0")
    return digest.hexdigest()


class _Memory(Protocol):
    def is_secret(self, text: Any) -> bool: ...


def _load(at: Path) -> ModuleType:
    spec = importlib.util.spec_from_file_location("_velody_native", at)
    if not at.is_file() or spec is None or spec.loader is None:
        if shutil.which("cargo") is None:
            raise ImportError("Install Rust with rustup (https://rustup.rs/) and put cargo on PATH, then run tools/native/build.sh.")
        raise ImportError(f"the Rust module of these sources is not built: {at}; build it with tools/native/build.sh")
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


if __name__ == "__main__":
    if sys.argv[1:] == ["--queue"]:
        print(id_of(HERE / "queue"))
    else:
        print(_load(Path(sys.argv[1])).SOURCE_ID if len(sys.argv) > 1 else id_of(HERE / "native"))
else:
    ID = id_of(HERE / "native")
    AT = HERE / ".native" / ID[:16] / "velody_native.abi3.so"
    _native = _load(AT)
    SOURCE_ID: str = _native.SOURCE_ID
    if SOURCE_ID != ID:
        raise ImportError(f"{AT} was built from other sources: remove it and run tools/native/build.sh")
    memory = cast(_Memory, _native.memory)
