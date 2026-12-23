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
from test_stage_late_lyrics import PLAIN, LateCase, settle
from test_stage_sandbox import StageTest

import finder
import music
import painter
import performance
import song_concept
import song_media
import song_prompts

look_up = song_concept.look_up  # the sandbox keeps the others from it
TRACK = {"id": "video1", "title": "체포하겠어", "artist": "ILLIT", "url": "http://x/a.m4a", "lyrics": PLAIN}
LOOK = "flash-lit 35mm, crimson & teal"
SHEET = f"""WRONG: 2
ARTWORK: 2 empty, 3 empty, 1 people
PALETTE: #1E1B18 #8C8371 #A3222B #5FB5B0 #E3D9C3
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
    return song_concept.Evidence([('cover of "BREAK EVEN" by ILLIT', picture(1)), ("thumbnail of the video", picture(2, (1280, 720)))],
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
        for patch in (mock.patch.object(song_concept, "KEPT", self.kept), mock.patch.object(painter, "ARTWORK", self.kept)):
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
        covers = [caption for caption, _ in evidence.pictures if caption.startswith("cover")]
        self.assertEqual({'cover of "album 1" by ILLIT, 2026, K-Pop'}, set(covers))
        self.assertEqual(("mv", True), (evidence.video, evidence.official))
        self.assertEqual(3, len(evidence.frames))  # the three stills, when the storyboard does not come
        self.assertIn("- 습관성 친절은 범죄", evidence.texts[0][1])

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
        self.assertEqual(["m", song_concept.EYES[0]], tried)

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
        self.assertEqual(('<figure data-picture="a"></figure>', {}), (concept.dress('<figure data-picture="a"></figure>'), concept.sheet))


class PainterTest(ConceptTest):
    def test_a_picture_is_ordered_as_a_piece_of_the_release(self) -> None:
        async def run():
            concept = song_concept.of(TRACK, "m")
            await concept.task
            return concept.dress('<cue id="w"><figure data-picture="a &quot;whistle&quot;" data-shape="wide"></figure>'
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
        beat = song_media.parse_beat('<cue op="media" line="0" means="약속은 없었다" idea="닿지 않은 새끼손가락" kind="picture" prompt="two hands"></cue>')
        self.assertEqual(("약속은 없었다", "닿지 않은 새끼손가락"), (beat.means, beat.idea))
        beat.world, beat.artwork = LOOK, "0123456789ab-art1.png"
        with mock.patch.object(painter, "picture", return_value="no such key") as order:
            song_media.collect(beat, 0)
        order.assert_called_once_with("two hands", "tall", LOOK, cut=False, artwork=("0123456789ab-art1.png",))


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
            while "song" not in performance._known or not getattr(performance._known["song"], "prompts", None):
                await asyncio.sleep(0.01)
            self.assertIn(LOOK, performance._known["song"].prompts[0][1])
            preparing.cancel()
        with mock.patch.object(song_concept, "look_up", return_value=found()), mock.patch.object(song_concept.models, "stream_model", says(SHEET)):
            self.play(story)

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

    def test_no_artwork_leaves_the_prompts_as_they_were(self) -> None:
        async def story(session, page):
            session.perform(self.track(lyrics=PLAIN))
            while "media" not in [name for name, _ in getattr(performance._known.get("song"), "prompts", [])]:
                await asyncio.sleep(0.01)
            for _, prompt in performance._known["song"].prompts:
                self.assertNotIn(song_prompts.CONCEPT[:40], prompt)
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
