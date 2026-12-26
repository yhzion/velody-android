"""Fills the private song library (backend/stage/song_library.py) from what is on this machine.

    python3 tools/dance/library.py                          enters the kept dances and their points; whatever is entered already is skipped
    python3 tools/dance/library.py --albums [--most 50]     asks Apple's shop, too, for albums and covers that are missing
    python3 tools/dance/library.py --words ID=song.lrc      hands in timed words for a recording that is in the library
    python3 tools/dance/library.py --snapshot FILE          takes the words of songs from this one recording of the stage
    python3 tools/dance/library.py --framing                samples how the dancer is framed around the phrases of every kept dance; what was sampled already is skipped

Only the second goes to the internet: a public search by singer and title, and the cover. No music, video or lyrics are fetched. Recordings of the
stage are never looked for; of one that is named here nothing is taken but which song it was, how long, and its timed lines. Those lines, like words
that are handed in, count as unheard: nobody sees them before the ear has found them in the song. One line of JSON at the end tells what was done."""
from __future__ import annotations

import argparse
import http.client
import json
import sys
import time
from collections import Counter
from pathlib import Path

BACKEND = Path(__file__).resolve().parents[2] / "backend"
sys.path[:0] = [str(BACKEND), str(BACKEND / "stage")]

import music
import song_library
import songs
import stage_shots
from point_dance import DANCES

PAUSE_S = 3.0  # between two songs: the shop answers some twenty questions a minute
SILENT = 3  # songs in a row for which nobody answered: then it is not the songs


def snapshot(file: Path) -> list[tuple[dict, list]]:
    """(track, timed lines) of every song in a recording of the stage, as they stood at its end. A last row that breaks off is left out."""
    last: dict[str, tuple[dict, list]] = {}
    with file.open(encoding="utf-8", errors="replace") as rows:
        for row in rows:
            if '"music"' not in row:
                continue
            try:
                msg = json.loads(row)
            except ValueError:
                continue
            value = msg.get("value") if isinstance(msg, dict) and msg.get("type") == "data" and msg.get("key") == "music" else None
            if not isinstance(value, dict) or not isinstance(value.get("id"), str):
                continue
            beats, seconds = value.get("beats"), value.get("duration")
            beats = beats if isinstance(beats, dict) else {}
            # the ear samples many times a second; songs.unheard does it once, and may have made the length up
            known = value.get("tempo") or beats.get("fps", 1) != 1 or beats.get("length_known") is True
            track = {**{k: value.get(k) for k in ("id", "title", "artist")},
                     "duration_ms": seconds * 1000 if known and song_library._number(seconds) and seconds > 0 else 0}
            last[value["id"]] = track, value.get("lyrics")
    return list(last.values())


def take_snapshots(files: list[Path]) -> dict:
    """Of several recordings of one song the one with the most lines is kept, of those whose lines are whole."""
    best: dict[str, tuple[dict, list]] = {}
    told: Counter = Counter()
    for file in files:
        try:
            found = snapshot(file)
        except OSError:
            told["unreadable"] += 1
            continue
        for track, lines in found:
            if isinstance(lines, list) and lines:
                whole = song_library._whole(lines, track["duration_ms"] / 1000)
                if track["id"] not in best or len(whole) > len(best[track["id"]][1]):
                    best[track["id"]] = track, whole
    for track, lines in best.values():
        told["kept" if song_library.remember(track, lines, verified=False, source="stage recording") else "refused"] += 1
    return dict(told)


def take_words(given: list[str]) -> dict:
    told: Counter = Counter()
    for one in given:
        name, _, file = one.partition("=")
        track = song_library.recording(name)
        try:
            rows = music.parse_lrc(Path(file).read_text(encoding="utf-8")) if track else []
        except (OSError, ValueError):
            rows = []
        lines = songs.unheard(track, [{"text": row["text"], "t": row["t_ms"] / 1000} for row in rows])["lines"] if rows else []
        told["kept" if lines and song_library.remember(track, lines, verified=False, source=song_library.SUPPLIED) else "refused"] += 1
    return dict(told)


def fill_albums(tracks: list[dict], most: int) -> dict:
    told: Counter = Counter()
    silent = 0
    for n, track in enumerate(tracks[:most]):
        if n:
            time.sleep(PAUSE_S)
        try:
            found = song_library.find_release(track)
        except (OSError, http.client.HTTPException):
            told["no answer"] += 1
            silent += 1
            if silent == SILENT:
                break
            continue
        except (ValueError, KeyError, TypeError):  # it answers something else than a list of songs, or no picture
            found = None
        silent = 0
        told["filled" if found and song_library.keep_release(track, *found) else "not found"] += 1
    return dict(told)


def sample_framing(files: list[Path]) -> dict:
    """The framing of the dancer, never the movement of a camera: that only formation.py measures."""
    dances, refused, windows = Counter(), Counter(), 0
    for file in files:
        found = stage_shots.framing(file)
        dances[found["state"]] += 1
        refused.update(found["refused"])
        windows += len(found["windows"])
    return {"dances": dict(dances), "windows": windows, "refused phrases": dict(refused)}


def main(argv: list[str] | None = None) -> dict:
    ask = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ask.add_argument("--dances", type=Path, default=DANCES, help="folder of the kept dances")
    ask.add_argument("--snapshot", type=Path, action="append", default=[], metavar="FILE", help="one recording of the stage; may be given again")
    ask.add_argument("--words", action="append", default=[], metavar="ID=FILE", help="an .lrc file for a recording; may be given again")
    ask.add_argument("--albums", action="store_true", help="look for missing albums and covers in Apple's shop")
    ask.add_argument("--most", type=int, default=50, help="songs that the shop is asked for in one run")
    ask.add_argument("--framing", action="store_true", help="sample the framing of the dancer around the phrases of the kept dances")
    args = ask.parse_args(argv)
    dances = sorted(args.dances.glob("*.jsonl"))
    told = {"library": str(song_library.DATABASE), "dances": dict(Counter(song_library.index_dance(file) for file in dances))}
    if args.framing:
        told["framing"] = sample_framing(dances)
    if args.snapshot:
        told["snapshots"] = take_snapshots(args.snapshot)
    if args.words:
        told["words"] = take_words(args.words)
    if args.albums:
        told["albums"] = fill_albums(song_library.without_album(), args.most)
    told["without album"] = [f"{track['artist']} - {track['title']}" for track in song_library.without_album()]
    print(json.dumps(told, ensure_ascii=False))
    return told


if __name__ == "__main__":
    main()
