"""The songs of the groups that are learned at night."""
from __future__ import annotations

import sys
import unittest
from pathlib import Path
from unittest import mock

BACKEND = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(BACKEND), str(BACKEND / "stage")]

import test_stage_sandbox  # noqa: E402, F401 (first: the stage gets an empty home and not the live one)
import catalog  # noqa: E402


def page(*rows: tuple[str, str, bool]) -> bytes:
    """A list of Melon's: (title, the numbers of the singers, a title song)."""
    out = "".join(f'<tr>{"<span class=\'icon_song title\'></span>".replace(chr(39), chr(34)) if lead else ""}'
                  f'<a href="#" class="fc_gray" title="x">{title}</a>' + "".join(f"goArtistDetail('{a}')" for a in singers.split()) + "</tr>"
                  for title, singers, lead in rows)
    return f"<table><tbody>{out}</tbody></table>".encode()


class Answer:
    def __init__(self, body: bytes):
        self.body = body

    def __enter__(self):
        return self

    def __exit__(self, *_):
        return False

    def read(self):
        return self.body


class CatalogTest(unittest.TestCase):
    def test_members_by_any_name_of_a_group(self):
        for said in ("NewJeans", "뉴진스", "NewJeans (뉴진스)", "르세라핌(lesserafim)", "IVE 아이브"):
            self.assertGreater(catalog.members(said), 1, said)
        for alone in ("Mariah Carey", "Boney M.", "Five", "David Guetta & Sia"):
            self.assertEqual(catalog.members(alone), 1, alone)
        for said, many in (("A2O & A2O LITE", 9), ("IVE, David Guetta", 6), ("&TEAM", 9), ("TOMORROW X TOGETHER", 5)):
            self.assertEqual(catalog.members(said), many, said)

    def test_newest_title_song_first_without_other_takes_and_guests(self):
        heard = page(("Hit", "7", True), ("Hit (Remix)", "7", True), ("B side", "7", False), ("Theirs", "1 2 7", True), ("Under a label", "3 7", True))
        dated = page(("Intro", "7", False), ("New one -Japanese ver.-", "7", True), ("New one", "7", True), ("Hit", "7", True))
        with mock.patch("urllib.request.urlopen", lambda request, timeout: Answer(dated if "ISSUE_DATE" in request.full_url else heard)):
            self.assertEqual(catalog._songs(7), ["New one", "Hit", "Under a label", "B side"])

    def test_the_groups_that_must_be_done_come_first_and_every_song_once(self):
        groups = [["Other", "남", 1, 4, 0], ["Must", "필", 2, 6, 1]]
        songs = {"Other": [f"o{i}" for i in range(8)], "Must": [f"m{i}" for i in range(8)]}
        with mock.patch.object(catalog, "groups", lambda: groups), mock.patch.object(catalog, "_told", lambda: songs):
            titles = [s["title"] for s in catalog.wanted()]
        self.assertEqual(titles[:12], ["m0", "m1", "m2", "m3", "m4", "o0", "o1", "o2", "o3", "o4", "m5", "o5"])
        self.assertEqual(sorted(titles), sorted(songs["Other"] + songs["Must"]))


if __name__ == "__main__":
    unittest.main()
