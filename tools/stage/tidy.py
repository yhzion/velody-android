"""Keeps what Velody made from piling up on the disk. Run every hour by velody-tidy.timer.

Everything in these folders is a cache: it is painted, found, sung or fetched again when it is asked for. A file nobody has
opened for a day leaves; when a folder outgrows its room, the longest unopened leave first. What was opened in the last
hour stays, whatever the room: it may be on a screen or in a song now.
"""
from __future__ import annotations

import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "backend/stage"))

from common import DATA, MATERIALS, RECORDINGS, SONGS

DAY = 86400
HOUR = 3600
GB = 1e9
MUSIC = Path.home() / ".local/share/velody/music"  # the song audio the bridge serves under /media/
FOLDERS = ((MATERIALS, 8 * GB), (RECORDINGS, 1 * GB), (MUSIC, 4 * GB), (SONGS, 4 * GB), (DATA / "heard", 1 * GB))


def leaving(folder: Path, room: float, now: float) -> list[Path]:
    """The files to delete so that nothing unopened for a day stays and the rest fits into `room` bytes.

    The files of one thing (a 3D model and its poster, a song's folder) stay and leave together."""
    things: dict[str, list] = {}
    for f in (folder.rglob("*") if folder.is_dir() else ()):
        if not f.is_file():
            continue
        stat = f.stat()
        rel = f.relative_to(folder)
        # relatime: accurate to a day, which is all the day rule needs; the hour rule gets the mtime of the last write
        thing = things.setdefault(rel.parts[0] if len(rel.parts) > 1 else f.name.split(".")[0], [0.0, 0, []])
        thing[0] = max(thing[0], stat.st_mtime, stat.st_atime if stat.st_atime > 0 else 0.0)
        thing[1] += stat.st_size
        thing[2].append(f)
    gone, kept = [], 0
    for seen, size, files in sorted(things.values(), key=lambda thing: thing[0], reverse=True):
        kept += size
        if now - seen > DAY or (kept > room and now - seen > HOUR):
            gone += files
    return gone


def main() -> None:
    for folder, room in FOLDERS:
        files = leaving(folder, room, time.time())
        size = sum(f.stat().st_size for f in files)
        for f in files:
            f.unlink()
        for d in sorted((d for d in folder.rglob("*") if d.is_dir()) if folder.is_dir() else (), key=lambda d: len(d.parts), reverse=True):
            if not any(d.iterdir()):
                d.rmdir()
        print(f"{folder.name}: {len(files)} files deleted, {size / 1e6:.1f} MB freed")


if __name__ == "__main__":
    main()
