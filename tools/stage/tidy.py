"""Keeps the stage's materials and recordings from growing for ever. Run nightly by velody-tidy.timer.

A thing leaves when nobody has looked at it for long, or, least recently seen first, when all of them together take too much
room. Everything here can be painted, found or built again; songs cannot, and live elsewhere (common.SONGS), out of reach.
"""
from __future__ import annotations

import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "backend/stage"))

from common import MATERIALS, RECORDINGS

DAY = 86400
GB = 1e9


def leaving(folder: Path, days: float, room: float, now: float) -> list[Path]:
    """The files to delete so that nothing unseen for `days` stays and the rest fits into `room` bytes."""
    things: dict[str, list] = {}  # a picture and its film, or a 3D thing and its poster, stay and leave together
    for f in folder.iterdir():
        if f.is_file():
            stat = f.stat()
            thing = things.setdefault(f.name.split(".")[0], [0.0, 0, []])
            thing[0] = max(thing[0], stat.st_atime, stat.st_mtime)  # relatime: accurate to a day, which is all we need
            thing[1] += stat.st_size
            thing[2].append(f)
    gone, kept = [], 0
    for seen, size, files in sorted(things.values(), key=lambda thing: thing[0], reverse=True):
        kept += size
        unseen = now - seen
        if unseen > days * DAY or (kept > room and unseen > DAY):  # what was on a screen today is never taken away
            gone += files
    return gone


def main() -> None:
    for folder, days, room in ((MATERIALS, 60, 20 * GB), (RECORDINGS, 14, 1 * GB)):
        files = leaving(folder, days, room, time.time())
        size = sum(f.stat().st_size for f in files)
        for f in files:
            f.unlink()
        print(f"{folder.name}: {len(files)} files deleted, {size / 1e6:.1f} MB freed")


if __name__ == "__main__":
    main()
