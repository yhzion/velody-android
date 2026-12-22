import json
import os
import sys
import tempfile
import time
import unittest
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
        self.assertEqual(args[args.index("--audio-format") + 1], "m4a")
        self.assertEqual(args[args.index("-o") + 1], str(self.cache / "abc123.%(ext)s"))
        self.assertEqual(args[-1], "https://www.youtube.com/watch?v=abc123")

    def test_returns_cached_file_without_running_ytdlp(self) -> None:
        cached = self.cache / "cached1.m4a"
        cached.write_bytes(b"audio")

        def runner(args):
            raise AssertionError("should not download when cached")

        path = prepare("cached1", cache_dir=self.cache, runner=runner)
        self.assertEqual(path, cached)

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
        url = seen[0]
        self.assertTrue(url.startswith("https://lrclib.net/api/get?"))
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
                {"trackName": "x", "duration": 220, "syncedLyrics": None},
                {"trackName": "y", "duration": 220, "syncedLyrics": "[00:01.50] 반짝\n[00:03.00] 반짝"},
            ]

        lines = lyrics("반짝반짝", "아이유", 220000, fetch=fetch)
        self.assertEqual(lines, [{"t_ms": 1500, "text": "반짝"}, {"t_ms": 3000, "text": "반짝"}])
        self.assertEqual(len(seen), 2)
        self.assertIn("https://lrclib.net/api/search?q=", seen[1])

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

    def test_none_when_no_synced_lyrics(self) -> None:
        def fetch(url):
            if "/api/get" in url:
                return {"syncedLyrics": None, "plainLyrics": "no timing"}
            return []

        self.assertIsNone(lyrics("제목", "가수", 100000, fetch=fetch))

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



class LyricsWebCorrectionTest(unittest.TestCase):
    LRC = "[00:01.00] 잘못된 가사\n[00:02.50] 둘째 줄"

    def _fetch(self, url):
        if "/api/get" in url:
            return {"syncedLyrics": self.LRC}
        return []

    def test_corrects_lines_preserving_timestamps_and_query(self) -> None:
        queries = []
        seen_args = []

        def search(query):
            queries.append(query)
            return "web reference text"

        def correct(title, artist, lines, reference):
            seen_args.append((title, artist, lines, reference))
            return ["  고친 가사  ", "둘째 줄"]

        result = lyrics("좋은 날", "아이유", 60000, fetch=self._fetch, search=search, correct=correct)
        self.assertEqual(
            result,
            [
                {"t_ms": 1000, "text": "고친 가사"},
                {"t_ms": 2500, "text": "둘째 줄"},
            ],
        )
        self.assertEqual(queries, ["좋은 날 아이유 가사"])
        self.assertEqual(seen_args, [("좋은 날", "아이유", ["잘못된 가사", "둘째 줄"], "web reference text")])

    def test_bad_correction_keeps_original_lines(self) -> None:
        original = [
            {"t_ms": 1000, "text": "잘못된 가사"},
            {"t_ms": 2500, "text": "둘째 줄"},
        ]
        cases = [
            (lambda q: "ref", lambda t, a, lines, ref: ["only one"]),
            (lambda q: "ref", lambda t, a, lines, ref: []),
            (lambda q: "ref", lambda t, a, lines, ref: (_ for _ in ()).throw(RuntimeError("llm down"))),
            (lambda q: (_ for _ in ()).throw(RuntimeError("search down")),
             lambda t, a, lines, ref: ["x", "y"]),
            (lambda q: "   ", lambda t, a, lines, ref: ["x", "y"]),
        ]
        for search, correct in cases:
            with self.subTest(search=search, correct=correct):
                result = lyrics("제목", "가수", 60000, fetch=self._fetch, search=search, correct=correct)
                self.assertEqual(result, original)

    def test_no_synced_lyrics_extracts_lines_without_timestamps(self) -> None:
        def fetch(url):
            if "/api/get" in url:
                return {"syncedLyrics": None, "plainLyrics": "no timing"}
            return []

        def search(query):
            return "reference with lyrics"

        def correct(title, artist, lines, reference):
            self.assertEqual(lines, [])
            self.assertEqual(reference, "reference with lyrics")
            return [" 첫 줄 ", "둘째 줄"]

        result = lyrics("제목", "가수", 60000, fetch=fetch, search=search, correct=correct)
        self.assertEqual(result, [{"text": "첫 줄"}, {"text": "둘째 줄"}])

    def test_no_synced_lyrics_empty_web_result_falls_back_to_plain(self) -> None:
        def fetch(url):
            return {"syncedLyrics": None, "plainLyrics": "no timing"} if "/api/get" in url else []

        self.assertEqual(
            lyrics("제목", "가수", 60000, fetch=fetch, search=lambda q: "ref", correct=lambda t, a, l, r: []),
            [{"text": "no timing"}],
        )
        self.assertEqual(
            lyrics("제목", "가수", 60000, fetch=fetch, search=lambda q: "", correct=lambda t, a, l, r: ["x"]),
            [{"text": "no timing"}],
        )

    def test_custom_fetch_without_search_makes_no_web_or_llm_call(self) -> None:
        from unittest import mock

        with mock.patch.object(music, "_search_lyrics", side_effect=AssertionError("search called")), \
                mock.patch.object(music, "_mend_lyrics", side_effect=AssertionError("correct called")):
            result = lyrics("제목", "가수", 60000, fetch=self._fetch)
        self.assertEqual(
            result,
            [{"t_ms": 1000, "text": "잘못된 가사"}, {"t_ms": 2500, "text": "둘째 줄"}],
        )

    def test_default_search_query_construction(self) -> None:
        self.assertEqual(music._lyrics_search_query("좋은 날", "아이유"), "좋은 날 아이유 가사")
        self.assertEqual(music._lyrics_search_query("Title", ""), "Title 가사")
        self.assertEqual(
            music._lyrics_search_queries("좋은 날", "아이유"),
            ["좋은 날 아이유 가사", "좋은 날 아이유 lyrics", "아이유 좋은 날"],
        )
        self.assertEqual(
            music._lyrics_search_queries("Title", ""),
            ["Title 가사", "Title lyrics", "Title"],
        )

    def test_first_successful_query_stops_searching(self) -> None:
        queries = []

        def search(query):
            queries.append(query)
            return "web reference text"

        result = lyrics(
            "좋은 날", "아이유", 60000, fetch=self._fetch, search=search,
            correct=lambda t, a, lines, ref: ["고친 가사", "둘째 줄"],
        )
        self.assertEqual(result, [{"t_ms": 1000, "text": "고친 가사"}, {"t_ms": 2500, "text": "둘째 줄"}])
        self.assertEqual(queries, ["좋은 날 아이유 가사"])

    def test_empty_first_query_retries_and_still_corrects(self) -> None:
        queries = []

        def search(query):
            queries.append(query)
            return "" if len(queries) == 1 else "web reference text"

        seen = []

        def correct(title, artist, lines, reference):
            seen.append((lines, reference))
            return ["고친 가사", "둘째 줄"]

        result = lyrics("좋은 날", "아이유", 60000, fetch=self._fetch, search=search, correct=correct)
        self.assertEqual(result, [{"t_ms": 1000, "text": "고친 가사"}, {"t_ms": 2500, "text": "둘째 줄"}])
        self.assertEqual(queries, ["좋은 날 아이유 가사", "좋은 날 아이유 lyrics"])
        self.assertEqual(seen, [(["잘못된 가사", "둘째 줄"], "web reference text")])

    def test_empty_first_query_retries_and_still_extracts(self) -> None:
        def fetch(url):
            if "/api/get" in url:
                return {"syncedLyrics": None, "plainLyrics": "no timing"}
            return []

        queries = []

        def search(query):
            queries.append(query)
            return "   " if len(queries) == 1 else "reference with lyrics"

        seen = []

        def correct(title, artist, lines, reference):
            seen.append((lines, reference))
            return [" 첫 줄 ", "둘째 줄"]

        result = lyrics("제목", "가수", 60000, fetch=fetch, search=search, correct=correct)
        self.assertEqual(result, [{"text": "첫 줄"}, {"text": "둘째 줄"}])
        self.assertEqual(queries, ["제목 가수 가사", "제목 가수 lyrics"])
        self.assertEqual(seen, [([], "reference with lyrics")])


    def test_split_title_uses_clean_identity_for_web_query_and_correct(self) -> None:
        title = "RESCENE (리센느) - LOVE ATTACK(러브어택) [가사 | Lyrics]"
        artist = "슬랴+"
        queries = []
        seen = []

        def fetch(url):
            return {"syncedLyrics": self.LRC} if "/api/get" in url else []

        def search(query):
            queries.append(query)
            return "web reference text"

        def correct(t, a, lines, reference):
            seen.append((t, a, lines, reference))
            return ["고친 가사", "둘째 줄"]

        result = lyrics(title, artist, 60000, fetch=fetch, search=search, correct=correct)
        self.assertEqual(
            result,
            [
                {"t_ms": 1000, "text": "고친 가사"},
                {"t_ms": 2500, "text": "둘째 줄"},
            ],
        )
        self.assertEqual(queries, ["LOVE ATTACK(러브어택) RESCENE (리센느) 가사"])
        self.assertEqual(
            seen,
            [("LOVE ATTACK(러브어택)", "RESCENE (리센느)", ["잘못된 가사", "둘째 줄"], "web reference text")],
        )

    def test_split_title_uses_clean_identity_for_extraction(self) -> None:
        title = "RESCENE (리센느) - LOVE ATTACK(러브어택) [가사 | Lyrics]"
        artist = "슬랴+"
        queries = []
        seen = []

        def fetch(url):
            return {} if "/api/get" in url else []

        def search(query):
            queries.append(query)
            return "web reference text"

        def correct(t, a, lines, reference):
            seen.append((t, a, lines, reference))
            return [" 첫 줄 ", "둘째 줄"]

        result = lyrics(title, artist, 60000, fetch=fetch, search=search, correct=correct)
        self.assertEqual(result, [{"text": "첫 줄"}, {"text": "둘째 줄"}])
        self.assertEqual(queries, ["LOVE ATTACK(러브어택) RESCENE (리센느) 가사"])
        self.assertEqual(
            seen,
            [("LOVE ATTACK(러브어택)", "RESCENE (리센느)", [], "web reference text")],
        )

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

    def test_reference_lyrics_heuristic_extracts_melon_block_before_genie(self) -> None:
        lines = music._lyrics_from_reference(self.REFERENCE)
        self.assertEqual(lines, self.EXPECTED_LINES)
        self.assertEqual(lines[0], "Feeling love attack!")
        self.assertTrue(any("걸음마다" in line for line in lines))
        self.assertTrue(any("완벽하게 어울려" in line for line in lines))
        self.assertFalse(any(
            "http" in line or "프린트" in line or "지니" in line or "Genie duplicate" in line
            for line in lines
        ))
        self.assertEqual(music._lyrics_from_reference("##### 가사\n한 줄\n둘째 줄"), [])

    def test_extract_lyrics_uses_reference_heuristic_and_skips_llm(self) -> None:
        def correct(*args, **kwargs):
            raise AssertionError("correct called")

        result = music._extract_lyrics(
            "RESCENE (리센느) - LOVE ATTACK(러브어택) [가사 | Lyrics]",
            "슬랴+",
            lambda query: self.REFERENCE,
            correct,
        )
        self.assertEqual(result, [{"text": line} for line in self.EXPECTED_LINES])

    def test_plain_lyrics_fallback_cleans_text_lines_when_web_is_empty(self) -> None:
        plain = "[ar:아이유]\n[00:00.00]\n[00:01.00] 첫 줄\n\n둘째 줄\n[ti:좋은 날]"

        def fetch(url):
            return {"syncedLyrics": None, "plainLyrics": plain} if "/api/get" in url else []

        result = lyrics(
            "좋은 날", "아이유", 60000, fetch=fetch,
            search=lambda q: "",
            correct=lambda t, a, lines, ref: (_ for _ in ()).throw(AssertionError("correct called")),
        )
        self.assertEqual(result, [{"text": "첫 줄"}, {"text": "둘째 줄"}])

    def test_plain_lyrics_corrected_same_length_when_web_reference_found(self) -> None:
        def fetch(url):
            if "/api/get" in url:
                return {"syncedLyrics": None, "plainLyrics": "잘못된 가사\n\n둘째 줄"}
            return []

        seen = []

        def correct(t, a, lines, reference):
            seen.append((t, a, lines, reference))
            if not lines:
                return []
            return ["  고친 가사  ", "둘째 줄"]

        result = lyrics("좋은 날", "아이유", 60000, fetch=fetch, search=lambda q: "ref", correct=correct)
        self.assertEqual(result, [{"text": "고친 가사"}, {"text": "둘째 줄"}])
        self.assertEqual(
            seen,
            [
                ("좋은 날", "아이유", [], "ref"),
                ("좋은 날", "아이유", ["잘못된 가사", "둘째 줄"], "ref"),
            ],
        )

    def test_plain_lyrics_fallback_from_lrclib_search_results(self) -> None:
        def fetch(url):
            if "/api/get" in url:
                return {}
            return [{"duration": 60, "syncedLyrics": None, "plainLyrics": "첫 줄\n\n둘째 줄"}]

        result = lyrics("제목", "가수", 60000, fetch=fetch, search=lambda q: "", correct=lambda t, a, l, r: [])
        self.assertEqual(result, [{"text": "첫 줄"}, {"text": "둘째 줄"}])

    def test_mend_synced_corrects_text_only_lines(self) -> None:
        lines = [{"text": "잘못된 가사"}, {"text": "둘째 줄"}]
        seen = []

        def correct(t, a, ls, ref):
            seen.append((t, a, ls, ref))
            return ["고친 가사", "둘째 줄"]

        result = music._mend_synced(lines, "좋은 날", "아이유", lambda q: "ref", correct)
        self.assertEqual(result, [{"text": "고친 가사"}, {"text": "둘째 줄"}])
        self.assertEqual(seen, [("좋은 날", "아이유", ["잘못된 가사", "둘째 줄"], "ref")])

    def test_mend_lyrics_extraction_uses_higher_budget_and_timeout(self) -> None:
        import model_choice

        seen = []
        reply = json.dumps({"lines": [" 첫 줄 ", "둘째 줄"]}, ensure_ascii=False)

        def ask(*args, **kwargs):
            seen.append((args, kwargs))
            return reply

        with mock.patch.object(model_choice, "ask", side_effect=ask):
            result = music._mend_lyrics("좋은 날", "아이유", [], "web reference text")
        self.assertEqual(result, ["첫 줄", "둘째 줄"])
        self.assertEqual(len(seen), 1)
        args, kwargs = seen[0]
        self.assertEqual(args[0], "datamaker/bunker-flash")
        self.assertEqual(args[2], 2400)
        self.assertEqual(args[3], "low")
        self.assertEqual(kwargs, {"timeout": 15})

    def test_mend_lyrics_uses_fast_model_and_applies_json(self) -> None:
        seen = []
        reply = json.dumps({"lines": [" 고친 가사 ", "둘째 줄"]}, ensure_ascii=False)

        def ask(*args, **kwargs):
            seen.append((args, kwargs))
            return reply

        import model_choice

        with mock.patch.object(model_choice, "ask", side_effect=ask):
            result = music._mend_lyrics("좋은 날", "아이유", ["잘못된 가사", "둘째 줄"], "web reference text")
        self.assertEqual(result, ["고친 가사", "둘째 줄"])
        self.assertEqual(len(seen), 1)
        args, kwargs = seen[0]
        self.assertEqual(args[0], "datamaker/bunker-flash")
        messages = args[1]
        self.assertTrue(any(
            message["role"] == "system" and "{\"lines\": [...]}" in message["content"]
            and "exactly one JSON object" in message["content"]
            for message in messages
        ))
        user = next(message["content"] for message in messages if message["role"] == "user")
        self.assertIn("잘못된 가사", user)
        self.assertIn("web reference text", user)
        self.assertEqual(args[2], max(600, min(4000, 2 * 80 + 400)))
        self.assertEqual(args[3], "low")
        self.assertEqual(kwargs, {"timeout": 8})

    def test_mend_lyrics_timeout_returns_original_lines(self) -> None:
        import model_choice

        original = ["잘못된 가사", "둘째 줄"]
        with mock.patch.object(model_choice, "ask", side_effect=TimeoutError("slow")):
            self.assertEqual(music._mend_lyrics("좋은 날", "아이유", original, "ref"), original)
        with mock.patch.object(model_choice, "ask", side_effect=TimeoutError("slow")):
            self.assertEqual(music._mend_lyrics("좋은 날", "아이유", [], "ref"), [])

    def test_mend_lyrics_bad_json_returns_original_lines(self) -> None:
        import model_choice

        original = ["잘못된 가사", "둘째 줄"]
        bad_replies = ["", "not json", "{}", '{"lines": "nope"}']
        for reply in bad_replies:
            with self.subTest(reply=reply), mock.patch.object(model_choice, "ask", return_value=reply):
                self.assertEqual(music._mend_lyrics("좋은 날", "아이유", original, "ref"), original)
                self.assertEqual(music._mend_lyrics("좋은 날", "아이유", [], "ref"), [])
        with self.subTest(reply="extraction"), mock.patch.object(model_choice, "ask", return_value='{"lines": ["only one"]}'):
            self.assertEqual(music._mend_lyrics("좋은 날", "아이유", original, "ref"), original)
            self.assertEqual(music._mend_lyrics("좋은 날", "아이유", [], "ref"), ["only one"])


if __name__ == "__main__":
    unittest.main()
