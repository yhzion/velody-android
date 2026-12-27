"""Load the Rust module built from the sources beside this file; as a script, print the source ID."""

import hashlib
import importlib.util
import os
import shutil
import sys
import tomllib
from pathlib import Path
from types import ModuleType
from typing import Any, Protocol, cast

HERE = Path(__file__).resolve().parent


def id_of(folder: Path) -> str:
    """Hash paths and contents of workspace manifests and crate sources, without following symlinks."""
    workspace = folder / "Cargo.toml"
    files = [workspace, folder / "Cargo.lock", folder / "rust-toolchain.toml"]
    members = []
    if not workspace.is_symlink() and workspace.is_file():
        members = tomllib.loads(workspace.read_text(encoding="utf-8"))["workspace"]["members"]
    for member in members:
        crate = folder / member
        if any(parent.is_symlink() or parent.name == "target" for parent in (crate, *crate.parents) if parent != folder and parent.is_relative_to(folder)):
            continue
        files.append(crate / "Cargo.toml")
        src = crate / "src"
        if not src.is_symlink():
            for directory, children, names in src.walk(follow_symlinks=False):
                children[:] = [child for child in children if child != "target"]
                files.extend(directory / name for name in names if name.endswith(".rs"))

    digest = hashlib.sha256()
    for path in sorted(files, key=lambda path: os.fsencode(path.relative_to(folder))):
        if not path.is_symlink() and path.is_file():
            digest.update(os.fsencode(path.relative_to(folder)))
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
    print(_load(Path(sys.argv[1])).SOURCE_ID if len(sys.argv) > 1 else id_of(HERE / "native"))
else:
    ID = id_of(HERE / "native")
    AT = HERE / ".native" / ID[:16] / "velody_native.abi3.so"
    _native = _load(AT)
    SOURCE_ID: str = _native.SOURCE_ID
    if SOURCE_ID != ID:
        raise ImportError(f"{AT} was built from other sources: remove it and run tools/native/build.sh")
    memory = cast(_Memory, _native.memory)
