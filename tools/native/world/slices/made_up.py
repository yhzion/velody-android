"""What the cases of O4 and O5 do to the made-up world between two calls, as ``velody-world-door/src/made_up.rs`` does it for the
Rust: a file of HOME is changed, the clock moves on, the token file is looked at, and the logs are searched for what may not stand
there."""

import contextlib
import json
import logging
import os
import struct
import time
from pathlib import Path

lines = []  # every line the product has logged, and every word it has answered


class _Heard(logging.Handler):
    def emit(self, record):
        lines.append(record.getMessage())


def reset():
    # The sandbox of the judge shuts every new file to others; the machine's own mask does not, so that a file the product
    # should have shut and did not is seen.
    os.umask(0o022)
    lines.clear()
    root = logging.getLogger()
    root.handlers = [_Heard()]
    root.setLevel(logging.DEBUG)


def _kept():
    folder = Path.home() / ".config" / "velody"
    path = folder / "microsoft-token.json"

    def mode(name):
        try:
            return (folder / name).stat().st_mode & 0o777
        except OSError:
            return None

    found = {"mode": mode("microsoft-token.json"), "lock": mode("microsoft.lock"), "files": sorted(os.listdir(folder)) if folder.is_dir() else []}
    try:
        token = json.loads(path.read_text())
    except (OSError, ValueError):
        return found
    if not isinstance(token, dict):
        return found
    now = time.time()
    for key in ("until", "looked"):
        if isinstance(token.get(key), (int, float)) and not isinstance(token.get(key), bool):
            token[key] = f"{round((token[key] - now) / 60)} min"
    with contextlib.suppress(PermissionError):  # a case may have shut the file against writing
        path.write_text(json.dumps(dict(sorted(token.items())), ensure_ascii=False, separators=(",", ":")))
    return found


def _jump(seconds):
    face = os.environ["VELODY_WORLD_CLOCK"]
    with open(face, "r+b") as out:
        wall, steady = struct.unpack("qq", out.read(16))
        out.seek(0)
        out.write(struct.pack("qq", wall + int(seconds * 1e9), steady + int(seconds * 1e9)))


def call(name, args):
    """(True, what it gives) for the calls every slice of this kind has."""
    home = Path.home()
    if name == "chmod":
        os.chmod(home / args[0], int(args[1], 8))
        return True, None
    if name == "write":
        (home / args[0]).write_text(args[1])
        return True, None
    if name == "jump":
        _jump(args[0])
        return True, None
    if name == "kept":
        return True, _kept()
    if name == "leaks":
        return True, [needle for needle in args if any(needle in line for line in lines)]
    return False, None
