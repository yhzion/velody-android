"""The private library of songs: what is kept of a recording, and what is refused. Every song, singer and line here is invented."""
import asyncio
import contextlib
import importlib.util
import io
import json
import sqlite3
import stat
import tempfile
import unittest
import urllib.error
import urllib.parse
from contextlib import closing
from pathlib import Path
from unittest import mock

import numpy as np
from PIL import Image
from test_stage_late_lyrics import BEATS, PLAIN, SYNCED, TIMES, WORDS, WRONG, Doubt, Ear, checked
from test_stage_sandbox import StageTest

import music
import skeleton
import song_concept
import song_library
import songs
from common import DATA

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location("fill_library", ROOT / "tools/dance/library.py")
fill = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(fill)

ID = "paperboat_1"
OTHER_LYRICS = music.other_lyrics
SECONDS = 60.0


def track(**more) -> dict:
    return {"id": ID, "title": "Paper Boats", "artist": "Test Choir", "duration_ms": SECONDS * 1000, "path": "/tmp/none.m4a", "url": "http://x/none.m4a?token=secret",
            "video": {"title": "Test Choir - Paper Boats", "channel": "Test Choir"}, "lyrics": [], "lyrics_check": getattr(more.get("lyrics"), "check", None), **more}


def timed(words: list[str] = WORDS) -> list[dict]:
    return [{"n": n, "t": float(t), "end": t + 3.0, "text": text, "chars": [t + 0.1 * i for i in range(4)]} for n, (t, text) in enumerate(zip(TIMES, words))]


def cover(size: int = 600) -> Image.Image:
    return Image.effect_noise((40, 40), 90).resize((size, size)).convert("RGB")


def row(**more) -> dict:
    """A song as the shop lists it."""
    return {"trackName": "Paper Boats", "artistName": "Test Choir", "collectionName": "Harbour - EP", "releaseDate": "2020-02-03T12:00:00Z", "trackTimeMillis": 61000,
            "trackViewUrl": "https://music.apple.com/us/album/harbour/12?i=34&uo=4", "artworkUrl100": "https://is1-ssl.mzstatic.com/a/100x100bb.jpg", **more}


def write_dance(folder: Path, name: str = ID, title: str = "Paper Boats", pictures: int = 60) -> Path:
    """A dance of which the first second was read from one video, and the rest from another."""
    file, t = folder / f"{name}.jsonl", np.arange(pictures) / skeleton.FPS
    head = {"song": {"id": name, "title": title, "artist": "Test Choir", "seconds": SECONDS},
            "videos": [{"id": "first", "offset": 5.0, "mirrored": False}, {"id": "second", "offset": 2.5, "mirrored": True}]}
    skeleton.write(file, head, "", t, np.zeros((pictures, 3)), np.zeros((pictures, len(skeleton.JOINTS), 3)), np.zeros((pictures, 12)), np.ones(pictures))
    windows = []
    for video, offset, there in ((0, 5.0, slice(0, 30)), (1, 2.5, slice(30, None))):
        n = len(t[there])
        windows.append((video, offset, {"t": t[there] + offset, "xy": np.ones((n, 133, 2)), "z": np.zeros((n, 133)), "score": np.ones((n, 133)), "box": np.ones((n, 4)),
                                        "who": np.zeros(n, int), "size": np.array([720, 1280])}))
    skeleton.write_points(file, windows)
    return file


class LibraryCase(StageTest):
    def setUp(self) -> None:
        super().setUp()
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.database = self.folder / "library.sqlite3"
        for patch in (mock.patch.object(song_library, "DATABASE", self.database), mock.patch.object(song_concept, "KEPT", self.folder / "heard"),
                      mock.patch.object(song_library.time, "sleep")):
            patch.start()
            self.addCleanup(patch.stop)

    def dump(self) -> str:
        with closing(sqlite3.connect(self.database)) as db:
            return "\n".join(db.iterdump())


class WordsTest(LibraryCase):
    def test_only_the_owner_may_read_it_and_the_stage_does_not_serve_it(self) -> None:
        self.assertTrue(song_library.remember(track(), timed(), verified=True, source="LRCLIB"))
        self.assertEqual(stat.S_IMODE(self.database.stat().st_mode), 0o600)
        self.assertNotIn("http", self.dump())
        self.assertNotIn("secret", self.dump())
        spec = importlib.util.spec_from_file_location("fresh_library", song_library.__file__)
        fresh = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(fresh)
        self.assertEqual(fresh.DATABASE.parent, DATA.parent)

    def test_what_nobody_has_heard_is_never_told_as_verified_nor_put_in_its_place(self) -> None:
        self.assertTrue(song_library.remember(track(), timed(["a", "b", "c", "d"]), verified=False, source="LRCLIB"))
        self.assertEqual(song_library.lines(track()), [])
        self.assertTrue(song_library.remember(track(), timed(), verified=True, source="LRCLIB"))
        self.assertFalse(song_library.remember(track(), timed(["a", "b", "c", "d"]), verified=False, source="LRCLIB"))
        song_library.remember(track(), timed(["a", "b", "c", "d"]), verified=False, source=song_library.SUPPLIED)
        self.assertEqual(song_library.lines(track()), timed())
        self.assertTrue(song_library.offered(track())["verified"])

    def test_an_id_stays_with_the_recording_that_came_first(self) -> None:
        song_library.remember(track(), timed(), verified=True, source="LRCLIB")
        other = track(title="Stone Garden", video={"title": "Test Choir - Stone Garden", "channel": "Test Choir"})
        for wrong in (other, track(duration_ms=75_000), track(title="Paper Boats (Live)", video=None), track(artist="Somebody", video=None)):
            with self.subTest(wrong["title"], ms=wrong["duration_ms"], by=wrong["artist"]):
                self.assertEqual(song_library.lines(wrong), [])
                self.assertFalse(song_library.remember(wrong, timed(["a", "b", "c", "d"]), verified=True, source="LRCLIB"))
        self.assertEqual(song_library.lines(track()), timed())
        self.assertEqual(song_library.recording(ID)["title"], "Paper Boats")
        self.assertEqual(song_library.lines(track(title="종이배", artist="합창단")), timed(), "a song may be called otherwise, its upload never is")

    def test_lines_that_are_not_whole_are_not_kept(self) -> None:
        good = timed()
        for name, wrong in {"no letters": [{**good[0], "chars": []}], "no number": [{**good[0], "t": float("nan")}], "backwards": [good[1], good[0]], "an address": [{**good[0], "text": "http://x/a.m4a"}],
                            "after the end": [{**good[0], "t": 90.0, "end": 91.0}], "text alone": [{"text": "a"}], "none": []}.items():
            with self.subTest(name):
                self.assertFalse(song_library.remember(track(), wrong, verified=True, source="LRCLIB"))
        for name in ("song", "velody-1234", "velody-20260101-120000"):
            self.assertFalse(song_library.remember(track(id=name), good, verified=True, source="LRCLIB"), "no upload that can be known again")

    def test_a_damaged_file_or_row_costs_the_library_and_not_the_song(self) -> None:
        song_library.remember(track(), timed(), verified=True, source="LRCLIB")
        with closing(sqlite3.connect(self.database)) as db, db:
            db.execute("UPDATE lyrics SET lines = substr(lines, 1, 40)")
        self.assertEqual(song_library.lines(track()), [])
        self.database.write_bytes(b"no database at all" * 100)
        self.assertEqual(song_library.lines(track()), [])
        self.assertIsNone(song_library.release(track()))
        self.assertFalse(song_library.remember(track(), timed(), verified=True, source="LRCLIB"))


class HearTest(LibraryCase):
    def setUp(self) -> None:
        super().setUp()
        self.others = mock.Mock(return_value=([], []))
        patch = mock.patch.object(music, "other_lyrics", self.others)
        patch.start()
        self.addCleanup(patch.stop)

    def hear(self, song: dict, ear=None) -> tuple[list[dict], list[list[str]]]:
        async def run():
            fake = ear or Ear()
            with mock.patch.object(songs, "ear", fake):
                return [part async for part in songs.hear(song)], getattr(fake, "asked", [])
        return asyncio.run(run())

    def test_words_that_were_sung_are_heard_again_when_the_next_play_has_none_or_wrong_ones(self) -> None:
        self.hear(track(lyrics=checked(PLAIN, False)))
        self.assertEqual([line["text"] for line in song_library.lines(track())], WORDS)
        parts, asked = self.hear(track())
        self.assertEqual((asked, [line["text"] for line in parts[-1]["lyrics"]], [line["text"] for line in parts[-1]["lines"]]), ([WORDS], WORDS, WORDS))
        parts, asked = self.hear(track(lyrics=checked(WRONG)))
        self.assertEqual((asked, parts[1]), ([[line["text"] for line in WRONG], WORDS], {"lyrics": [], "lines": []}))
        self.assertEqual([line["text"] for line in parts[-1]["lines"]], WORDS)
        self.others.assert_not_called()

    def test_kept_words_are_never_confirmed_unless_the_voice_sings_them(self) -> None:
        """Since 2026-12-26 they glide all the same where nothing else is known, unconfirmed: "확인 안 되는 가사도 늦게라도 보여 줘"."""
        away = mock.Mock(hear=mock.Mock(side_effect=OSError("no room on the card")))
        song_library.remember(track(), timed(), verified=True, source="LRCLIB")
        parts, _ = self.hear(track(), away)
        self.assertEqual(([l["text"] for l in parts[-1]["lines"]], parts[-1]["lyrics_check"]["confirmed"]), (WORDS, False))  # at the times they came with
        self.assertEqual(song_library.lines(track()), timed(), "and nothing unheard took their place")
        song_library.remember(track(), timed(["w", "x", "y", "z"]), verified=True, source="LRCLIB")
        self.others.return_value = [checked(PLAIN, False)], []
        parts, asked = self.hear(track())
        self.assertEqual((asked, [line["text"] for line in parts[-1]["lines"]]), ([["w", "x", "y", "z"]] * 2 + [WORDS], WORDS))  # the second ask only glides
        self.assertEqual([line["text"] for line in song_library.lines(track())], WORDS, "and what is sung takes the place of the old")

    def test_what_only_two_hands_confirm_is_shown_but_not_kept(self) -> None:
        away = mock.Mock(hear=mock.Mock(side_effect=OSError("no room on the card")))
        parts, _ = self.hear(track(lyrics=checked([{"text": text, "t_ms": t * 1000} for text, t in zip(WORDS, TIMES)])), away)
        self.assertEqual([line["text"] for line in parts[-1]["lines"]], WORDS)
        self.assertIsNone(song_library.offered(track()))

    def sources(self, lines: list[dict], hands: int = 2) -> None:
        """The real search, for which so many hands have written these lines, the second with one letter more."""
        second = [*lines[:-1], {**lines[-1], "text": lines[-1]["text"] + "이"}]
        self.others.side_effect = lambda song, wrong, **how: OTHER_LYRICS(song, wrong, lambda url: None, **how)
        for name, found in {"_store": [music.Version("LRCLIB", 0.0, lines)], "_video": [music.Version("its subtitles", 0.0, second)] if hands == 2 else []}.items():
            patch = mock.patch.object(music, name, return_value=found)
            patch.start()
            self.addCleanup(patch.stop)

    def test_kept_words_that_the_ear_could_not_judge_do_not_stand_in_the_way_of_two_hands(self) -> None:
        class Leaving(Ear):
            """Judges so many lyrics, and is away from then on."""
            def __init__(self, judges: int):
                super().__init__()
                self.judges = judges

            async def hear(self, audio, lines, **how):
                if len(self.asked) >= self.judges:
                    raise OSError("no room on the card")
                async for part in super().hear(audio, lines, **how):
                    yield part

        song_library.remember(track(), timed(), verified=True, source="LRCLIB")
        for name, judges, lyrics in (("kept words first", 0, []), ("kept words second", 1, checked(WRONG))):
            with self.subTest(name):
                self.sources(SYNCED)
                parts, _ = self.hear(track(lyrics=lyrics), Leaving(judges))
                self.assertEqual([line["text"] for line in parts[-1]["lines"]][:3], WORDS[:3])
                self.assertTrue(parts[-1]["lyrics_check"]["confirmed"])
                self.sources(SYNCED, hands=1)
                parts, _ = self.hear(track(lyrics=lyrics), Leaving(judges))
                self.assertEqual(([l["text"] for l in parts[-1]["lines"]], parts[-1]["lyrics_check"]["confirmed"]), (WORDS, False),
                                 "what is kept is no second hand: one hand's words are not confirmed by it, and what is kept only glides")
        self.assertEqual(song_library.lines(track()), timed(), "and nothing unheard took their place")

    def test_kept_words_that_the_ear_refused_are_not_tried_again(self) -> None:
        song_library.remember(track(), timed([line["text"] for line in WRONG]), verified=True, source="LRCLIB")
        self.sources(WRONG)
        parts, asked = self.hear(track())
        self.assertEqual((asked, parts[-1]["lines"]), ([[line["text"] for line in WRONG]] * 2, []))  # asked to glide too, and there is nothing it can place

    def test_two_hands_bring_back_kept_words_that_the_ear_doubted(self) -> None:
        """2026-12-26, 체포하겠어, through the real search: what one hand wrote and the ear refused by 1.16 against 1.20 is heard again once two hands have it."""
        song_library.remember(track(), timed(), verified=True, source="LRCLIB")
        self.sources(SYNCED)
        parts, asked = self.hear(track(), Doubt())
        self.assertEqual((asked, [line["text"] for line in parts[-1]["lines"]], parts[-1]["lyrics_check"]["confirmed"]),
                         ([WORDS, WORDS, [*WORDS[:-1], "마지막 줄이"]], WORDS, True))  # asked to glide in between; the second hand has one letter more

    def test_an_ear_that_goes_away_after_measuring_takes_no_measurement_back(self) -> None:
        class Half:
            async def hear(self, *_, **__):
                yield {"beats": BEATS}
                raise RuntimeError("the listener is gone")
        parts, _ = self.hear(track(duration_ms=0), Half())
        self.assertEqual([part["beats"] for part in parts if "beats" in part], [BEATS])

    def test_words_that_are_still_to_come_are_waited_for(self) -> None:
        song_library.remember(track(), timed(), verified=True, source="LRCLIB")
        parts, asked = self.hear(track(lyrics_late=True))
        self.assertEqual((asked, parts[-1]["lines"]), ([[]], []))


class DanceTest(LibraryCase):
    def test_the_points_are_found_by_video_and_second_until_the_files_change(self) -> None:
        file = write_dance(self.folder)
        self.assertEqual([song_library.index_dance(file) for _ in range(2)], ["indexed", "unchanged"])
        kept = song_library.dance(track())
        self.assertEqual((kept["file"], kept["points"]), (file, skeleton.keypoints(file)))
        self.assertEqual([(s["first"], s["pictures"], s["start"], s["from"], s["video"][-6:], s["mirrored"]) for s in kept["spans"]],
                         [(0, 30, 0.0, 5.0, "=first", False), (30, 30, 1.0, 3.5, "second", True)])
        self.assertIsNone(song_library.dance(track(title="Stone Garden", video=None)))
        write_dance(self.folder, pictures=50)
        self.assertIsNone(song_library.dance(track()), "the index is of the old one")
        self.assertEqual(song_library.index_dance(file), "indexed")
        self.assertEqual([s["pictures"] for s in song_library.dance(track())["spans"]], [30, 20])

    def test_points_that_break_off_or_name_no_video_leave_the_dance_without_them(self) -> None:
        file = write_dance(self.folder)
        points = skeleton.keypoints(file)
        whole = points.read_bytes()
        with np.load(points) as kept:
            arrays = dict(kept)

        def saved(**wrong) -> bytes:
            out = io.BytesIO()
            np.savez_compressed(out, **{**arrays, **wrong})
            return out.getvalue()
        for name, data in {"cut": whole[: len(whole) // 2], "empty": b"", "unknown video": saved(video=np.full(60, 7, np.uint8)), "shape": saved(xyz=arrays["xyz"][:, :17]),
                           "order": saved(t=arrays["t"][::-1])}.items():
            with self.subTest(name):
                points.write_bytes(data)
                self.assertEqual(song_library.index_dance(file), "malformed points")
                kept = song_library.dance(track())
                self.assertEqual((kept["points"], kept["spans"]), (None, []))

    def test_a_dance_that_breaks_off_or_has_another_name_is_not_entered(self) -> None:
        file = write_dance(self.folder)
        whole = file.read_text()
        file.write_text(whole[:-20])
        self.assertEqual(song_library.index_dance(file), "malformed")
        (moved := self.folder / "paperboat_2.jsonl").write_text(whole)
        self.assertEqual(song_library.index_dance(moved), "malformed")
        self.assertIsNone(song_library.recording(ID))

    def test_a_dance_does_not_take_the_id_of_another_recording(self) -> None:
        song_library.remember(track(), timed(), verified=True, source="LRCLIB")
        self.assertEqual(song_library.index_dance(write_dance(self.folder, title="Stone Garden")), "collision")
        self.assertIsNone(song_library.dance(track()))
        self.assertEqual(song_library.lines(track()), timed())

    def test_an_entry_is_made_whole_or_not_at_all(self) -> None:
        file = write_dance(self.folder)
        twice = (0, 30, 0, 967, "first", 5.0, 0, 0)
        with mock.patch.object(song_library, "_spans", return_value=[twice, twice]):
            self.assertEqual(song_library.index_dance(file), "unsaved")
        self.assertIsNone(song_library.recording(ID))
        self.assertEqual(song_library.index_dance(file), "indexed")


class AlbumTest(LibraryCase):
    def shop(self, *rows: dict):
        jpeg = io.BytesIO()
        cover().save(jpeg, "JPEG")
        self.asked: list[str] = []

        def fetch(url: str, timeout: float, limit: int) -> bytes:
            self.asked.append(urllib.parse.urlsplit(url).netloc)
            return json.dumps({"results": rows}).encode() if "itunes" in url else jpeg.getvalue()
        return fetch

    def test_only_the_same_version_by_the_same_singer_and_as_long_is_the_album(self) -> None:
        wrong = (row(trackName="Paper Boats (Night Remix)"), row(trackName="Paper Boats (Live)"), row(trackName="Paper"), row(artistName="Another Choir"), row(trackTimeMillis=70000),
                 row(trackTimeMillis=None))
        self.assertIsNone(song_library.find_release(track(), self.shop(*wrong)))
        self.assertIsNone(song_library.find_release(track(), self.shop(row(artworkUrl100="https://mzstatic.com.example/100x100bb.jpg"))), "a picture from elsewhere")
        about, image = song_library.find_release(track(), self.shop(*wrong, row(collectionName="Greatest Hits"), row(collectionName="Paper Boats - Single"), row()))
        self.assertEqual((about["album"], about["released"], about["link"]), ("Harbour", "2020-02-03", "https://music.apple.com/us/album/harbour/12?i=34"))
        self.assertTrue(song_library.keep_release(track(), about, image))
        self.assertEqual(song_library.release(track())["album"], "Harbour")
        for other in (track(duration_ms=80_000), track(title="Paper Boats (Live)"), track(artist="Another Choir")):
            self.assertIsNone(song_library.release(other))
            self.assertFalse(song_library.keep_release(other, about, image))

    def test_the_shop_is_asked_again_a_few_times_and_not_for_what_it_refuses(self) -> None:
        for error, times in ((TimeoutError(), 3), (urllib.error.HTTPError("https://x", 503, "", {}, None), 3), (urllib.error.HTTPError("https://x", 404, "", {}, None), 1)):
            fetch = mock.Mock(side_effect=error)
            with self.subTest(repr(error)), self.assertRaises(OSError):
                song_library.find_release(track(), fetch)
            self.assertEqual(fetch.call_count, times)

    def test_a_cover_comes_back_after_it_was_tidied_away_unless_it_is_damaged(self) -> None:
        found = song_concept.Evidence()
        found.add("album", "cover", "Apple", cover(), "2020-02-03", song_library.entry(row()))
        shown = song_concept.sleeve(track(), found)
        file = song_concept.KEPT / Path(shown["cover"]).name
        image = file.read_bytes()
        file.unlink()
        self.assertEqual(song_concept.kept_sleeve(track()), shown)
        self.assertEqual(file.read_bytes(), image)
        self.assertEqual([one.name for one in song_concept.KEPT.iterdir()], [file.name])
        file.unlink()
        with closing(sqlite3.connect(self.database)) as db, db:
            db.execute("UPDATE releases SET image = substr(image, 1, 100)")
        self.assertEqual(song_concept.kept_sleeve(track()), {})
        self.assertFalse(file.exists())

    def test_a_cover_that_the_shop_does_not_vouch_for_is_shown_but_not_kept(self) -> None:
        for source, entry in (("Genius", None), ("Apple", song_library.entry(row(trackName="Paper Boats (Live)")))):
            found = song_concept.Evidence()
            found.add("song", "cover", source, cover(), "", entry)
            self.assertTrue(song_concept.sleeve(track(), found))
            self.assertIsNone(song_library.release(track()))


class FillTest(LibraryCase):
    def fill(self, *args: str) -> dict:
        with contextlib.redirect_stdout(io.StringIO()):
            return fill.main(["--dances", str(self.folder), *args])

    def test_it_enters_the_dances_and_asks_for_albums_only_when_told(self) -> None:
        write_dance(self.folder)
        (self.folder / "broken_one1.jsonl").write_text('{"version": 1')
        with mock.patch.object(song_library, "find_release", return_value=(song_library.entry(row()), song_library.webp(cover()))) as asked:
            told = self.fill()
            self.assertEqual((told["dances"], told["without album"]), ({"indexed": 1, "malformed": 1}, ["Test Choir - Paper Boats"]))
            asked.assert_not_called()
            told = self.fill("--albums")
            self.assertEqual((told["dances"]["unchanged"], told["albums"], told["without album"]), (1, {"filled": 1}, []))
            self.fill("--albums")
            asked.assert_called_once()

    def test_of_a_recording_of_the_stage_only_the_song_and_its_lines_are_taken_and_not_believed(self) -> None:
        def music_of(lines: list[dict]) -> str:
            return json.dumps({"dt": 1, "type": "data", "key": "music", "value": {"id": ID, "title": "Paper Boats", "artist": "Test Choir", "tempo": 120, "duration": SECONDS, "radio": False,
                               "url": "http://x/none.m4a?token=secret", "along": {"words": "private"}, "lyrics": [{**line, "note": "private"} for line in lines]}})
        file = self.folder / "recordings" / "music-1.jsonl"
        file.parent.mkdir()
        file.write_text("\n".join((json.dumps({"type": "say", "text": "private music"}), music_of(timed()[:2]), music_of(timed()), music_of(timed())[:200])))
        self.assertNotIn("snapshots", self.fill())
        self.assertFalse(self.database.exists() and song_library.recording(ID), "nothing is looked for that was not named")
        self.assertEqual(self.fill("--snapshot", str(file))["snapshots"], {"kept": 1})
        self.assertEqual(song_library.lines(track()), [])
        self.assertEqual(song_library.offered(track())["lines"], timed())
        for private in ("private", "secret", "http"):
            self.assertNotIn(private, self.dump())

    def music_row(self, file: str, lines: list[dict], beats: dict) -> str:
        value = {"id": ID, "title": "Paper Boats", "artist": "Test Choir", "tempo": beats["tempo"], "duration": beats["duration"], "beats": beats, "lyrics": lines}
        (path := self.folder / file).write_text(json.dumps({"type": "data", "key": "music", "value": value}))
        return str(path)

    def test_a_length_is_kept_without_a_beat_but_never_one_that_was_made_up(self) -> None:
        for name, beats, kept in (("told with the track", songs.unheard(track(), [])["beats"], 60_000), ("heard, no pulse", {**BEATS, "tempo": 0, "fps": 30}, 60_000),
                                  ("made up", songs.unheard(track(duration_ms=0), [])["beats"], 0), ("no number", {**BEATS, "duration": float("nan")}, 0),
                                  ("a yes", {**BEATS, "duration": True}, 0), ("before the start", {**BEATS, "duration": -60.0}, 0)):
            with self.subTest(name):
                self.database.unlink(missing_ok=True)
                self.assertEqual(self.fill("--snapshot", self.music_row("stage.rows", timed(), beats))["snapshots"], {"kept": 1})
                self.assertEqual(song_library.recording(ID)["duration_ms"], kept)
                self.assertEqual(song_library.offered(track())["lines"], timed(), "the recording itself is still known by it")

    def test_broken_lines_do_not_push_out_whole_ones(self) -> None:
        broken = self.music_row("broken.rows", [*timed(), {"n": 4, "t": 50.0, "end": 52.0, "text": "a", "chars": []}], BEATS)
        self.assertEqual(self.fill("--snapshot", broken)["snapshots"], {"refused": 1})
        self.assertIsNone(song_library.offered(track()))
        whole = self.music_row("whole.rows", timed(), BEATS)
        self.assertEqual(self.fill("--snapshot", broken, "--snapshot", whole)["snapshots"], {"kept": 1})
        self.assertEqual(song_library.offered(track())["lines"], timed())

    def test_words_that_are_handed_in_wait_for_the_ear(self) -> None:
        write_dance(self.folder)
        (words := self.folder / "song.lrc").write_text("".join(f"[00:{t:02d}.00]{text}\n" for t, text in zip(TIMES, WORDS)), encoding="utf-8")
        self.assertEqual(self.fill("--words", f"{ID}={words}", "--words", f"unknown_one={words}")["words"], {"kept": 1, "refused": 1})
        self.assertEqual(song_library.lines(track()), [])
        self.assertEqual([line["text"] for line in song_library.offered(track())["lines"]], WORDS)


if __name__ == "__main__":
    unittest.main()
