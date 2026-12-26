"""The songs of the K-pop girl and boy groups whose choreographies are learned at night (tools/dance/learn.py).

groups.json names them: [name, name in Korean, artist number at Melon, members, must]. Melon lists the songs of an artist by date and by how
often they are heard, and marks the title songs. What it told is kept in DATA/catalog.json for a week.

    python3 backend/stage/catalog.py        prints the songs in the order in which they are learned"""
from __future__ import annotations

import functools
import html
import http.client
import json
import logging
import re
import time
import urllib.request
from pathlib import Path

from common import BROWSER, DATA

log = logging.getLogger("catalog")
GROUPS = Path(__file__).with_name("groups.json")
KEPT = DATA / "catalog.json"
FRESH_S = 7 * 86400
SONGS = 12  # of a group: its newest title, then the most heard
MUST = 5  # songs of every group that must be done, before the others begin
PACE_S = 2.0  # between two groups; asked faster for long, Melon answers 406
LIST = "https://www.melon.com/artist/songPaging.htm?startIndex=1&pageSize=50&listType=A&orderBy={}&artistId={}"
# another take of a song that is there, or one for another country: it has the same dance
_VARIANT = re.compile(r"\b(?:inst(?:rumental)?|remix|mix|edit|ver(?:sion)?|tv size|sped|slowed|acoustic|live|karaoke|english|japanese|chinese|jpn|eng|mr)\b|리믹스", re.I)
_EXTRA = re.compile(r"[(\[].*?[)\]]|\s-\s.*$|-[^-]*\bver\b[^-]*-", re.I)
_KANA = re.compile(r"[\u3040-\u30ff]")
_TOGETHER = re.compile(r"\s+(?:&|feat\.?|ft\.?)\s+|\s*,\s*", re.I)  # several who sing: "A2O & A2O LITE"; "&TEAM" is one


def _key(text: str) -> str:
    return re.sub(r"[\W_]+", "", text).lower()


@functools.cache
def groups() -> list[list]:
    return json.loads(GROUPS.read_text())


def _group(artist: str) -> int:
    """How many the group of this name has; 0 when it is no group that is known here."""
    said = {_key(x) for x in (re.sub(r"\(.*?\)", " ", artist), *re.findall(r"\((.*?)\)", artist),
                              re.sub(r"[^A-Za-z0-9&!*_ ]", " ", artist), re.sub(r"[^가-힣 ]", " ", artist))} - {""}
    return next((count for name, ko, _, count, _ in groups() if said & {_key(name), _key(ko)}), 0)


def members(artist: str) -> int:
    """How many the group of this name has, of several that are named together the largest; 1 when none is a group that is known here."""
    return _group(artist) or max(map(_group, _TOGETHER.split(artist))) or 1


def _rows(order: str, artist: int) -> list[tuple[str, bool]]:
    """(title, whether it is a title song) of what an artist sings, in the order asked for, without other takes."""
    with urllib.request.urlopen(urllib.request.Request(LIST.format(order, artist), headers={"User-Agent": BROWSER, "Referer": "https://www.melon.com/"}), timeout=15) as r:
        page = r.read().decode("utf-8", "ignore")
    out = []
    for row in re.findall(r"<tr[^>]*>(.*?)</tr>", page.partition("<tbody")[2], re.S):
        title = re.search(r'class="fc_gray"[^>]*>(.*?)</a>', row, re.S)
        # the first two names: A2O LITE stands behind its label, and a group that is only a guest further back
        singers = list(dict.fromkeys(re.findall(r"goArtistDetail\('(\d+)'\)", row)))[:2]
        if not title or str(artist) not in singers:
            continue
        name = html.unescape(title[1]).replace("\xa0", " ").strip()
        if not _KANA.search(name) and not _VARIANT.search(" ".join(_EXTRA.findall(name))):
            out.append((name, "icon_song title" in row))
    return out


def _songs(artist: int) -> list[str]:
    heard = _rows("POPULAR_SONG_LIST", artist)
    dated = _rows("ISSUE_DATE", artist)
    newest = next((name for name, lead in dated if lead), dated[0][0] if dated else None)
    named: dict[str, str] = {}
    for name in [newest] * bool(newest) + [n for n, lead in heard if lead] + [n for n, lead in heard if not lead]:
        named.setdefault(_key(_EXTRA.sub("", name)) or _key(name), name)
    return list(named.values())[:SONGS]


def _told() -> dict[str, list[str]]:
    """The songs of every group; asked again after a week. A group that cannot be asked keeps what was told before."""
    try:
        kept = json.loads(KEPT.read_text())
    except (OSError, ValueError):
        kept = {"at": 0, "songs": {}}
    songs = kept["songs"]
    stale = time.time() - kept["at"] > FRESH_S
    asked = [(name, artist) for name, _, artist, _, _ in groups() if stale or name not in songs]
    if not asked:
        return songs
    left = len(asked)
    for name, artist in asked:
        try:
            if told := _songs(artist):
                songs[name] = told
            left -= 1
        except (OSError, http.client.HTTPException) as why:
            log.info("%s: its songs are not told: %s", name, str(why)[:120])
            if getattr(why, "code", 0) == 406:  # asked too often: the rest another night
                break
        time.sleep(PACE_S)
    KEPT.parent.mkdir(parents=True, exist_ok=True)
    KEPT.write_text(json.dumps({"at": time.time() if stale and not left else kept["at"], "songs": songs}, ensure_ascii=False))
    return songs


def wanted() -> list[dict]:
    """{"artist", "title", "members"} in the order of learning: first the newest and the most heard of the groups that must be done, then
    round after round through all of them, those groups in front."""
    songs = _told()
    ranked = sorted(groups(), key=lambda g: not g[4])
    rows = [(r, g) for r in range(MUST) for g in ranked if g[4]] + [(r, g) for r in range(SONGS) for g in ranked]
    out: dict[tuple[str, int], dict] = {}
    for r, (name, _, _, count, _) in rows:
        if r < len(songs.get(name, [])):
            out.setdefault((name, r), {"artist": name, "title": songs[name][r], "members": count})
    return list(out.values())


if __name__ == "__main__":
    logging.basicConfig(level=logging.INFO, format="%(message)s")
    for song in wanted():
        print(f"{song['artist']} - {song['title']}")
