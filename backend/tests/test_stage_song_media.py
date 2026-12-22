"""The song's media beats: parsed from the planner, collected without blocking, and staged in 3D with film-recap effects."""
import re
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from test_stage_sandbox import StageTest, common, cues, painter

import finder
import solids
import song_media


def overlap(a: tuple[float, float, float, float], b: tuple[float, float, float, float]) -> float:
    ox = min(a[0] + a[2], b[0] + b[2]) - max(a[0], b[0])
    oy = min(a[1] + a[3], b[1] + b[3]) - max(a[1], b[1])
    return max(0.0, ox) * max(0.0, oy)


def css_of(cue: str) -> str:
    return cue.split("<style>", 1)[1].split("</style>", 1)[0]


class ParseBeatTest(unittest.TestCase):
    TEXT = {0: "첫 줄", 3: "강동원 살짝 닮고"}

    def test_a_planner_line_becomes_a_beat(self) -> None:
        cue = ('<cue op="media" line="3" kind="meme" name="강동원" en="Kang Dong-won" query="강동원 짤" prompt="" '
               'motion="" shape="wide" effect="punch" place="" caption="강동원?!"> </cue>')
        beat = song_media.parse_beat(cue, self.TEXT)
        self.assertIsNotNone(beat)
        self.assertEqual((beat.line, beat.kind, beat.name, beat.en, beat.query),
                         (3, "meme", "강동원", "Kang Dong-won", "강동원 짤"))
        self.assertEqual((beat.shape, beat.effect, beat.place, beat.caption), ("wide", "punch", "", "강동원?!"))
        self.assertEqual(beat.raw, cue.strip())

    def test_defaults_and_op_may_be_absent(self) -> None:
        beat = song_media.parse_beat('<cue line="0" kind="picture" prompt="a red fox"></cue>', self.TEXT)
        self.assertIsNotNone(beat)
        self.assertEqual((beat.shape, beat.effect, beat.place, beat.caption), ("tall", "cutin", "", ""))
        self.assertEqual((beat.name, beat.en, beat.query, beat.motion), ("", "", "", ""))


    def test_on_is_kept_only_for_velody(self) -> None:
        beat = song_media.parse_beat(
            '<cue op="media" line="0" kind="picture" prompt="x" on="velody"></cue>', self.TEXT)
        self.assertEqual(beat.on, "velody")
        beat = song_media.parse_beat(
            '<cue op="media" line="0" kind="picture" prompt="x" on="vel&#111;dy"></cue>', self.TEXT)
        self.assertEqual(beat.on, "velody")
        for other in ("", "main", "Velody", "velody x"):
            with self.subTest(other):
                cue = f'<cue op="media" line="0" kind="picture" prompt="x" on="{other}"></cue>'
                self.assertEqual(song_media.parse_beat(cue, self.TEXT).on, "")

    def test_a_valid_place_is_kept_and_an_invalid_one_cleared(self) -> None:
        cue = '<cue op="media" line="0" kind="picture" prompt="x" place="0.1 0.2 0.3 0.4"></cue>'
        self.assertEqual(song_media.parse_beat(cue, self.TEXT).place, "0.1 0.2 0.3 0.4")
        for bad in ("0.8 0 0.5 0.5", "0 0 0 0.5", "0 0 1", "abc", "-0.1 0 0.5 0.5", "nan 0 0.5 0.5"):
            with self.subTest(bad):
                cue = f'<cue op="media" line="0" kind="picture" prompt="x" place="{bad}"></cue>'
                self.assertEqual(song_media.parse_beat(cue, self.TEXT).place, "")

    def test_caption_is_stripped_and_limited_to_thirty_characters(self) -> None:
        cue = '<cue op="media" line="0" kind="picture" prompt="x" caption="  ' + "가" * 40 + '  "></cue>'
        self.assertEqual(song_media.parse_beat(cue, self.TEXT).caption, "가" * 30)

    def test_escaped_planner_values_are_unescaped_once(self) -> None:
        cue = ('<cue op="media" line="0" kind="photo" name="A &amp; B" en="C &amp; D" query="x &amp; y" '
               'prompt="p &amp; q" motion="m &amp; n" place="0.1 0.2 0.3 0.4" '
               'caption="강동원 &amp; 친구"></cue>')
        beat = song_media.parse_beat(cue, self.TEXT)
        self.assertIsNotNone(beat)
        self.assertEqual((beat.name, beat.en, beat.query), ("A & B", "C & D", "x & y"))
        self.assertEqual((beat.prompt, beat.motion), ("p & q", "m & n"))
        self.assertEqual((beat.place, beat.caption), ("0.1 0.2 0.3 0.4", "강동원 & 친구"))
        asset = song_media.Asset(key="x.jpg", kind="photo")
        out = song_media.build_cue(beat, asset, start=0, until=1, place="full", cue_id="m1")
        self.assertIn('<div class="cap">강동원 &amp; 친구</div>', out)
        self.assertNotIn("&amp;amp;", out)

    def test_photo_and_meme_need_any_one_name_or_query(self) -> None:
        for kind in ("photo", "meme"):
            for attr in ("name", "en", "query"):
                with self.subTest(kind=kind, attr=attr):
                    cue = f'<cue op="media" line="0" kind="{kind}" {attr}="Kang"></cue>'
                    self.assertIsNotNone(song_media.parse_beat(cue, self.TEXT))
            with self.subTest(kind=kind, missing=True):
                self.assertIsNone(song_media.parse_beat(f'<cue op="media" line="0" kind="{kind}"></cue>', self.TEXT))

    def test_solid_accepts_a_name_or_a_prompt_but_not_neither(self) -> None:
        for attr in ("name", "en", "query", "prompt"):
            with self.subTest(attr=attr):
                cue = f'<cue op="media" line="0" kind="solid" {attr}="a brass teapot"></cue>'
                beat = song_media.parse_beat(cue, self.TEXT)
                self.assertIsNotNone(beat)
                self.assertEqual(beat.kind, "solid")
        for cue in ('<cue op="media" line="0" kind="solid"></cue>',
                    '<cue op="media" line="0" kind="solid" caption="no source"></cue>'):
            with self.subTest(cue=cue):
                self.assertIsNone(song_media.parse_beat(cue, self.TEXT))

    def test_generated_kinds_need_a_prompt_and_a_film_a_motion(self) -> None:
        for kind in ("picture", "cutout"):
            with self.subTest(kind=kind):
                self.assertIsNotNone(song_media.parse_beat(f'<cue op="media" line="0" kind="{kind}" prompt="x"></cue>', self.TEXT))
                self.assertIsNone(song_media.parse_beat(f'<cue op="media" line="0" kind="{kind}"></cue>', self.TEXT))
        self.assertIsNotNone(song_media.parse_beat(
            '<cue op="media" line="0" kind="film" prompt="x" motion="waves roll"></cue>', self.TEXT))
        self.assertIsNone(song_media.parse_beat(
            '<cue op="media" line="0" kind="film" prompt="x"></cue>', self.TEXT))
        self.assertIsNone(song_media.parse_beat(
            '<cue op="media" line="0" kind="film" motion="waves roll"></cue>', self.TEXT))

    def test_bad_cues_are_not_beats(self) -> None:
        bad = [
            '<cue op="art" line="0" kind="picture" prompt="x"></cue>',
            '<cue op="media" kind="picture" prompt="x"></cue>',
            '<cue op="media" line="-1" kind="picture" prompt="x"></cue>',
            '<cue op="media" line="x" kind="picture" prompt="x"></cue>',
            '<cue op="media" line="2" kind="picture" prompt="x"></cue>',
            '<cue op="media" line="0" kind="dance" name="x"></cue>',
            '<cue op="media" line="0" kind="picture" prompt="x" shape="huge"></cue>',
            '<cue op="media" line="0" kind="picture" prompt="x" effect="wobble"></cue>',
            '<div op="media" line="0" kind="picture" prompt="x"></div>',
            "not a cue at all",
        ]
        for case in bad:
            with self.subTest(case):
                self.assertIsNone(song_media.parse_beat(case, self.TEXT))

    def test_parse_beats_keeps_only_valid_lines_in_order(self) -> None:
        lines = [
            '<cue op="media" line="0" kind="picture" prompt="first"></cue>',
            '<cue op="media" line="0" kind="picture"></cue>',
            '<cue op="media" line="3" kind="meme" name="강동원" effect="punch"></cue>',
        ]
        beats = song_media.parse_beats(lines, self.TEXT)
        self.assertEqual([b.line for b in beats], [0, 3])
        self.assertEqual([b.prompt for b in beats], ["first", ""])


class ChoosePlaceTest(unittest.TestCase):
    def test_explicit_place_is_kept(self) -> None:
        beat = song_media.Beat(line=0, kind="picture", prompt="x", place="0.1 0.2 0.3 0.4")
        self.assertEqual(song_media.choose_place(beat, "0.06 0.68 0.88 0.24", {"w": 475, "h": 751}), "0.1 0.2 0.3 0.4")

    def test_invalid_explicit_place_is_ignored(self) -> None:
        beat = song_media.Beat(line=0, kind="picture", prompt="x", place="0.9 0.9 0.5 0.5")
        place = song_media.choose_place(beat, "0.06 0.68 0.88 0.24", {"w": 475, "h": 751})
        box = cues.box(place)
        self.assertIsNotNone(box)
        self.assertFalse(cues.touch(box, cues.box("0.06 0.68 0.88 0.24")))

    def test_fullbleed_takes_the_whole_screen(self) -> None:
        beat = song_media.Beat(line=0, kind="meme", name="강동원", effect="fullbleed")
        self.assertEqual(song_media.choose_place(beat, "0.06 0.68 0.88 0.24", {"w": 475, "h": 751}), "full")

    def test_velody_props_take_the_anchor_or_their_own_place_and_ignore_the_lyric(self) -> None:
        hello = {"w": 475, "h": 751}
        line_place = "0.06 0.68 0.88 0.24"
        beat = song_media.Beat(line=0, kind="solid", prompt="x", on="velody")
        self.assertEqual(song_media.choose_place(beat, line_place, hello, anchor="0.3 0.62 0.4 0.3"), "0.3 0.62 0.4 0.3")
        self.assertEqual(song_media.choose_place(beat, line_place, hello, anchor="0.06 0.68 0.88 0.24"), line_place)
        beat = song_media.Beat(line=0, kind="solid", prompt="x", place="0.1 0.2 0.3 0.4", on="velody")
        self.assertEqual(song_media.choose_place(beat, line_place, hello, anchor="0.3 0.62 0.4 0.3"), "0.1 0.2 0.3 0.4")
        beat = song_media.Beat(line=0, kind="solid", prompt="x", on="velody")
        self.assertEqual(song_media.choose_place(beat, line_place, hello, anchor="not a place"), line_place)
        self.assertEqual(song_media.choose_place(beat, "bad", hello, anchor=""), "full")

    def test_every_effect_avoids_the_lyric_box_on_tall_and_wide_screens(self) -> None:
        sizes = {"cutin": (0.42, 0.32), "punch": (0.5, 0.42), "sticker": (0.38, 0.38),
                 "split": (0.5, 0.55), "portal": (0.5, 0.5)}
        for hello in ({"w": 475, "h": 751}, {"w": 1280, "h": 720}):
            for line_place in ("0.06 0.68 0.88 0.24", "0.06 0.08 0.88 0.3", "0.2 0.35 0.6 0.3"):
                lyric = cues.box(line_place)
                for effect, (bw, bh) in sizes.items():
                    with self.subTest(hello=hello, line_place=line_place, effect=effect):
                        beat = song_media.Beat(line=0, kind="photo", name="x", effect=effect)
                        place = song_media.choose_place(beat, line_place, hello)
                        self.assertRegex(place, r"^[\d.\s]+$")
                        x, y, w, h = cues.box(place)
                        self.assertTrue(all(0.0 <= v <= 1.0 for v in (x, y, w, h)), place)
                        self.assertLessEqual(x + w, 1.0 + 1e-6)
                        self.assertLessEqual(y + h, 1.0 + 1e-6)
                        if effect != "split":
                            self.assertAlmostEqual(w, bw, places=2)
                            self.assertAlmostEqual(h, bh, places=2)
                        self.assertLessEqual(overlap((x, y, w, h), lyric) / (lyric[2] * lyric[3]), 0.5, place)
                        if "0.68" in line_place:
                            self.assertFalse(cues.touch((x, y, w, h), lyric), place)


class BuildCueTest(unittest.TestCase):
    def test_cutin_photo_cue_has_stage_attrs_material_caption_and_3d_css(self) -> None:
        beat = song_media.Beat(line=2, kind="photo", effect="cutin", caption="강동원?!")
        asset = song_media.Asset(key="abc123.jpg", kind="photo", source="naver", of="강동원")
        cue = song_media.build_cue(beat, asset, start=12.34, until=14.5, place="0.04 0.04 0.42 0.32", cue_id="m1")
        self.assertTrue(cue.startswith('<cue id="m1" layer="info" place="0.04 0.04 0.42 0.32"'
                                       ' at="t:12.34" until="t:14.50" out="0.18s">'))
        self.assertTrue(cue.endswith("</cue>"))
        self.assertIn('<figure data-material="abc123.jpg"></figure>', cue)
        self.assertIn('<div class="cap">강동원?!</div>', cue)
        css = css_of(cue)
        self.assertLess(len(css), 2500)
        for needle in ("perspective: 900px", "transform-style: preserve-3d", "rotateY", "rotateX", "translateZ", "@keyframes"):
            self.assertIn(needle, css)
        self.assertNotIn("url(", css)
        self.assertNotIn("http", css)

    def test_every_effect_has_its_own_3d_style(self) -> None:
        styles = {}
        for effect in sorted(song_media.EFFECTS):
            with self.subTest(effect=effect):
                beat = song_media.Beat(line=0, kind="picture", effect=effect, caption="짤")
                asset = song_media.Asset(key="pic-0123456789ab.webp", kind="picture")
                cue = song_media.build_cue(beat, asset, start=0, until=2, place="0.04 0.04 0.4 0.4", cue_id="m1")
                css = css_of(cue)
                styles[effect] = css
                self.assertIn("perspective: 900px", css)
                self.assertIn("transform-style: preserve-3d", css)
                self.assertIn("rotateY", css)
                self.assertIn("translateZ", css)
                self.assertIn("@keyframes", css)
                self.assertNotIn("url(", css)
                self.assertLess(len(css), 2500)
        self.assertEqual(len(set(styles.values())), len(song_media.EFFECTS))
        self.assertIn("object-fit: cover !important", styles["fullbleed"])
        self.assertIn("object-fit: contain", styles["sticker"])
        self.assertIn("scale(1.3)", styles["punch"])
        self.assertIn("scale(.55)", styles["cutin"])
        self.assertIn("drop-shadow", styles["sticker"])
        self.assertIn("4s", styles["portal"])

    def test_film_asset_carries_data_film_and_custom_layer(self) -> None:
        beat = song_media.Beat(line=1, kind="film", effect="portal")
        asset = song_media.Asset(key="pic-abc123.webp", kind="film", film="pic-abc123.webm")
        cue = song_media.build_cue(beat, asset, start=1.5, until=4, place="0.1 0.1 0.5 0.5", cue_id="m2", layer="front")
        self.assertTrue(cue.startswith('<cue id="m2" layer="front" place="0.1 0.1 0.5 0.5"'))
        self.assertIn('<figure data-material="pic-abc123.webp" data-film="pic-abc123.webm"></figure>', cue)
        self.assertIn('at="t:1.50" until="t:4.00"', cue)
        self.assertNotIn('<div class="cap">', cue)

    def test_glb_solid_is_not_transformed_and_keeps_perspective(self) -> None:
        beat = song_media.Beat(line=2, kind="solid", effect="portal", caption="입체")
        asset = song_media.Asset(key="3d-deadbeef.glb", kind="solid")
        cue = song_media.build_cue(beat, asset, start=3, until=6, place="0.3 0.1 0.5 0.5", cue_id="m3")
        self.assertIn('<figure data-material="3d-deadbeef.glb"></figure>', cue)
        self.assertIn('<div class="cap">입체</div>', cue)
        css = css_of(cue)
        self.assertIn("perspective: 900px", css)
        self.assertIn("transform-style: preserve-3d", css)
        self.assertNotIn("rotateY", css)
        self.assertNotIn("rotateX", css)
        self.assertNotIn("translateZ", css)
        figure = css.split(".m figure{", 1)[1].split("}", 1)[0]
        self.assertNotIn("transform", figure)
        self.assertNotIn("overflow:hidden", figure)
        self.assertNotIn("url(", css)
        self.assertLess(len(css), 2500)

    def test_every_caption_avoids_ultra_bold_and_negative_tracking(self) -> None:
        cases = [(effect, "pic-0123456789ab.webp", "picture") for effect in sorted(song_media.EFFECTS)]
        cases += [(effect, "3d-deadbeef.glb", "solid") for effect in sorted(song_media.EFFECTS)]
        for effect, key, kind in cases:
            with self.subTest(effect=effect, kind=kind):
                beat = song_media.Beat(line=0, kind=kind, effect=effect, caption="캡션")
                cue = song_media.build_cue(beat, song_media.Asset(key=key, kind=kind),
                                           start=0, until=2, place="0.04 0.04 0.4 0.4", cue_id="m1")
                css = css_of(cue)
                self.assertNotRegex(css, r"font-weight\s*:\s*[89]00\b")
                self.assertNotRegex(css, r"letter-spacing\s*:\s*-")
                weights = [int(v) for v in re.findall(r"font-weight\s*:\s*(\d+)", css)]
                self.assertTrue(weights)
                self.assertTrue(all(600 <= w <= 700 for w in weights), weights)
                tracking = re.findall(r"letter-spacing\s*:\s*([^;}]+)", css)
                self.assertTrue(tracking)
                self.assertTrue(all(not v.strip().startswith("-") for v in tracking), tracking)
                heights = [float(v) for v in re.findall(r"line-height\s*:\s*([\d.]+)", css)]
                self.assertTrue(heights)
                self.assertTrue(all(v >= 1.1 for v in heights), heights)

    def test_every_effect_responds_to_live_melody_signals_without_external_loads(self) -> None:
        cases = [(effect, "pic-0123456789ab.webp", "picture") for effect in sorted(song_media.EFFECTS)]
        cases += [(effect, "3d-deadbeef.glb", "solid") for effect in sorted(song_media.EFFECTS)]
        for effect, key, kind in cases:
            with self.subTest(effect=effect, kind=kind):
                beat = song_media.Beat(line=0, kind=kind, effect=effect, caption="박자")
                cue = song_media.build_cue(beat, song_media.Asset(key=key, kind=kind),
                                           start=0, until=2, place="0.04 0.04 0.4 0.4", cue_id="m1")
                css = css_of(cue)
                self.assertRegex(cue, r"--pulse(?![\w-])")
                self.assertRegex(cue, r"--bass(?![\w-])")
                self.assertIn("calc(1 + var(--pulse, 0)", css)
                self.assertRegex(css, r"rotate\(calc\(\(?[^;{}]*var\(--bass, 0\)")
                self.assertNotIn("url(", css)
                self.assertNotIn("http", css)
                self.assertNotIn("@import", css)
                m_rule = css.split(".m{", 1)[1].split("}", 1)[0]
                self.assertIn("--pulse", m_rule)
                self.assertIn("--bass", m_rule)
                if kind == "solid":
                    figure = css.split(".m figure{", 1)[1].split("}", 1)[0]
                    self.assertNotIn("transform", figure)

    def test_caption_is_escaped(self) -> None:
        beat = song_media.Beat(line=0, kind="photo", caption='<b>"밤" &</b>')
        cue = song_media.build_cue(beat, song_media.Asset(key="x.jpg", kind="photo"),
                                   start=0, until=1, place="full", cue_id="m1")
        self.assertIn('<div class="cap">&lt;b&gt;&quot;밤&quot; &amp;&lt;/b&gt;</div>', cue)
        self.assertNotIn("<b>", cue)

    def test_unsafe_keys_ids_and_layers_are_refused(self) -> None:
        beat = song_media.Beat(line=0, kind="photo")
        for asset in (song_media.Asset(key="../etc/passwd", kind="photo"),
                      song_media.Asset(key="x.jpg", kind="film", film='a"b'),
                      song_media.Asset(key="", kind="photo")):
            with self.subTest(asset=asset), self.assertRaises(ValueError):
                song_media.build_cue(beat, asset, start=0, until=1, place="full", cue_id="m1")
        with self.assertRaises(ValueError):
            song_media.build_cue(beat, song_media.Asset(key="x.jpg", kind="photo"),
                                 start=0, until=1, place="full", cue_id="m 1")
        with self.assertRaises(ValueError):
            song_media.build_cue(beat, song_media.Asset(key="x.jpg", kind="photo"),
                                 start=0, until=1, place="full", cue_id="m1", layer='a"b')


class CollectTest(StageTest):
    def setUp(self) -> None:
        super().setUp()
        folder = tempfile.TemporaryDirectory(prefix="velody-song-media-")
        self.addCleanup(folder.cleanup)
        self.materials = Path(folder.name) / "materials"
        self.materials.mkdir()
        patch = mock.patch.object(common, "MATERIALS", self.materials)
        patch.start()
        self.addCleanup(patch.stop)

    def patch(self, target, name: str, **kw):
        kw.setdefault("create", True)
        patch = mock.patch.object(target, name, **kw)
        self.addCleanup(patch.stop)
        return patch.start()

    def test_photo_takes_the_first_result_whose_file_exists(self) -> None:
        (self.materials / "good.jpg").write_bytes(b"jpg")
        beat = song_media.Beat(line=0, kind="photo", name="강동원", en="Kang Dong-won")
        photos = self.patch(finder, "photos", return_value=[
            {"key": "missing.jpg", "source": "a", "of": "강동원"},
            {"key": "good.jpg", "source": "naver", "of": "강동원"},
        ])
        asset = song_media.collect(beat, timeout=0)
        photos.assert_called_once_with("Kang Dong-won", "강동원", 1)
        self.assertEqual(asset, song_media.Asset(key="good.jpg", kind="photo", source="naver", of="강동원"))

    def test_photo_returns_none_when_nothing_arrives_or_lookup_fails(self) -> None:
        beat = song_media.Beat(line=0, kind="photo", en="Nobody")
        self.patch(finder, "photos", return_value=[])
        self.assertIsNone(song_media.collect(beat, timeout=0))
        self.patch(finder, "photos", side_effect=RuntimeError("down"))
        self.assertIsNone(song_media.collect(beat, timeout=0))

    def test_keys_outside_materials_are_ignored(self) -> None:
        (self.materials.parent / "outside.jpg").write_bytes(b"x")
        beat = song_media.Beat(line=0, kind="photo", en="x")
        self.patch(finder, "photos", return_value=[{"key": "../outside.jpg", "source": "x", "of": "x"}])
        self.assertIsNone(song_media.collect(beat, timeout=0))

    def test_meme_uses_memes_first(self) -> None:
        (self.materials / "meme.webp").write_bytes(b"m")
        beat = song_media.Beat(line=0, kind="meme", name="강동원", en="Kang Dong-won", query="강동원 짤")
        memes = self.patch(finder, "memes", return_value=[{"key": "meme.webp", "source": "dcinside", "of": "강동원"}])
        photos = self.patch(finder, "photos")
        asset = song_media.collect(beat, timeout=0)
        memes.assert_called_once_with("강동원", "Kang Dong-won", 1, query="강동원 짤")
        photos.assert_not_called()
        self.assertEqual(asset, song_media.Asset(key="meme.webp", kind="meme", source="dcinside", of="강동원"))

    def test_meme_falls_back_to_a_photo(self) -> None:
        (self.materials / "p.jpg").write_bytes(b"p")
        beat = song_media.Beat(line=0, kind="meme", name="강동원", en="Kang Dong-won", query="강동원 짤")
        memes = self.patch(finder, "memes", return_value=[])
        photos = self.patch(finder, "photos", return_value=[{"key": "p.jpg", "source": "wiki", "of": "강동원"}])
        asset = song_media.collect(beat, timeout=0)
        memes.assert_called_once_with("강동원", "Kang Dong-won", 1, query="강동원 짤")
        photos.assert_called_once_with("Kang Dong-won", "강동원", 1)
        self.assertEqual(asset, song_media.Asset(key="p.jpg", kind="photo", source="wiki", of="강동원"))

    def test_meme_with_only_a_query_still_asks_memes(self) -> None:
        (self.materials / "m.webp").write_bytes(b"m")
        beat = song_media.Beat(line=0, kind="meme", query="웃긴 짤")
        memes = self.patch(finder, "memes", return_value=[{"key": "m.webp", "source": "x", "of": ""}])
        asset = song_media.collect(beat, timeout=0)
        memes.assert_called_once_with("", "", 1, query="웃긴 짤")
        self.assertEqual(asset.kind, "meme")

    def test_picture_waits_for_the_painted_file(self) -> None:
        key = "pic-0123456789ab.webp"
        beat = song_media.Beat(line=0, kind="picture", prompt="a red fox in snow", shape="wide")

        def paint(prompt, shape, world, cut=False):
            (self.materials / key).write_bytes(b"painted")
            return key

        picture = self.patch(painter, "picture", side_effect=paint)
        asset = song_media.collect(beat, timeout=0)
        picture.assert_called_once_with("a red fox in snow", "wide", None, cut=False)
        self.assertEqual(asset, song_media.Asset(key=key, kind="picture"))

    def test_cutout_asks_for_a_cut_picture(self) -> None:
        key = "cut-0123456789ab.webp"
        beat = song_media.Beat(line=0, kind="cutout", prompt="a fox sticker", shape="square")

        def paint(prompt, shape, world, cut=False):
            self.assertTrue(cut)
            (self.materials / key).write_bytes(b"cut")
            return key

        picture = self.patch(painter, "picture", side_effect=paint)
        asset = song_media.collect(beat, timeout=0)
        picture.assert_called_once_with("a fox sticker", "square", None, cut=True)
        self.assertEqual(asset, song_media.Asset(key=key, kind="cutout"))

    def test_a_picture_appearing_later_is_waited_for(self) -> None:
        key = "pic-late.webp"
        beat = song_media.Beat(line=0, kind="picture", prompt="late")
        self.patch(painter, "picture", return_value=key)

        def appears(_):
            (self.materials / key).write_bytes(b"late")

        with mock.patch.object(song_media.time, "sleep", side_effect=appears) as sleep:
            asset = song_media.collect(beat, timeout=5)
        sleep.assert_called_once_with(song_media.POLL)
        self.assertEqual(asset, song_media.Asset(key=key, kind="picture"))

    def test_picture_that_never_appears_returns_none(self) -> None:
        beat = song_media.Beat(line=0, kind="picture", prompt="never")
        self.patch(painter, "picture", return_value="pic-never.webp")
        self.assertIsNone(song_media.collect(beat, timeout=0))

    def test_painter_failure_returns_none(self) -> None:
        beat = song_media.Beat(line=0, kind="cutout", prompt="boom")
        self.patch(painter, "picture", side_effect=ConnectionError("refused"))
        self.assertIsNone(song_media.collect(beat, timeout=0))

    def test_film_waits_for_the_picture_before_starting_and_returns_the_film(self) -> None:
        pic, reel = "pic-abc123.webp", "pic-abc123.webm"
        beat = song_media.Beat(line=0, kind="film", prompt='a "red" fox & <snow>', motion="the fox runs", shape="wide")
        ordered = f'<figure data-material="{pic}" data-film="{reel}"></figure>'
        order = self.patch(painter, "order_pictures", return_value=ordered)
        seen = []

        def start(path):
            seen.append((path, (self.materials / pic).is_file(), (self.materials / reel).is_file()))
            (self.materials / reel).write_bytes(b"film")

        job = self.patch(painter, "job", side_effect=start)

        def appears(_):
            (self.materials / pic).write_bytes(b"picture")

        with mock.patch.object(song_media.time, "sleep", side_effect=appears) as sleep:
            asset = song_media.collect(beat, timeout=5)
        sleep.assert_called_once_with(song_media.POLL)
        order.assert_called_once()
        raw = order.call_args.args[0]
        self.assertTrue(raw.startswith("<figure ") and raw.endswith("></figure>"), raw)
        self.assertIn('data-shape="wide"', raw)
        self.assertIn('data-motion="the fox runs"', raw)
        self.assertIn("&quot;red&quot;", raw)
        self.assertIn("&lt;snow&gt;", raw)
        self.assertIn("&amp;", raw)
        job.assert_called_once_with(self.materials / reel)
        self.assertEqual(seen, [(self.materials / reel, True, False)])
        self.assertEqual(asset, song_media.Asset(key=pic, kind="film", film=reel))

    def test_film_falls_back_to_the_picture_when_the_film_is_late(self) -> None:
        pic, reel = "pic-abc123.webp", "pic-abc123.webm"
        (self.materials / pic).write_bytes(b"picture")
        beat = song_media.Beat(line=0, kind="film", prompt="a calm sea", motion="waves roll in")
        ordered = f'<figure data-material="{pic}" data-film="{reel}"></figure>'
        self.patch(painter, "order_pictures", return_value=ordered)
        job = self.patch(painter, "job")
        asset = song_media.collect(beat, timeout=0)
        job.assert_called_once_with(self.materials / reel)
        self.assertEqual(asset, song_media.Asset(key=pic, kind="film", film=""))

    def test_film_with_nothing_ready_returns_none(self) -> None:
        pic, reel = "pic-abc123.webp", "pic-abc123.webm"
        beat = song_media.Beat(line=0, kind="film", prompt="a calm sea", motion="waves roll in")
        ordered = f'<figure data-material="{pic}" data-film="{reel}"></figure>'
        self.patch(painter, "order_pictures", return_value=ordered)
        job = self.patch(painter, "job")
        self.assertIsNone(song_media.collect(beat, timeout=0))
        job.assert_not_called()

    def test_film_without_prompt_or_motion_is_refused(self) -> None:
        order = self.patch(painter, "order_pictures")
        self.assertIsNone(song_media.collect(song_media.Beat(line=0, kind="film", prompt="sea"), timeout=0))
        self.assertIsNone(song_media.collect(song_media.Beat(line=0, kind="film", motion="roll"), timeout=0))
        order.assert_not_called()

    def test_film_failure_returns_none(self) -> None:
        beat = song_media.Beat(line=0, kind="film", prompt="sea", motion="waves")
        self.patch(painter, "order_pictures", side_effect=RuntimeError("no painter"))
        self.assertIsNone(song_media.collect(beat, timeout=0))

    def test_solid_waits_for_glb_and_poster(self) -> None:
        (self.materials / "photo.jpg").write_bytes(b"photo")
        glb, poster = "3d-abc123.glb", "3d-abc123.png"
        (self.materials / glb).write_bytes(b"glb")
        (self.materials / poster).write_bytes(b"png")
        beat = song_media.Beat(line=0, kind="solid", name="강동원", en="Kang Dong-won")
        photos = self.patch(finder, "photos", return_value=[{"key": "photo.jpg", "source": "wiki", "of": "강동원"}])
        order = self.patch(solids, "order", return_value=glb)
        asset = song_media.collect(beat, timeout=0)
        photos.assert_called_once_with("Kang Dong-won", "강동원", 1)
        order.assert_called_once_with("photo.jpg")
        self.assertEqual(asset, song_media.Asset(key=glb, kind="solid", source="wiki", of="강동원"))

    def test_solid_falls_back_to_the_photo_when_3d_is_not_ready(self) -> None:
        (self.materials / "photo.jpg").write_bytes(b"photo")
        glb, poster = "3d-abc123.glb", "3d-abc123.png"
        beat = song_media.Beat(line=0, kind="solid", name="강동원", en="Kang Dong-won")
        self.patch(finder, "photos", return_value=[{"key": "photo.jpg", "source": "wiki", "of": "강동원"}])
        self.patch(solids, "order", return_value=glb)
        self.assertEqual(song_media.collect(beat, timeout=0), song_media.Asset(key="photo.jpg", kind="photo"))
        (self.materials / glb).write_bytes(b"glb")  # the glb alone is not a solid while its poster is missing
        self.assertEqual(song_media.collect(beat, timeout=0), song_media.Asset(key="photo.jpg", kind="photo"))
        self.assertFalse((self.materials / poster).exists())

    def test_solid_without_a_photo_returns_none(self) -> None:
        order = self.patch(solids, "order")
        self.patch(finder, "photos", return_value=[])
        self.assertIsNone(song_media.collect(song_media.Beat(line=0, kind="solid", en="Nobody"), timeout=0))
        order.assert_not_called()

    def test_solid_maker_failure_returns_none(self) -> None:
        (self.materials / "photo.jpg").write_bytes(b"photo")
        self.patch(finder, "photos", return_value=[{"key": "photo.jpg", "source": "wiki", "of": "강동원"}])
        self.patch(solids, "order", side_effect=OSError("maker down"))
        self.assertIsNone(song_media.collect(song_media.Beat(line=0, kind="solid", en="Kang"), timeout=0))

    def test_solid_from_a_prompt_paints_a_cutout_and_turns_it_into_a_solid(self) -> None:
        cut_key, glb, poster = "cut-0123456789ab.webp", "3d-abc123.glb", "3d-abc123.png"
        beat = song_media.Beat(line=0, kind="solid", prompt="a small brass teapot", shape="wide")

        def paint(prompt, shape, world, cut=False):
            self.assertEqual((prompt, shape, world, cut), ("a small brass teapot", "wide", None, True))
            (self.materials / cut_key).write_bytes(b"cut")
            return cut_key

        def make(photo_key):
            self.assertTrue((self.materials / photo_key).is_file())
            (self.materials / glb).write_bytes(b"glb")
            (self.materials / poster).write_bytes(b"png")
            return glb

        picture = self.patch(painter, "picture", side_effect=paint)
        photos = self.patch(finder, "photos")
        order = self.patch(solids, "order", side_effect=make)
        asset = song_media.collect(beat, timeout=0)
        picture.assert_called_once_with("a small brass teapot", "wide", None, cut=True)
        photos.assert_not_called()
        order.assert_called_once_with(cut_key)
        self.assertEqual(asset, song_media.Asset(key=glb, kind="solid"))

    def test_solid_from_a_prompt_falls_back_to_the_cutout_when_3d_is_not_ready(self) -> None:
        cut_key, glb, poster = "cut-0123456789ab.webp", "3d-abc123.glb", "3d-abc123.png"
        beat = song_media.Beat(line=0, kind="solid", prompt="a small brass teapot")

        def paint(prompt, shape, world, cut=False):
            (self.materials / cut_key).write_bytes(b"cut")
            return cut_key

        self.patch(painter, "picture", side_effect=paint)
        order = self.patch(solids, "order", return_value=glb)
        self.assertEqual(song_media.collect(beat, timeout=0),
                         song_media.Asset(key=cut_key, kind="cutout"))
        (self.materials / glb).write_bytes(b"glb")  # the glb alone is not a solid while its poster is missing
        self.assertEqual(song_media.collect(beat, timeout=0),
                         song_media.Asset(key=cut_key, kind="cutout"))
        order.assert_called_with(cut_key)
        self.assertFalse((self.materials / poster).exists())

    def test_solid_from_a_prompt_returns_none_when_the_cutout_never_arrives(self) -> None:
        beat = song_media.Beat(line=0, kind="solid", prompt="never")
        self.patch(painter, "picture", return_value="cut-never.webp")
        order = self.patch(solids, "order")
        self.assertIsNone(song_media.collect(beat, timeout=0))
        order.assert_not_called()

    def test_an_unknown_kind_returns_none(self) -> None:
        self.assertIsNone(song_media.collect(song_media.Beat(line=0, kind="dance"), timeout=0))


if __name__ == "__main__":
    unittest.main()
