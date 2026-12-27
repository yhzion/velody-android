"""The songs of the groups that are learned at night, and how the night goes through them."""
from __future__ import annotations

import contextlib
import json
import sys
import tempfile
import unittest
from datetime import datetime
from pathlib import Path
from unittest import mock

BACKEND = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(BACKEND), str(BACKEND / "stage"), str(BACKEND.parent / "tools/dance")]

import test_stage_sandbox  # noqa: E402, F401 (first: the stage gets an empty home and not the live one)
import catalog  # noqa: E402
import learn  # noqa: E402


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


class NightTest(unittest.TestCase):
    def test_the_morning_is_the_next_time_the_clock_shows_it(self):
        self.assertEqual(datetime.fromtimestamp(learn.deadline("07:00", datetime(2026, 12, 25, 0, 0))), datetime(2026, 12, 25, 7))
        self.assertEqual(datetime.fromtimestamp(learn.deadline("07:00", datetime(2026, 12, 25, 7, 0))), datetime(2026, 12, 26, 7))

    def test_sound_fetched_to_learn_is_deleted_and_his_own_stays(self):
        with tempfile.TemporaryDirectory() as tmp:
            kept = Path(tmp) / "kept.m4a"
            kept.write_bytes(b"x")

            def prepare(track_id, cache_dir=None, sign_in=True):
                self.assertFalse(sign_in, "what is learned at night is never asked for as him")
                if cache_dir is None:
                    return kept
                Path(cache_dir).mkdir(parents=True, exist_ok=True)
                (Path(cache_dir) / "new.m4a").write_bytes(b"x")
                return Path(cache_dir) / "new.m4a"

            with mock.patch.object(learn.point_dance, "DANCES", Path(tmp) / "dances"), mock.patch.object(learn.music, "prepare", prepare):
                with mock.patch.object(learn.music, "here", lambda _: False), self.assertRaises(KeyboardInterrupt):
                    with learn._audio("new") as fetched:
                        self.assertTrue(fetched.exists())
                        raise KeyboardInterrupt
                self.assertFalse(fetched.exists())
                with mock.patch.object(learn.music, "here", lambda _: True):
                    with learn._audio("kept") as path:
                        pass
            self.assertTrue(path.exists())

    def test_a_song_that_he_interrupted_is_tried_again(self):
        busy = iter([True, False, True, True, True])  # quiet, then he talks while the song breaks, then quiet again
        tried: list[str] = []

        def recording(song):
            tried.append(song["title"])
            raise learn.point_dance.Unlearned("it was given up", 0)

        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(learn.point_dance, "DANCES", Path(tmp)), \
                mock.patch.object(learn.point_dance, "known", lambda _: None), mock.patch.object(learn.point_dance, "not_yet", lambda _: None), \
                mock.patch.object(learn, "_recording", recording), mock.patch.object(learn.time, "sleep", lambda _: None):
            told = learn.run([{"artist": "a", "title": "t"}], 5, lambda: next(busy, True), end=learn.time.time() + learn.music.REFUSED_S + 3600)
        self.assertEqual(tried, ["t", "t"])
        self.assertEqual(list(told["failed"]), ["a - t"])

    def test_a_dance_that_was_learned_without_keypoints_is_learned_again_from_its_recording(self):
        with tempfile.TemporaryDirectory() as tmp:
            old = Path(tmp) / "abc.jsonl"
            old.write_text(json.dumps({"version": learn.skeleton.VERSION, "song": {"id": "abc"}}) + "\n")
            with mock.patch.object(learn.point_dance, "known", lambda _: old):
                self.assertEqual(learn._at({"id": "found-anew"})["id"], "abc")
                (Path(tmp) / "abc.keypoints.npz").write_bytes(b"x")
                self.assertIsNone(learn._at({"id": "found-anew"}))

    def night(self, why: tuple[str, float], songs: int, **patched):
        def recording(song):
            raise learn.point_dance.Unlearned(*why)

        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(learn.point_dance, "DANCES", Path(tmp)), \
                mock.patch.object(learn.point_dance, "known", lambda _: None), mock.patch.object(learn.point_dance, "not_yet", lambda _: None), \
                mock.patch.object(learn.point_dance, "failed", lambda *_: None), mock.patch.object(learn, "_recording", recording), \
                mock.patch.object(learn.time, "sleep", lambda _: None), mock.patch.multiple(learn, **patched or {"SONG_S": 60}):
            return learn.run([{"artist": "a", "title": f"t{i}"} for i in range(songs)], 100, lambda: True, end=learn.time.time() + learn.music.REFUSED_S + 3600)

    def test_a_night_that_fails_for_reasons_of_its_own_stops(self):
        told = self.night(("no room on the graphics card", 0), 20)
        self.assertEqual(len(told["failed"]), learn.BREAKS)
        self.assertEqual(len(self.night(("no video of its dance was found", 14 * 86400), 20)["failed"]), 20)

    def test_a_song_that_takes_too_long_is_put_off(self):
        told = self.night(("it was given up for something that matters more", 0), 1, SONG_S=0)
        self.assertEqual(told["failed"], {"a - t0": "it took too long"})

    def test_youtube_is_asked_nothing_before_his_morning(self):
        """2026-12-25: YouTube refused this computer from 06:02 to 08:03, and "Feliz Navidad" could not be had at 07:45."""
        tried: list[str] = []

        def recording(song):
            tried.append(song["title"])
            raise learn.point_dance.Unlearned("no video of its dance was found", 14 * 86400)

        songs = [{"artist": "a", "title": f"t{i}"} for i in range(3)]
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(learn.point_dance, "DANCES", Path(tmp)), \
                mock.patch.object(learn.point_dance, "known", lambda _: None), mock.patch.object(learn.point_dance, "not_yet", lambda _: None), \
                mock.patch.object(learn, "_recording", recording), mock.patch.object(learn.time, "sleep", lambda _: None):
            told = learn.run(songs, 100, lambda: True, end=learn.time.time() + learn.music.REFUSED_S - 1)
            self.assertEqual((tried, told["stopped"]), ([], "YouTube is left in peace before his morning"))
            told = learn.run(songs, 100, lambda: True, end=learn.time.time() + learn.music.REFUSED_S + 3600)
        self.assertEqual((tried, told["stopped"]), (["t0", "t1", "t2"], ""))

    def test_a_night_that_youtube_has_refused_is_over_and_no_song_is_blamed(self):
        """It is not about the songs: one that could not be had then is tried another night, as anybody."""
        for broke in (learn.music.SignInRequired("yt-dlp failed: Sign in to confirm you’re not a bot"), learn.point_dance.Unlearned("the sound of no video could be fetched", learn.point_dance.BROKEN_S)):
            with self.subTest(broke=str(broke)), tempfile.TemporaryDirectory() as tmp:
                tried: list[str] = []
                asked: list[bool] = []

                def recording(song):
                    tried.append(song["title"])
                    return {"id": "abc123", **song}

                def prepare(track_id, cache_dir=None, sign_in=True):
                    self.assertFalse(sign_in, "what is learned at night is never asked for as him, whatever cookies he has")
                    asked.append(True)
                    raise broke

                with mock.patch.object(learn.point_dance, "DANCES", Path(tmp) / "dances"), mock.patch.object(learn.point_dance, "known", lambda _: None), \
                        mock.patch.object(learn.point_dance, "not_yet", lambda _: None), mock.patch.object(learn.point_dance, "scout", lambda *_, **__: (mock.Mock(result=lambda _: []), None)), \
                        mock.patch.object(learn.point_dance, "danced", lambda videos: True), mock.patch.object(learn.point_dance, "failed", mock.Mock()) as blamed, \
                        mock.patch.object(learn.music, "prepare", prepare), mock.patch.object(learn.music, "here", lambda _: False), \
                        mock.patch.object(learn.music, "refused", lambda: bool(asked)), mock.patch.object(learn, "_recording", recording), \
                        mock.patch.object(learn.time, "sleep", lambda _: None):
                    told = learn.run([{"artist": "a", "title": f"t{i}"} for i in range(3)], 100, lambda: True, end=learn.time.time() + learn.music.REFUSED_S + 3600)
                self.assertTrue(asked, "the song was asked for")
                self.assertEqual((tried, told["failed"], told["stopped"]), (["t0"], {}, "YouTube asks him to sign in"), str(broke))
                blamed.assert_not_called()

    def learning(self, learned) -> tuple[list[str], dict]:
        """A night in which the sound of every song can be had, and ``learned`` is what the learning of one does."""
        tried: list[str] = []

        def recording(song):
            tried.append(song["title"])
            return {"id": "abc123", **song}

        async def heard(*_):
            return None

        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(learn.point_dance, "DANCES", Path(tmp)), mock.patch.object(learn.point_dance, "known", lambda _: None), \
                mock.patch.object(learn.point_dance, "not_yet", lambda _: None), mock.patch.object(learn.point_dance, "scout", lambda *_, **__: (mock.Mock(result=lambda _: []), None)), \
                mock.patch.object(learn.point_dance, "danced", lambda videos: True), mock.patch.object(learn.point_dance, "learn", learned), \
                mock.patch.object(learn, "_audio", lambda _: contextlib.nullcontext(Path(tmp) / "a.m4a")), mock.patch.object(learn, "_hear", heard), \
                mock.patch.object(learn, "_recording", recording), mock.patch.object(learn.time, "sleep", lambda _: None):
            told = learn.run([{"artist": "a", "title": f"t{i}"} for i in range(3)], 100, lambda: True, end=learn.time.time() + learn.music.REFUSED_S + 60)
        return tried, told

    def test_a_refusal_in_a_song_that_could_still_be_learned_ends_the_night(self):
        """What YouTube tells of the parts people watch again is asked for on the side; a refusal there breaks nothing."""
        refused: list[bool] = []
        with mock.patch.object(learn.music, "refused", lambda: bool(refused)):
            tried, told = self.learning(lambda track, hear, wanted: refused.append(True))
        self.assertEqual((tried, told["learned"], told["stopped"]), (["t0"], ["a - t0"], "YouTube asks him to sign in"))

    def test_a_song_that_is_still_being_learned_when_youtube_is_to_be_left_alone_is_given_up(self):
        later, now, wanted_then = [0.0], learn.time.time, []

        def learned(track, hear, wanted):
            later[0] = 120.0  # the two hours before his morning have begun
            wanted_then.append(wanted())
            raise learn.point_dance.Unlearned("it was given up", 0)

        with mock.patch.object(learn.time, "time", lambda: now() + later[0]):
            tried, told = self.learning(learned)
        self.assertEqual((tried, wanted_then, told["failed"], told["stopped"]), (["t0"], [False], {}, "YouTube is left in peace before his morning"))


if __name__ == "__main__":
    unittest.main()
