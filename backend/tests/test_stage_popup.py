"""A song is on the stage, and he says something: the answer lies above it as a card, and the song goes on untouched."""
import asyncio
import types
import unittest
from unittest import mock

from test_stage_sandbox import cues
from test_stage_walls import DRAWN, Page, SessionCase

import cards
import performance
import streams


class LinesTest(unittest.TestCase):
    def test_each_part_of_the_words_is_a_line(self) -> None:
        lead = '<cue place="0 0 1 .2" id="lead"><div style="font:40px">네, 제가 직접</div><div style="font:92px">지우는 중이에요</div></cue>'
        self.assertEqual(cues.lines(lead), ["네, 제가 직접", "지우는 중이에요"])
        noted = '<cue id="note"><div>예전 일정은 아직<br>회사 달력에 <span>남아</span> 있어요</div><style>.a{color:red}</style></cue>'
        self.assertEqual(cues.lines(noted), ["예전 일정은 아직", "회사 달력에 남아 있어요"])

    def test_what_is_drawn_is_not_read(self) -> None:
        drawn = '<cue id="main"><svg><text>그림 속 글자</text></svg><div>읽을 글자</div><img src="x"></cue>'
        self.assertEqual(cues.lines(drawn), ["읽을 글자"])
        self.assertEqual(cues.lines('<cue id="lead">글자만</cue>'), ["글자만"])
        self.assertEqual(cues.lines('<cue op="patch" id="lead" place="0 0 1 .2"></cue>'), [])

    def test_what_is_wrapped_is_read_block_by_block(self) -> None:
        wrapped = '<cue id="lead"><div style="width:700px"><div style="font-size:82px">네, 실제로 있어요</div><div style="font-size:44px">대전 동구 ' \
                  '<b style="color:#9a3f30">미래길 4</b></div><div style="font-size:24px">Google · 11월 4일 기준</div></div></cue>'
        self.assertEqual(cues.lines(wrapped), ["네, 실제로 있어요", "대전 동구 미래길 4", "Google · 11월 4일 기준"])


class CardTest(unittest.TestCase):
    def answer(self, now: dict, data: dict | None = None):
        return cards.Popup(None, types.SimpleNamespace(req="r1", now=now, data=data or {}))

    def test_the_words_of_the_answer_and_what_was_added_to_them(self) -> None:
        pop = self.answer({
            "lead": '<cue id="lead"><div>여기서는 못 지워요</div><div>달력 앱에서 지워 주세요</div></cue>',
            "world": '<cue op="add" id="world" layer="back"><figure data-material="pic-1.webp"></figure></cue>',
            "main": '<cue id="main"><svg><text>달력</text></svg></cue>',
            "aside": '<cue id="aside"><div>따뜻한 빛</div></cue>',
            "n1": '<cue op="next" id="n1" ask="더 알려 줘"></cue>',
            "velody": '<cue op="velody" id="velody" mood="happy"></cue>',
            "note": '<cue id="note"><div>예전 일정은 남아 있어요</div></cue>',
        }, {"materials": [{"kind": "solid", "key": "s.glb"}, {"kind": "photo", "key": "p.jpg", "of": "교회"}]})
        self.assertEqual(pop.form(), {"form": "photo", "title": "여기서는 못 지워요", "text": "달력 앱에서 지워 주세요\n예전 일정은 남아 있어요",
                                      "photos": [{"key": "p.jpg", "of": "교회"}]})

    def test_the_first_line_is_the_title_and_the_rest_stand_under_it(self) -> None:
        pop = self.answer({"lead": '<cue id="lead"><div><div>3.9°</div><div>밤 10시 눈, 내일 <b>-10°</b><br>지금은 초미세먼지 <b>매우나쁨</b></div></div></cue>'})
        self.assertEqual(pop.form(), {"form": "word", "title": "3.9°", "text": "밤 10시 눈, 내일 -10°\n지금은 초미세먼지 매우나쁨"})

    def test_a_line_of_signs_alone_is_not_the_title(self) -> None:
        pop = self.answer({"lead": '<cue id="lead"><div>♪ ? ♪</div><div>어떤 노래인지</div><div>제겐 안 들려요</div></cue>'})
        self.assertEqual(pop.form(), {"form": "word", "title": "어떤 노래인지", "text": "제겐 안 들려요"})
        self.assertIsNone(self.answer({"lead": '<cue id="lead"><div>♪ ? ♪</div></cue>'}).form())

    def test_nothing_to_read_is_no_card(self) -> None:
        for now in ({}, {"world": '<cue id="world"><figure data-material="pic-1.webp"></figure></cue>', "velody": '<cue op="velody" id="velody"></cue>'}):
            self.assertIsNone(self.answer(now).form(), now)

    def test_what_is_long_ends_with_a_whole_word(self) -> None:
        pop = self.answer({"lead": '<cue id="lead"><p>제목</p></cue>', "note": f'<cue id="note"><p>{"낱말 " * 100}</p></cue>'})
        text = pop.form()["text"]
        self.assertLessEqual(len(text), 160)
        self.assertTrue(text.endswith("낱말…"), text[-10:])


class SongCase(SessionCase):
    def song(self, s):
        """A performance that is on the stage until the one who tests says otherwise."""
        over = asyncio.Event()

        async def for_good():
            await over.wait()
        s.play = s.spawn(for_good())
        s.record = lambda *_: None
        return over


class PopupTest(SongCase):
    def laid(self, page) -> list[dict]:
        return [m for m in page.got if m["type"] == "card"]

    def test_an_answer_during_a_song_lies_above_it_and_the_song_goes_on(self) -> None:
        async def day():
            page = Page()
            s = self.session(page)
            self.song(s)
            await s.spawn(s.ask({"id": "r1", "ask": "직접 지워"}))
            return page.got, s.play.done()
        got, ended = asyncio.run(day())
        self.assertFalse(ended, "the song was ended by a question")
        self.assertEqual([m["type"] for m in got], ["card"], "the screen was turned away from the song")
        self.assertEqual((got[0]["id"], got[0]["kind"], got[0]["form"], got[0]["asked"]), ("r1", cards.REPLY, {"form": "word", "title": "답", "text": ""}, True))
        self.assertGreaterEqual(got[0]["life"], cards.ASKED_S)

    def test_once_the_song_is_over_an_answer_takes_the_screen_as_before(self) -> None:
        async def day():
            page = Page()
            s = self.session(page)
            over = self.song(s)
            await s.spawn(s.ask({"id": "r1", "ask": "직접 지워"}))
            over.set()
            await s.play
            await s.spawn(s.ask({"id": "r2", "ask": "안녕"}))
            return [m["type"] for m in page.got]
        kinds = asyncio.run(day())
        self.assertEqual(kinds[0], "card")
        self.assertEqual(kinds.count("moment"), 1, kinds)
        self.assertIn("cue", kinds)

    def test_what_is_added_to_the_answer_reaches_its_card(self) -> None:
        async def speak(who):
            yield '<cue id="note"><p>달력 앱에서 직접 지워 주세요</p></cue>' if who.id.endswith("-again") else "".join(DRAWN)

        async def day():
            page = Page()
            s = self.session(page)
            self.song(s)
            await s.spawn(s.ask({"id": "r1", "ask": "직접 지워"}))
            await s.more({"id": "r1", "data": {"fact": 2}})
            return self.laid(page)
        with mock.patch.object(streams.models, "speak", speak):
            laid = asyncio.run(day())
        self.assertEqual([(m["form"]["title"], m["form"]["text"]) for m in laid], [("답", ""), ("답", "달력 앱에서 직접 지워 주세요")])

    def test_what_the_voice_says_alone_stays_off_the_screen(self) -> None:
        async def day():
            page = Page()
            s = self.session(page)
            self.song(s)
            await s.spawn(s.ask({"id": "n1", "ask": "고마워", "optional": True}))
            return page.got
        self.assertEqual(asyncio.run(day()), [])

    def test_clearing_the_screen_takes_the_cards_off(self) -> None:
        async def day():
            page = Page()
            s = self.session(page)
            over = self.song(s)
            await s.spawn(s.ask({"id": "r1", "ask": "직접 지워"}))
            over.set()
            await s.play
            await s.clear()
            return [m["type"] for m in page.got]
        self.assertEqual(asyncio.run(day())[-2:], ["clear", "card"])

    def test_a_song_that_begins_takes_the_cards_of_before_off(self) -> None:
        async def never(*_):
            await asyncio.Event().wait()

        async def day():
            page = Page()
            s = self.session(page)
            over = self.song(s)
            await s.spawn(s.ask({"id": "r1", "ask": "직접 지워"}))
            over.set()
            await s.play
            with mock.patch.object(performance, "perform", never):
                s.perform({"id": "비"})
                await asyncio.sleep(0.05)
            return page.got
        self.assertEqual(asyncio.run(day())[-1], {"type": "card", "id": "r1", "gone": True})


class DrawnTest(SongCase):
    def test_over_a_song_only_the_words_of_the_answer_are_written(self) -> None:
        spoke = []

        async def speak(who):
            spoke.append(who.id.rsplit("-", 1)[1])
            yield "".join(DRAWN)

        async def day():
            s = self.session(Page())
            self.song(s)
            await s.spawn(s.ask({"ask": "직접 지워"}))
        with mock.patch.object(streams.models, "speak", speak):
            asyncio.run(day())
        self.assertEqual(spoke, ["open"])

    def test_on_a_screen_of_its_own_the_light_and_the_rest_are_made_as_before(self) -> None:
        spoke = []

        async def speak(who):
            spoke.append(who.id.rsplit("-", 1)[1])
            yield "".join(DRAWN)

        async def day():
            s = self.session(Page())
            await s.spawn(s.ask({"ask": "직접 지워"}))
        with mock.patch.object(streams.models, "speak", speak):
            asyncio.run(day())
        self.assertIn("light", spoke)
        self.assertIn("open", spoke)


if __name__ == "__main__":
    unittest.main()
