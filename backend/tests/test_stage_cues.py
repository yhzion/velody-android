import unittest
from html.parser import HTMLParser

from test_stage_sandbox import StageTest, cues

STREAM = ("Sure! Here it is:\n```html\n"
          '<cue id="sky" op="scene" bg="linear-gradient(#0a1f3c, #000)"></cue>\n'
          "and < now > the answer, a <b>cute</b> one\n"
          "<cue id=\"t\" place='0 0 1 .4' note=\"3 > 2 </cue> it's\"><style>.a > .b { color: red }</style><h1>27°</h1></cue>"
          '<cue op="next" key="tomorrow" ask="내일은 \'어때\'?"/>'
          '<CUE id="end">끝</CUE> bye <cue id="half"><p>never fin')
CUES = ['<cue id="sky" op="scene" bg="linear-gradient(#0a1f3c, #000)"></cue>',
        "<cue id=\"t\" place='0 0 1 .4' note=\"3 > 2 </cue> it's\"><style>.a > .b { color: red }</style><h1>27°</h1></cue>",
        '<cue op="next" key="tomorrow" ask="내일은 \'어때\'?"></cue>',
        '<CUE id="end">끝</CUE>']


def parse(*pieces: str) -> list[str]:
    parser = cues.CueParser()
    return [cue for piece in pieces for cue in parser.feed(piece)]


class ParserTest(unittest.TestCase):
    def test_cues_are_cut_out_of_everything_around_them(self) -> None:
        self.assertEqual(parse(STREAM), CUES)

    def test_the_way_the_text_is_split_does_not_matter(self) -> None:
        for i in range(len(STREAM)):
            self.assertEqual(parse(STREAM[:i], STREAM[i:]), CUES, f"split at {i}")
        for size in (1, 2, 3, 7):
            self.assertEqual(parse(*(STREAM[i:i + size] for i in range(0, len(STREAM), size))), CUES, f"pieces of {size}")

    def test_a_cue_is_handed_over_the_moment_it_closes(self) -> None:
        parser = cues.CueParser()
        self.assertEqual(parser.feed('<cue id="a"><p>하나</p></cue'), [])
        self.assertEqual(parser.feed(">"), ['<cue id="a"><p>하나</p></cue>'])
        self.assertEqual(parser.feed('<cue id="b"/'), [])
        self.assertEqual(parser.feed(">"), ['<cue id="b"></cue>'])

    def test_letters_that_grow_when_they_are_lowered_shift_nothing(self) -> None:
        text = '<cue id="a"><h1>İstanbul</h1></cue><cue id="b">이즈미르 İzmir</cue><cue id="c">끝</cue>'
        self.assertEqual([cues.attr(cue, "id") for cue in parse(text)], ["a", "b", "c"])
        self.assertEqual("".join(parse(text)), text)

    def test_a_cue_that_never_ends_does_not_take_the_others_with_it(self) -> None:
        for name, start in {"in its tag": '<cue id="a" note="', "in its body": '<cue id="a"><p>'}.items():
            with self.subTest(name):
                parser = cues.CueParser()
                for piece in (start, *["말 "] * cues.MAX_CUE):
                    self.assertEqual(parser.feed(piece), [])
                    self.assertLess(len(parser.buf), cues.MAX_CUE + 100)
                self.assertEqual(parser.feed('<cue id="b">다음</cue>'), ['<cue id="b">다음</cue>'])

    def test_a_quote_too_many_stays_inside_its_own_cue(self) -> None:
        self.assertEqual([cues.words(cue) for cue in parse('<cue id="a place="0 0 1 1">하나</cue><cue id="b">둘</cue>')], ["하나", "둘"])

    def test_a_long_silence_between_cues_is_forgotten(self) -> None:
        self.assertEqual(parse(*["blah < cu <cu " * 50] * 200, '<cue id="a"></cue>'), ['<cue id="a"></cue>'])


class Seen(HTMLParser):
    """What a browser would find: element names, attribute names, visible words."""

    def __init__(self, text: str) -> None:
        super().__init__()
        self.tags: list[str] = []
        self.attrs: list[str] = []
        self.words = ""
        self.feed(text)
        self.close()

    def handle_starttag(self, tag, attrs):
        self.tags.append(tag)
        self.attrs += [name for name, _ in attrs]

    def handle_data(self, data):
        self.words += data


ATTACKS = {
    "script": "<script>steal()</script>",
    "script with attributes": '<script type="module" src="x.js"></script >',
    "script in capitals": "<SCRIPT>steal()</SCRIPT>",
    "script in an svg": "<svg><script>steal()</script><circle r='4'/></svg>",
    "script that never ends": "<script>steal()",
    "script put together by the cleaning": "<scr<script></script>ipt>steal()</scr<script></script>ipt>",
    "script put together twice": "<scr<scr<script></script>ipt></script>ipt>steal()</script>",
    "handler": '<p onclick="steal()">a</p>',
    "handler in single quotes": "<p onclick='steal()'>a</p>",
    "handler without quotes": "<p onclick=steal()>a</p>",
    "handler in capitals and spaced out": '<p OnClick\n=\n"steal()">a</p>',
    "handler after a slash": "<svg/onload=steal()></svg>",
    "handler after a quote": '<p title="x"onclick="steal()">a</p>',
    "handler after a value with a bracket": '<p title="a > b" onclick="steal()">a</p>',
    "handler put together by the cleaning": '<p o onx=""nclick="steal()">a</p>',
    "handler around a script": '<p on<script></script>click="steal()">a</p>',
    "handler behind a stray quote": '<p a" onclick=steal()>a</p>',
    "handler on the cue itself": None,
}


class CleanTest(StageTest):
    def test_nothing_that_runs_survives(self) -> None:
        for name, attack in ATTACKS.items():
            cue = f'<cue id="a">{attack}<b>살아남는 말</b></cue>' if attack else '<cue id="a" onclick="steal()"><b>말</b></cue>'
            with self.subTest(name):
                cleaned = cues.clean(cue)
                if cleaned is None:  # giving up the whole cue is safe too
                    continue
                seen = Seen(cleaned)
                self.assertNotIn("script", seen.tags)
                self.assertEqual([a for a in seen.attrs if a.startswith("on")], [], cleaned)

    def test_an_honest_cue_is_left_alone(self) -> None:
        for body in ("<p>one = 하나, only=오직</p>",
                     '<button data-say="on time = 정각에">정각</button>',
                     "<style>.a > .b { transition: opacity 1s } @keyframes onset { to { opacity: 1 } }</style><h1>27°</h1>",
                     '<svg viewBox="0 0 10 10"><animate attributeName="r" dur="2s" repeatCount="indefinite"/></svg>',
                     '<figure data-material="yt-24ryUZmtUHc"></figure>',
                     '<p title="press one = start">a</p>'):
            cue = f'<cue id="a" layer="text">{body}</cue>'
            with self.subTest(body):
                self.assertEqual(cues.clean(cue), cue)

    def test_a_script_in_the_cues_own_tag_leaves_nothing(self) -> None:
        self.assertIsNone(cues.clean('<cue id="a" note="<script>">말</cue>'))

    def test_a_cue_without_end_is_refused(self) -> None:
        self.assertIsNone(cues.clean(f'<cue id="a">{"<p>x</p>" * 20000}</cue>'))


class ReadingTest(unittest.TestCase):
    CUE = ("<cue id=\"rain\" place='0 .1 1 .4' layer=\"text\" say=\"it's\" empty=\"\"><style>p { color: red }</style>"
           '<p id="inner" class="x">비가\n  <b>그쳐요</b></p></cue>')

    def test_attr_reads_the_cue_and_not_what_is_inside(self) -> None:
        for name, value in {"id": "rain", "place": "0 .1 1 .4", "say": "it's", "empty": "", "class": None, "lace": None}.items():
            with self.subTest(name):
                self.assertEqual(cues.attr(self.CUE, name), value)

    def test_attr_reads_past_a_bracket_in_a_value(self) -> None:
        self.assertEqual(cues.attr('<cue id="a" ask="3 > 2?" key="k"></cue>', "key"), "k")

    def test_attr_reads_values_without_quotes(self) -> None:
        self.assertEqual(cues.attr("<cue id=lead op=scene>", "op"), "scene")

    def test_a_value_cannot_bring_attributes_of_its_own(self) -> None:
        value = cues.attr("<cue mood='calm\" onclick=\"steal()'></cue>", "mood")
        self.assertEqual(Seen(cues.with_attr('<cue id="a"></cue>', "mood", value)).attrs, ["mood", "id"])

    def test_outline_says_what_and_where_in_one_line(self) -> None:
        line = cues.outline(self.CUE)
        self.assertNotIn("\n", line)
        for part in ("rain", "text", "0 .1 1 .4", "비가 그쳐요"):
            self.assertIn(part, line)
        self.assertNotIn("color", line)

    def test_outline_leaves_out_the_fixed_controls(self) -> None:
        line = cues.outline('<cue id="buttons" layer="front">비 <button data-do="back" title="Back"><svg></svg><span>Back</span></button> <button data-say>우산 챙길까?</button></cue>')
        self.assertNotIn("Back", line)
        self.assertIn("비 우산 챙길까?", line)

    def test_outline_of_a_long_cue_stays_short(self) -> None:
        self.assertLess(len(cues.outline(f'<cue id="a"><p>{"말 " * 3000}</p></cue>')), 400)


class RoomTest(unittest.TestCase):
    def test_a_place_that_is_no_place_is_the_whole_screen(self) -> None:
        for place in (None, "", "full", "0 0 1", "nan 0 1 1", "0 0 inf 1", "10% 0 1 1"):
            with self.subTest(place):
                self.assertIsNone(cues.box(place))

    def test_the_largest_room_that_is_left(self) -> None:
        for taken, room in (([], (0, 0, 1, 1)), ([(0, 0, 1, 0.4)], (0, 0.4, 1, 0.6)), ([(0.3, 0, 0.7, 1), (0, 0, 0.3, 0.2)], (0, 0.2, 0.3, 0.8)),
                            ([(0, 0, 1, 1)], (0, 0.8, 1, 0.2))):
            with self.subTest(taken):
                for got, wanted in zip(cues.free_room(taken), room):
                    self.assertAlmostEqual(got, wanted)


if __name__ == "__main__":
    unittest.main()
