"""The artwork and the world of a song. 2026-12-23: "해당 노래와 앨범과 가수의 아트워크를 배경이미지로 생성해라." """
import asyncio
import colorsys
import io
import json
import logging
import tempfile
import threading
import urllib.parse
from pathlib import Path
from unittest import mock

from PIL import Image, ImageFilter, ImageStat
from test_stage_late_lyrics import PLAIN, SYNCED, LateCase, settle
from test_stage_sandbox import StageTest

import finder
import model_choice
import music
import painter
import performance
import song_concept
import song_styles

look_up = song_concept.look_up  # the sandbox keeps the others from it
TRACK = {"id": "video1", "title": "체포하겠어", "artist": "ILLIT", "url": "http://x/a.m4a", "lyrics": PLAIN}
LOOK = "flash-lit 35mm, crimson & teal"
SHEET = f"""WRONG: 2
GENRE: kpop
ARTWORK: 2 empty, 3 empty, 1 people
PALETTE: #1E1B18 #8C8371 #A3222B #5FB5B0 #E3D9C3
COLOURS: near-black, greige 회색, crimson
INK: #F1E9D8
PAINT: {LOOK}
OPENING: an empty steel counter
STUFF: worn chrome
TYPE: slanted heavy grotesque
ABOUT: habitual kindness misled her, she ends it
SIGNS: iced tea = evidence
NEVER: a real police station
PLACES: billiard hall
THINGS: whistle
TAKEN: girls running on a road
WEAR: black jackets
TASTE: the whistle hook
MOOD: deadpan
SURE: known"""


def picture(seed: int, size: tuple[int, int] = (640, 640)) -> Image.Image:
    return Image.effect_noise((40, 40), 90 + seed).resize(size, Image.Resampling.NEAREST).convert("RGB")


def jpeg(seed: int, size: tuple[int, int] = (640, 640)) -> bytes:
    out = io.BytesIO()
    picture(seed, size).save(out, "JPEG")
    return out.getvalue()


def found(official: bool = True) -> song_concept.Evidence:
    return song_concept.Evidence([song_concept.Seen("song", "cover of the song", "Apple", picture(1)), song_concept.Seen("video", "thumbnail", "YouTube", picture(2, (1280, 720)))],
                                 [picture(n, (320, 180)) for n in (3, 4)], [("Genius", "about kindness")], "mv1", official)


def says(text: str, asked: list | None = None):
    def stream(model, system, user, on_text, stop, max_tokens=0, *more):
        if asked is not None:
            asked.append(user)
        for row in text.splitlines(keepends=True):
            on_text(row)
    return stream


class ConceptTest(StageTest):
    def setUp(self) -> None:
        super().setUp()
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.kept = Path(folder.name) / "heard"
        self.style = mock.Mock(return_value=song_styles.ARTWORK)
        for patch in (mock.patch.dict(song_styles._had, clear=True), mock.patch.object(song_styles.random, "choice", self.style),
                      mock.patch.object(song_concept, "KEPT", self.kept), mock.patch.object(painter, "ARTWORK", self.kept)):
            patch.start()
            self.addCleanup(patch.stop)


class SourcesTest(ConceptTest):
    def test_player_shows_catalogue_cover_and_date_but_never_a_video_still(self) -> None:
        evidence = song_concept.Evidence()
        evidence.add("video", "frame", "test", picture(1))
        self.assertEqual(song_concept.sleeve(TRACK, evidence), {})
        evidence.add("album", "cover", "test", picture(2), "2025-02")
        result = song_concept.sleeve(TRACK, evidence)
        self.assertEqual(result["released"], "2025-02")
        with Image.open(self.kept / Path(result["cover"]).name) as image:
            self.assertEqual(image.size, (400, 400))

    def test_a_song_that_waits_gets_its_cover_from_the_first_catalogue_that_has_it(self) -> None:
        asked = []

        def fetch(url, timeout=10, limit=0):
            at = urllib.parse.urlsplit(url)
            asked.append(at.netloc + (urllib.parse.parse_qs(at.query).get("country", [""])[0]))
            if at.netloc == "art":
                return jpeg(3, (600, 600))
            if at.netloc == "genius.com":
                raise OSError("away")
            here = [{"trackName": "Super Shy", "artistName": "NewJeans", "artworkUrl100": "https://art/1/100x100bb.jpg", "releaseDate": "2023-07-07", "collectionName": "Get Up",
                     "primaryGenreName": "K-Pop"}] if "country=kr" in at.query and "Super" in at.query else []
            return json.dumps({"results": here}).encode()

        with mock.patch.object(song_concept.finder, "fetch", fetch), mock.patch.dict(song_concept._sleeves, clear=True):
            song = {"title": "Super Shy", "artist": "NewJeans"}
            file = song_concept.coming_sleeve(song).result(5)
            self.assertEqual(file.parent, self.kept)
            self.assertEqual(asked[-1], "art")
            self.assertNotIn("itunes.apple.comjp", asked)
            before = len(asked)
            self.assertEqual(song_concept.coming_sleeve(song).result(5), file)
            self.assertEqual(len(asked), before, "a list that is drawn again asks the catalogues again")
            file.unlink()  # tidied away after a day
            self.assertTrue(song_concept.coming_sleeve(song).result(5).is_file())
            other = {"title": "Nobody Knows It", "artist": "Nobody"}
            for _ in range(2):  # one of the catalogues did not answer: the next time it may
                before = len(asked)
                self.assertIsInstance(song_concept.coming_sleeve(other).exception(5), OSError)
                self.assertGreater(len(asked), before)

    def test_only_what_belongs_to_the_song_and_the_artist_is_found(self) -> None:
        def fetch(url, timeout=10, limit=0):
            at = urllib.parse.urlsplit(url)
            if at.netloc == "itunes.apple.com":
                def song(title, by, n):
                    return {"trackName": title, "artistName": by, "artworkUrl100": f"https://art/{n}/100x100bb.jpg", "releaseDate": "2026-10-26",
                            "collectionName": f"album {n}", "primaryGenreName": "K-Pop"}
                return json.dumps({"results": [song("체포하겠어 (Cover Version)", "ILLIT", 7), song("체포하겠어", "다른 가수", 8), song("Magnetic", "ILLIT", 9),
                                               song("체포하겠어 (You're Under Arrest)", "ILLIT", 1)]}).encode()
            if at.netloc in ("art", "i.ytimg.com"):
                return jpeg(sum(map(ord, at.path)), (1280, 720) if "ytimg" in url else (600, 600))
            raise OSError("away")

        def ytdlp(args, runner):
            if "ytsearch" in args[-1]:
                return json.dumps({"entries": [
                    {"id": "fan", "title": "ILLIT 체포하겠어 reaction", "channel": "fan", "duration": 190, "view_count": 9},
                    {"id": "other", "title": "Somebody - Something Official MV", "channel": "x", "duration": 190, "view_count": 99},
                    {"id": "mv", "title": "ILLIT (아일릿) '체포하겠어 (You’re Under Arrest)’ Official MV", "channel": "HYBE LABELS", "duration": 190, "view_count": 5}]})
            if args[-1].endswith("=mv") and "--write-comments" in args:
                return json.dumps({"comments": [{"text": "습관성 친절은\n범죄"}]})
            raise music.MusicError("no storyboard")

        with mock.patch.object(finder, "fetch", fetch), mock.patch.object(music, "_run_ytdlp", ytdlp):
            evidence = look_up(TRACK)
        covers = {p.caption for p in evidence.pictures if p.kind in ("song", "album")}
        self.assertEqual({'cover of the album "album 1" by ILLIT, 2026, K-Pop'}, covers)
        self.assertIn("song: no cover of its own", evidence.report())
        self.assertRegex(evidence.report(), "artist: not found, tried .* / ")  # in other words the second time
        self.assertEqual(("mv", True), (evidence.video, evidence.official))
        self.assertEqual(3, len(evidence.frames))  # the three stills, when the storyboard does not come
        self.assertIn("- 습관성 친절은 범죄", evidence.texts[0][1])

    def artist(self, fit: list) -> song_concept.Evidence:
        """What is found of the artist when the web has two pictures and the model that sees them answers with these."""
        evidence = song_concept.Evidence(names=["ILLIT (아일릿)"], album="BREAK EVEN")
        evidence.named.set()
        listed = [{"title": "ILLIT BREAK EVEN", "source": f"news{n}.com", "thumb": str(n)} for n in (1, 2)] + [{"title": "ILLIT", "source": "youtube.com", "thumb": "3"}]
        with mock.patch.object(finder, "web", return_value=listed) as self.web, mock.patch.object(finder, "small", lambda url: picture(int(url))), \
                mock.patch.object(finder, "ask", side_effect=fit) as self.asked:
            song_concept._artist("체포하겠어", "ILLIT", evidence)
        return evidence

    def test_a_picture_from_the_web_counts_only_when_a_model_has_seen_the_artist_on_it(self) -> None:
        self.assertEqual(["news2.com"], [p.source for p in self.artist([{"fit": [2, 9]}]).pictures])
        self.assertNotIn("youtube.com", self.asked.call_args.args[0])
        again = self.artist([{"fit": [1]}])  # the next song of the release: looked for anew
        self.assertEqual(["news1.com"], [p.source for p in again.pictures])

    def test_what_is_not_found_is_looked_for_in_other_words_and_then_said(self) -> None:
        for answers in ([{"fit": []}, {"fit": []}], [TimeoutError(), {"fit": []}]):
            evidence = self.artist(answers)
            self.assertEqual(2, len({call.args[1] for call in self.web.call_args_list}))
            self.assertIn("artist: not found, tried ILLIT", evidence.report())
        with mock.patch.object(song_concept.models, "stream_model", says(SHEET + "\nARTIST: striped shirts")):
            sheet = song_concept.draw_up(TRACK, found(), "m")
        self.assertEqual(("not found", "not found"), (sheet["ARTIST"], sheet["ALBUM"]))  # whatever the model believes to have seen

    def test_a_video_that_only_somebody_made_is_not_artwork(self) -> None:
        with mock.patch.object(song_concept.models, "stream_model", says(SHEET.replace("ARTWORK: 2 empty, 3 empty", "ARTWORK: 3 empty"))):
            sheet = song_concept.draw_up(TRACK, found(official=False), "m")
        self.assertEqual(1, len(sheet["ARTWORK"].split()))  # the cover alone

    def test_the_video_is_the_one_that_the_artist_has_published(self) -> None:
        def video(n, title, channel, seen):
            return {"id": n, "title": title, "channel": channel, "duration": 200, "view_count": seen}
        for videos, wanted in (([video("ai", "머무르 - 꿈꾸던 어른이 되었나요 AI MV", "Wondong", 900), video("own", "꿈꾸던 어른이 되었나요?", "머무르", 5)], "own"),
                               ([video("own", "꿈꾸던 어른이 되었나요?", "머무르", 5), video("mv", "꿈꾸던 어른이 되었나요? Official MV", "머무르", 1)], "mv")):
            self.assertEqual(wanted, song_concept._official(videos, "꿈꾸던 어른이 되었나요?", "머무르")["id"])
        self.assertTrue(song_concept._published(video("a", "[MV] IU(아이유) _ Through the Night(밤편지)", "1theK (원더케이)", 1), "아이유"))
        self.assertFalse(song_concept._published(video("a", "머무르 - 꿈꾸던 어른이 되었나요?", "NN Music", 1), "머무르"))


class SheetTest(ConceptTest):
    def test_it_grows_line_by_line_and_holds_files_of_fitting_artwork_only(self) -> None:
        seen = []
        with mock.patch.object(song_concept.models, "stream_model", says(SHEET)):
            sheet = song_concept.draw_up(TRACK, found(), "m", seen.append)
        self.assertNotIn("ABOUT", seen[0])
        self.assertEqual(LOOK, seen[0]["PAINT"])
        files = sheet["ARTWORK"].split()
        self.assertEqual(2, len(files))  # 1 and 3: picture 2 was said to be of something else
        for name in files:
            with Image.open(self.kept / name) as im:
                self.assertAlmostEqual(512 * 512, im.width * im.height, delta=20000)

    def test_a_picture_with_people_reaches_the_painter_only_as_colours(self) -> None:
        def detail(sheet, n):
            with Image.open(self.kept / sheet["ARTWORK"].split()[n]) as im:
                return ImageStat.Stat(im.convert("L").filter(ImageFilter.FIND_EDGES)).mean[0]
        with mock.patch.object(song_concept.models, "stream_model", says(SHEET.replace("3 empty", "3"))):
            unsaid = song_concept.draw_up(TRACK, found(), "m")
        blurred = detail(unsaid, 0)  # nobody has said that it is empty
        with mock.patch.object(song_concept.models, "stream_model", says(SHEET)):
            sheet = song_concept.draw_up(TRACK, found(), "m")
        self.assertGreater(detail(sheet, 0), 2 * detail(sheet, 1))
        self.assertGreater(detail(sheet, 0), 2 * blurred)

    def test_no_description_tells_an_age_or_makes_a_person_its_subject(self) -> None:
        for said, wanted in (("nine teenage girls, about 13 to 17, before a white wall", "nine small distant fully dressed figure, before a white wall"),
                             ("a 15-year-old girl with a whistle", "a small distant fully dressed figure with a whistle"),
                             ("a silver whistle on a manhole cover", "a silver whistle on a manhole cover")):
            self.assertEqual(wanted, song_concept.decent(said))

    def test_another_model_looks_when_the_chosen_one_cannot(self) -> None:
        tried = []

        def stream(model, *rest):
            tried.append(model)
            if len(tried) == 1:
                raise OSError("blind")
            says(SHEET)(model, *rest)
        with mock.patch.object(song_concept.models, "stream_model", stream):
            self.assertTrue(song_concept.draw_up(TRACK, found(), "m"))
        self.assertEqual({"m", model_choice.chosen("eyes")}, set(tried))

    def test_every_play_reads_the_world_of_the_song_anew(self) -> None:
        async def run():
            concept = song_concept.Concept(TRACK, "m")
            await concept.task
            return concept.sheet
        with mock.patch.object(song_concept, "look_up", return_value=found()) as look:
            for look_of_it in (LOOK, "ink on paper"):
                with mock.patch.object(song_concept.models, "stream_model", says(SHEET.replace(LOOK, look_of_it))):
                    self.assertEqual(look_of_it, asyncio.run(run())["PAINT"])
        self.assertEqual(2, look.call_count)
        self.assertEqual([], [f.name for f in self.kept.iterdir() if f.suffix == ".json"], "nothing is written down for another time")

    def test_without_a_picture_one_line_of_the_log_says_so(self) -> None:
        async def run():
            concept = song_concept.Concept(TRACK, "m")
            await concept.task
            return concept
        logging.disable(logging.NOTSET)
        with self.assertLogs("song_concept", "INFO") as logged, mock.patch.object(song_concept.models, "stream_model") as model:
            concept = asyncio.run(run())
        model.assert_not_called()
        self.assertEqual(1, len(logged.output))
        self.assertIn("no picture of the song was found", logged.output[0])
        self.assertEqual({}, concept.sheet)


class PainterTest(ConceptTest):
    def play(self, track=TRACK, looks=(), evidence=None, sheet=SHEET) -> song_concept.Look:
        """How a play of the song is painted, when its sheet is there."""
        async def run():
            look = song_concept.Look(track, "m", list(looks))
            await look.concept.task
            return look
        with mock.patch.object(song_concept, "look_up", return_value=evidence or found()), mock.patch.object(song_concept.models, "stream_model", says(sheet)):
            return asyncio.run(run())

    def test_one_hand_for_the_whole_play_and_another_one_for_the_next(self) -> None:
        song_styles.random.choice.side_effect = lambda row: row[0]
        first, second = self.play(), self.play()
        self.assertEqual([song_styles.ARTWORK, "cartoon"], [first.style, second.style])
        other = self.play({**TRACK, "title": "다른 노래"})
        self.assertNotIn(other.style, (second.style,))
        self.assertIn(self.play().style, (song_styles.ARTWORK, *song_styles.GENRES["kpop"]))

    def test_the_ear_tells_the_genre_when_nothing_is_written_about_it(self) -> None:
        look = self.play({**TRACK, "taste": {"genre": [["jazz", 0.6], ["blues", 0.2]]}}, sheet=SHEET.replace("GENRE: kpop\n", ""))
        self.assertEqual("jazz", look.genre())
        for heard, genre in (([["jazz", 0.6], ["kpop", 0.2]], "kpop"), ([["jazz", 0.4]], "kpop"), ([["jazz", 0.6]], "jazz")):  # the ear has to be sure
            self.assertEqual(genre, self.play({**TRACK, "title": f"b{heard}", "taste": {"genre": heard}}).genre())
        self.assertEqual("carol", self.play({**TRACK, "title": "c", "taste": {"genre": [["jazz", 0.9]]}}, sheet=SHEET.replace("GENRE: kpop", "GENRE: carol")).genre())

    def test_what_he_asks_for_is_heeded(self) -> None:
        for said, wanted in (("수묵화로 해줘", ("ink wash", set())), ("지브리 말고", (None, {"watercolour anime background"})),
                             ("지브리 말고 수채화로", ("watercolour", {"watercolour anime background"})), ("흑백 만화로", ("black-and-white manga", set())),
                             ("글자 더 크게", (None, set())), ("no cartoon please", (None, {"cartoon"}))):
            self.assertEqual(wanted, song_styles.wished([said]), said)
        look = self.play(looks=["수묵화로 해줘"])
        self.assertEqual("ink wash", look.style)
        self.assertFalse(look.restyle(["수묵화로 해줘", "글자 더 크게"]))
        self.assertTrue(look.restyle(["수묵화로 해줘", "픽셀로"]))
        self.assertEqual("pixel art", look.style) if "pixel art" in song_styles.STYLES else self.assertNotEqual("ink wash", look.style)

    def test_every_genre_has_styles_that_exist(self) -> None:
        self.assertEqual(set(song_styles.STYLES), {name for row in song_styles.TABLE.values() for name in row})

    def test_without_the_files_it_is_painted_from_the_words(self) -> None:
        with mock.patch.object(painter, "paint") as paint:
            painter.paint_like("k.webp", "like it", (800, 1280), ("0123456789ab-art1.png",), "plain words")
        paint.assert_called_once_with("k.webp", "plain words", (800, 1280))

class CourseTest(ConceptTest):
    """Where the light of the official video turns is measured, not described."""

    SCENES = [{"t": float(t), "end": t + 20.0, "lines": []} for t in range(0, 120, 20)]

    @staticmethod
    def stills(*colours) -> list:
        """One picture in two seconds, twenty seconds of every colour."""
        return [(k * 20 + n * 2 + 1.0, Image.new("RGB", (64, 36), c)) for k, c in enumerate(colours) for n in range(10)]

    def test_it_turns_where_the_hues_change_and_nowhere_else(self) -> None:
        teal, dark, rust = "#1e5a60", "#123a44", "#7a3a16"
        for colours, turns in (((teal, dark, teal, dark, rust, rust), [0, 4]), ((teal, dark) * 3, [0]), ((teal, teal, rust, rust, teal, dark), [0, 2, 4]), (("#404040",) * 6, [])):
            chapters = song_concept.chapters(self.stills(*colours), self.SCENES, [])
            self.assertEqual(turns, [c["from"] for c in chapters], colours)
        self.assertEqual([], song_concept.chapters(self.stills(*["#0a0a0b", "#c8c8c8"] * 3), self.SCENES, []))  # black and white
        first, last = song_concept.chapters(self.stills(teal, dark, teal, dark, rust, rust), self.SCENES, ["#2c6e6a", "#e8e8e8"])
        hue = lambda c: colorsys.rgb_to_hls(*(int(c[i: i + 2], 16) / 255 for i in (1, 3, 5)))[0]  # noqa: E731
        self.assertAlmostEqual(hue("#2c6e6a"), hue(first["light"]), delta=0.02, msg="in the shade that the sheet has for it")
        self.assertLess(hue(last["light"]), 0.12)


class SongTest(ConceptTest, LateCase):
    """The song goes on while its artwork is still being looked for."""

    def test_the_space_is_there_before_the_artwork_is_found_and_then_takes_its_colours(self) -> None:
        there = threading.Event()
        self.addCleanup(there.set)

        def look(track):
            there.wait(5)
            return found()

        async def story(session, page):
            session.perform(self.track(lyrics=SYNCED))
            await settle()
            self.assertTrue(page.space()[0]["scenes"], "nobody has waited")
            self.assertNotIn("#a3222b", page.space()[-1]["palette"])
            there.set()
            while "#a3222b" not in page.space()[-1]["palette"]:
                await asyncio.sleep(0.01)
            self.assertEqual("#f1e9d8", page.space()[-1]["ink"])
            songs = [m["value"] for m in page.got if m.get("key") == "music"]
            self.assertNotIn("cover", songs[0])
            self.assertTrue(songs[-1]["cover"].endswith("-cover.webp"))
            self.assertEqual(sum(m["type"] == "play" for m in page.got), 1)
        with mock.patch.object(song_concept, "look_up", look), mock.patch.object(song_concept.models, "stream_model", says(SHEET)):
            self.play(story)


if __name__ == "__main__":
    import unittest
    unittest.main()
