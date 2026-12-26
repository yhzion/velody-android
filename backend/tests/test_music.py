import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.error
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.parse import parse_qs, urlparse

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import music
from music import MusicError, lyrics, playlist, prepare, search
from unittest import mock


def search_json(entries):
    return json.dumps({"entries": entries}, ensure_ascii=False)


SEARCH_ENTRIES = [
    {"id": "mv1", "title": "아이유 - 좋은 날 M/V", "duration": 221, "channel": "1theK", "uploader": "1theK"},
    {"id": "audio1", "title": "IU - 좋은 날 (Official Audio)", "duration": 220, "channel": "IU - Topic", "uploader": "IU - Topic"},
    {"id": "lyr1", "title": "아이유 좋은 날 가사", "duration": 225, "channel": "가사채널", "uploader": "가사채널", "thumbnail": "https://img/lyr1.jpg"},
    {"id": "live1", "title": "IU Good Day Live", "duration": 300, "channel": "Stage", "uploader": "Stage"},
    {"id": "react1", "title": "좋은 날 Reaction", "duration": 500, "channel": "Reactor", "uploader": "Reactor"},
    {"id": "short1", "title": "좋은 날 teaser", "duration": 30, "channel": "x", "uploader": "x"},
    {"id": "long1", "title": "좋은 날 1 hour loop", "duration": 3600, "channel": "loop", "uploader": "loop"},
]


class SearchTest(unittest.TestCase):
    def test_command_and_track_fields(self) -> None:
        seen = []

        def runner(args):
            seen.append(list(args))
            return search_json(SEARCH_ENTRIES)

        tracks = search("아이유 좋은 날", limit=5, runner=runner)
        self.assertEqual(len(seen), 1)
        args = seen[0]
        self.assertIn("--flat-playlist", args)
        self.assertIn("--dump-single-json", args)
        self.assertEqual(args[-1], "ytsearch5:아이유 좋은 날")
        self.assertEqual(len(tracks), 5)
        for t in tracks:
            self.assertIsInstance(t["id"], str)
            self.assertIsInstance(t["title"], str)
            self.assertIsInstance(t["artist"], str)
            self.assertIsInstance(t["duration_ms"], int)
            self.assertIsInstance(t["thumbnail"], str)
            self.assertTrue(t["thumbnail"].startswith("https://"))

        top = {t["id"]: t for t in tracks}
        self.assertEqual(top["audio1"]["artist"], "IU")
        self.assertEqual(top["audio1"]["duration_ms"], 220000)
        self.assertEqual(top["audio1"]["thumbnail"], "https://i.ytimg.com/vi/audio1/hqdefault.jpg")
        self.assertEqual(top["lyr1"]["thumbnail"], "https://img/lyr1.jpg")

    def test_prefers_audio_and_lyrics_over_mv_live_reaction(self) -> None:
        tracks = search("아이유 좋은 날", limit=7, runner=lambda args: search_json(SEARCH_ENTRIES))
        ids = [t["id"] for t in tracks]
        self.assertEqual(set(ids[:2]), {"audio1", "lyr1"})
        self.assertLess(ids.index("mv1"), ids.index("react1"))
        self.assertLess(ids.index("audio1"), ids.index("live1"))
        self.assertLess(ids.index("audio1"), ids.index("short1"))
        self.assertNotIn("long1", ids)

    def test_compilations_are_never_offered_as_songs(self) -> None:
        entries = [
            {"id": "comp1", "title": "[Playlist] Iconic K-POP Christmas Songs | Winter Mix", "uploader": "x", "duration": 3600},
            {"id": "comp2", "title": "겨울 노래 모음 1시간 연속듣기", "uploader": "x", "duration": 200},
            {"id": "comp3", "title": "신나는 캐롤 플레이리스트", "uploader": "x", "duration": 240},
            {"id": "long2", "title": "Snowman (Official Audio)", "uploader": "Sia", "duration": 1500},
            {"id": "song1", "title": "Snowman (Official Audio)", "uploader": "Sia - Topic", "duration": 165},
        ]
        tracks = search("winter", limit=5, runner=lambda args: search_json(entries))
        self.assertEqual([t["id"] for t in tracks], ["song1"])

    def test_limit_is_passed_to_ytsearch(self) -> None:
        seen = []

        def runner(args):
            seen.append(args)
            return search_json(SEARCH_ENTRIES)

        tracks = search("q", limit=3, runner=runner)
        self.assertEqual(len(tracks), 3)
        self.assertEqual(seen[0][-1], "ytsearch3:q")

    def test_runner_failure_raises_clear_error(self) -> None:
        def runner(args):
            raise RuntimeError("yt-dlp exploded")

        with self.assertRaises(MusicError):
            search("q", runner=runner)

    def test_empty_result(self) -> None:
        self.assertEqual(search("q", runner=lambda args: json.dumps({"entries": []})), [])


class PlaylistTest(unittest.TestCase):
    def test_builds_queries_dedups_and_varies_artists(self) -> None:
        queries = []

        def runner(args):
            target = args[-1]
            query = target.split(":", 1)[1]
            queries.append(query)
            if query == "신나는 겨울 노래":
                entries = [
                    {"id": "a1", "title": "Jingle Bell Rock (Official Audio)", "duration": 125, "uploader": "Bobby - Topic"},
                    {"id": "dup1", "title": "Winter Wonderland (Official Audio)", "duration": 150, "uploader": "Michael Buble"},
                    {"id": "dup2", "title": "Winter Wonderland [Lyrics]", "duration": 151, "uploader": "Some Cover"},
                    {"id": "b1", "title": "Sleigh Ride", "duration": 180, "uploader": "The Ronettes"},
                ]
            else:
                entries = [
                    {"id": "a2", "title": "Frosty the Snowman", "duration": 170, "uploader": "Bobby"},
                    {"id": "c1", "title": "Let It Snow", "duration": 190, "uploader": "Dean Martin"},
                    {"id": "d1", "title": "Rockin Around the Christmas Tree", "duration": 130, "uploader": "Brenda Lee"},
                    {"id": "e1", "title": "Happy Holiday", "duration": 140, "uploader": "Andy Williams"},
                    {"id": "a3", "title": "Holly Jolly Christmas", "duration": 120, "uploader": "Bobby"},
                ]
            return search_json(entries)

        tracks = playlist("신나는 겨울 노래", count=5, runner=runner)
        self.assertTrue(2 <= len(queries) <= 3)
        self.assertIn("신나는 겨울 노래", queries)
        self.assertIn("winter upbeat songs official audio", queries)
        self.assertEqual(len(tracks), 5)
        ids = [t["id"] for t in tracks]
        self.assertNotIn("dup2", ids)
        self.assertEqual(ids.count("dup1"), 1)
        artists = [t["artist"] for t in tracks]
        self.assertEqual(len(set(artists)), len(artists))

    def test_english_mood_also_works(self) -> None:
        queries = []

        def runner(args):
            queries.append(args[-1].split(":", 1)[1])
            return search_json([{"id": f"t{len(queries)}", "title": f"Song {len(queries)}", "duration": 200, "uploader": f"Artist {len(queries)}"}])

        tracks = playlist("calm rainy jazz", count=4, runner=runner)
        self.assertTrue(2 <= len(queries) <= 3)
        self.assertTrue(all("calm rainy jazz" in q for q in queries))
        self.assertLessEqual(len(tracks), 4)


class PrepareTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.cache = Path(self.tmp.name)
        self._cap = music.CACHE_CAP_BYTES

    def tearDown(self) -> None:
        music.CACHE_CAP_BYTES = self._cap
        self.tmp.cleanup()

    def _runner(self, calls):
        def runner(args):
            calls.append(list(args))
            pattern = args[args.index("-o") + 1]
            out = Path(pattern.replace("%(ext)s", "m4a"))
            out.write_bytes(b"x" * 400)
            return ""

        return runner

    def test_downloads_and_converts_to_m4a(self) -> None:
        calls = []
        path = prepare("abc123", cache_dir=self.cache, runner=self._runner(calls))
        self.assertEqual(path, self.cache / "abc123.m4a")
        self.assertTrue(path.exists())
        args = calls[0]
        self.assertIn("-x", args)
        self.assertTrue(args[args.index("-f") + 1].startswith("bestaudio[ext=m4a]"), "no time is spent on turning one format into another")
        self.assertEqual(args[args.index("--audio-format") + 1], "m4a")
        self.assertEqual(args[args.index("-o") + 1], str(self.cache / "abc123.%(ext)s"))
        self.assertEqual(args[-1], "https://www.youtube.com/watch?v=abc123")

    def test_returns_cached_file_without_running_ytdlp(self) -> None:
        cached = self.cache / "cached1.m4a"
        cached.write_bytes(b"audio")

        def runner(args):
            raise AssertionError("should not download when cached")

        fetched = time.time() - 80_000
        os.utime(cached, (fetched, fetched))
        path = prepare("cached1", cache_dir=self.cache, runner=runner)
        self.assertEqual(path, cached)
        self.assertAlmostEqual(cached.stat().st_mtime, fetched, delta=1, msg="a day after it was fetched it goes, however often it is played")
        self.assertAlmostEqual(cached.stat().st_atime, time.time(), delta=60, msg="but not while it is in the list that is playing")

    def test_missing_output_after_download_is_an_error(self) -> None:
        with self.assertRaises(MusicError):
            prepare("nofile", cache_dir=self.cache, runner=lambda args: "")

    def test_rejects_unsafe_track_id(self) -> None:
        with self.assertRaises(ValueError):
            prepare("../escape", cache_dir=self.cache, runner=lambda args: "")

    def test_lru_cache_trim(self) -> None:
        old1 = self.cache / "old1.m4a"
        old2 = self.cache / "old2.m4a"
        recent = self.cache / "recent.m4a"
        for p in (old1, old2, recent):
            p.write_bytes(b"x" * 400)
        now = time.time()
        os.utime(old1, (now - 3000, now - 3000))
        os.utime(old2, (now - 2000, now - 2000))
        os.utime(recent, (now - 100, now - 100))
        music.CACHE_CAP_BYTES = 900
        calls = []
        path = prepare("new1", cache_dir=self.cache, runner=self._runner(calls))
        self.assertTrue(path.exists())
        self.assertFalse(old1.exists())
        self.assertFalse(old2.exists())
        self.assertTrue(recent.exists())
        total = sum(p.stat().st_size for p in self.cache.iterdir())
        self.assertLessEqual(total, 900)


REFUSED = ("yt-dlp failed (1): ERROR: [youtube] vid0aaaa: Sign in to confirm you’re not a bot. This helps protect our community. "
           "Use --cookies-from-browser or --cookies for the authentication.")


class RefusedTest(unittest.TestCase):
    """YouTube refuses a computer that has asked for too much: "Sign in to confirm you're not a bot". Measured 2026-12-25: at 06:02, five
    hours into a night of learning dances, until 08:03. "Feliz Navidad" was asked for at 07:45 and could not be had."""

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.cache, self.cookies, self.macs = (Path(folder.name) / name for name in ("music", "youtube-cookies.txt", "youtube-cookies-mac.txt"))
        patch = mock.patch.multiple(music, COOKIE_FILE=self.cookies, MAC_COOKIES=self.macs, EGO_BROWSER="no-browser-on-a-mac", _refused_at=float("-inf"),
                                    _mac_asked_at=float("-inf"), _mac_brought=0)
        patch.start()
        self.addCleanup(patch.stop)

    def ytdlp(self, serves: Callable[[list[str]], bool], calls: list[list[str]]) -> Callable:
        """yt-dlp's command line. `serves` tells whether a call with these arguments is answered with the song or with YouTube's refusal."""
        def runner(args):
            calls.append(list(args))
            if not serves(args):
                raise MusicError(REFUSED)
            Path(args[args.index("-o") + 1].replace("%(ext)s", "m4a")).write_bytes(b"x" * 400)
            return ""
        return runner

    @staticmethod
    def signed(args: list[str]) -> bool:
        return "--cookies" in args

    def after(self, seconds: float):
        """The clock, `seconds` from now."""
        return mock.patch.object(music.time, "monotonic", return_value=time.monotonic() + seconds)

    def mac(self, brings: bool = True, takes: float = 0.0):
        """His Mac, whose browser is signed in to YouTube or not."""
        def refresh() -> bool:
            time.sleep(takes)
            if brings:
                self.macs.write_text("# Netscape HTTP Cookie File\n# new\n")
            return brings
        return mock.patch.object(music, "refresh_cookies_from_mac", side_effect=refresh)

    def of(self, calls: list[list[str]]) -> list[str]:
        """As whom yt-dlp was asked each time."""
        return [{str(self.cookies): "his file", str(self.macs): "the Mac"}[args[args.index("--cookies") + 1]] if self.signed(args) else "anybody" for args in calls]

    def helper(self, signed_in: bool) -> music.Helper:
        """yt-dlp as a process that stays, played by lines that refuse this computer as anybody and, unless `signed_in`, as him too."""
        script = ("import sys, json\n"
                  "for line in sys.stdin:\n"
                  "    n, do, what, more = json.loads(line)\n"
                  f"    if do == 'sign in' and {signed_in!r}:\n"
                  "        open(more[0].replace('%(ext)s', 'm4a'), 'wb').write(b'x')\n"
                  "        print(json.dumps([n, True, '']))\n"
                  "    else:\n"
                  "        print(json.dumps([n, False, 'yt-dlp failed: ERROR: [youtube] ' + what + ': Sign in to confirm you’re not a bot. This helps protect our community.']))\n")
        helper = music.Helper((sys.executable, "-uc", script))
        self.addCleanup(lambda: helper._process and helper._process.kill())
        return helper

    def test_a_refusal_is_told_apart_and_youtube_is_asked_once(self) -> None:
        calls: list[list[str]] = []
        with self.assertRaises(music.SignInRequired) as refused:
            prepare("vid0aaaa", cache_dir=self.cache, runner=self.ytdlp(lambda args: False, calls))
        self.assertIsInstance(refused.exception, MusicError)
        self.assertFalse(refused.exception.signed)
        self.assertEqual([self.signed(args) for args in calls], [False])
        self.assertTrue(music.refused())

    def test_with_his_cookies_the_song_is_asked_for_signed_in_and_so_is_the_next(self) -> None:
        self.cookies.write_text("# Netscape HTTP Cookie File\n")
        calls: list[list[str]] = []
        ytdlp = self.ytdlp(self.signed, calls)
        with self.assertLogs("velody.music", "WARNING") as logged:
            self.assertTrue(prepare("vid0aaaa", cache_dir=self.cache, runner=ytdlp).exists())
        self.assertIn("vid0aaaa is asked for signed in", logged.output[0])
        self.assertEqual([self.signed(args) for args in calls], [False, True])
        self.assertEqual(calls[1][calls[1].index("--cookies") + 1], str(self.cookies))
        with self.after(music.REFUSED_S / 2):
            self.assertTrue(prepare("vid1aaaa", cache_dir=self.cache, runner=ytdlp).exists())
        self.assertEqual([self.signed(args) for args in calls[2:]], [True], "a computer that has just been refused is not asked as anybody again")
        with self.after(2 * music.REFUSED_S):
            self.assertFalse(music.refused())
            prepare("vid2aaaa", cache_dir=self.cache, runner=self.ytdlp(lambda args: True, calls))
        self.assertEqual([self.signed(args) for args in calls[3:]], [False], "two hours later anybody is asked first again")

    def test_cookies_that_do_not_sign_in_are_told_of(self) -> None:
        self.cookies.write_text("# Netscape HTTP Cookie File\n")
        calls: list[list[str]] = []
        ytdlp = self.ytdlp(lambda args: False, calls)
        with self.assertLogs("velody.music", "WARNING"), self.assertRaises(music.SignInRequired) as refused:
            prepare("vid0aaaa", cache_dir=self.cache, runner=ytdlp)
        self.assertTrue(refused.exception.signed)
        with self.assertRaises(music.SignInRequired) as refused:
            prepare("vid1aaaa", cache_dir=self.cache, runner=ytdlp)
        self.assertTrue(refused.exception.signed)
        self.assertEqual([self.signed(args) for args in calls], [False, True, True], "a song after a refusal is not asked as anybody again")

    def test_a_night_of_learning_never_signs_in(self) -> None:
        self.cookies.write_text("# Netscape HTTP Cookie File\n")
        calls: list[list[str]] = []
        with self.mac() as mac, self.assertRaises(music.SignInRequired):
            prepare("vid0aaaa", cache_dir=self.cache, runner=self.ytdlp(self.signed, calls), sign_in=False)
        self.assertEqual([self.signed(args) for args in calls], [False])
        mac.assert_not_called()

    def test_what_the_helper_is_refused_the_command_line_is_not_asked(self) -> None:
        helper = self.helper(signed_in=True)  # cookies would be served; he has given none
        with mock.patch.object(music, "_helper", helper), mock.patch.object(music, "_run_ytdlp") as command:
            with self.assertRaises(music.SignInRequired) as refused:
                prepare("vid0aaaa", self.cache)
        command.assert_not_called()
        self.assertFalse(refused.exception.signed)
        self.assertEqual((helper._count, music.refused()), (1, True), "it is not asked to sign in")

    def test_signed_in_the_helper_is_asked_signed_in_and_then_asked_so_at_once(self) -> None:
        self.cookies.write_text("# Netscape HTTP Cookie File\n")
        helper = self.helper(signed_in=True)
        with mock.patch.object(music, "_helper", helper), mock.patch.object(music, "_run_ytdlp") as command, self.assertLogs("velody.music", "WARNING") as logged:
            self.assertTrue(prepare("vid0aaaa", self.cache).exists())
            self.assertTrue(prepare("vid1aaaa", self.cache).exists())
        command.assert_not_called()
        self.assertEqual((helper._count, len(logged.records)), (3, 1), "fetch, sign in; then sign in at once")
        self.assertIn("vid0aaaa is asked for signed in", logged.output[0])

    def test_cookies_that_do_not_sign_in_are_told_of_by_the_helper_too(self) -> None:
        self.cookies.write_text("# Netscape HTTP Cookie File\n")
        helper = self.helper(signed_in=False)
        with mock.patch.object(music, "_helper", helper), mock.patch.object(music, "_run_ytdlp") as command, self.assertLogs("velody.music", "WARNING"):
            for song in ("vid0aaaa", "vid1aaaa"):
                with self.assertRaises(music.SignInRequired) as refused:
                    prepare(song, self.cache)
                self.assertTrue(refused.exception.signed)
        command.assert_not_called()
        self.assertEqual(helper._count, 3)

    def test_youtubes_words_on_the_command_line_are_told_apart(self) -> None:
        for said, kind in (("ERROR: [youtube] vid0aaaa: Sign in to confirm you’re not a bot. This helps protect our community.", music.SignInRequired),
                           ("ERROR: [youtube] vid0aaaa: Video unavailable", MusicError)):
            done = subprocess.CompletedProcess(("yt-dlp", "--version"), 1, "", said)
            with mock.patch.object(music.subprocess, "run", return_value=done), self.assertRaises(kind) as failed:
                music._run_ytdlp(["--version"], None)
            self.assertIs(type(failed.exception), kind)

    def test_a_line_of_his_cookie_file_is_never_repeated_and_a_refusal_far_down_is_still_seen(self) -> None:
        """yt-dlp prints the whole line of a cookie file that it cannot read (measured with 2026.12.12)."""
        unread = "WARNING: skipping cookie file entry due to invalid length 1: '.youtube.com TRUE / TRUE 0 SID s3cret'\n"
        for said, kind in ((unread + "WARNING: [youtube] nothing of note\n" * 20 + "ERROR: [youtube] vid0aaaa: Sign in to confirm you’re not a bot.", music.SignInRequired),
                           ("ERROR: invalid Netscape format cookies file 'c.txt': '.youtube.com\\tFALSE\\t/\\ts3cret'", MusicError)):
            done = subprocess.CompletedProcess(("yt-dlp",), 1, "", said)
            with mock.patch.object(music.subprocess, "run", return_value=done), self.assertRaises(kind) as failed:
                music._run_ytdlp(["--cookies", str(self.cookies)], None)
            self.assertNotIn("s3cret", str(failed.exception))

    def test_a_computer_that_has_just_started_has_not_been_refused(self) -> None:
        """The clock that counts may stand near nothing then."""
        subprocess.run([sys.executable, "-c", "import time, music; time.monotonic = lambda: 10.0; assert not music.refused()"],
                       cwd=Path(music.__file__).parent, check=True)

    def test_without_a_file_of_his_the_cookies_come_from_the_mac(self) -> None:
        """2026-12-26: "맥에 있는것으로 해줘"."""
        calls: list[list[str]] = []
        with self.mac() as mac:
            self.assertTrue(prepare("vid0aaaa", cache_dir=self.cache, runner=self.ytdlp(self.signed, calls)).exists())
            self.assertTrue(prepare("vid1aaaa", cache_dir=self.cache, runner=self.ytdlp(self.signed, calls)).exists())
        self.assertEqual(self.of(calls), ["anybody", "the Mac", "the Mac"])
        mac.assert_called_once()
        self.assertFalse(self.cookies.exists())

    def test_a_file_of_his_that_is_let_in_no_more_stays_as_it_is_and_the_mac_is_asked(self) -> None:
        self.cookies.write_text("# Netscape HTTP Cookie File\n# his own\n")
        os.utime(self.cookies, (1, 1))
        calls: list[list[str]] = []
        ytdlp = self.ytdlp(lambda args: str(self.macs) in args, calls)
        with self.mac():
            prepare("vid0aaaa", cache_dir=self.cache, runner=ytdlp)
            prepare("vid1aaaa", cache_dir=self.cache, runner=ytdlp)
        self.assertEqual(self.of(calls), ["anybody", "his file", "the Mac", "the Mac"], "what was written last goes first")
        self.assertIn("# his own", self.cookies.read_text())

    def test_a_file_he_has_exported_since_goes_before_the_macs(self) -> None:
        self.macs.write_text("# Netscape HTTP Cookie File\n")
        os.utime(self.macs, (1, 1))
        self.cookies.write_text("# Netscape HTTP Cookie File\n")
        calls: list[list[str]] = []
        with self.mac() as mac:
            prepare("vid0aaaa", cache_dir=self.cache, runner=self.ytdlp(self.signed, calls))
        self.assertEqual(self.of(calls), ["anybody", "his file"])
        mac.assert_not_called()

    def test_a_mac_that_brings_nothing_is_not_asked_for_every_song(self) -> None:
        calls: list[list[str]] = []
        ytdlp = self.ytdlp(self.signed, calls)
        with self.mac(brings=False) as mac:
            for seconds, asked in ((0, 1), (music.REFRESH_S / 2, 1), (2 * music.REFRESH_S, 2)):
                with self.after(seconds), self.assertRaises(music.SignInRequired) as refused:
                    prepare("vid0aaaa", cache_dir=self.cache, runner=ytdlp)
                self.assertEqual((mac.call_count, refused.exception.signed), (asked, False))
        self.assertEqual(self.of(calls), ["anybody"] * 3)

    def test_two_songs_refused_at_once_both_have_the_cookies_the_mac_brings_once(self) -> None:
        calls: list[list[str]] = []
        both, served = threading.Barrier(2, timeout=5), self.ytdlp(self.signed, calls)

        def ytdlp(args):
            if not self.signed(args):
                both.wait()
            return served(args)
        with self.mac(takes=0.3) as mac, ThreadPoolExecutor(2) as pool:
            songs = list(pool.map(lambda song: prepare(song, cache_dir=self.cache, runner=ytdlp), ("vid0aaaa", "vid1aaaa")))
        self.assertTrue(all(song.exists() for song in songs))
        mac.assert_called_once()


class MacCookiesTest(unittest.TestCase):
    """What the browser on his Mac tells, played by a script that prints it as ego-browser does over ssh: on the error output."""
    SID = {"name": "SID", "value": "s3cret", "domain": ".youtube.com", "path": "/", "secure": True, "expires": 2000000000.5}
    HERE = {"name": "YSC", "value": "y", "domain": "www.youtube.com", "path": "/x", "secure": False, "expires": -1}

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.browser, self.his, self.macs = (Path(folder.name) / name for name in ("ego-browser", "velody/youtube-cookies.txt", "velody/youtube-cookies-mac.txt"))
        patch = mock.patch.multiple(music, COOKIE_FILE=self.his, MAC_COOKIES=self.macs, EGO_BROWSER=str(self.browser))
        patch.start()
        self.addCleanup(patch.stop)

    def tells(self, script: str) -> None:
        self.browser.write_text(f"#!/bin/sh\ncat >/dev/null\n{script}\n")
        self.browser.chmod(0o755)

    def test_they_are_put_into_a_file_of_their_own_that_only_he_can_read(self) -> None:
        self.tells(f"echo 'VELODY_COOKIES:{json.dumps([self.HERE, self.SID])}' >&2")
        with self.assertLogs("velody.music", "INFO") as logged:
            self.assertTrue(music.refresh_cookies_from_mac())
        self.assertEqual(self.macs.read_text().splitlines(), ["# Netscape HTTP Cookie File", ".youtube.com\tTRUE\t/\tTRUE\t2000000000\tSID\ts3cret",
                                                              "www.youtube.com\tFALSE\t/x\tFALSE\t0\tYSC\ty"])
        self.assertEqual((self.macs.stat().st_mode & 0o777, sorted(self.macs.parent.iterdir())), (0o600, [self.macs]))
        self.assertNotIn("s3cret", " ".join(logged.output))
        self.assertFalse(music.refresh_cookies_from_mac(), "the same ones have just been refused")

    def test_a_mac_that_has_none_leaves_what_is_here(self) -> None:
        for script in (f"echo 'VELODY_COOKIES:{json.dumps([self.HERE])}'", "echo 'VELODY_COOKIES:[{\"name\": \"SID\", \"value\": \"s3cr' >&2",
                       "echo 'ssh: connect to host localhost port 2222: Connection refused' >&2; exit 255", "exec sleep 5"):
            self.tells(script)
            with self.subTest(script=script), mock.patch.object(music, "REFRESH_TIMEOUT_S", 0.5), self.assertLogs("velody.music", "WARNING") as logged:
                self.assertFalse(music.refresh_cookies_from_mac())
                self.assertNotIn("s3cr", " ".join(logged.output))
                self.assertFalse(self.macs.exists())
        self.browser.unlink()
        self.assertFalse(music.refresh_cookies_from_mac(), "a computer without that command")


LRC = """[ar:아이유]
[ti:좋은 날]
[00:12.34] 좋은 날이야
[00:15.00]
[00:17.50]첫 줄
[01:02.10] 둘째 줄
"""


class LyricsTest(unittest.TestCase):
    def test_get_synced_lyrics_and_clean_query(self) -> None:
        seen = []

        def fetch(url):
            seen.append(url)
            return {"syncedLyrics": LRC}

        lines = lyrics("IU - 좋은 날 (Official Audio) [MV] Lyrics feat. Someone", "아이유 - Topic", 220000, fetch=fetch)
        self.assertEqual(
            lines,
            [
                {"t_ms": 12340, "text": "좋은 날이야"},
                {"t_ms": 17500, "text": "첫 줄"},
                {"t_ms": 62100, "text": "둘째 줄"},
            ],
        )
        url = next(url for url in seen if url.startswith("https://lrclib.net/api/get?"))
        q = parse_qs(urlparse(url).query)
        self.assertEqual(q["track_name"], ["IU - 좋은 날"])
        self.assertEqual(q["artist_name"], ["아이유"])
        self.assertEqual(q["duration"], ["220"])

    def test_falls_back_to_search_when_get_fails(self) -> None:
        seen = []

        def fetch(url):
            seen.append(url)
            if "/api/get" in url:
                raise RuntimeError("404")
            return [
                {"trackName": "반짝반짝", "duration": 220, "syncedLyrics": None},
                {"trackName": "반짝반짝", "duration": 220, "syncedLyrics": "[00:01.50] 반짝\n[00:03.00] 반짝"},
            ]

        lines = lyrics("반짝반짝", "아이유", 220000, fetch=fetch)
        self.assertEqual(lines, [{"t_ms": 1500, "text": "반짝"}, {"t_ms": 3000, "text": "반짝"}])
        self.assertTrue(any(url.startswith("https://lrclib.net/api/search?q=") for url in seen))

    def test_search_prefers_duration_match(self) -> None:
        def fetch(url):
            if "/api/get" in url:
                return {}
            return [
                {"duration": 100, "syncedLyrics": "[00:01.00] wrong"},
                {"duration": 221, "syncedLyrics": "[00:02.00] right"},
            ]

        lines = lyrics("제목", "가수", 220500, fetch=fetch)
        self.assertEqual(lines, [{"t_ms": 2000, "text": "right"}])

    def test_artist_dash_title_from_fan_upload(self) -> None:
        from urllib.parse import parse_qs, urlparse

        def fetch(url):
            q = parse_qs(urlparse(url).query)
            if "/api/get" in url and q.get("track_name") == ["좋은 날"] and q.get("artist_name", [""])[0].startswith("아이유"):
                return {"syncedLyrics": "[00:15.97] 어쩜 이렇게 하늘은 더 파란 건지"}
            return [] if "/api/search" in url else None

        lines = music.lyrics("아이유(IU) - 좋은 날 [가사/Lyrics]", "웅키", 236000, fetch=fetch)
        self.assertEqual(lines, [{"t_ms": 15970, "text": "어쩜 이렇게 하늘은 더 파란 건지"}])

    def test_none_when_nobody_has_them(self) -> None:
        self.assertIsNone(lyrics("제목", "가수", 100000, fetch=lambda url: {} if "/api/get" in url else []))

    def test_multiple_timestamps_and_milliseconds(self) -> None:
        def fetch(url):
            return {"syncedLyrics": "[00:10.00][00:20.000] 반복\n[00:30] 짧은"}

        lines = lyrics("t", "a", 60000, fetch=fetch)
        self.assertEqual(
            lines,
            [
                {"t_ms": 10000, "text": "반복"},
                {"t_ms": 20000, "text": "반복"},
                {"t_ms": 30000, "text": "짧은"},
            ],
        )



def found(synced: str | None = None, plain: str | None = None, duration: float = 60) -> dict:
    return {"duration": duration, "syncedLyrics": synced, "plainLyrics": plain}


class SourcesTest(unittest.TestCase):
    """2026-12-23: the lyrics came after 8.8 seconds, one look-up after the other, and were thrown away."""
    KOREAN = "새끼손가락 건 약속은 안 했지만\n졌잖아 우리 사이에 남은 신호\n그때 아이스티는 내 맛 최애였잖아\n맞잖아 나만 몰랐던 이야기"
    ROMANISED = ("[00:12.00]Saekkisongarak geon yaksogeun an haetjiman\n[00:17.00]Jyeotjana uri saie nameun sinho\n"
                 "[00:19.00]Geuttae aiseutineun nae mat choeaeyeotjana\n[00:23.00]Matjana naman mollatdeon iyagi")
    ENGLISH = "[00:01.00]Don't cry, snowman, not in front of me\n[00:04.00]Who'll catch your tears if you can't catch me"

    def synced(self, text: str, start: int = 10) -> str:
        return "".join(f"[00:{start + 3 * n}.00]{line}\n" for n, line in enumerate(text.splitlines()))

    def best(self, *items, page: str = "", **kw):
        return lyrics("제목", "가수", 60000, fetch=lambda url: {} if "/api/get" in url else list(items), search=lambda query: page,
                      read=kw.get("read", mock.Mock(side_effect=AssertionError("a model was asked"))))

    def test_every_look_up_goes_out_at_once(self) -> None:
        together = threading.Barrier(4)  # two names, by `get` and by search: whoever came one after the other would break it

        def fetch(url):
            together.wait(5)
            return found(plain=self.KOREAN) if "/api/get" in url else []

        self.assertEqual(len(lyrics("밤편지 (Through the Night)", "", 60000, fetch=lambda url: fetch(url) if "bug" not in url else [])), 4)

    def test_the_songs_own_script_comes_before_its_romanisation(self) -> None:
        self.assertEqual(self.best(found(self.ROMANISED), found(None, self.KOREAN), found(self.synced(self.KOREAN), duration=62))[0],
                         {"t_ms": 10000, "text": "새끼손가락 건 약속은 안 했지만"})
        self.assertEqual(self.best(found(self.ROMANISED), found(None, self.KOREAN))[0], {"text": "새끼손가락 건 약속은 안 했지만"})

    def test_a_song_of_which_only_a_romanisation_is_known_has_no_lyrics_until_somebody_has_them(self) -> None:
        with self.assertLogs("velody.music", "INFO") as told:
            self.assertIsNone(self.best(found(self.ROMANISED)))
        self.assertIn("only a romanisation is known: Saekkisongarak", told.output[0])
        self.assertEqual(self.best(found(self.ROMANISED), page=f"### 가사\n{self.KOREAN}")[0]["text"], "새끼손가락 건 약속은 안 했지만")

    def test_a_romanised_entry_never_wins_over_the_same_words_in_hangul(self) -> None:
        """2026-12-23, NEON by A2O LITE, 208 s: `get` brings entry 39097199, romanised and half English, at once."""
        refrain = "[00:00.00]Neon and beyond, that's what we on and beyond, yup\n[00:03.00]Grab a hold on to something tight\n"
        there = threading.Event()

        def fetch(url):
            if "/api/get" in url:
                threading.Timer(0.05, there.set).start()
                return found(refrain + self.ROMANISED, duration=208)
            there.wait(5)
            return [found(refrain + self.ROMANISED, duration=196), found(refrain + self.synced(self.KOREAN), duration=208)]

        got = lyrics("NEON", "A2O LITE", 208000, fetch=fetch, search=lambda query: "")
        self.assertEqual([line["text"] for line in got][1:3], ["Grab a hold on to something tight", "새끼손가락 건 약속은 안 했지만"])

    def test_a_translation_does_not_win_over_the_words_that_are_sung(self) -> None:
        """Despacito has one entry in Chinese among twenty, a cover."""
        translated = "[00:01.00]울지 마 눈사람 내 앞에서는\n[00:04.00]날 잡지 못하면 누가 네 눈물을 잡아 주겠니"
        spanish = "[00:01.00]Sí, sabes que ya llevo un rato mirándote\n[00:04.00]Tengo que bailar contigo hoy"
        for sung in (self.ENGLISH, spanish):
            self.assertEqual(self.best(found(translated), found(sung), found(sung))[0]["text"], music.parse_lrc(sung)[0]["text"])

    def test_two_hands_confirm_and_copies_count_once(self) -> None:
        other = self.KOREAN.replace("졌잖아", "줬잖아")
        for items, confirmed, by in (([self.KOREAN, self.KOREAN], False, ["LRCLIB"]), ([self.KOREAN, other], True, ["LRCLIB x2"]),
                                     ([self.KOREAN, "아주 다른 노래의 첫 줄\n그리고 둘째 줄도 다르다"], False, ["LRCLIB"])):
            check = self.best(*(found(plain=text) for text in items)).check
            self.assertEqual((check["confirmed"], check["by"], check["script"]), (confirmed, by, "Hangul"))
            self.assertEqual(check["agreement"] > 0.7, confirmed)

    def test_line_breaks_do_not_make_other_words(self) -> None:
        self.assertTrue(self.best(found(plain=self.KOREAN), found(plain=self.KOREAN.replace("\n", " ", 1) + "!")).check["agreement"] == 0)
        joined = found(plain=self.KOREAN.replace("\n", " ", 1).replace("맛", "맘"))
        self.assertTrue(self.best(found(plain=self.KOREAN), joined).check["confirmed"])

    def test_every_line_is_as_most_have_it(self) -> None:
        odd, one, two = (self.KOREAN.replace("졌잖아", "줬잖아"), self.KOREAN.replace("맞잖아", "맞자나"), self.KOREAN.replace("최애였잖아", "최애였다"))
        got = self.best(found(self.synced(odd), duration=60), found(self.synced(one), duration=61), found(self.synced(two), duration=61))
        self.assertEqual([line["text"] for line in got], self.KOREAN.splitlines())

    def test_an_entry_of_another_song_by_the_artist_does_not_count(self) -> None:
        self.assertIsNone(self.best({"trackName": "다른 노래", **found(plain=self.KOREAN)}))
        self.assertIsNotNone(self.best({"trackName": "제목 (Title)", **found(plain=self.KOREAN)}))

    def test_the_web_and_a_model_are_asked_only_when_the_store_has_nothing(self) -> None:
        search = mock.Mock(return_value="a page without any heading")
        read = mock.Mock(return_value=["첫 줄", "둘째 줄"])
        lyrics("제목", "가수", 60000, fetch=lambda url: found(plain=self.KOREAN), search=search, read=read)
        self.assertEqual((search.call_count, read.call_count), (0, 0))
        self.assertEqual(lyrics("제목", "가수", 60000, fetch=lambda url: [], search=search, read=read), [{"text": "첫 줄"}, {"text": "둘째 줄"}])

    def test_a_look_up_that_hangs_is_not_waited_for(self) -> None:
        over = threading.Event()
        self.addCleanup(over.set)
        with mock.patch.object(music, "SOURCES_S", 0.1):
            began = time.monotonic()
            got = lyrics("제목", "가수", 60000, fetch=lambda url: found(plain=self.KOREAN) if "/api/get" in url else over.wait(5) and [])
        self.assertEqual(len(got), 4)
        self.assertLess(time.monotonic() - began, 3)

    def test_a_web_search_without_quota_is_left_alone_until_it_is_back(self) -> None:
        refused = urllib.error.HTTPError("https://search", 429, "rate limit", {"Retry-After": "3356"}, None)
        with mock.patch("urllib.request.urlopen", side_effect=refused) as line, mock.patch.object(music, "_search_rests", 0.0), \
                self.assertLogs("velody.music", "WARNING") as told:
            self.assertEqual([music._search_lyrics("NEON"), music._search_lyrics("NEON")], ["", ""])
        self.assertEqual((line.call_count, len(told.output)), (1, 1))

    def test_labels_and_markup_are_not_lyrics(self) -> None:
        for line in ("[Intro]", "[Verse 1: Jimin]", "\\[Chorus]", "(Chorus)", "Verse 2", "Chorus:", "(Hook x2)", "후렴", "**[Bridge]**",
                     "_[Romanized:]_", "작사: 아이유", "♪", "**"):
            self.assertEqual(music._lyric(line), "", line)
        for line, sung in (("**체포하겠어**", "체포하겠어"), ("(Don't you run away)", "(Don't you run away)"), ("F*ck that", "F*ck that"),
                           ("Bridge over troubled water", "Bridge over troubled water"), ("Drop it", "Drop it"), ("Break", "Break"),
                           ("[원희] _상냥하게_ (**Yeah**)", "상냥하게 (Yeah)"), ("[jelly, smelly](https://genius.com/421/x)", "jelly, smelly")):
            self.assertEqual(music._lyric(line), sung)
        marked = "[00:01.00][Verse 1]\n[00:02.00]첫 줄\n[00:03.00]Chorus:\n[00:04.00]**둘째 줄**"
        self.assertEqual(self.best(found(marked)), [{"t_ms": 2000, "text": "첫 줄"}, {"t_ms": 4000, "text": "둘째 줄"}])
        page = '## "You\'re Under Arrest (체포하겠어)" 가사\n\n**"You\'re Under Arrest (체포하겠어)"**\n_[Romanized:]_\n' + self.KOREAN
        self.assertEqual([line["text"] for line in lyrics("체포하겠어", "", 60000, fetch=lambda url: [], search=lambda query: page)], self.KOREAN.splitlines())

    def test_a_song_that_the_store_knows_under_another_name_is_asked_under_it(self) -> None:
        """2026-12-26, 체포하겠어: the store has it only as "You’re Under Arrest" and was never asked under that. All that was found was one hand's
        28 lines, which the ear refused by 1.16 against the 1.20 one hand needs."""
        other = "다른 손이 적은 줄 하나\n둘째 줄은 다르다\n셋째 줄도 다르다\n넷째 줄도 다르다"
        page = (f"ILLIT – 체포하겠어 (You’re Under Arrest) Lyrics | Genius Lyrics\nhttps://genius.com/Illit-youre-under-arrest-lyrics\n### 가사\n{other}\n\n"
                f"ILLIT (아일릿) - 체포하겠어 [가사/Lyrics]\nhttps://www.youtube.com/watch?v=bSavDIXZPJg\n{other}\n\n"
                "곡 정보>멜론\nhttps://www.melon.com/song/detail.htm?songId=603709840\n## 곡 정보\n**곡명** 체포하겠어")
        asked = []

        entries = [found(self.synced(text), duration=length) for text, length in
                   ((self.KOREAN.replace("맞잖아", "맞잖아요"), 181.5), (self.KOREAN, 181), (self.KOREAN.replace("졌잖아", "줬잖아"), 182))]  # three hands

        def fetch(url):
            q = parse_qs(urlparse(url).query)
            asked.append(q.get("track_name", q.get("q"))[0])
            return entries if q.get("track_name", [""])[0] == "You’re Under Arrest" else []

        got = lyrics("체포하겠어", "ILLIT", 182000, fetch=fetch, search=lambda query: page)
        self.assertEqual(([line["text"] for line in got], got[0]["t_ms"], got.check["by"]), (self.KOREAN.splitlines(), 10000, ["LRCLIB x3"]))
        self.assertEqual(sorted(set(asked)), sorted(["체포하겠어", "You’re Under Arrest", "체포하겠어 ILLIT", "You’re Under Arrest ILLIT"]))

    def test_nothing_else_in_brackets_is_taken_for_the_songs_other_name(self) -> None:
        """Nor the singer's other name, nor a language, nor "lyrics"."""
        for page, song, by in (("RESCENE (리센느) - LOVE ATTACK(러브어택) [가사 | Lyrics] - YouTube\nhttps://www.youtube.com/watch?v=abc123\n### 가사\n"
                                "Feeling love attack!\n\nRESCENE - Love Attack (Color Coded Lyrics) (English Translation)\nhttps://a.b/2\n### 가사\nFeeling love attack!",
                                "LOVE ATTACK(러브어택)", "슬랴+"),
                               ("ILLIT - \"You're Under Arrest (체포하겠어)\" 가사 | Lyrics at AZLyrics.com\nhttps://a.b/3\n### 가사\n다른 줄", "체포하겠어", "ILLIT"),
                               ("Red Velvet (레드벨벳) (レッドベルベット) Psycho (사이코)\nhttps://a.b/4\n### 가사\n다른 줄", "Psycho (사이코)", "Red Velvet")):
            self.assertEqual(music._otherwise(page, music._called(song), by), [])
        titles = ("ILLIT – 체포하겠어 (You’re Under Arrest) Lyrics | Genius Lyrics", "ILLIT (아일릿) '체포하겠어 (You’re Under Arrest)’ Official MV",
                  "ILLIT – (체포하겠어) (You’re Under Arrest) Lyrics", "체포하겠어 lyrics (Youre Under Arrest) – ILLIT | Plyric",
                  "ILLIT (아일릿) - 체포하겠어 (You’re Under Arrest) [Color Coded Lyrics]")
        self.assertEqual(music._otherwise("\n\n".join(f"{title}\nhttps://a.b/{n}\n### 가사\n첫 줄" for n, title in enumerate(titles)), music._called("체포하겠어"), "ILLIT"),
                         ["You’re Under Arrest"])

    def test_the_webs_words_are_not_held_back_by_a_store_that_hangs_under_another_name(self) -> None:
        over = threading.Event()
        self.addCleanup(over.set)
        page = f"ILLIT – 체포하겠어 (You’re Under Arrest) Lyrics | Genius Lyrics\nhttps://genius.com/x\n### 가사\n{self.KOREAN}"

        def fetch(url):
            if parse_qs(urlparse(url).query).get("track_name", [""])[0] == "You’re Under Arrest":
                over.wait(5)
            return []

        with mock.patch.object(music, "SOURCES_S", 0.1):
            began = time.monotonic()
            got = lyrics("체포하겠어", "ILLIT", 60000, fetch=fetch, search=lambda query: page)
        self.assertEqual([line["text"] for line in got], self.KOREAN.splitlines())
        self.assertLess(time.monotonic() - began, 3)

    def test_where_the_web_has_nothing_the_store_is_waited_for(self) -> None:
        page = "ILLIT – 체포하겠어 (You’re Under Arrest) Lyrics | Genius Lyrics\nhttps://genius.com/x\nnothing is written here"

        def fetch(url):
            if parse_qs(urlparse(url).query).get("track_name", [""])[0] == "You’re Under Arrest":
                time.sleep(0.3)  # longer than the wait that holds back words the web already has
                return [found(self.synced(self.KOREAN))]
            return []

        with mock.patch.object(music, "SOURCES_S", 0.1):
            got = lyrics("체포하겠어", "ILLIT", 60000, fetch=fetch, search=lambda query: page)
        self.assertEqual([line["text"] for line in got], self.KOREAN.splitlines())


class OtherLyricsTest(unittest.TestCase):
    TRACK = {"id": "mL_ixGah8Bw", "title": "Alfie", "artist": "ILLIT", "duration_ms": 160000,
             "video": {"title": "Oh! Alfie - RUN-AWAY!", "channel": "Oh! Alfie"}}
    OWN = ["Yeah, you're touching on me in the front", "With your lover in the back", "Yeah, we go tit-for-tat", "This game ain't built to last"]
    WRONG = [{"text": f"another song altogether, number {n}"} for n in range(5)]

    def test_the_videos_own_words_and_name_are_looked_up(self) -> None:
        def fetch(url):
            q = parse_qs(urlparse(url).query)
            name = q.get("track_name", [""])[0], q.get("artist_name", [""])[0]
            if name == ("RUN-AWAY!", "Oh! Alfie"):
                return found(plain="run\nrun away\nfrom me\nbaby")
            return found(plain="\n".join(line["text"] for line in self.WRONG)) if name == ("Alfie", "ILLIT") else []

        info = {"description": "SHOT BY ME\n\nLyrics:\n" + "\n".join(self.OWN) + "\n\n#music\nhttps://example.com"}
        got, silent = music.other_lyrics(self.TRACK, [self.WRONG], fetch, runner=lambda args: json.dumps(info))
        self.assertEqual([([line["text"] for line in lines], lines.check["by"]) for lines in got],
                         [(self.OWN, ["the video"]), (["run", "run away", "from me", "baby"], ["LRCLIB"])])
        self.assertEqual(silent, [])

    def test_subtitles_that_somebody_wrote_count_and_automatic_ones_do_not(self) -> None:
        def fetch(url):
            if not url.startswith("https://subs/"):
                return []
            self.assertEqual(url, "https://subs/en")
            return {"events": [{"tStartMs": 1000 * n, "segs": [{"utf8": text}]} for n, text in enumerate(["[Music]", *self.OWN])]}

        kinds = lambda name: [{"ext": "vtt", "url": "x"}, {"ext": "json3", "url": f"https://subs/{name}"}]  # noqa: E731
        info = {"subtitles": {"en": kinds("en"), "live_chat": kinds("chat")}, "automatic_captions": {"ko": kinds("auto")},
                "description": "Lyrics:\n" + "\n".join([*self.OWN[:3], "This game is not built to last"])}
        got, _ = music.other_lyrics(self.TRACK, [], fetch, runner=lambda args: json.dumps(info))
        self.assertEqual((len(got), got[0][0], got[0].check["confirmed"]), (1, {"t_ms": 1000, "text": self.OWN[0]}, True))
        self.assertEqual(sorted(got[0].check["by"]), ["its subtitles", "the video"])

    def test_sources_that_do_not_answer_are_named(self) -> None:
        with mock.patch.object(music, "_search_rests", time.monotonic() + 100):
            got, silent = music.other_lyrics(self.TRACK, [], lambda url: found(plain="run\naway") if "/api/get" in url else [],
                                             search=lambda query: "", runner=mock.Mock(side_effect=OSError))
        self.assertEqual((got, silent), ([[{"text": "run"}, {"text": "away"}]], ["the video", "the web"]))

    def test_the_same_words_come_back_only_when_the_ear_doubted_them_and_two_hands_wrote_them(self) -> None:
        """2026-12-26, 체포하겠어: one hand's words were refused by 1.16 against 1.20, and when the web later had them twice they were thrown away as
        the refused ones. What the ear refused outright stays away, whoever writes it."""
        wrong = [{"text": line["text"]} for line in self.WRONG]
        alike = "\n".join([*(line["text"] for line in self.WRONG[:-1]), self.WRONG[-1]["text"] + "이"])

        def store(hands: int):
            def fetch(url):
                q = parse_qs(urlparse(url).query)
                if (q.get("track_name", [""])[0], q.get("artist_name", [""])[0]) != ("Alfie", "ILLIT"):
                    return []
                return [found(plain="\n".join(line["text"] for line in self.WRONG))] + ([found(plain=alike)] if hands == 2 else [])
            return fetch

        for refused, doubted, hands, welcome in (([wrong], [], 2, False), ([], [wrong], 1, False), ([], [wrong], 2, True), ([wrong], [wrong], 2, False)):
            with self.subTest(refused=bool(refused), doubted=bool(doubted), hands=hands):
                got, silent = music.other_lyrics(self.TRACK, refused, store(hands), search=lambda query: "", runner=lambda args: json.dumps({}), doubted=doubted)
                self.assertEqual(([lines.check["confirmed"] for lines in got], silent), ([True] if welcome else [], []))


def video(title: str, channel: str) -> dict:
    return {"id": title, "title": title, "artist": channel}


class FittingTest(unittest.TestCase):
    """2026-12-23: for ILLIT's "Alfie" the boss heard "RUN-AWAY!" by a band called Oh! Alfie. All of these are real videos."""

    def test_the_song_by_the_artist_is_recognised(self) -> None:
        for title, artist, name, channel in (
                ("You're Under Arrest", "ILLIT", "ILLIT (아일릿) '체포하겠어 (You’re Under Arrest)' (Color Coded Lyrics)", "Jaeguchi"),
                ("체포하겠어", "ILLIT", "아일릿(ILLIT) - 체포하겠어 [가사/Lyrics]", "웅키"),
                ("밤편지", "아이유", "[MV] IU(아이유) _ Through the Night(밤편지)", "1theK (원더케이)"),
                ("겨울잠", "아이유", "[IU] '겨울잠 (Winter Sleep)' Live Clip", "이지금 [IU Official]"),
                ("Love wins all", "아이유", "IU 'Love wins all' MV", "이지금 [IU Official]"),
                ("Dynamite", "방탄소년단", "BTS - Dynamite (Lyrics)", "Cakes & Eclairs"),
                ("LOVE ATTACK", "리센느", "LOVE ATTACK - RESCENE (리센느) [가사/Lyrics]", "리리카Lyrica"),
                ("Snowman", "Sia", "(🎄크리스마스 캐롤) ☃️ Snowman - Sia [가사/해석/lyrics] 시아", "고막청소"),
                ("첫눈", "EXO", "EXO(엑소) - 첫 눈 [가사/Lyrics]", "웅키"),
                ("APT.", "로제", "❤️ ROSÉ & Bruno Mars - APT. [Eng/Han Lyrics]", "기몽초 ɢɪᴍᴏɴɢᴄʜᴏ"),
                ("일 안 해도 돼", "스윙스", "Forget about Work (일 안 해도 돼) (feat.Dok2, The Quiett, Dana)", "Swings"),
                ("Halo", "Beyoncé", "Beyonce - Halo (한국어 가사/해석/자막)", "orange jellybean"),
                ("Alfie", "Burt Bacharach", "Alfie", "Burt Bacharach"),
                ("夜に駆ける", "YOASOBI", "YOASOBI - Yoru ni Kakeru 「夜に駆ける」Lyrics [Kan/Rom/Eng]", "mimanimi"),
                ("RUN-AWAY!", "Oh! Alfie", "Oh! Alfie - RUN-AWAY!", "Oh! Alfie")):
            self.assertIsNotNone(music.fitting([video(name, channel)], title, artist), name)

    def test_another_song_or_another_artist_is_not(self) -> None:
        for title, artist, name, channel in (
                ("Alfie", "ILLIT", "Oh! Alfie - RUN-AWAY!", "Oh! Alfie"),
                ("Alfie", "Oh! Alfie", "Oh! Alfie - RUN-AWAY!", "Oh! Alfie"),
                ("Alfie", "ILLIT", "Burt Bacharach - Alfie (with lyrics/한글)", "Dharma"),
                ("Alfie", "ILLIT", "Alfie Castley - Killer, Baby (Official Audio)", "Alfie Castley"),
                ("RUN-AWAY!", "Oh! Alfie", "Runaway by Del Shannon | Missioned Souls | Family Band Studio Cover", "Missioned Souls"),
                ("Alfie", "ILLIT", "ILLIT (아일릿) 'Aim High' @GLITTERDAY IN SEOUL", "ILLIT"),
                ("Snow", "Sia", "Sia - Snowman [Official Video]", "Sia"),
                ("Psycho", "레드벨벳", "NewJeans (뉴진스) - Ditto [가사/Lyrics]", "웅키"),
                ("Ditto", "아이유", "NewJeans (뉴진스) - Ditto [가사/Lyrics]", "웅키"),
                ("Perfect", "Sia", "Ed Sheeran - Perfect (Official Music Video)", "Ed Sheeran"),
                ("밤편지", "윤하", "아이유 - 밤편지 [유희열의 스케치북]", "KBS Kpop")):
            self.assertIsNone(music.fitting([video(name, channel)], title, artist), name)

    def test_a_named_artist_is_preferred_and_anyone_will_do_only_on_request(self) -> None:
        cover, other_script, own = (video("Burt Bacharach - Alfie", "Dharma"), video("아일릿 - Alfie [가사]", "웅키"), video("ILLIT - Alfie", "웅키"))
        self.assertIs(music.fitting([cover, other_script, own], "Alfie", "ILLIT"), own)
        self.assertIs(music.fitting([cover, other_script], "Alfie", "ILLIT"), other_script)
        self.assertIsNone(music.fitting([cover], "Alfie", "ILLIT"))
        self.assertIs(music.fitting([cover], "Alfie", "ILLIT", by_anyone=True), cover)
        self.assertIsNone(music.fitting([video("Oh! Alfie - RUN-AWAY!", "Oh! Alfie")], "Alfie", "ILLIT", by_anyone=True))


class UploadTest(unittest.TestCase):
    """Which of the videos found with his words may be played without a search for the song itself (#156)."""

    def track(self, title, artist="fan", seconds=200):
        return {"id": title, "title": title, "artist": artist, "duration_ms": seconds * 1000}

    def test_only_the_record_counts(self) -> None:
        for title, counts in (("듀스 - 여름 안에서 [가사/Lyrics]", True), ("The Weeknd - Save Your Tears (Official Audio)", True), ("TXT 'Angel Bite' Official MV", False),
                              ("Angel Bite sung by TXT's lyricist", False), ("TOMORROW X TOGETHER - Angel Bite - Line Distribution + Lyrics", False), ("밤편지 커버 (가사)", False),
                              ("The Weeknd & Ariana Grande - Save Your Tears (Remix) (Lyrics)", False), ("2026 SBS 가요대전", False)):
            self.assertEqual(music.sung(self.track(title)), counts, title)

    def test_a_with_in_the_name_of_a_song_is_no_guest(self) -> None:
        video = self.track("BTS (방탄소년단) - Boy With Luv (작은 것들을 위한 시) feat. Halsey (Color Coded Lyrics Eng/Rom/Han/가사)", "Jaeguchi")
        self.assertIs(music.fitting([video], "작은 것들을 위한 시 (Boy With Luv) (feat. Halsey)", "방탄소년단"), video)
        self.assertIsNotNone(music.fitting([self.track("ZICO - SPOT! [가사]")], "SPOT! (with JENNIE)", "ZICO"))

    def test_a_mash_up_is_none_of_its_songs(self) -> None:
        """Measured, 2026-12-24: he was understood as "르세라핌 하우스윗", and heard three bands at once."""
        mixed, song = self.track("NewJeans x ILLIT x LE SSERAFIM – How Sweet / Magnetic / Perfect Night / ETA MASHUP"), self.track("NewJeans (뉴진스) - How Sweet [가사/Lyrics]")
        self.assertIs(music.fitting([mixed, song], "How Sweet", "LE SSERAFIM", by_anyone=True), song)
        self.assertIsNone(music.fitting([mixed], "How Sweet", "LE SSERAFIM", by_anyone=True))

    def test_certain_is_only_where_the_artist_is_named(self) -> None:
        other = self.track("서연 - 여름 안에서 [가사/Lyrics]")
        self.assertIs(music.fitting([other], "여름 안에서", "DEUX"), other)
        self.assertIsNone(music.fitting([other], "여름 안에서", "DEUX", certain=True))


class HelperTest(unittest.TestCase):
    """yt-dlp as a process that stays. Played by a few lines that answer in its place."""

    def helper(self, answers: str) -> music.Helper:
        helper = music.Helper((sys.executable, "-uc", f"import sys, json, time\nfor line in sys.stdin:\n    n, do, what, more = json.loads(line)\n    {answers}"))
        self.addCleanup(lambda: helper._process and helper._process.kill())
        return helper

    def test_answers_come_to_who_has_asked_in_any_order(self) -> None:
        helper = self.helper("held = globals().setdefault('held', []); held.append((n, what)); len(held) == 2 and [print(json.dumps([n, True, what])) for n, what in reversed(held)]")
        with ThreadPoolExecutor(2) as pool:
            self.assertEqual(list(pool.map(lambda what: helper.ask("search", what, 1, 5), ("a", "b"))), ["a", "b"])

    def test_one_that_dies_or_hangs_is_an_error_and_the_next_request_has_a_new_one(self) -> None:
        for answers, limit in (("sys.exit() if what == 'bad' else print(json.dumps([n, True, what]))", 5), ("time.sleep(60) if what == 'bad' else print(json.dumps([n, True, what]))", 0.5)):
            helper = self.helper(answers)
            self.assertEqual(helper.ask("search", "good", 1, 5), "good")
            with self.assertRaises(music.MusicError):
                helper.ask("search", "bad", 1, limit)
            self.assertEqual(helper.ask("search", "good", 1, 5), "good")

    def test_a_refusal_that_the_helper_reports_is_told_apart(self) -> None:
        helper = self.helper('print(json.dumps([n, False, "yt-dlp failed: ERROR: [youtube] x: Sign in to confirm you’re not a bot. This helps protect our community."]))')
        with self.assertRaises(music.SignInRequired):
            helper.ask("fetch", "x", "p")

    def test_what_the_helper_cannot_do_the_command_line_does(self) -> None:
        broken = music.Helper(("/nonexistent",))
        asked = []

        def ytdlp(args, runner):
            asked.append(args[-1])
            if "-o" in args:
                Path(args[args.index("-o") + 1].replace("%(ext)s", "m4a")).write_bytes(b"x")
            return search_json([{"id": "a", "title": "Song", "uploader": "X", "duration": 200}])

        with mock.patch.object(music, "_helper", broken), mock.patch.object(music, "_run_ytdlp", ytdlp), tempfile.TemporaryDirectory() as folder, self.assertLogs("velody.music", "WARNING"):
            self.assertEqual([t["id"] for t in music.search("words", 3)], ["a"])
            self.assertTrue(music.prepare("vid0aaaa", folder).exists())
        self.assertEqual(asked, ["ytsearch3:words", "https://www.youtube.com/watch?v=vid0aaaa"])


class WebLyricsTest(unittest.TestCase):
    REFERENCE = """RESCENE (리센느) - LOVE ATTACK(러브어택) [가사 | Lyrics] - YouTube
https://www.youtube.com/watch?v=abc123

##### 가사
프린트 가사오류신고
[전체선택]() [프린트]()
Feeling love attack!
시선을 끌어
걸음마다 리듬이 번져
(때를 기다려)
완벽하게 어울려
LOVE ATTACK(러브어택) - 03:02

음악, 그리고 설레임 - 지니
https://www.genie.co.kr/detail/songInfo?xgnm=123456
### 가사
Genie duplicate line one
Genie duplicate line two
Genie duplicate line three
Genie duplicate line four
"""
    EXPECTED_LINES = [
        "Feeling love attack!",
        "시선을 끌어",
        "걸음마다 리듬이 번져",
        "(때를 기다려)",
        "완벽하게 어울려",
    ]

    def test_the_lyrics_of_every_page_are_read_without_what_surrounds_them(self) -> None:
        genie = [f"Genie duplicate line {n}" for n in ("one", "two", "three", "four")]
        self.assertEqual(music._lyrics_from_reference(self.REFERENCE), [self.EXPECTED_LINES, genie])
        self.assertEqual(music._lyrics_from_reference("##### 가사\n한 줄\n둘째 줄"), [])

    def test_a_page_about_another_song_of_the_artist_is_not_read(self) -> None:
        """2026-12-23: for a song that nobody knows, 15 lines of another one were found and passed the ear with 0.33."""
        words = "\n".join(self.EXPECTED_LINES)
        for page, wanted in ((f"ILLIT - Magnetic Lyrics\nhttps://a.b/1\n### 가사\n{words}", None),
                             (f"ILLIT - Alfie Lyrics\nhttps://a.b/1\n### 가사\n{words}", self.EXPECTED_LINES),
                             (f"음악, 그리고 설레임 - 지니\nhttps://a.b/1\n## Alfie\n### 가사\n{words}", self.EXPECTED_LINES)):
            got = lyrics("Alfie", "ILLIT", 60000, fetch=lambda url: [], search=lambda query: page, read=lambda *a: [])
            self.assertEqual(got and [line["text"] for line in got], wanted)

    def test_the_web_is_asked_for_the_song_and_not_for_the_upload(self) -> None:
        queries = []

        def search(query):
            queries.append(query)
            return "" if len(queries) == 1 else self.REFERENCE

        got = lyrics("RESCENE (리센느) - LOVE ATTACK(러브어택) [가사 | Lyrics]", "슬랴+", 60000, fetch=lambda url: [], search=search)
        self.assertEqual(got, [{"text": line} for line in self.EXPECTED_LINES])
        self.assertEqual(queries, ["LOVE ATTACK(러브어택) RESCENE (리센느) 가사", "LOVE ATTACK(러브어택) RESCENE (리센느) lyrics"])

    def test_plain_lyrics_fallback_cleans_text_lines_when_web_is_empty(self) -> None:
        plain = "[ar:아이유]\n[00:00.00]\n[00:01.00] 첫 줄\n\n둘째 줄\n[ti:좋은 날]"

        def fetch(url):
            return {"syncedLyrics": None, "plainLyrics": plain} if "/api/get" in url else []

        result = lyrics(
            "좋은 날", "아이유", 60000, fetch=fetch,
            search=lambda q: "",
        )
        self.assertEqual(result, [{"text": "첫 줄"}, {"text": "둘째 줄"}])

    def test_plain_lyrics_fallback_from_lrclib_search_results(self) -> None:
        def fetch(url):
            if "/api/get" in url:
                return {}
            return [{"duration": 60, "syncedLyrics": None, "plainLyrics": "첫 줄\n\n둘째 줄"}]

        result = lyrics("제목", "가수", 60000, fetch=fetch, search=lambda q: "")
        self.assertEqual(result, [{"text": "첫 줄"}, {"text": "둘째 줄"}])

    def test_a_model_that_reads_a_page_badly_finds_nothing(self) -> None:
        import model_choice

        for reply in ("", "not json", "{}", '{"lines": "nope"}', TimeoutError("slow")):
            with self.subTest(reply=reply), mock.patch.object(model_choice, "ask", side_effect=[reply]):
                self.assertEqual(music._read_lyrics("좋은 날", "아이유", "ref"), [])
        with mock.patch.object(model_choice, "ask", return_value='{"lines": [" 첫 줄 ", "[Chorus]", "둘째 줄"]}'):
            self.assertEqual(music._read_lyrics("좋은 날", "아이유", "ref"), ["첫 줄", "둘째 줄"])


class AlbumTest(unittest.TestCase):
    """The shop names a Korean singer and her albums in Latin letters."""

    ALBUMS = [("송영주", "찬송 모음", 1, 9), ("Song Young Joo", "Jazz Meets Hymns", 12, 1), ("Song Young Joo", "Simplicity - Single", 1, 2), ("Song Young Joo", "Simplicity", 13, 3), ("Woong San", "Longing for Mother", 1, 4)]
    SONGS = [("Sky Blue", 1, 3), ("Spring Again", 1, 1), ("Encore", 2, 1), ("Awakening Morning", 1, 2)]

    def fetch(self, url):
        asked = parse_qs(urlparse(url).query)
        if "/search" in url:
            return {"results": [{"artistName": by, "collectionName": name, "trackCount": n, "collectionId": at, "releaseDate": "2026-10-19T07:00:00Z"} for by, name, n, at in self.ALBUMS]}
        self.opened = asked["id"]
        return {"results": [{"wrapperType": "collection"}, *({"kind": "song", "trackName": name, "artistName": "Song Young Joo", "discNumber": disc, "trackNumber": at, "trackTimeMillis": 1000} for name, disc, at in self.SONGS)]}

    def test_an_album_is_found_by_its_sound_and_its_songs_stand_in_order(self) -> None:
        for title in ("심플리시티", "Simplicity"):
            songs = music.album("송영주", title, fetch=self.fetch)
            self.assertEqual((self.opened, [song["title"] for song in songs]), (["3"], ["Spring Again", "Awakening Morning", "Sky Blue", "Encore"]), title)

    def test_an_album_of_another_name_is_chosen_from_the_list_or_not_at_all(self) -> None:
        given = []
        self.assertEqual(music.album("송영주", "재즈로 만난 찬송가", lambda names: given.append(names), fetch=self.fetch), [])
        self.assertTrue(any(name.startswith("Jazz Meets Hymns") for name in given[0]))
        self.assertFalse(any("Longing" in name for name in given[0]), "another singer's")
        self.assertTrue(music.album("송영주", "재즈로 만난 찬송가", lambda names: next(n for n, name in enumerate(names) if "Hymns" in name), fetch=self.fetch))
        self.assertEqual(self.opened, ["1"])

    def test_the_recording_is_the_one_as_long_as_on_the_album(self) -> None:
        song = {"title": "Flowers Fall", "artist": "송영주", "by": "Song Young Joo", "duration_ms": 281246}
        entries = [{"id": "live", "title": "피아니스트 송영주 'Flowers Fall'", "duration": 393, "channel": "TBS eFM", "uploader": "TBS eFM"},
                   {"id": "record", "title": "Flowers Fall", "duration": 282, "channel": "Youngjoo Song", "uploader": "Youngjoo Song"},
                   {"id": "other", "title": "Late Fall", "duration": 281, "channel": "Youngjoo Song", "uploader": "Youngjoo Song"}]
        self.assertEqual(music.recording(song, lambda args: search_json(entries))["id"], "record")
        self.assertIsNone(music.recording(song, lambda args: search_json(entries[2:])))


if __name__ == "__main__":
    unittest.main()
