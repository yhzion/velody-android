"""Keeps what Velody made from piling up on the disk. Run every hour by velody-tidy.timer.

Everything in these folders is painted, found, fetched or sung again when it is asked for. The recordings of songs, the pictures and the
spaces leave a day after they were made, however often they are used; the songs that she has written for him leave when nobody has opened
them for a day. When a folder outgrows its room, the longest unopened leave first. What was opened in the last two hours stays in any
case: it may be on a screen, or in the list that is playing. Dance skeletons and reusable surface tiles are kept.
"""
from __future__ import annotations

import sys
import time
from pathlib import Path

BACKEND = Path(__file__).resolve().parents[2] / 'backend'
sys.path[:0] = [str(BACKEND / 'stage'), str(BACKEND)]

from common import DATA, MATERIALS, RECORDINGS, SONGS

DAY = 86400
HOUR = 3600
IN_USE = 2 * HOUR
GB = 1e9
HOME = Path.home() / ".local/share/velody"
# folder, its room, and whether the day counts from the last use instead of from the making
FOLDERS = ((MATERIALS, 8 * GB, False), (RECORDINGS, 1 * GB, False), (DATA / "heard", 1 * GB, False),
           (HOME / "images", 1 * GB, False),  # the painter's own copies
           (HOME / "music", 4 * GB, False),  # the song audio the bridge serves under /media/
           (SONGS, 4 * GB, True))


def leaving(folder: Path, room: float, now: float, by_use: bool = False) -> list[Path]:
    """The files to delete so that nothing older than a day stays (`by_use`: nothing unopened for a day) and the rest fits into `room` bytes.

    The files of one thing (a 3D model and its poster, a song's folder) stay and leave together."""
    things: dict[str, list] = {}
    for f in (folder.rglob("*") if folder.is_dir() else ()):
        if not f.is_file():
            continue
        stat = f.stat()
        rel = f.relative_to(folder)
        thing = things.setdefault(rel.parts[0] if len(rel.parts) > 1 else f.name.split(".")[0], [0.0, 0.0, 0, []])
        thing[0] = max(thing[0], stat.st_mtime)
        # relatime: a file that is read again within a day may not tell; music.prepare() sets it for every song that is asked for
        thing[1] = max(thing[1], stat.st_mtime, stat.st_atime)
        thing[2] += stat.st_size
        thing[3].append(f)
    gone, kept = [], 0
    for made, opened, size, files in sorted(things.values(), key=lambda thing: thing[1], reverse=True):
        kept += size
        if now - opened > IN_USE and (now - (opened if by_use else made) > DAY or kept > room):
            gone += files
    return gone


def main() -> None:
    for folder, room, by_use in FOLDERS:
        files = leaving(folder, room, time.time(), by_use)
        size = sum(f.stat().st_size for f in files)
        for f in files:
            f.unlink()
        for d in sorted((d for d in folder.rglob("*") if d.is_dir()) if folder.is_dir() else (), key=lambda d: len(d.parts), reverse=True):
            if not any(d.iterdir()):
                d.rmdir()
        print(f"{folder.name}: {len(files)} files deleted, {size / 1e6:.1f} MB freed")

    if time.localtime().tm_hour == 3:
        from tile_index import review
        done, failed = review()
        print(f'tiles: {done} classified, {failed} to retry')


if __name__ == "__main__":
    main()
