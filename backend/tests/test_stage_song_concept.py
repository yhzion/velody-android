"""The artwork and the world of a song. 2026-12-23: "해당 노래와 앨범과 가수의 아트워크를 배경이미지로 생성해라." """
import asyncio
import io
import json
import logging
import tempfile
import threading
import urllib.parse
from pathlib import Path
from unittest import mock

from PIL import Image, ImageFilter, ImageStat
from test_stage_late_lyrics import PLAIN, SYNCED, LateCase, hands, settle
from test_stage_sandbox import StageTest

import finder
import model_choice
import music
import painter
import performance
import song_concept
import song_media
import song_prompts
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
        song_concept._concepts.clear()
        self.style = mock.Mock(return_value=song_styles.ARTWORK)
        for patch in (mock.patch.object(song_styles, "FILE", Path(folder.name) / "styles.json"), mock.patch.object(song_styles.random, "choice", self.style),
                      mock.patch.object(song_concept, "KEPT", self.kept), mock.patch.object(painter, "ARTWORK", self.kept)):
            patch.start()
            self.addCleanup(patch.stop)


class SourcesTest(ConceptTest):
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
        again = self.artist([])  # the next song of the release
        self.web.assert_not_called()
        self.assertEqual(["news2.com"], [p.source for p in again.pictures])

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
        beat = song_media.parse_beat('<cue op="media" line="0" kind="picture" prompt="young woman running"></cue>')
        self.assertEqual("small distant fully dressed figure running", beat.prompt)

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

    def test_the_second_time_it_is_there_at_once_whichever_upload_is_played(self) -> None:
        async def run(track):
            concept = song_concept.of(track, "m")
            await concept.known.wait()
            await concept.task
            return concept.sheet
        with mock.patch.object(song_concept, "look_up", return_value=found()) as look, mock.patch.object(song_concept.models, "stream_model", says(SHEET)):
            first = asyncio.run(run(TRACK))
            song_concept._concepts.clear()  # another day
            again = asyncio.run(run({**TRACK, "id": "video2"}))
        self.assertEqual(LOOK, first["PAINT"])
        self.assertEqual(first, again)
        look.assert_called_once()

    def test_without_a_picture_one_line_of_the_log_says_so(self) -> None:
        async def run():
            concept = song_concept.of(TRACK, "m")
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

    def test_nothing_is_painted_before_the_hand_is_known(self) -> None:
        async def run():
            look = song_concept.Look(TRACK, "m", [])
            self.assertEqual("<figure hidden></figure>", look.dress('<figure data-picture="too early"></figure>'))
            look.prefer("ink wash")  # instead of what?
            self.assertEqual("", look.style)
            await look.concept.task
        asyncio.run(run())
        self.style.assert_not_called()

    def ordered(self, cue: str) -> list[tuple]:
        """What the painter is told for every picture of a cue."""
        with mock.patch.object(painter, "painters") as painters:
            self.left = painter.order_pictures(cue)
        return [call.args for call in painters.submit.call_args_list]

    def test_no_hangul_reaches_the_painter(self) -> None:
        for style in (song_styles.ARTWORK, *song_styles.STYLES):
            with self.subTest(style):
                self.style.return_value = style
                look = self.play(sheet=SHEET.replace("worn chrome", "worn 크롬 chrome").replace(LOOK, LOOK + " 한국 노래"))
                told = self.ordered(look.dress('<cue><figure data-picture="a 호루라기 whistle"></figure><figure data-picture="a 별 star" data-cut></figure>'
                                               '<figure data-picture="호루라기"></figure></cue>') + look.opening(False))
                self.assertEqual(3, len(told))
                for prompt in (args[2] for args in told):
                    self.assertTrue(prompt.isascii(), prompt)
                beat = song_media.parse_beat('<cue op="media" line="0" kind="picture" means="고백 love" prompt="a 빨간 red door"></cue>')
                self.assertTrue((beat.prompt + beat.means).isascii())
                self.assertIsNone(song_media.parse_beat('<cue op="media" line="0" kind="picture" prompt="빨간 문"></cue>'))

    def test_another_hand_leads_the_words_and_sees_only_the_colours(self) -> None:
        self.style.return_value = "pop art"
        whole, cut = self.ordered(self.play().dress('<cue><figure data-picture="a whistle"></figure><figure data-picture="a star" data-cut></figure></cue>'))
        self.assertTrue(whole[2].startswith("A pop art print: a whistle, thick black contours"), whole[2])
        self.assertIn("Colours: near-black, greige, crimson", whole[2])
        self.assertNotIn(LOOK, whole[2])
        self.assertTrue(whole[4][0].endswith("-tone.png"))
        with Image.open(self.kept / whole[4][0]) as im:
            self.assertLess(max(im.size), 400)
        self.assertTrue(cut[2].startswith("A pop art print: a star"))
        self.style.return_value = "pencil drawing"  # without colours
        self.assertEqual(painter.paint, self.ordered(self.play().dress('<figure data-picture="a door">'))[0][0])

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
        before = look.order("a door")
        self.assertFalse(look.restyle(["수묵화로 해줘", "글자 더 크게"]))
        self.assertTrue(look.restyle(["수묵화로 해줘", "픽셀로"]))
        self.assertNotEqual(before, look.order("a door"))

    def test_the_director_may_refuse_the_style_until_something_is_painted(self) -> None:
        look = self.play()
        look.prefer("ink wash")
        self.assertEqual("ink wash", look.style)
        look.order("a door")
        look.prefer("pop art")
        self.assertEqual("ink wash", look.style)
        look = self.play(looks=["유화로"])
        look.prefer("pop art")
        self.assertEqual("oil painting", look.style)

    def test_a_hand_paints_nothing_by_itself(self) -> None:
        cue = '<cue id="l1-x"><figure data-picture="a wall"></figure><figure data-material="abc.jpg"></figure></cue>'
        self.assertEqual('<cue id="l1-x"><figure hidden></figure><figure data-material="abc.jpg"></figure></cue>', self.play().bare(cue))

    def test_the_painter_never_hears_of_a_lens(self) -> None:
        for said, heard in (("low sun, horizon low, wide anamorphic lens", "low sun, horizon low"), ("24mm wide-angle, cold ring light.", "cold ring light"),
                            ("soft glow, grainy 35mm film", "soft glow, grainy 35mm film"), ("wide lens", "")):
            self.assertEqual(heard, song_concept.unframed(said))
        look = self.play(sheet=SHEET + "\nLIGHT: low sun, wide anamorphic lens\n")
        look.prefer("ink wash")
        self.assertIn("low sun", look.order("a door")[0])
        self.assertNotIn("lens", look.order("a door")[0])

    def test_a_picture_with_hands_is_not_painted(self) -> None:
        cue = '<cue op="media" line="1" why="w" kind="picture" prompt="{}"></cue>'
        self.assertIsNone(song_media.parse_beat(cue.format("a fence curving into an open hand")))
        self.assertIsNotNone(song_media.parse_beat(cue.format("a hand-painted wooden door")))

    def test_every_genre_has_styles_that_exist(self) -> None:
        self.assertEqual(set(song_styles.STYLES), {name for row in song_styles.TABLE.values() for name in row})

    def test_a_picture_is_ordered_as_a_piece_of_the_release(self) -> None:
        async def run():
            look = song_concept.Look(TRACK, "m", [])
            await look.concept.task
            return look.dress('<cue id="w"><figure data-picture="a &quot;whistle&quot;" data-shape="wide"></figure>'
                                 '<figure data-picture="a spark for a young woman" data-cut data-world="mine"></figure></cue>')
        with mock.patch.object(song_concept, "look_up", return_value=found()), mock.patch.object(song_concept.models, "stream_model", says(SHEET)):
            cue = asyncio.run(run())
        with mock.patch.object(painter, "painters") as painters:
            out = painter.order_pictures(cue)
        whole, cut = [call.args for call in painters.submit.call_args_list]
        self.assertEqual((painter.paint_like, painter.SHAPES["wide"]), (whole[0], whole[3]))
        self.assertTrue(whole[2].startswith(LOOK))  # behind the motif it has no effect on the painter
        self.assertIn('a "whistle"', whole[2])
        self.assertEqual(2, len(whole[4]))
        self.assertEqual(painter.paint, cut[0])
        self.assertIn("worn chrome", cut[2])
        self.assertNotIn("woman", cut[2])
        self.assertNotIn("data-artwork", out)
        self.assertNotIn("data-world", out)

    def test_without_the_files_it_is_painted_from_the_words(self) -> None:
        with mock.patch.object(painter, "paint") as paint:
            painter.paint_like("k.webp", "like it", (800, 1280), ("0123456789ab-art1.png",), "plain words")
        paint.assert_called_once_with("k.webp", "plain words", (800, 1280))

    def test_a_beat_brings_its_reading_and_is_painted_like_the_release(self) -> None:
        beat = song_media.parse_beat('<cue op="media" line="0" means="no promise" idea="a loose ribbon" kind="picture" prompt="two cups"></cue>')
        self.assertEqual(("no promise", "a loose ribbon"), (beat.means, beat.idea))
        beat.world, beat.artwork = LOOK, "0123456789ab-art1.png"
        with mock.patch.object(painter, "picture", return_value="no such key") as order:
            song_media.collect(beat, 0)
        order.assert_called_once_with("two cups", "tall", LOOK, cut=False, artwork=("0123456789ab-art1.png",))


class SongTest(ConceptTest, LateCase):
    """The song goes on while its artwork is still being looked for."""

    def test_the_light_is_up_before_the_artwork_is_found_and_then_changes_to_it(self) -> None:
        there = threading.Event()
        self.addCleanup(there.set)

        def look(track):
            there.wait(5)
            return found()

        async def story(session, page):
            def scenes():
                return [m["xml"] for m in page.got if m["type"] == "cue" and 'op="scene"' in m["xml"]]
            session.perform(self.track(lyrics=PLAIN))
            await settle()
            p = performance._known["song"]
            self.assertEqual(1, len(scenes()))  # nobody has waited
            self.assertNotIn(LOOK, p.prompts[0][1])
            self.assertNotIn("media", [name for name, _ in p.prompts])  # pictures from another world are not even planned
            there.set()
            while len(scenes()) < 2 or "media" not in [name for name, _ in p.prompts] or not any('id="world"' in m.get("xml", "") for m in page.got):
                await asyncio.sleep(0.01)
            self.assertIn('palette="#1E1B18 #8C8371 #A3222B #5FB5B0 #E3D9C3"', scenes()[1])
            self.assertIn('ink="#F1E9D8"', scenes()[1])
            self.assertIn(".v1", scenes()[1])  # the letters stay
            backs = [m["xml"] for m in page.got if m["type"] == "cue" and 'id="world"' in m["xml"]]
            self.assertEqual(1, len(backs))  # the first background waits for no model
            self.assertIn("data-material=", backs[0])
            self.assertIn("habitual kindness misled her", next(prompt for name, prompt in p.prompts if name == "media"))
        with mock.patch.object(song_concept, "look_up", look), mock.patch.object(song_concept.models, "stream_model", says(SHEET)):
            self.play(story)

    def test_a_prepared_song_begins_in_its_own_light(self) -> None:
        async def story(session, page):
            preparing = asyncio.create_task(performance.prepare(session.hello, self.track(lyrics=PLAIN), "m"))
            while "curtain" not in [name for name, _ in getattr(performance._known.get("song"), "prompts", [])]:
                await asyncio.sleep(0.01)
            self.assertIn(LOOK, next(prompt for name, prompt in performance._known["song"].prompts if name == "curtain"))
            preparing.cancel()
        with mock.patch.object(song_concept, "look_up", return_value=found()), mock.patch.object(song_concept.models, "stream_model", says(SHEET)):
            self.play(story)

    def test_what_a_hand_would_paint_never_reaches_the_painter(self) -> None:
        async def speak(stream):
            yield '<cue id="l0-x" layer="words"><b>word</b><figure data-picture="a wall nobody has planned"></figure></cue>'

        async def read():
            p = performance.Performance(self.track(lyrics=PLAIN), {"w": 475, "h": 751}, "m")
            try:
                return [cue async for cue in p._read("l0", "write it", 0, "m")]
            finally:
                p.look.concept.task.cancel()
        self.read.stop()
        self.addCleanup(self.read.start)
        with mock.patch.object(performance.models, "speak", speak), mock.patch.object(performance, "system_text", lambda: "x"), \
                mock.patch.object(painter, "picture") as painted:
            cues = asyncio.run(read())
        painted.assert_not_called()
        self.assertEqual(1, len(cues))
        self.assertIn("word", cues[0])

    def test_the_planner_of_the_pictures_does_not_get_the_rules_for_drawing(self) -> None:
        async def speak(stream):
            asked[stream.id.rsplit("-", 1)[1]] = stream.system
            yield ""

        async def read():
            p = performance.Performance(self.track(lyrics=PLAIN), {"w": 475, "h": 751}, "m")
            try:
                for name in ("media", "l0"):
                    [cue async for cue in p._read(name, "write it", 0, "m")]
            finally:
                p.look.concept.task.cancel()
        asked: dict[str, str] = {}
        self.read.stop()
        self.addCleanup(self.read.start)
        with mock.patch.object(performance.models, "speak", speak), mock.patch.object(performance, "system_text", lambda: "how to draw"):
            asyncio.run(read())
        self.assertEqual({"media": song_prompts.MEDIA, "l0": "how to draw"}, asked)

    def test_the_release_is_there_before_a_slow_curtain(self) -> None:
        async def slow(p, name, prompt, rank, model):
            if name == "curtain":
                await asyncio.sleep(60)
            yield ""

        async def story(session, page):
            session.perform(self.track(lyrics=PLAIN))
            while not any('id="world"' in m.get("xml", "") for m in page.got):
                await asyncio.sleep(0.01)
            told = [m["xml"] for m in page.got if m["type"] == "cue"]
            light = next(xml for xml in told if 'op="scene"' in xml)
            self.assertIn("#1E1B18 #8C8371", light)
            kinds = [m["type"] for m in page.got]
            self.assertLess(kinds.index("moment"), page.got.index(next(m for m in page.got if m.get("xml") == light)))  # that clears the page
        with mock.patch.object(song_concept, "look_up", return_value=found()), mock.patch.object(song_concept.models, "stream_model", says(SHEET)), \
                mock.patch.object(performance.Performance, "_read", slow):
            self.play(story)

    def test_a_plan_made_while_it_plays_begins_with_the_lines_to_come(self) -> None:
        sections = [{"start": 0.0, "end": 30.0, "energy": 0.5}]
        plan = song_prompts.media_prompt({"title": "노래"}, {0: "하나", 7: "여덟"}, sections, {}, 7)
        self.assertIn("before line 7 comes too late", plan)
        self.assertNotIn("too late", song_prompts.media_prompt({"title": "노래"}, {0: "하나"}, sections, {}))

    def test_a_wish_for_another_hand_repaints_what_is_still_to_come(self) -> None:
        ordered = []

        def order(words, *more, **kw):
            ordered.append(words)
            (painter.MATERIALS / "pic-000000000000.webp").write_bytes(b"painted")
            return "pic-000000000000.webp"

        async def planned(p, name, prompt, rank, model):
            if name == "media":
                yield '<cue op="media" line="3" kind="picture" why="the turn" prompt="a red door"></cue>'
                yield '<cue op="media" line="1" kind="picture" prompt="wallpaper"></cue>'
                return
            async for cue in hands(p, name, prompt, rank, model):
                yield cue

        async def story(session, page):
            session.perform(self.track(lyrics=SYNCED))
            while not any("a red door" in words for words in ordered):
                await asyncio.sleep(0.01)
            p = performance._known["song"]
            p.wish({**p.wishes, "looks": ["수묵화로 해줘"]}, "수묵화로 해줘")
            while not any("ink wash" in words and "a red door" in words for words in ordered):
                await asyncio.sleep(0.01)
            self.assertEqual(["a red door"], [beat.prompt for beat in p.media.values()])  # one without a reason is not painted
            await settle()
            since = next(i for i, words in enumerate(ordered) if "ink wash" in words)
            self.assertTrue(all("ink wash" in words for words in ordered[since:]), ordered)
        with mock.patch.object(song_concept, "look_up", return_value=found()), mock.patch.object(song_concept.models, "stream_model", says(SHEET)), \
                mock.patch.object(performance.Performance, "_read", planned), mock.patch.object(painter, "picture", order):
            self.play(story)

    def test_no_artwork_leaves_the_prompts_as_they_were(self) -> None:
        async def story(session, page):
            session.perform(self.track(lyrics=PLAIN))
            while "media" not in [name for name, _ in getattr(performance._known.get("song"), "prompts", [])]:
                await asyncio.sleep(0.01)
            for _, prompt in performance._known["song"].prompts:
                self.assertNotIn("ABOUT:", prompt)
        self.play(story)

    def test_the_letters_of_a_dark_scene_are_readable_in_a_light_release(self) -> None:
        scene = '<cue op="scene" palette="#000000" ink="#ffffff" bg="#000"><style>.v1 .u{color:#fefefe}.v2 .u{color:#1D4F91}</style></cue>'
        lit = performance._relit(scene, {"PALETTE": "#FBFDF8 #A6EA6C #5DB62E #1D4F91 #0B0D0C", "INK": "#0B0D0C"})
        self.assertEqual("#0B0D0C", performance.attr(lit, "ink"))
        self.assertIn("#FBFDF8", performance.attr(lit, "bg"))
        self.assertIn(".v1 .u{color:var(--ink)}.v2 .u{color:#1D4F91}", lit)


if __name__ == "__main__":
    import unittest
    unittest.main()
