"""The letters of a song: their outlines, what a hand may write about them, and what the page makes of it (tools/stage/typetest.mjs)."""
import asyncio
import html
import json
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from test_stage_sandbox import director  # noqa: F401  puts the stage on the path

import cues
import glyphs
import type_direction

SCRIPT = Path(__file__).resolve().parents[2] / "tools/stage/typetest.mjs"
BROWSER = re.search(r"CHROME = '([^']+)'", SCRIPT.with_name("lettertest.mjs").read_text())[1]


@unittest.skipUnless(shutil.which("node"), "needs node")
class PageTest(unittest.TestCase):
    def test_words_can_be_read_and_debris_is_the_same_every_time(self) -> None:
        run = subprocess.run(["node", "--no-warnings", str(SCRIPT)], capture_output=True, text=True, timeout=180)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)

    def test_the_fields_are_what_they_were(self) -> None:
        run = subprocess.run(["node", "--no-warnings", str(SCRIPT.with_name("fieldtest.mjs"))], capture_output=True, text=True, timeout=60)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)

    @unittest.skipUnless(Path(BROWSER).exists(), "needs the workstation's browser")
    def test_they_are_drawn_on_the_real_page(self) -> None:
        run = subprocess.run(["node", "--no-warnings", str(SCRIPT.with_name("lettertest.mjs"))], capture_output=True, text=True, timeout=180)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)

    def test_the_server_knows_the_words_of_the_page(self) -> None:
        web = SCRIPT.parents[2] / "backend/stage/web"
        ask = (f"const t = await import('{web}/type.js'), i = await import('{web}/ink.js');"
               "console.log(JSON.stringify([Object.keys(t.NAMES), i.MATTERS]))")
        run = subprocess.run(["node", "--no-warnings", "--input-type=module", "-e", ask], capture_output=True, text=True, timeout=30, check=True)
        names, matters = json.loads(run.stdout)
        self.assertEqual(type_direction.ACTS, set(names))
        self.assertEqual(list(type_direction.MATTERS), matters)


class HandTest(unittest.TestCase):
    CUE = ('<cue id="x" layer="letters" matter="clay" onclick="run()" in="drop url(x)" hold="stretch:1>1.6" out="g:0,1" path="M0 0 L10 10"><style>b{}</style>'
           '너를 <b size="2" hold="puff:0>1" style="color:red" as="moon">달</b><i>이라</i><br/>불렀어<script>run()</script></cue>')

    def test_a_cue_keeps_its_words_and_forces_and_nothing_else(self) -> None:
        cue = type_direction.typed(self.CUE)
        self.assertEqual(cues.words(cue), "너를 달 이라 불렀어")
        self.assertIn('hold="stretch:1>1.6"', cue)
        self.assertIn('<b size="2" hold="puff:0>1" as="moon">달</b>이라<br>불렀어', cue)
        for bad in ("onclick", "url", "style", "script", "run()"):
            self.assertNotIn(bad, cue)
        self.assertEqual(type_direction.typed(cue), cue)

    def test_a_growing_number_does_not_hide_the_words_from_the_server(self) -> None:
        self.assertEqual(cues.words('<cue hold="stretch:1>1.6">너를 <b hold="puff:0>1">달</b></cue>'), "너를 달")

    def test_the_rules_write_every_line_whole(self) -> None:
        song = {0: "I said, ooh, I'm blinded by the lights", 1: "밤편지를 <보낼게요>", 2: "아", 3: "Save your tears (so)"}
        for sheet in (None, {}, {"LETTERS": "nonsense"}, *({"LETTERS": f"matter={m} gravity={g} acts=drop, swing why=because it falls"} for m in type_direction.MATTERS for g in ("down", "up", "none"))):
            for loud in (None, 0.2, 1.0):
                for act in (None, *type_direction.ACTS):
                    for n, text in song.items():
                        cue = type_direction.verse(n, text, sheet, loud, act=act, song=song)
                        self.assertEqual(re.sub(r"\s", "", html.unescape(cues.words(cue))), re.sub(r"\s", "", text))
                        self.assertEqual(type_direction.typed(cue), cue)

    def test_one_matter_for_a_song_and_the_same_words_the_same_way(self) -> None:
        song = {n: t for n, t in enumerate(["one", "two and three", "one", "four"])}
        sheet = {"LETTERS": "matter=neon gravity=none acts=swing echo magnet why=signs"}
        made = [type_direction.verse(n, t, sheet, 0.6, song=song) for n, t in song.items()]
        self.assertEqual({cues.attr(c, "matter") for c in made}, {"neon"})
        self.assertEqual(made[0], made[2])

    def test_the_title_stands_there_as_it_is_written(self) -> None:
        self.assertEqual(html.unescape(cues.words(type_direction.title({"title": "<밤> & 별", "artist": "가수"}, None))), "<밤> & 별 가수")


FONTS = Path.home() / ".local/share/velody/stage/fonts"


@unittest.skipUnless((FONTS / "fonts.css").is_file(), "needs the stage's fonts")
class ShapeTest(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        for name, where in (("KEPT", Path(folder.name) / "glyphs.db"), ("FONTS", FONTS)):
            place = mock.patch.object(glyphs, name, where)
            place.start()
            self.addCleanup(place.stop)

    def test_a_syllable_comes_apart_into_its_jamo(self) -> None:
        for family, weight in (("Noto Sans KR", 700), ("Black Han Sans", 400), ("Noto Serif KR", 600), ("East Sea Dokdo", 400), ("Do Hyeon", 400)):
            found = glyphs.letters(family, weight, "가밤흔꽃웠의iA")["glyphs"]
            self.assertEqual({c: len(g["p"]) for c, g in found.items()}, {"가": 2, "밤": 3, "흔": 3, "꽃": 3, "웠": 3, "의": 2, "i": 2, "A": 1}, family)
            for char, last in (("밤", 2), ("꽃", 2)):  # the last consonant lies lowest
                middle = [sum(p["h"][0][1::2]) / (len(p["h"][0]) / 2) for p in found[char]["p"]]
                self.assertEqual(max(range(3), key=middle.__getitem__), last, f"{family} {char}")

    def test_a_circle_without_corners_is_drawn(self) -> None:
        for family, weight, chars in (("Monoton", 400, "OoQ08"), ("Unbounded", 700, "Oo"), ("Jua", 400, "ㅇ아응Oo"), ("Dongle", 700, "아오O")):
            for char, glyph in glyphs.letters(family, weight, chars)["glyphs"].items():
                xs = [x for p in glyph["p"] for b in p["c"] for x in b[0][::2]]
                self.assertGreater(max(xs) - min(xs), 0.35 * glyph["w"], f"{family} {char}")

    def test_what_a_typeface_lacks_stands_in_another_or_as_text(self) -> None:
        self.assertIsNone(glyphs.letters("Anton", 400, "밤"))
        cue, shapes = type_direction.outlines('<cue layer="letters" font="Anton">밤 A</cue>')
        self.assertEqual((cues.attr(cue, "font"), set(shapes["glyphs"])), ("Noto Sans KR|700", {"밤", "A"}))
        cue, shapes = type_direction.outlines('<cue layer="letters" font="Anton">\U0001f600 <b size="2">A</b></cue>')
        self.assertIsNone(shapes)
        self.assertEqual((cues.attr(type_direction.as_text(cue), "layer"), cues.words(type_direction.as_text(cue))), ("text", "\U0001f600 A"))

    def test_shapes_go_before_the_word_of_an_answer(self) -> None:
        session = director.Session("fold")
        sent = []

        async def send(msg):
            sent.append(msg)
        session.send = send
        asyncio.run(session._show("a1", '<cue id="big" layer="letters" font="Do Hyeon" in="drop"><i>24</i>도</cue>'))
        asyncio.run(session._show("a1", '<cue id="t" layer="text">글</cue>'))
        self.assertEqual([(m["type"], m.get("key")) for m in sent], [("data", "glyphs big"), ("cue", None), ("cue", None)])
        self.assertEqual(set(sent[0]["value"]["glyphs"]), set("24도"))
        self.assertEqual(sent[2]["xml"], '<cue id="t" layer="text">글</cue>')

    def test_the_second_time_nothing_is_drawn(self) -> None:
        first = glyphs.letters("Do Hyeon", 400, "나비")
        with mock.patch.object(glyphs, "draw", side_effect=AssertionError):
            self.assertEqual(glyphs.letters("Do Hyeon", 400, "비나"), {"font": first["font"], "glyphs": {c: first["glyphs"][c] for c in "나비"}})


if __name__ == "__main__":
    unittest.main()
