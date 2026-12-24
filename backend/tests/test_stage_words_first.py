"""The lines of an answer can be read one by one, before the model has written all of it, and nothing else about the answer changes."""
import asyncio
import json
import subprocess
import unittest
from pathlib import Path
from unittest import mock

from test_stage_walls import DRAWN, HELLO, Page, SessionCase, cues

import models
import prompts
import streams

FIRST = '<cue id="lead" align="start end"><div style="font-family:Jua"><div style="font-size:.5em">대전 &amp; 근처</div>'
SECOND = '<div style="font-size:3em">맑음 <b style="color:red">5°</b><br>'
THIRD = "체감 2°</div></div></cue>"
FORM = FIRST + SECOND + THIRD


def leads(page: Page) -> list[str]:
    return [m["xml"] for m in page.got if m["type"] == "cue" and cues.attr(m["xml"], "id") == "lead"]


class WordsFirstTest(SessionCase):
    def shown(self, *written: str | None, light_s: float = 0, again: str = "", **asked) -> list[str]:
        """The forms of the words on the page when a model writes these pieces, one after the other. None: another model takes over."""
        self.seen = []  # what the others who draw were told of the words

        async def speak(who):
            if who.id.endswith("-open"):
                for piece in written:
                    yield piece
                    await asyncio.sleep(0.03)
            elif who.id.endswith("-light"):
                await asyncio.sleep(light_s)
                yield DRAWN[0]
            elif who.id.endswith("-more"):
                self.seen.append(who.user)
            elif who.id.endswith("-again"):
                yield again

        async def day() -> list[str]:
            page = Page()
            s = self.session(page)
            asking = s.spawn(s.ask({"ask": "오늘 날씨 어때", "data": {"t": 1}, **asked}))
            if again:
                while not leads(page):
                    await asyncio.sleep(0.005)
                s.answers[0].add()
            await asyncio.wait_for(asking, 5)
            self.board = [m["xml"] for (kind, *_), m in s.board.items() if kind == "cue" and cues.attr(m["xml"], "id") == "lead"]
            return leads(page)
        with mock.patch.object(streams.models, "speak", speak):
            return asyncio.run(day())

    def test_he_reads_the_first_line_while_the_model_still_writes_the_others(self) -> None:
        async def day() -> tuple[list, list]:
            rest, page = asyncio.Event(), Page()

            async def speak(who):
                if who.id.endswith("-open"):
                    for letter in FIRST:
                        yield letter
                    await rest.wait()
                    yield SECOND + THIRD
                elif who.id.endswith("-light"):
                    yield DRAWN[0]
            with mock.patch.object(streams.models, "speak", speak):
                s = self.session(page)
                asking = s.spawn(s.ask({"ask": "오늘 날씨 어때", "data": {"t": 1}}))
                for _ in range(200):
                    if leads(page):
                        break
                    await asyncio.sleep(0.01)
                early = leads(page)
                rest.set()
                await asyncio.wait_for(asking, 5)
            return early, leads(page)
        early, all_of_them = asyncio.run(day())
        self.assertEqual([x.split(">", 1)[1] for x in early], ['<div style="font-family:Jua"><div style="font-size:.5em">대전 &amp; 근처</div></div><div style="height:3.4em"></div></cue>'], "in its own type, with room for more")
        self.assertEqual(all_of_them[-1].split(">", 1)[1], FORM.split(">", 1)[1], "and in the end the answer is what the model has written")
        self.assertEqual({(cues.attr(x, "place"), cues.attr(x, "align")) for x in all_of_them}, {("0 0 1 0.4", "start end")}, "all in one place")

    def test_what_he_has_read_stays_and_more_comes_to_it(self) -> None:
        got = [cues.words(x) for x in self.shown(FIRST, SECOND, THIRD)]
        self.assertEqual(got, ["대전 &amp; 근처", "대전 &amp; 근처 맑음 5°", "대전 &amp; 근처 맑음 5° 체감 2°"])

    def test_who_goes_by_the_words_waits_for_all_of_them(self) -> None:
        self.shown(FIRST, SECOND, THIRD)
        self.assertEqual(["체감 2°" in seen for seen in self.seen], [True])
        self.assertEqual([cues.attr(x, "begun") for x in self.board], [None], "a page that comes later sees them once and whole")

    def test_what_another_model_or_a_correction_says_is_not_mixed_with_the_beginning(self) -> None:
        other = '<cue id="lead"><p>흐림</p></cue>'
        self.assertEqual(cues.words(self.shown(FIRST, None, other)[-1]), "흐림")
        got = self.shown(FIRST, "", "", "", SECOND, "", again=other)
        self.assertEqual([cues.words(x) for x in got], ["대전 &amp; 근처", "흐림"], "no line of the old words comes after the correction")

    def test_half_an_answer_does_not_stay(self) -> None:
        got = self.shown(FIRST, SECOND)
        self.assertEqual([cues.attr(x, "op") for x in got][-1], "remove")
        self.assertNotIn("add", [cues.attr(x, "op") or "add" for x in self.board])

    def test_words_that_had_to_wait_for_the_light_come_whole(self) -> None:
        only, = self.shown(FIRST, SECOND, THIRD, light_s=0.3)
        self.assertIn("체감 2°", only)

    def test_what_nobody_waits_for_is_written_in_one(self) -> None:
        async def speak(who):
            for piece in (FIRST, SECOND, THIRD) if who.id.endswith("-open") else DRAWN[:1]:
                yield piece

        async def ahead() -> list[str]:
            a = streams.Answer("p1", "fake/one", "오늘 날씨 어때", {"t": 1}, HELLO, rank=models.AHEAD)
            q = a.subscribe()
            await a.run()
            return [c for c in iter(q.get_nowait, None) if cues.attr(c, "id") == "lead"]
        with mock.patch.object(streams.models, "speak", speak):
            self.assertEqual(len(asyncio.run(ahead())), 1)

    def test_only_lines_that_already_look_as_they_will_are_shown(self) -> None:
        for written in ('<cue id="lead"><p class="a">맑음</p><p>', '<cue id="lead"><style>p{color:red}</style><p>맑음</p><p>', '<cue id="lead"><svg><text>맑음</text></svg><p>',
                        '<cue id="lead"><p>맑음', '<cue id="lead"><div style="color:red"><b>맑음</b>', '<cue id="main"><p>맑음</p><p>', '<cue id="lead" split="chars"><p>맑음</p><p>',
                        '<cue id="lead" layer="letters">55<br>', '<cue id="lead" pla', '<cue id="lead"><p></p><br>'):
            with self.subTest(written):
                self.assertEqual(prompts.begun(written), "")
        self.assertTrue(prompts.begun('<cue id="lead"><p>맑음</p><p class="a">5°</p>').endswith('><p>맑음</p><div style="height:3.4em"></div></cue>'))
        self.assertTrue(prompts.begun('<cue id="lead"><p style="font-size:40px">맑음</p><p>').endswith("맑음</p></cue>"), "a size in px is final")


class GrownTest(unittest.TestCase):
    """The page's side (``grown`` in stage.js), run in node with words that know their text and nothing else."""

    def paired(self, old: list[str], new: list[str], begun: str = ' begun="1"') -> list | None:
        script = (Path(__file__).resolve().parents[1] / "stage/web/stage.js").read_text()
        source = script[script.index("const LETTER = "):script.index("/** Makes `to` out of what is there.")]
        code = f"""{source}
const cue = (words, begun) => ({{ xml: `<cue id="lead"${{begun}}>`, words: words.map((textContent, n) => ({{ textContent, n }})) }});
const pairs = grown(cue({json.dumps(old)}, {json.dumps(begun)}), cue({json.dumps(new)}, ''));
console.log(JSON.stringify(pairs && [...pairs].map(([to, from]) => [from.n, to.n])));"""
        out = subprocess.run(["node", "-e", code], capture_output=True, text=True)
        self.assertEqual(out.returncode, 0, out.stderr)
        return json.loads(out.stdout)

    def test_every_word_that_stands_there_keeps_its_own(self) -> None:
        self.assertEqual(self.paired(["눈", "·", "눈"], ["눈", "·", "눈", "눈"]), [[0, 0], [2, 2]], "the same word twice as well")

    def test_other_words_are_left_to_the_usual_way(self) -> None:
        self.assertIsNone(self.paired(["맑음"], ["흐림"]))
        self.assertIsNone(self.paired(["맑음", "5°"], ["맑음"]))
        self.assertIsNone(self.paired(["맑음"], ["맑음"], begun=""))


if __name__ == "__main__":
    unittest.main()
