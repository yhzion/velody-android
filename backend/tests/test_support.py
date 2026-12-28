import asyncio
import json
import sys
import tempfile
import time
import unittest
from collections import Counter
from pathlib import Path
from types import SimpleNamespace
from unittest import mock


HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE.parent), str(HERE)]

import growth
import scripture
import support
from support import Support
from support_store import Store
from test_voice_gateway import FakeHaru, GatewayCase, tone
from waits import settled


class Screen:
    """The stage's side of the line: keeps what it is told."""

    def __init__(self):
        self.states, self.cards, self.away = [], [], 0

    def support(self, device, state):
        self.states.append(state)

    def card(self, device, card):
        self.cards.append(card)

    def card_away(self, device):
        self.away += 1

    def kinds(self):
        return [card["kind"] for card in self.cards]


class Model:
    """Answers with what the test has laid ready, and keeps what it was asked."""

    def __init__(self, *cues, notes=None):
        self.cues, self.asked, self.notes = list(cues), [], notes or {"title": "예산 회의", "overview": "예산을 정했습니다.", "points": ["삼백만 원으로 합니다."], "next": []}

    async def __call__(self, role, system, user, max_tokens, within):
        self.asked.append((role, system, user))
        if role == "notes":
            return json.dumps(self.notes, ensure_ascii=False)
        cue = self.cues.pop(0) if self.cues else {"situation": "", "sure": 0, "card": None}
        if isinstance(cue, Exception):
            raise cue
        return json.dumps(cue, ensure_ascii=False)


def cue(kind="term", term="RAG", situation="", sure=0.0, **more):
    return {"situation": situation, "sure": sure, "card": {"kind": kind, "term": term, "title": term, "text": "찾은 글로 답하는 방법이에요.", "ask": f"{term}가 뭐야?", "search": True, "see": None, **more}}


async def until(true, limit=5.0):
    end = time.monotonic() + limit
    while not true():
        if time.monotonic() > end:
            raise AssertionError("it did not happen in time")
        await asyncio.sleep(0.02)


async def voice(text):
    """What her own voice sounds like in the tests."""
    return tone(0.8, 0.1)


class WordsTest(unittest.TestCase):
    def test_what_turns_it_on_and_off(self):
        for text in ("벨로디 대화 지원 모드 켜 줘", "대화지원 시작해", "회의 지원 켜줘", "지금부터 회의니까 대화 지원 모드로 전환해 줘", "예배 도우미 켜"):
            self.assertIs(support.wish(text), True, text)
        for text in ("대화 지원 꺼", "대화 지원 모드 종료해 줘", "이제 대화 지원 그만", "대화 지원 모드는 이제 꺼 줘"):
            self.assertIs(support.wish(text), False, text)
        for text in ("대화 지원 켜지 마", "대화 지원이 뭐야?", "지원 부서와 대화를 시작했다", "불 꺼 줘", "회의 시작합시다"):
            self.assertIsNone(support.wish(text), text)

    def test_the_words_that_turn_it_on_may_name_the_occasion(self):
        self.assertEqual(support.occasion("벨로디 대화 지원 모드 켜 줘"), "")
        self.assertEqual(support.situation_in(support.occasion("지금 예배 중이니까 대화 지원 켜 줘")), "worship")
        self.assertEqual(support.situation_in(support.occasion("회의 지원 켜 줘")), "meeting")

    def test_questions_about_what_something_is(self):
        for text in ("이게 뭐야?", "그 사람이 누구야", "엠씨피가 뭐예요?", "저건 뭐지?", "그게 무슨 뜻이야?"):
            self.assertTrue(support.asks(text), text)
        for text in ("뭐 먹을까", "이거 좋다", "누구나 할 수 있어요"):
            self.assertFalse(support.asks(text), text)

    def test_words_of_the_song_that_plays(self):
        lyrics = "그대 떠나가는 발걸음 소리에 나는 눈을 감아요 다시 만날 그날까지"
        self.assertTrue(support.from_song("그대 떠나가는 발걸음 소리", lyrics))
        self.assertFalse(support.from_song("다음 휴게소에서 좀 쉬었다 가자", lyrics))
        self.assertFalse(support.from_song("그대 떠나가는", ""))

    def test_a_list_of_the_given_words_is_noise(self):
        words = "RAG, 노바엣지, 신제품 가격 회의"
        self.assertTrue(support.recited("지구, 노바엣지, 신제품 가격 회의", words))
        for text in ("노바엣지", "노바엣지에 RAG를 붙이는 게 어떨까요", "회의 시작합시다"):
            self.assertFalse(support.recited(text, words), text)

    def test_minutes_need_an_overview(self):
        self.assertRaises(ValueError, support.notes_of, support.parsed("잘 모르겠습니다"))
        notes = support.notes_of(support.parsed('```json\n{"overview": "정했습니다.", "points": ["가", ""], "details": [{"topic": "나"}, {"text": "다"}], "next": "라"}\n```'))
        self.assertEqual(notes, {"title": "정했습니다.", "overview": "정했습니다.", "points": ["가"], "details": [{"topic": "", "text": "다"}], "next": []})


class Room(GatewayCase, unittest.TestCase):
    """A gateway with a phone on the line, and conversation support with a store of its own."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.store, self.screen, self.model = Store(Path(folder.name) / "support.db"), Screen(), Model()
        self.reached = []  # what got as far as the ones who act
        for name, value in (("LOOK_S", 0.05), ("LULL_S", 0.1), ("BETWEEN_S", 0.0)):
            patched = mock.patch.object(support, name, value)
            patched.start()
            self.addCleanup(patched.stop)

    def room(self, script, heard=(), on=True, mode="continuous", sense=None):
        holder = {}
        if on:
            self.store.set_mode("test", True)

        async def reached(session, text):
            self.reached.append(text)
            return False

        async def whole(ws):
            holder["deps"].support = lambda session: Support(session, self.store, self.screen, self.model, sense)
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": mode, "wake": False}))
            await asyncio.sleep(0.2)
            await script(ws, next(iter(holder["gw"].sessions.values())))

        return self.run_session(list(heard), whole, synthesize=voice, on_user_text=reached, holder=holder)

    @staticmethod
    def sounds(events):
        return sum(isinstance(e, bytes) for e in events)


class SilenceTest(Room):
    async def everything(self, ws, session):
        """Whatever makes her speak or plays something, one after another."""
        await session.speak("회의가 곧 시작돼요.")
        await session.report("맡기신 일이 끝났어요.")
        await session.ack("찾아볼게요.")
        await session.open_haru(greeting=True)
        await session.open_haru(farewell=True)
        await session.send_json(json.dumps({"type": "music", "action": "play",
                                            "track": {"id": "a", "artist": "가", "title": "나", "duration_ms": 1000, "url": "http://x/a.mp3"},
                                            "tracks": [{"id": "a", "artist": "가", "title": "나", "duration_ms": 1000}]}))
        await session.send_json(json.dumps({"type": "music", "action": "offer",
                                            "track": {"id": "a", "artist": "가", "title": "나", "duration_ms": 1000, "url": "http://x/a.mp3"},
                                            "tracks": [{"id": "a", "artist": "가", "title": "나", "duration_ms": 1000}]}))
        await self.listen(ws, 2.0)

    def test_nothing_sounds_while_it_is_on(self):
        events = self.room(self.everything)
        self.assertEqual(self.sounds(events), 0)
        self.assertEqual([e for e in events if isinstance(e, dict) and e["type"] == "music"], [])
        self.assertEqual(FakeHaru.opened, [])
        self.assertEqual([card["text"] for card in self.screen.cards], ["회의가 곧 시작돼요.", "맡기신 일이 끝났어요."])

    def test_the_same_sounds_while_it_is_off(self):
        events = self.room(self.everything, on=False)
        self.assertGreater(self.sounds(events), 5)
        self.assertEqual(len([e for e in events if isinstance(e, dict) and e["type"] == "music"]), 2)
        self.assertEqual(self.screen.cards, [])

    def test_she_breaks_off_when_it_is_turned_on(self):
        async def script(ws, session):
            async def long(text):
                return tone(6.0, 0.1)

            session.deps.synthesize = long
            speaking = asyncio.create_task(session.speak("긴 이야기예요."))
            await asyncio.sleep(1.0)
            await session.support.switch(True)
            marks.append(len(events_at()))
            await self.listen(ws, 1.5)
            marks.append(len(events_at()))
            speaking.cancel()

        marks, sent = [], []
        events_at = lambda: sent

        def counted(session):
            made = Support(session, self.store, self.screen, self.model)
            real = session.ws.send

            async def send(payload):
                if isinstance(payload, bytes):
                    sent.append(payload)
                await real(payload)

            session.ws = mock.Mock(wraps=session.ws, send=send)
            return made

        holder = {}

        async def whole(ws):
            holder["deps"].support = counted
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "continuous", "wake": False}))
            await asyncio.sleep(0.2)
            await script(ws, next(iter(holder["gw"].sessions.values())))

        self.run_session([], whole, synthesize=voice, holder=holder)
        self.assertGreater(marks[0], 0)
        self.assertEqual(marks[0], marks[1])


class ListeningTest(Room):
    def test_what_is_said_is_written_down_and_reaches_nobody_who_acts(self):
        async def script(ws, session):
            await self.speak(ws, 1.2, quiet=1.0)
            await self.speak(ws, 1.2, quiet=1.0)
            await until(lambda: len(self.lines()) == 2)

        events = self.room(script, heard=["불 꺼 줘 그리고 메일 보내", "다음 안건으로 넘어갑시다"])
        self.assertEqual([line["text"] for line in self.lines()], ["불 꺼 줘 그리고 메일 보내", "다음 안건으로 넘어갑시다"])
        self.assertEqual((self.reached, FakeHaru.opened, self.sounds(events)), ([], [], 0))

    def test_the_recogniser_is_told_what_the_cards_were_about(self):
        self.model.cues = [cue(term="노바엣지")]
        given = []

        async def overhear(wav, words):
            given.append(words)
            return "노바엣지 제안서를 다시 검토해 보도록 합시다"

        async def script(ws, session):
            session.deps.overhear = overhear
            await session.support.place("신제품 가격 회의")
            await self.speak(ws, 1.2, quiet=1.0)
            await until(lambda: self.screen.cards)
            await self.speak(ws, 1.2, quiet=1.0)
            await until(lambda: len(given) == 2)

        self.room(script)
        self.assertEqual(given, ["신제품 가격 회의", "노바엣지, 신제품 가격 회의"])

    def test_what_the_recogniser_makes_of_a_piano_is_not_written_down(self):
        heard = [{"speech": 0.0, "music": 1.0}, {"speech": 0.9, "music": 0.2}]

        async def sense(audio):
            return heard.pop(0)

        async def script(ws, session):
            await self.speak(ws, 1.2, quiet=1.0)
            await self.speak(ws, 1.2, quiet=1.0)
            await until(lambda: self.lines())

        self.room(script, heard=["아멘 할렐루야", "다 같이 일어나시겠습니다"], sense=sense)
        self.assertEqual([line["text"] for line in self.lines()], ["다 같이 일어나시겠습니다"])

    def lines(self):
        return [line for record in self.store.records("test") for line in self.store.lines(record["id"])]

    def test_it_is_still_on_after_the_line_was_lost(self):
        async def script(ws, session):
            await self.speak(ws, 1.2, quiet=1.0)
            await until(lambda: self.lines())

        self.room(script, heard=["첫 번째 이야기입니다"])
        self.room(script, heard=["두 번째 이야기입니다"], on=False)  # nobody turns it on again
        self.assertEqual(len(self.store.records("test")), 1)
        self.assertEqual([line["text"] for line in self.lines()], ["첫 번째 이야기입니다", "두 번째 이야기입니다"])

    def test_muted_the_record_rests_and_what_he_says_holding_the_screen_is_for_her(self):
        self.model.cues = [cue("answer", "RAG")]

        async def script(ws, session):
            await ws.send(json.dumps({"type": "set_mode", "mode": "idle", "reason": "mute"}))
            await until(lambda: session.mode == "idle")
            self.assertFalse(self.screen.states[-1]["listening"])
            await ws.send(json.dumps({"type": "set_mode", "mode": "tap", "reason": "orb_hold"}))
            await self.speak(ws, 1.2, quiet=0.0)
            await ws.send(json.dumps({"type": "release"}))
            await until(lambda: self.screen.cards)
            self.assertEqual(session.mode, "idle")

        self.room(script, heard=["방금 말한 약자 설명해 줘"])
        self.assertEqual([line["kind"] for line in self.lines()], ["asked"])
        self.assertTrue(self.screen.cards[0]["asked"])

    def test_turned_on_by_word_and_off_by_word(self):
        async def script(ws, session):
            await self.speak(ws, 1.5, quiet=1.6)
            await until(lambda: session.silent)
            self.assertEqual((session.support.situation, session.mode), ("meeting", "continuous"))
            await self.speak(ws, 1.2, quiet=1.0)
            await self.speak(ws, 1.2, quiet=1.0)
            await until(lambda: not session.silent)
            await until(lambda: "summary" in self.screen.kinds())
            self.assertEqual(session.mode, "continuous")  # the conversation was open before

        self.room(script, heard=["지금 회의 중이니까 대화 지원 켜 줘", "이번 분기 예산은 삼백만 원으로 하고 담당은 김 대리가 맡아서 다음 주 금요일까지 정리하기로 합시다 그리고 나머지는 다음에 봅시다", "대화 지원 꺼"], on=False)
        (record,) = self.store.records("test")
        self.assertEqual((record["title"], record["situation"], record["said"]), ("예산 회의", "meeting", 1))
        self.assertIsNotNone(record["ended"])
        self.assertFalse(self.store.mode("test")["on"])
        self.assertEqual(self.reached, [])

    def test_typed_words_are_answered_with_a_card(self):
        self.model.cues = [cue("answer", "RAG")]

        async def script(ws, session):
            await ws.send(json.dumps({"type": "say", "text": "RAG가 뭐야"}))
            await until(lambda: self.screen.cards)

        events = self.room(script)
        self.assertEqual((self.reached, self.sounds(events)), ([], 0))


class CardsTest(Room):
    def shown(self, *said, playing=False, lyrics="", sounds=None, before=None, after=None):
        """The cards that come of the words ``said``, one after another."""
        async def script(ws, session):
            if playing:
                session.sounds.add("music")
                session.context.update(now_playing="a", playlist={"tracks": [{"id": "a", "lyrics": [{"t_ms": 0, "text": lyrics}] if lyrics else []}]})
            if before:
                before(session.support)
            for text in said:
                asked = len(self.model.asked)
                await session.support.heard(text, time.time(), sounds=sounds)
                await asyncio.sleep(0.35)
                self.looks.append(len(self.model.asked) - asked)
            if after:
                await until(after)  # what a look comes to may reach the screen later than the next words would
            self.session = session

        self.looks = []
        self.room(script)
        return self.screen.cards

    def test_a_term_gets_a_card_once(self):
        self.model.cues = [cue(), cue(), cue(term="MCP")]
        cards = self.shown("그건 래그로 붙이면 되고 벡터 검색은 따로 둡시다", "래그를 쓰면 검색이 먼저 돌아야 하니까 느립니다", "엠씨피 서버를 하나 두면 도구를 붙이기가 쉬워집니다")
        self.assertEqual([card["term"] for card in cards], ["RAG", "MCP"])
        self.assertIn("shown: rag", self.model.asked[1][2])

    def test_a_question_always_gets_an_answer(self):
        self.model.cues = [cue("answer", "RAG"), {"situation": "", "card": None}, OSError("away")]
        cards = self.shown("래그가 뭐야?", "저게 뭐야?", "벨로디 이순신이 누구야?")
        self.assertEqual([card["kind"] for card in cards], ["answer", "answer", "note"])
        self.assertTrue(all(support.ASKED in system for _, system, _ in self.model.asked))
        self.assertIn("못 들었어요", cards[1]["title"])

    def test_what_the_model_only_believes_is_looked_up(self):
        for kind, asked, text, looked_up in (("person", "", "주한 대사예요.", True), ("thing", "", "전통찻집이에요.", True), ("answer", "", "2016년이에요.", True),
                                             ("number", "", "약 105만 원이에요.", True), ("term", "", "틈을 채우는 재료예요.", True), ("point", "", "", False),
                                             ("answer", "지난주에 뭐라고 했지?", "화요일에 만나기로 했어요.", False), ("answer", "이게 뭐야?", "", True)):
            card = support.Support._shaped({"kind": kind, "term": "이름", "text": text, "search": False}, asked)
            self.assertEqual(card["search"], looked_up, (kind, asked))

    def test_a_sum_is_left_to_the_program(self):
        card = support.Support._shaped({"kind": "answer", "term": "식비", "search": True, "sum": {"expr": "12000*25", "unit": "원"}}, "만 이천 원에 스물다섯 명이면 얼마야?")
        self.assertEqual((card["sum"], card["search"], card["text"]), ({"expr": "12000*25", "unit": "원"}, False, ""))
        self.assertIsNone(support.Support._shaped({"kind": "answer", "term": "식비", "sum": {"expr": "", "unit": "원"}}, "")["sum"])

    def test_a_short_remark_waits_for_silence_and_not_for_a_fixed_time(self):
        def due(spoken, voice, fresh="짧은 말"):
            return support.Support._due(SimpleNamespace(_fresh=[fresh], _looked_at=0.0, _spoken_at=spoken, _voice_at=voice, now=lambda: 100.0))

        self.enterContext(mock.patch.multiple(support, LULL_S=6.0, QUIET_S=2.0, LOOK_S=7.0))
        self.assertEqual(due(100.0, 99.5), support.QUIET_S)
        self.assertEqual(due(97.0, 100.0), support.QUIET_S, "somebody goes on: the next line comes when it has been spoken")
        self.assertLessEqual(due(100.0 - support.LULL_S, 100.0), 0, "where it is never quiet")
        self.assertLessEqual(due(100.0, 100.0, "이만큼 길게 말했으면 조용해질 때까지 기다리지 않아도 됩니다"), 0)

    def test_what_she_is_to_do_is_offered_and_not_done(self):
        self.model.cues = [cue("order", "메일")]
        cards = self.shown("벨로디 김 대리에게 메일 보내 줘")
        self.assertEqual(cards[0]["buttons"], [{"label": "끄고 하기", "do": "off", "value": "김 대리에게 메일 보내 줘"}])
        self.assertEqual(self.reached, [])

    def test_a_passage_and_a_hymn_are_there_at_once(self):
        with mock.patch.object(scripture, "verses", lambda passage: [(16, "하나님이 세상을 이처럼 사랑하사")]):
            cards = self.shown("오늘 말씀은 요한복음 3장 16절 말씀입니다", "다 같이 찬송가 310장을 부르시겠습니다", "요한복음 3장 16절을 다시 보겠습니다")
        self.assertEqual([(card["kind"], card["title"]) for card in cards], [("scripture", "요한복음 3장 16절"), ("hymn", "찬송가 310장")])
        self.assertEqual((cards[0]["text"], cards[0]["source"], cards[1]["hymn"]), ("16 하나님이 세상을 이처럼 사랑하사", "개역한글", 310))

    def test_the_words_of_a_song_that_plays_are_no_conversation(self):
        lyrics = "그대 떠나가는 발걸음 소리에 나는 눈을 감아요 다시 만날 그날까지"
        self.model.cues = [cue(term="휴게소")]
        cards = self.shown("그대 떠나가는 발걸음 소리에", "나는 눈을 감아요 다시 만날", "다음 휴게소에서 좀 쉬었다 가는 게 어떨까요", playing=True, lyrics=lyrics)
        self.assertEqual(self.looks, [0, 0, 1])
        self.assertEqual(len(cards), 1)
        (record,) = self.store.records("test")
        self.assertEqual([line["kind"] for line in self.store.lines(record["id"])], ["song", "song", "said"])

    def test_a_song_that_is_sung_there_may_be_named(self):
        self.model.cues = [cue("song", "봄날", ask="보고 싶다 이렇게 말하니까 더 보고 싶다 라는 가사의 노래")]
        cards = self.shown("보고 싶다 이렇게 말하니까 더 보고 싶다", sounds={"singing": 0.9, "speech": 0.6})
        self.assertEqual([card["kind"] for card in cards], ["song"])
        self.assertIn("(보고 싶다", self.model.asked[0][2])

    def test_a_kind_he_puts_away_comes_seldom(self):
        def before(s):
            s.store.begin("test", 1.0)
            for n in range(8):
                self.store.card("old", {"id": f"c{n}", "at": time.time(), "kind": "term", "title": "x"})
                self.store.outcome(f"c{n}", "away")

        self.model.cues = [cue(term="가나"), cue(term="다라"), cue("person", "마바")]
        cards = self.shown("첫 번째로 이야기할 것은 가나라는 기술인데요", "두 번째로 이야기할 것은 다라라는 기술인데요", "세 번째로 이야기할 사람은 마바라는 분인데요", before=before)
        self.assertEqual([card["term"] for card in cards], ["가나", "마바"])
        self.assertIn("mostly puts away cards of kind term", self.model.asked[0][2])

    def test_the_situation_needs_the_same_answer_twice(self):
        self.model.cues = [{"situation": "worship", "sure": 0.9, "card": None}, {"situation": "talk", "sure": 0.9, "card": None},
                           {"situation": "worship", "sure": 0.9, "card": None}, {"situation": "worship", "sure": 0.9, "card": None}]
        seen = []
        real = Screen.support
        with mock.patch.object(Screen, "support", lambda s, d, state: (seen.append(state["situation"]), real(s, d, state))[1]):
            self.shown(*["성도 여러분 오늘도 주님의 은혜가 함께하시기를 바랍니다"] * 4, after=lambda: "worship" in seen)
        self.assertEqual([s for n, s in enumerate(seen) if n == 0 or seen[n - 1] != s], ["", "worship"])
        self.assertEqual(self.looks, [1, 1, 1, 1])

    def test_when_unsure_she_asks_once(self):
        self.model.cues = [{"situation": "lecture", "sure": 0.6, "card": None}] * 5
        cards = self.shown(*["그래서 이 함수의 도함수는 이렇게 정리할 수 있습니다"] * 5)
        self.assertEqual([card["kind"] for card in cards], ["situation"])
        self.assertEqual(cards[0]["buttons"][0], {"label": "맞아요", "do": "situation", "value": "lecture"})

    def test_what_he_says_himself_is_not_overruled(self):
        self.model.cues = [{"situation": "meeting", "sure": 0.95, "card": None}] * 3
        self.shown("벨로디 지금 예배 중이야", *["그러면 이 안건은 이렇게 처리하도록 하겠습니다"] * 3)
        self.assertEqual(self.screen.states[-1]["situation"], "worship")
        self.assertIn("His own hint about this occasion: 지금 예배 중이야", self.model.asked[0][2])

    def test_a_long_silence_begins_a_new_record(self):
        async def script(ws, session):
            long_ago = time.time() - support.GAP_S - 60
            await session.support.heard("아침 회의에서 나온 이야기입니다. 예산을 이렇게 나누고 다음 주에 다시 모여서 정하기로 했으니까 그때까지 각자 준비해 주시기 바랍니다", long_ago)
            await session.support.heard("점심 먹으러 갑시다", time.time())
            await until(lambda: any(role == "notes" for role, *_ in self.model.asked))
            await settled(0.1)

        self.room(script)
        later, earlier = self.store.records("test")
        self.assertEqual((later["ended"], earlier["title"]), (None, "예산 회의"))

    def test_a_record_that_lost_its_summary_gets_it_later(self):
        record = self.store.begin("test", time.time() - 4000)
        self.store.line(record, time.time() - 4000, "예산을 이렇게 나누고 다음 주에 다시 모여서 정하기로 했으니까 그때까지 각자 준비해 주시고 자료는 미리 돌려 주시기 바랍니다 감사합니다")
        self.store.end(record)

        async def script(ws, session):
            await until(lambda: self.store.record(record)["summary"])

        self.room(script, on=False)
        self.assertEqual(self.store.record(record)["title"], "예산 회의")


class LogTest(Room):
    """What he can read afterwards to see whether the mode works: every step of it, and not one word that was said."""

    def logged(self, script, **more):
        with self.assertLogs("velody.support", "INFO") as logs:
            self.said = logs.output
            self.room(script, **more)
        return "\n".join(logs.output)

    def test_every_step_is_in_the_log_and_no_word_that_was_said(self):
        self.model.cues = [cue(term="노바엣지", situation="meeting", sure=0.8), cue(term="노바엣지"), OSError("away")]

        async def script(ws, session):
            await session.support.touched("on", "")
            for count in (1, 2, 3):
                await self.speak(ws, 1.2, quiet=1.0)
                await until(lambda: len(self.model.asked) == count)
            await self.speak(ws, 1.2, quiet=1.0)
            await session.support.touched("off", "")
            await until(lambda: not session.support.record and any("summary of record" in line for line in self.said), 20)

        log = self.logged(script, on=False, heard=["노바엣지 제안서를 다시 검토해 보도록 합시다 예산은 삼백만 원입니다", "노바엣지 담당은 김 대리가 맡기로 합시다",
                                                    "그러면 다음 주 금요일까지 정리해서 다시 모이는 것으로 합시다", "뚝 뚝 뚝"])
        for step in ("touched on", "conversation support on", "sound from the microphone arrives", "of sound understood in", "line written (said,",
                     "looked at 1 new line(s)", ": card of kind term (situation meeting 0.80)", " card term ", "card of kind term held back: it was explained a short while ago",
                     "nobody could look", "not written down (a phrase the recogniser makes up)", "touched off", "conversation support off after",
                     "3 lines written, 1 not written down, 3 looks (1 failed), 1 cards", "summary of record"):
            self.assertIn(step, log)
        for word in ("노바엣지", "예산", "김 대리", "금요일", "뚝"):
            self.assertNotIn(word, log)

    def test_a_kind_the_model_makes_up_is_not_written_into_the_log(self):
        self.model.cues = [cue(kind="김 대리", term="김 대리"), cue(kind="김 대리", term="김 대리")]

        async def script(ws, session):
            await session.support.heard("담당은 그분이 맡아서 다음 주까지 정리하기로 합시다", time.time())
            await until(lambda: len(self.model.asked) == 1)
            await settled(0.2)
            await session.support.heard("이게 뭐야?", time.time())
            await until(lambda: self.screen.cards)

        log = self.logged(script)
        self.assertIn("looked at 1 new line(s) in", log)
        self.assertIn("card of kind unknown held back", log)
        self.assertNotIn("김 대리", log)
        self.assertEqual(self.screen.kinds(), ["answer"])

    def test_a_look_that_ends_after_the_mode_is_off_is_still_told(self):
        go = asyncio.Event()

        class Slow(Model):
            async def __call__(model, *asked):
                answer = await super().__call__(*asked)
                await go.wait()
                return answer

        self.model = Slow(cue())

        async def script(ws, session):
            await session.support.heard("래그를 쓰면 검색이 먼저 돌아야 하니까 느립니다", time.time())
            await until(lambda: self.model.asked)
            await session.support.touched("off", "")
            go.set()
            await settled(0.3)

        log = self.logged(script)
        self.assertIn("1 looks (0 failed), 0 cards", log)
        self.assertIn("looked at 1 new line(s)", log)
        self.assertIn("nothing comes of it, the mode is off", log)
        self.assertEqual(self.screen.cards, [])

    def test_a_look_that_fails_before_the_model_is_asked_counts_as_a_look(self):
        async def script(ws, session):
            session.support._view = mock.Mock(side_effect=OSError("view down"))
            await session.support.heard("래그를 쓰면 검색이 먼저 돌아야 하니까 느립니다", time.time())
            await until(lambda: session.support._view.called)
            await settled(0.2)
            await session.support.touched("off", "")
            await settled(0.3)

        self.assertIn("1 looks (1 failed)", self.logged(script))

    def test_a_mode_that_stays_on_is_told_when_the_phone_leaves_and_comes_back(self):
        async def script(ws, session):
            await self.speak(ws, 1.2, quiet=1.0)
            await until(lambda: self.store.records("test"))

        self.assertIn("conversation support still on, the phone has gone after", self.logged(script, heard=["첫 번째 이야기입니다"]))
        self.assertIn("conversation support goes on (it was on before)", self.logged(script, heard=["두 번째 이야기입니다"], on=False))


class DayTest(Room):
    """His day: what was said from one midnight to the next, however many records it fell into, written as one account that he can read later."""

    SINCE = 1_790_000_000.0  # a midnight where the phone is, long ago: nothing of it is picked up by itself

    def said(self, hours, *lines, device="test", kind="said"):
        at = self.SINCE + hours * 3600
        record = self.store.begin(device, at)
        for n, line in enumerate(lines):
            self.store.line(record, at + n, line, kind)
        self.store.end(record)  # it is long over: nothing of it is still being picked up
        return record

    def of_the_day(self, day=None):
        return self.store.day("test", self.SINCE if day is None else day)

    def asked_for(self, times=1):
        async def script(ws, session):
            for _ in range(times):
                await session.support.touched("day", str(int(self.SINCE)))

        self.room(script, on=False)
        return [user for role, _, user in self.model.asked if role == "notes"]

    def test_it_is_written_from_the_minutes_of_its_records_and_the_words_of_those_that_have_none(self):
        meeting = self.said(9, "제안서는 팀장님이 다음 주까지 다시 쓰기로 했고 예산은 그대로 가기로 했습니다")
        self.store.summarise(meeting, "제안 회의", {"title": "제안 회의", "overview": "제안서를 다시 쓰기로 했습니다.", "points": ["예산은 그대로입니다."], "details": [], "next": ["팀장: 제안서"]},
                             self.store.lines(meeting)[-1]["id"])
        self.said(12, "점심은 국수로 하고 오후에는 도서관에 들러서 빌린 책을 돌려주고 새 책도 몇 권 빌려 오겠습니다")
        self.said(13, "후렴만 되풀이되는 노래 가사입니다", kind="song")
        self.said(25, "다음 날의 이야기입니다")
        self.said(10, "남의 폰에서 들은 이야기입니다", device="other")

        (user,) = self.asked_for()
        for part in ("제안서를 다시 쓰기로 했습니다.", "예산은 그대로입니다.", "팀장: 제안서", "점심은 국수로 하고"):
            self.assertIn(part, user)
        for part in ("다시 쓰기로 했고", "후렴만", "다음 날", "남의 폰"):  # the words that the minutes stand for, songs, another day, another phone
            self.assertNotIn(part, user)
        self.assertLess(user.index("제안서를"), user.index("점심은"))
        day = self.of_the_day()
        self.assertEqual((day["summary"]["overview"], day["stale"]), ("예산을 정했습니다.", False))

    def test_it_is_written_once_and_again_only_when_more_has_been_said(self):
        record = self.said(9, "오늘은 아침부터 병원에 들러서 검사를 받고 결과는 다음 주 화요일에 다시 와서 듣기로 했습니다 그리고 약국에도 갔습니다")
        self.assertEqual(len(self.asked_for(times=2)), 1)
        self.assertEqual(len(self.asked_for()), 1)
        self.store.line(record, self.SINCE + 40000, "저녁에는 가족과 밥을 먹었습니다")
        self.assertTrue(self.of_the_day()["stale"])
        self.assertIn("저녁에는 가족과", self.asked_for()[-1])
        self.assertFalse(self.of_the_day()["stale"])

    def test_of_a_day_on_which_hardly_anything_was_said_nothing_is_made_up(self):
        self.said(9, "안녕하세요")
        self.assertEqual(self.asked_for(), [])
        day = self.of_the_day()
        self.assertEqual((day["summary"], day["stale"], day["worth"], len(day["records"])), (None, False, False, 1))

    def test_when_nobody_can_write_it_the_words_stay_and_it_can_be_asked_again(self):
        self.said(9, "오늘은 아침부터 병원에 들러서 검사를 받고 결과는 다음 주 화요일에 다시 와서 듣기로 했습니다 그리고 약국에도 갔습니다")
        written, self.model.notes = self.model.notes, {"nothing": "here"}
        self.asked_for()
        self.assertEqual((self.of_the_day()["summary"], self.of_the_day()["stale"]), (None, True))
        self.model.notes = written
        self.asked_for()
        self.assertEqual(self.of_the_day()["summary"]["title"], "예산 회의")


class StoreTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "s.db"
        self.store = Store(self.path)

    def test_only_he_can_read_it(self):
        self.assertEqual(self.path.stat().st_mode & 0o777, 0o600)

    def test_search_takes_every_word_as_it_is(self):
        one, two = self.store.begin("a", 1.0), self.store.begin("a", 2.0)
        self.store.line(one, 1.0, "할인율은 100% 입니다")
        self.store.line(two, 2.0, "할인은 1000원입니다")
        self.store.begin("a", 3.0)  # nobody has said anything in it
        self.assertEqual([r["id"] for r in self.store.records("a")], [two, one])
        self.assertEqual([r["id"] for r in self.store.records("a", "할인 100%")], [one])
        self.assertEqual(self.store.records("b"), [])

    def test_forgotten_is_gone(self):
        record = self.store.begin("a", 1.0)
        self.store.line(record, 1.0, "비밀입니다")
        self.store.card(record, {"id": "c", "kind": "term", "title": "비밀"})
        self.assertTrue(self.store.forget(record))
        self.assertIsNone(self.store.record(record))
        self.assertEqual(self.store.newer_lines(0), [])
        self.assertFalse(self.store.forget(record))

    def test_what_is_forgotten_is_gone_from_the_account_of_its_day(self):
        notes = {"title": "하루", "overview": "비밀을 들었습니다.", "points": [], "details": [], "next": []}
        secret, plain, later = self.store.begin("a", 1000.0), self.store.begin("a", 2000.0), self.store.begin("a", 90000.0)
        for record in (secret, plain, later):
            self.store.line(record, 1000.0, "비밀 이야기를 길게 나누었습니다")
        self.assertTrue(self.store.keep_day("a", 0.0, 2, notes, [secret, plain]))
        self.assertTrue(self.store.keep_day("a", 86400.0, 3, notes, [later]))
        self.store.forget(secret)
        self.assertIsNone(self.store.day("a", 0.0)["summary"])
        self.assertIsNotNone(self.store.day("a", 86400.0)["summary"])
        # written while he was forgetting one of its records: it is not kept
        self.assertFalse(self.store.keep_day("a", 0.0, 2, notes, [secret, plain]))
        self.assertIsNone(self.store.day("a", 0.0)["summary"])

    def test_older_records_are_reached_from_the_last_one_shown(self):
        ids = []
        for n in range(5):
            ids.append(self.store.begin("a", 100.0 * n))
            self.store.line(ids[-1], 100.0 * n, "이야기")
        first = self.store.records("a", limit=2)
        self.assertEqual([r["id"] for r in first], [ids[4], ids[3]])
        self.assertEqual([r["id"] for r in self.store.records("a", limit=2, before=first[-1]["last"])], [ids[2], ids[1]])

    def test_what_he_did_with_a_card_is_not_overwritten_by_its_end(self):
        self.store.card("r", {"id": "c", "at": 5.0, "kind": "term", "title": "x"})
        self.store.outcome("c", "kept")
        self.store.outcome("c", "read")
        self.assertEqual(self.store.outcomes(0), {"term": {"kept": 1}})


class ScriptureTest(unittest.TestCase):
    def test_a_hymn_number_alone_counts_only_in_worship(self):
        self.assertEqual(scripture.hymn("찬송가 310장 부르시겠습니다"), 310)
        self.assertEqual(scripture.hymn("310장 다 같이 부르시겠습니다", worship=True), 310)
        self.assertIsNone(scripture.hymn("310장 다 같이 부르시겠습니다"))

    def test_passages_as_they_are_spoken(self):
        for text, name in (("요한복음 3장 16절 말씀입니다", "요한복음 3장 16절"), ("시편 23편을 읽겠습니다", "시편 23편"), ("로마서 팔장 이십팔절", "로마서 8장 28절")):
            self.assertEqual([p.name for p in scripture.passages(text)], [name], text)
        for text in ("삼 장짜리 보고서", "마가린 3장", "이번 장은 넘어갑시다"):
            self.assertEqual(scripture.passages(text), [], text)


class GrowthTest(unittest.TestCase):
    LOG = ["2026-12-25 10:00:01 velody.actions ERROR 김 대리 메일 failed", "Traceback (most recent call last):", '  File "/home/x/yhzion/velody-android/backend/actions.py", line 12, in find', "    work()",
           '  File "/usr/lib/python3.14/json/decoder.py", line 3, in decode', "json.decoder.JSONDecodeError: 김 대리에게 보낼 말: line 1", "INFO fine"]

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.repairs = growth.Repairs(Path(folder.name) / "growth.json")

    def test_a_mistake_is_named_by_its_place_and_never_by_words_that_may_be_his(self):
        self.assertEqual(growth.errors("velody-gateway", self.LOG * 3), Counter({"velody-gateway: JSONDecodeError in backend/actions.py, find": 3}))

    def test_an_error_counts_whatever_it_is_called(self):
        place = ["Traceback (most recent call last):", '  File "/home/x/yhzion/velody-android/backend/music.py", line 12, in ask', "    work()"]
        for said in ("music.SignInRequired: 김 대리의 노래", "websockets.exceptions.InvalidUpgrade: 김 대리", "KeyboardInterrupt", "app.Gone"):
            name = said.partition(":")[0].rpartition(".")[2]
            self.assertEqual(growth.errors("s", [*place, said]), Counter({f"s: {name} in backend/music.py, ask": 1}))

    def test_what_happens_in_code_of_others_is_not_hers_to_repair(self):
        self.assertEqual(growth.errors("s", ["Traceback (most recent call last):", '  File "/usr/lib/python3.14/x.py", line 3, in y', "EOFError: z"]), Counter())

    def test_it_is_laid_ready_once_and_asked_once_a_day(self):
        for day in range(3):
            growth.look(self.repairs, ("velody-gateway",), lambda service: self.LOG * 4, 1e9 + day * 86400)
        self.repairs.propose("another", "?", "!", 1e9)
        first = self.repairs.next(1e9)
        self.assertIn("JSONDecodeError in backend/actions.py, find", first["order"])
        self.assertIsNone(self.repairs.next(1e9 + 3600))
        self.assertEqual(self.repairs.decided(first["key"]), first)
        self.assertIsNone(self.repairs.decided(first["key"]), "a button that is pressed twice does it once")
        self.assertEqual(self.repairs.next(1e9 + 86400)["order"], "!")

    def test_he_is_asked_by_a_card_in_a_quiet_moment_and_only_his_button_starts_it(self):
        import actions

        started, cards = [], []

        class Loop(actions.Actions):
            def __init__(this, repairs):  # as much of it as this needs
                this.repairs, this.devloop, this.phones, this.tasks = repairs, object(), {}, []
                this.stage = mock.Mock(card=lambda device, card: cards.append(card))

            async def _start_dev(this, session, order):
                started.append(order)

            def spawn(this, work):
                this.tasks.append(asyncio.ensure_future(work))

        async def flow(press):
            a = Loop(self.repairs)
            phone = a.phones["p"] = mock.Mock(device="p", closed=False, mode="idle", silent=False, busy=lambda: talks[0])
            talks, looks = [True], []
            with mock.patch.object(actions, "datetime", mock.Mock(now=lambda: looks.append(1) or mock.Mock(hour=10))):
                asking = asyncio.ensure_future(a.offer_repairs(0.01))
                await until(lambda: len(looks) > 1)  # it looks again: whatever its first look would lay is laid by now
                self.assertEqual(cards, [], "not while he talks")
                talks[0] = False
                await until(lambda: cards)
                asking.cancel()
            button = next(b for b in cards[0]["buttons"] if b["do"] == press)
            for _ in range(2):
                a.on_support(phone.device, {"type": "support", **button})
            await asyncio.gather(*a.tasks)

        for press, orders in (("leave", []), ("repair", ["repair it"])):
            cards.clear()
            self.repairs.path.unlink(missing_ok=True)
            self.repairs.propose("x", "?", "repair it")
            asyncio.run(flow(press))
            self.assertEqual(started, orders)

    def test_rare_mistakes_are_left_alone(self):
        self.assertEqual(growth.look(self.repairs, ("velody-gateway",), lambda service: self.LOG * 2, 1e9), [])


if __name__ == "__main__":
    unittest.main()
