"""The words of an answer can be read before the model has written what they look like, and he reads them only once."""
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

TAG = '<cue id="lead" text="맑음 5° / 체감 2° &amp; 바람" align="start end">'
FORM = TAG + '<div style="font-size:3em">맑음, <b>5°</b></div><div>체감 2° &amp;<br>바람</div></cue>'
OTHER = FORM.replace("<b>5°", "<b>7°")
READ = "맑음 5° 체감 2° &amp; 바람"


def leads(page: Page) -> list[str]:
    return [m["xml"] for m in page.got if m["type"] == "cue" and cues.attr(m["xml"], "id") == "lead"]


class WordsFirstTest(SessionCase):
    def shown(self, *written: str, again: str = "", corrected: bool = False, **asked) -> list[str]:
        """The forms of the words on the page when a model writes these pieces, one after the other, and `again` when it is asked once more."""
        async def speak(who):
            if who.id.endswith("-open"):
                for piece in written:
                    yield piece
                    await asyncio.sleep(0.03)
            elif who.id.endswith(("-form", "-again")):
                self.asked_again += 1
                yield again
            elif who.id.endswith("-light"):
                yield DRAWN[0]

        async def day() -> list[str]:
            page = Page()
            s = self.session(page)
            asking = s.spawn(s.ask({"ask": "오늘 날씨 어때", "data": {"t": 1}, **asked}))
            if corrected:
                while not leads(page):
                    await asyncio.sleep(0.005)
                s.answers[0].add()
            await asyncio.wait_for(asking, 5)
            self.board = [m["xml"] for (kind, *_), m in s.board.items() if kind == "cue" and cues.attr(m["xml"], "id") == "lead"]
            return leads(page)
        self.asked_again = 0
        with mock.patch.object(streams.models, "speak", speak):
            return asyncio.run(day())

    def test_he_reads_the_words_while_the_model_still_writes_their_form(self) -> None:
        async def day() -> tuple[list, list]:
            rest, page = asyncio.Event(), Page()

            async def speak(who):
                if who.id.endswith("-open"):
                    for letter in TAG + "<div":
                        yield letter
                    await rest.wait()
                    yield FORM[len(TAG + "<div"):]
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
        self.assertEqual([cues.words(x) for x in early], [READ])
        self.assertIn("var(--ink)", early[0], "in the light that is up")
        self.assertEqual(len(all_of_them), 2)
        self.assertIn("font-size:3em", all_of_them[1])
        self.assertEqual({(cues.attr(x, "place"), cues.attr(x, "align")) for x in all_of_them}, {("0 0 1 0.4", "start end")}, "both stand in the same place")

    def test_a_model_that_does_not_give_the_words_first_is_shown_as_it_writes(self) -> None:
        for body in ('<div style="font-size:3em">맑음</div></cue>', "맑음</cue>"):
            got = self.shown('<cue id="lead">', body[:4], body[4:])
            self.assertEqual([x.split(">", 1)[1] for x in got], [body])
        self.assertEqual(self.asked_again, 0)

    def test_words_without_a_form_get_it_from_a_second_look(self) -> None:
        for written in ((TAG + "</cue>",), (TAG, "<div"), (TAG, FORM[len(TAG):].replace("<b>5°", "<b>7°"))):
            with self.subTest(written):
                first, then = self.shown(*written, again=FORM)
                self.assertEqual((cues.words(first), "font-size:3em" in then, self.asked_again), (READ, True, 1))

    def test_what_he_has_read_does_not_change(self) -> None:
        rest = FORM[len(TAG):]
        for other in (rest.replace("<b>5°", "<b>7°"), rest.replace("바람", ""), rest.replace("2°", "2.5°")):
            with self.subTest(other):
                only, = self.shown(TAG, other, again=TAG + other)
                self.assertEqual(cues.words(only), READ)
        self.assertEqual(len(self.shown(TAG, rest, OTHER)), 2, "nor once they have their form")

    def test_a_correction_is_not_undone_by_the_form_of_the_old_words(self) -> None:
        got = self.shown(TAG, "", "", "", FORM[len(TAG):], again=OTHER, corrected=True)
        self.assertEqual(["7°" in cues.words(x) for x in got], [False, True])
        self.assertEqual(self.asked_again, 1)

    def test_a_page_that_comes_later_sees_them_once_and_in_their_form(self) -> None:
        self.assertEqual(len(self.shown(TAG, FORM[len(TAG):])), 2)
        self.assertEqual(["font-size:3em" in x for x in self.board], [True])

        async def speak(who):
            for piece in (TAG, FORM[len(TAG):]) if who.id.endswith("-open") else DRAWN[:1]:
                yield piece

        async def ahead() -> list[str]:
            a = streams.Answer("p1", "fake/one", "오늘 날씨 어때", {"t": 1}, HELLO, rank=models.AHEAD)
            await a.run()
            return [c for c in a.cues if cues.attr(c, "id") == "lead"]
        with mock.patch.object(streams.models, "speak", speak):
            only, = asyncio.run(ahead())
        self.assertIn("font-size:3em", only)

    def test_words_that_had_to_wait_for_the_light_come_in_their_form_at_once(self) -> None:
        async def speak(who):
            if who.id.endswith("-light"):
                await asyncio.sleep(0.2)
                yield DRAWN[0]
            elif who.id.endswith("-open"):
                yield TAG
                yield FORM[len(TAG):]

        async def day() -> list[str]:
            page = Page()
            await asyncio.wait_for(self.session(page).ask({"ask": "오늘 날씨 어때", "data": {"t": 1}}), 5)
            return leads(page)
        with mock.patch.object(streams.models, "speak", speak):
            only, = asyncio.run(day())
        self.assertIn("font-size:3em", only)

    def test_letters_that_are_bodies_come_once(self) -> None:
        only, = self.shown('<cue id="lead" text="55" layer="letters" in="drop" font="Jua">', "55</cue>")
        self.assertEqual(cues.attr(only, "in"), "drop")

    def test_what_he_did_not_ask_for_gives_its_words_the_same_way(self) -> None:
        got = self.shown(DRAWN[0], TAG, FORM[len(TAG):], optional=True)
        self.assertEqual([cues.attr(x, "place") for x in got], ["0 0 1 0.4"] * 2)

    def test_the_model_is_asked_for_the_words_first(self) -> None:
        for optional in (False, True):
            self.assertIn('id="lead" text="', prompts.opening_prompt("날씨", {"t": 1}, HELLO, optional=optional))

    def test_the_words_say_what_could_not_be_found_out(self) -> None:
        asked: list[str] = []

        async def speak(who):
            if who.id.endswith("-open"):
                asked.append(who.user)
            yield DRAWN[0]

        async def day(*missing: str) -> None:
            await streams.Answer("q1", "fake/one", "누가 만들었어?", {"t": 1, "not_found": list(missing)}, HELLO).run()
        with mock.patch.object(streams.models, "speak", speak):
            asyncio.run(day("창업자", "회사 사진"))
            asyncio.run(day("회사 사진"))
        self.assertIn("Not found out: 창업자. The answer", asked[0])
        self.assertNotIn("Not found out", asked[1], "a missing picture is no gap in the words")


class FormedTest(unittest.TestCase):
    """The page's side (``formed`` in stage.js), run in node with words that know their text and nothing else."""

    def paired(self, plain: list[str], form: list[str], marked: bool = True) -> list | None:
        script = (Path(__file__).resolve().parents[1] / "stage/web/stage.js").read_text()
        source = script[script.index("const LETTER = "):script.index("/** Makes `to` out of what is there.")]
        code = """
const word = (textContent) => ({ localName: 'v-w', textContent, replaceChildren() {} });
const document = { createElement: () => word('') };
const cue = (words, marked) => ({ words: words.map(word), body: { querySelector: () => marked } });
""" + source + f"""
const pairs = formed(cue({json.dumps(plain)}, {json.dumps(marked)}), cue({json.dumps(form)}, false));
console.log(JSON.stringify(pairs && [...pairs].map(([to, from]) => [from.textContent, to.textContent])));
"""
        out = subprocess.run(["node", "-e", code], capture_output=True, text=True)
        self.assertEqual(out.returncode, 0, out.stderr)
        return json.loads(out.stdout)

    def test_every_piece_of_the_form_finds_itself_in_the_plain_words(self) -> None:
        self.assertEqual(self.paired(["미국", "제너럴푸즈와", "합작"], ["미국", "제너럴푸즈", "와 합작"]),
                         [["미국", "미국"], ["제너럴푸즈", "제너럴푸즈"], ["와", "와 "], ["합작", "합작"]])
        self.assertEqual(self.paired(["3.9도,", "3.9도"], ["3.9", "도", "3.9도"]), [["3.9", "3.9"], ["도,", "도"], ["3.9도", "3.9도"]], "the same word twice keeps its order")

    def test_other_words_are_left_to_the_usual_way(self) -> None:
        self.assertIsNone(self.paired(["5도"], ["7도"]))
        self.assertIsNone(self.paired(["5도"], ["5도"], marked=False))


if __name__ == "__main__":
    unittest.main()
