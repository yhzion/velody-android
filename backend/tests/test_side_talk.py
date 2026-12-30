"""In an open conversation Velody answers what is said to her, and stays out of what is said to somebody else."""

import asyncio
import json
import sys
import unittest
import urllib.error
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import handover
import model_choice
import phrases
import side_talk
import voice_gateway
from audio import SAMPLE_RATE
from side_talk import SideTalk
from test_actions import ActionsCase, FakeAgent, fact, run
from test_voice_gateway import GatewayCase, tone
from waits import settled


class Notebook:
    """The memory: what was written down, as (role, text)."""

    def __init__(self):
        self.turns, self.distilled = [], 0

    def record(self, role, text, session, source="voice"):
        self.turns.append((role, text))

    def distill(self):
        self.distilled += 1

    apply_corrections = staticmethod(lambda text: text)
    recent_transcript = staticmethod(lambda n: "")
    card_context = staticmethod(lambda *a, **k: "")


class Talk(GatewayCase):
    """``self.talk`` says sentences into an open conversation; the router and the ear answer as told."""

    router_s = 0.6
    reason = "phone"  # how it was opened: without the orb

    def talk(self, *said, ear=None, spell=True, before=None):
        """``said``: (words, what the router makes of them). ``spell``: somebody beside him has been spoken to lately.
        Returns for each sentence: whether her voice was heard, how long after the words were recognised, the captions, how soon the first of them came."""
        out, holder = [], {}
        self.notebook, self.requests = Notebook(), []
        verdicts = dict(said)

        async def on_user_text(session, text):
            await asyncio.sleep(self.router_s)
            self.requests.append((text, [line for _, line in session.transcript[:-1]]))
            if session.side.judged(text, verdicts[text]):  # she answers what is hers
                await session.report("네.")

        async def script(ws):
            deps = holder["deps"]
            deps.memory, deps.for_her = self.notebook, ear
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": self.reason}))
            await self.listen(ws, 0.8)
            self.session = session = next(iter(holder["gw"].sessions.values()))
            session.aecho = True
            if self.reason == "phone":
                session.side.for_her_at = -1e9  # it was opened a while ago
            if spell:
                session.side.aside_at = session.deps.clock()
            if before:
                before(session)
            sent, sounds = session.send_json, []
            captions, shown = [], []

            async def send_json(payload):
                message = json.loads(payload)
                if message["type"] == "user_text":
                    captions.append(message["text"])
                    shown.append(session.deps.clock())
                await sent(payload)

            async def send_audio(pcm):
                if np.abs(np.frombuffer(pcm, "<i2")).max() > 0:
                    sounds.append(session.deps.clock())

            session.send_json, session.send_audio = send_json, send_audio
            for words, _ in said:
                sounds.clear(), captions.clear(), shown.clear()
                heard = []
                with mock.patch.object(session.side, "hears", side_effect=lambda text, began, real=session.side.hears: (heard.append(session.deps.clock()), real(text, began))):
                    await self.speak(ws, 0.8, 0.2, quiet=2.0 + self.router_s)
                    await self.listen(ws, 1.4)
                self.assertTrue(heard, words)
                out.append(SimpleNamespace(sounds=len(sounds), after=sounds[0] - heard[0] if sounds else None, first=[at - sounds[0] for at in sounds], captions=list(captions),
                                           shown=shown[0] - heard[0] if shown else None))

        self.run_session([words for words, _ in said], script, synthesize=lambda text: asyncio.sleep(0, tone(8 * voice_gateway.FRAME_SECONDS, 0.1)), on_user_text=on_user_text, holder=holder)
        return out

    @staticmethod
    def ear(*for_her):
        async def listen(text, turns, music):
            await asyncio.sleep(0.05)
            return text in for_her

        return listen


class SideTalkTest(Talk, unittest.TestCase):
    __test__ = True

    def test_side_talk_is_met_with_silence_and_leaves_nothing_behind(self):
        with mock.patch.object(side_talk, "FOLLOW_S", 0.5):  # what comes right after her answer would count as a follow-up
            aside, order, more = self.talk(("그건 형이 먼저 먹었잖아", "none"), ("신나는 노래 틀어줘", "music"), ("양말은 어디 뒀어", "none"), ear=self.ear())
        self.assertEqual((aside.sounds, more.sounds), (0, 0))
        self.assertGreater(order.sounds, 0, "an order needs no name")
        self.assertEqual((aside.captions, order.captions), ([], ["신나는 노래 틀어줘"]))
        self.assertEqual(self.notebook.turns[:1], [("user", "신나는 노래 틀어줘")])
        self.assertNotIn(("user", "양말은 어디 뒀어"), self.notebook.turns)
        self.assertNotIn(("user", "그건 형이 먼저 먹었잖아"), self.session.transcript)
        self.assertEqual(self.requests[1][1], [], "the next request is read without it")

    def test_an_order_in_the_middle_of_side_talk_is_taken_for_hers_before_the_router_has_read_it(self):
        self.router_s = 1.5
        (order,) = self.talk(("신나는 노래 틀어줘", "music"), ear=self.ear())
        self.assertLess(order.shown, 0.4)
        self.assertLess(order.after - self.router_s, 0.4, "nothing but the router is waited for")

    def test_what_the_ear_takes_for_hers_is_shown_at_once(self):
        self.router_s = 1.5
        (chat,) = self.talk(("오늘 좀 피곤하네", "chat"), ear=self.ear("오늘 좀 피곤하네"))
        self.assertLess(chat.shown, 0.5)
        self.assertLess(chat.after - self.router_s, 0.5, "nothing but the router is waited for")
        self.assertEqual(self.notebook.turns[0], ("user", "오늘 좀 피곤하네"))

    def test_what_only_the_router_takes_for_hers_is_answered_late_but_whole(self):
        (chat,) = self.talk(("자장가 하나 골라 볼까", "music"), ear=self.ear())
        self.assertGreater(chat.after, 0.6)
        self.assertGreaterEqual(chat.sounds, 8, "all of her clip is heard")
        self.assertLessEqual(sum(at < 0.1 for at in chat.first), 3, "the phone would drop the beginning of a burst")
        self.assertEqual(chat.captions, ["자장가 하나 골라 볼까"])

    def test_a_question_about_the_world_is_his_even_when_the_ear_takes_it_for_kitchen_talk(self):
        for kind in ("research", "recall", "unable"):
            (asked,) = self.talk(("대파 값이 왜 이렇게 올랐어", kind), ear=self.ear())
            self.assertGreater(asked.sounds, 0, kind)
            self.assertEqual(self.notebook.turns[:1], [("user", "대파 값이 왜 이렇게 올랐어")], kind)

    def test_a_remark_is_hers_only_when_something_besides_the_router_says_so(self):
        async def away(text, turns, music):
            raise OSError("no line")

        for ear, hers in ((self.ear(), False), (away, True), (self.ear("양말은 어디 뒀어"), True)):
            (words,) = self.talk(("양말은 어디 뒀어", "chat"), ear=ear)
            self.assertEqual((words.sounds > 0, bool(words.captions), ("user", "양말은 어디 뒀어") in self.notebook.turns), (hers,) * 3)

    def test_her_name_counts_whatever_the_models_say(self):
        (call,) = self.talk(("벨로디 그거 말이야", "none"), ear=self.ear())
        self.assertGreater(call.sounds, 0)
        self.assertEqual(self.notebook.turns[0], ("user", "벨로디 그거 말이야"))

    def test_an_ear_that_does_not_answer_changes_nothing_unless_they_are_talking_among_themselves(self):
        async def away(text, turns, music):
            raise OSError("no line")

        for spell, captions in ((False, ["그건 형이 먼저 먹었잖아", ""]), (True, [])):  # taken for hers until the router has read it, or not
            (aside,) = self.talk(("그건 형이 먼저 먹었잖아", "none"), ear=away, spell=spell)
            self.assertEqual((aside.sounds, aside.captions), (0, captions), spell)
            self.assertEqual([turn for turn in self.notebook.turns if turn[0] == "user"], [], "remembered it is in neither case")

    def test_nothing_is_heard_of_her_until_a_slow_ear_has_told_and_then_all_of_it(self):
        """The stand-in of the ear takes 0.8 s."""
        for hers in (False, True):

            async def ear(text, turns, music):
                await asyncio.sleep(1.2)
                return hers

            self.router_s = 1.5
            (follow,) = self.talk(("양말은 어디 뒀어", "chat"), ear=ear, spell=False, before=lambda session: setattr(session, "assistant_last_voice", session.deps.clock()))
            self.assertEqual(follow.sounds, 8 * hers)

    def test_a_follow_up_to_her_answer_is_shown_at_once_and_taken_back_when_it_was_none(self):
        follow, aside = self.talk(
            ("양말은 어디 뒀어", "none"),
            ("그건 형이 먼저 먹었잖아", "none"),
            ear=self.ear("양말은 어디 뒀어"),
            spell=False,
            before=lambda session: setattr(session, "assistant_last_voice", session.deps.clock()),
        )
        self.assertEqual((follow.sounds, follow.captions), (0, ["양말은 어디 뒀어", ""]), "the caption is taken down")
        self.assertEqual((aside.sounds, aside.captions), (0, []), "from then on she stays out of it")
        self.assertEqual([turn for turn in self.notebook.turns if turn[0] == "user"], [])
        self.assertEqual(self.session.transcript, [], "nor is it part of the conversation")

    def test_words_after_the_orb_are_hers(self):
        self.reason = "orb_long_press"
        (pressed,) = self.talk(("그건 형이 먼저 먹었잖아", "none"), ear=self.ear(), spell=False)
        self.assertGreater(pressed.sounds, 0)

    def test_side_talk_is_not_distilled(self):
        with mock.patch.object(voice_gateway, "DISTILL_EVERY", 1):
            self.talk(("그건 형이 먼저 먹었잖아", "none"), ear=self.ear())
            self.assertEqual(self.notebook.distilled, 0)
            self.talk(("신나는 노래 틀어줘", "music"), ear=self.ear())
            self.assertEqual(self.notebook.distilled, 1)


class TapTest(GatewayCase, unittest.TestCase):
    """He taps and asks for one thing; there are people around him."""

    __test__ = True

    def tap(self, *said, ear=(), every=1.2, lasts=0.8, synthesize=None, start=None, glued=False, recognising=0.0, hears=None, looks=False):
        """Says the first of ``said`` after a tap and waits for the answer; the others follow it, ``every`` seconds from the beginning of one to that of the next.
        ``ear``: what it takes for hers, None when it does not answer, or the ear itself. ``hears``: what is recognised in so many seconds, before or after her answer.
        ``looks``: he is listened to while he speaks. Returns what the router was given, and when the tap was over after the end of her answer."""
        holder, read = {}, []

        async def on_user_text(session, text):
            read.append(text)
            if text == said[0] or glued and text.startswith(said[0]):
                await handover.sentence_over()
                await (start(session) if start else session.report("내일은 오후에 비가 와요."))
                holder["answered"] = session.deps.clock()
            elif await session.side.reads(text, "chat"):
                await session.report("모레는 맑아요.")

        async def listens(text, turns, music):
            await asyncio.sleep(0.05)
            if ear is None:
                raise OSError("no line")
            return text in ear

        async def script(ws):
            holder["deps"].for_her = ear if callable(ear) else listens
            holder["deps"].is_check = (lambda text: False) if looks else None
            recognise = holder["deps"].transcribe

            async def transcribe(wav):
                await asyncio.sleep(recognising)
                return hears(len(wav) / 2 / SAMPLE_RATE, "answered" in holder) if hears else await recognise(wav)

            holder["deps"].transcribe = transcribe
            await ws.send(json.dumps({"type": "hello", "device": "test", "mode": "idle", "wake": False, "aecho": True}))
            await ws.send(json.dumps({"type": "set_mode", "mode": "tap", "reason": "orb_tap"}))
            await self.listen(ws, 0.5)
            self.session = session = next(iter(holder["gw"].sessions.values()))
            self.began = session.deps.clock()
            await self.speak(ws, 0.8, 0.2, quiet=0.5 if glued else 0.0)
            while not glued and (start is None and "answered" not in holder or start and not session.clip_playing):
                await self.listen(ws, 0.2)
            for _ in said[1:]:
                await self.speak(ws, lasts, 0.2, quiet=every - lasts)
            await self.listen(ws, 5.0)

        async def sound(text):
            return np.full(int(SAMPLE_RATE * 0.4), 0.1, np.float32)

        modes, real = [], voice_gateway.PhoneSession.set_mode

        async def set_mode(session, mode, reason, report=None):
            modes.append((mode, reason, session.deps.clock()))
            await real(session, mode, reason, report)

        with mock.patch.object(voice_gateway.PhoneSession, "set_mode", set_mode):
            self.run_session(list(said), script, synthesize=synthesize or sound, on_user_text=on_user_text, holder=holder)
        ends = [at for mode, reason, at in modes if (mode, reason) == ("idle", "turn_end")]
        return read, ends[0] - holder["answered"] if ends else None

    def test_talk_among_people_starts_nothing_and_does_not_keep_the_tap_open(self):
        room = ("양말은 어디 뒀어", "그건 형이 먼저 먹었잖아", "이모네는 몇 시에 온대", "거기 놔둬 이따 치울게", "저기 비행기 간다", "숙제는 다 했니", "이쪽으로 접어야지", "과자 하나만 더")
        read, over = self.tap("내일 비 와?", *room)
        self.assertEqual(read, ["내일 비 와?"], "the mind reads his request and nothing else")
        self.assertIsNotNone(over)
        self.assertLess(over, 5.0)

    def test_what_he_adds_to_her_answer_is_answered(self):
        read, _ = self.tap("내일 비 와?", "그럼 모레는", ear=("그럼 모레는",), every=2.0)
        self.assertEqual(read, ["내일 비 와?", "그럼 모레는"])
        self.assertIn(("assistant", "모레는 맑아요."), self.session.transcript)

    def test_a_follow_up_is_heard_when_the_ear_is_away_until_somebody_else_has_spoken(self):
        read, over = self.tap("내일 비 와?", "그럼 모레는", ear=None, every=2.0)
        self.assertEqual(read, ["내일 비 와?", "그럼 모레는"])

    def test_a_sentence_that_begins_in_time_is_heard_to_its_end(self):
        read, _ = self.tap("내일 비 와?", "그럼 모레 아침에는 우산을 챙겨서 나가는 게 좋을까", ear=("그럼 모레 아침에는 우산을 챙겨서 나가는 게 좋을까",), every=4.5, lasts=3.4)
        self.assertEqual(len(read), 2)

    def test_the_tap_is_not_over_while_his_words_are_being_recognised(self):
        read, _ = self.tap("내일 비 와?", "그럼 모레는 어떨까", ear=("그럼 모레는 어떨까",), every=2.0, lasts=1.4, recognising=1.2)
        self.assertEqual(len(read), 2)

    def test_the_answer_is_not_cut_by_the_request_it_answers(self):
        """She begins before his sentence is over for certain, and when it is, that is no new word of his."""

        async def sound(text):
            return np.full(int(SAMPLE_RATE * 2.0), 0.1, np.float32)

        read, _ = self.tap("내일 비 와?", "양말은 거기 뒀잖아", "모레 날씨도 알려 줘", every=2.3, synthesize=sound)
        self.assertEqual(read, ["내일 비 와?", "모레 날씨도 알려 줘"])
        self.assertEqual(self.session.said, "모레는 맑아요.")

    def test_the_ear_may_refuse_the_beginning_of_what_he_says(self):
        whole = "그럼 모레 저녁에 한강에 나가면 많이 추울 것 같은데"
        for last in (True, None):  # it takes the whole for hers, or gives no answer to that

            async def ear(text, turns, music):
                if text == whole and last is None:
                    raise OSError("no line")
                return text == whole

            read, _ = self.tap(
                "내일 비 와?", whole, every=5.0, lasts=4.0, looks=True, ear=ear, hears=lambda seconds, answered: ("그럼 모레" if seconds < 3.0 else whole) if answered else "내일 비 와?"
            )
            self.assertEqual(read, ["내일 비 와?", whole], last)

    def test_what_he_begins_just_before_the_end_is_heard(self):
        side = SideTalk(SimpleNamespace(mode="tap", deps=SimpleNamespace(clock=lambda: 100.0), vad=SimpleNamespace(begins=True, active=False), boss_goes_on=lambda: True, utterance_began=90.0))
        self.assertTrue(side.holds(99.9), "his first sound")
        side.session.vad.active, side.session.utterance_began = True, 99.95
        self.assertTrue(side.holds(99.8), "the detector opens a little later")
        self.assertFalse(side.holds(99.0), "it began when the tap was over")

    def test_talk_that_is_glued_to_his_request_is_not_as_certain_as_that(self):
        now = [100.0]
        side = SideTalk(
            SimpleNamespace(
                id="s",
                mode="tap",
                music_playing=False,
                transcript=[],
                assistant_last_voice=-1e9,
                said="",
                said_at=-1e9,
                question=None,
                question_waits=lambda: False,
                has_guests=lambda: False,
                turn=SimpleNamespace(user_voice=lambda at: None),
                deps=SimpleNamespace(clock=lambda: now[0], for_her=None, match_stop=lambda text: False),
            )
        )
        side.begins("orb_tap")
        side.pressed_at = -1e9
        for now[0], text, began in ((102.0, "내일 비 와?", 101.0), (105.0, "내일 비 와? 저기 새 간다", 101.0), (106.5, "저기 새 간다 그건 형이 먹었잖아", 102.4)):
            side.hears(text, began)
        self.assertFalse(side.speaking.sure)

    def test_her_words_go_on_through_talk_that_is_not_for_her(self):
        """2026-12-24, 19:42:23: a word in the room, and a sentence of the lesson began anew."""
        begun = []

        async def sound(text):
            return np.full(int(SAMPLE_RATE * 3.0), 0.1, np.float32)

        async def lesson(session):
            session.on_clip = lambda piece, audio, wait: begun.append(piece)
            self.told = await session.report("먼저 왼발을 앞으로 내딛어요.", again=True)
            session.on_clip = None

        self.tap("춤 가르쳐 줘", "그건 형이 먼저 먹었잖아", synthesize=sound, start=lesson)
        self.assertEqual(begun, ["먼저 왼발을 앞으로 내딛어요."], "the sentence has begun once")
        self.assertEqual(self.session.said, "먼저 왼발을 앞으로 내딛어요.")

    def test_a_yes_to_somebody_else_does_not_cut_a_lesson(self):
        begun = []

        async def sound(text):
            return np.full(int(SAMPLE_RATE * 3.0), 0.1, np.float32)

        async def lesson(session):
            session.on_clip = lambda piece, audio, wait: begun.append(piece)
            await session.report("먼저 왼발을 앞으로 내딛어요.", again=True)
            session.on_clip, self.told = None, session.said

        self.tap("춤 가르쳐 줘", "응", synthesize=sound, start=lesson)
        self.assertEqual((begun, self.told), (["먼저 왼발을 앞으로 내딛어요."], "먼저 왼발을 앞으로 내딛어요."))

    def test_a_word_for_her_stops_the_lesson(self):
        async def sound(text):
            return np.full(int(SAMPLE_RATE * 4.0), 0.1, np.float32)

        async def lesson(session):
            session.on_clip = lambda piece, audio, wait: None
            await session.report("먼저 왼발을 앞으로 내딛어요.", again=True)
            session.on_clip, self.told = None, session.said

        self.tap("춤 가르쳐 줘", "벨로디 잠깐만", synthesize=sound, start=lesson)
        self.assertEqual(self.told, "", "nothing of it was said to its end")

    def test_talk_that_begins_with_his_request_does_not_put_its_answer_off_for_ever(self):
        """Without a pause between them, all of it is one sentence that never ends."""
        room = ["내일 비 와?"]
        for more in ("양말은", "어디 뒀어", "그건 형이", "먹었잖아", "이모네는", "언제 온대", "숙제는", "다 했니", "저기 봐", "비행기다"):
            room.append(f"{room[-1]} {more}")
        spoken = []

        async def begins(session):
            spoken.append(session.deps.clock())
            session.on_clip = lambda piece, audio, wait: setattr(self, "begun", session.deps.clock())
            await session.report("내일은 오후에 비가 와요.")

        with mock.patch.object(voice_gateway, "GOES_ON_S", 1.5):
            _, over = self.tap(*room, start=begins, glued=True)
        self.assertEqual(len(spoken), 1)
        self.assertLess(spoken[0] - self.began, 4.0)
        self.assertLess(self.begun - self.began, 9.5, "they talked for thirteen seconds; without a look at their words she waits PATIENCE_S for a pause")


class EvidenceTest(unittest.TestCase):
    def test_what_counts_without_a_model(self):
        def evidence(text, *, mode="continuous", voice=-1e9, said="", waits=False, offered=False, aside=None, orb=None, music=False, spoken=-1e9, tapped=False):
            session = SimpleNamespace(
                mode=mode,
                deps=SimpleNamespace(clock=lambda: 100.0, match_stop=lambda t: "대화 끝" in t),
                said=said,
                said_at=voice,
                assistant_last_voice=voice,
                music_playing=music,
                has_guests=lambda: False,
                question=waits or None,
                question_waits=lambda: offered,
            )
            side = SideTalk(session)
            side.aside_at, side.for_her_at, side.tapped = aside, spoken, tapped
            if orb is not None:
                side.pressed_at = side.for_her_at = orb
            why, sure = side.evidence(text, 100.0)
            return bool(why), sure

        self.assertEqual(evidence("바지는"), (False, False))
        self.assertEqual(evidence("바지는", mode="tap", tapped=True), (True, True))
        self.assertEqual(evidence("바지는", mode="tap", voice=60.0), (False, False), "a tap is for one request")
        self.assertEqual(evidence("바지는", mode="tap", voice=95.0), (True, False), "he may go on with her answer")
        self.assertEqual(evidence("벨로디 바지는", mode="tap", voice=60.0), (True, True))
        self.assertEqual(evidence("응", mode="tap", voice=80.0, said="어느 쪽으로 할까요?"), (True, False))
        for words in ("다음", "정지", "잠깐만", "소리 줄여", "소리 좀 더 키워", "응"):
            self.assertEqual((evidence(words, mode="tap", voice=60.0), evidence(words, voice=60.0)), ((True, False), (False, False)), words)
        self.assertEqual(evidence("바지는", waits=True), (True, True))
        self.assertEqual(evidence("바지는", offered=True, voice=80.0), (True, False))
        self.assertEqual(evidence("바지는", offered=True, voice=80.0, spoken=90.0, aside=99.0), (False, False), "he has answered it, or turned away")
        self.assertEqual(evidence("바지는", offered=True, voice=60.0), (False, False), "she asked long ago")
        self.assertEqual(evidence("바지는", orb=95.0), (True, True))
        self.assertEqual(evidence("바지는", orb=70.0), (True, False), "he takes his time after opening the conversation")
        self.assertEqual(evidence("바지는", orb=70.0, aside=80.0), (False, False))
        self.assertEqual(evidence("바지는", orb=30.0), (False, False))
        self.assertEqual(evidence("이제 대화 끝"), (True, True))
        self.assertEqual(evidence("자장가 불러 줄 수 있니", aside=99.0), (True, False))
        self.assertEqual(evidence("바지는", voice=95.0), (True, False))
        self.assertEqual(evidence("바지는", voice=95.0, aside=99.0), (False, False), "her voice was before the side talk")
        self.assertEqual(evidence("바지는", voice=95.0, music=True), (False, False), "it may be the song")
        self.assertEqual(evidence("두 번째", voice=80.0, said="어느 쪽으로 할까요?"), (True, False))
        self.assertEqual(evidence("두 번째", voice=80.0, said="두 가지가 있어요."), (False, False))

    def test_all_he_begins_to_say_while_he_holds_the_screen_is_hers_and_unmuting_says_nothing_of_what_was_before(self):
        now = [100.0]
        session = SimpleNamespace(
            mode="tap",
            deps=SimpleNamespace(clock=lambda: now[0], match_stop=lambda text: False),
            said="",
            said_at=-1e9,
            assistant_last_voice=-1e9,
            music_playing=False,
            has_guests=lambda: False,
            question=None,
            question_waits=lambda: False,
        )
        side = SideTalk(session)
        side.begins("orb_hold")
        self.assertFalse(side.one_request)
        self.assertEqual([side.evidence("바지는", at)[1] for at in (99.0, 101.0, 100.0 + 3 * side_talk.OPENED_S)], [False, True, True])
        now[0], session.mode = 300.0, "continuous"
        side.begins("orb_unmute")
        self.assertEqual([side.evidence("바지는", at) for at in (99.0, 301.0)], [("", False), ("the orb was pressed", True)])
        self.assertTrue(side.evidence("바지는", 299.0)[1], "he was still holding the screen")


class EarTest(unittest.IsolatedAsyncioTestCase):
    async def test_the_ear_is_asked_again_only_when_there_are_more_words(self):
        asked, ended = [], []

        async def for_her(text, turns, music):
            asked.append(text)
            await asyncio.sleep(0.02)
            ended.append(text)
            return False

        side = SideTalk(
            SimpleNamespace(
                id="s",
                mode="continuous",
                music_playing=False,
                transcript=[],
                question=None,
                question_waits=lambda: False,
                said="",
                said_at=-1e9,
                assistant_last_voice=-1e9,
                invited_at=0.0,
                _spawn=asyncio.ensure_future,
                deps=SimpleNamespace(clock=lambda: 100.0, for_her=for_her, match_stop=lambda text: False),
            )
        )
        side.for_her_at = -1e9
        for text in ("저 배는", "저 배는 얼마야", "저 배는 얼마야?"):  # twice while he speaks, then the finished sentence
            side.hears(text, 99.0)
            await asyncio.sleep(0.01)
        await settled(0.03)
        self.assertEqual((asked, ended), (["저 배는", "저 배는 얼마야"], ["저 배는 얼마야"]))

    async def test_a_yes_for_the_first_word_does_not_speak_for_the_whole(self):
        """1.2.0: "고마워." was taken for thanks to her, and she cut into two people talking about the dishes."""
        whole = "고마워. 나는 설거지하고 좀 누워 있을게."

        async def for_her(text, turns, music):
            return text == "고마워."

        side = SideTalk(
            SimpleNamespace(
                id="s",
                mode="continuous",
                music_playing=False,
                transcript=[],
                question=None,
                question_waits=lambda: False,
                said="",
                said_at=-1e9,
                assistant_last_voice=-1e9,
                invited_at=0.0,
                has_guests=lambda: False,
                _spawn=asyncio.ensure_future,
                turn=SimpleNamespace(user_voice=lambda now: None),
                deps=SimpleNamespace(clock=lambda: 100.0, for_her=for_her, match_stop=lambda text: False),
            )
        )
        side.for_her_at = -1e9
        side.hears("고마워.", 99.0)
        await asyncio.sleep(0.01)
        self.assertTrue(side.turned_to_her(), "alone it may well be said to her")
        side.session.assistant_last_voice = 99.5  # she has begun to answer the first word, and that does not make the rest follow her
        self.assertEqual(side.session.invited_at, 100.0)
        side.hears(whole, 99.0)
        self.assertEqual(side.session.invited_at, float("-inf"), "the yes to the first word invites her no longer")
        side.handed_over(whole, ("user", whole), lambda: None, lambda: None, typed=False)
        self.assertFalse(await side.reads(whole, "chat"))

    async def test_a_no_that_comes_before_the_sentence_is_handed_over_still_holds_right_after_her_answer(self):
        """The ear answers in 0.1 s, while he is still being recognised: the moment she has just spoken in does not speak for the words again."""

        async def for_her(text, turns, music):
            return False

        side = SideTalk(
            SimpleNamespace(
                id="s",
                mode="continuous",
                music_playing=False,
                transcript=[],
                question=None,
                question_waits=lambda: False,
                said="",
                said_at=-1e9,
                assistant_last_voice=99.0,
                assistant_text="",
                invited_at=0.0,
                _spawn=asyncio.ensure_future,
                deps=SimpleNamespace(clock=lambda: 100.0, for_her=for_her, match_stop=lambda text: False),
            )
        )
        side.for_her_at = -1e9
        said = "어제 저녁에 먹은 김치찌개 진짜 맛있더라"
        side.hears(said, 100.0)
        await side.speaking.asked
        side.hears(said, 100.0)  # the recognition of the whole sentence, with the same words
        side.handed_over(said, ("user", said), lambda: None, lambda: None, False)
        self.assertFalse(side.judged(said, "chat"))


class StandInTest(unittest.IsolatedAsyncioTestCase):
    """The model of the ear is away: the next one is asked in the same two seconds."""

    async def test_the_next_model_hears_at_once_and_goes_first_until_the_other_has_rested(self):
        asked, now = [], [1000.0]

        def post(url, payload, headers, timeout):
            asked.append((payload["model"], round(timeout, 1)))
            if payload["model"] == model_choice.BUNKER:
                now[0] += 0.5
                raise urllib.error.HTTPError(url, 530, "HM", {}, None)
            return {"choices": [{"message": {"content": "1"}}]}

        with (
            mock.patch.object(model_choice, "PATH", Path("/nowhere/models.json")),
            mock.patch.object(model_choice, "_rests", {}),
            mock.patch.object(model_choice, "post", post),
            mock.patch.object(model_choice, "time", SimpleNamespace(monotonic=lambda: now[0])),
        ):
            stand_in = model_choice.pool("fast")[1]
            for _ in range(2):
                self.assertTrue(await side_talk.ask_ear("내일 우산 챙겨야 하나", [], False))
            now[0] += model_choice.REST_S + 1
            self.assertTrue(await side_talk.ask_ear("내일 우산 챙겨야 하나", [], False))
        self.assertEqual(asked, [(model_choice.BUNKER, 2.0), (stand_in, 1.5), (stand_in, 2.0), (model_choice.BUNKER, 2.0), (stand_in, 1.5)])

    async def test_a_piece_the_ear_was_slow_or_failed_on_does_not_speak_for_the_whole(self):
        """She was told no about "그럼 모레" when the whole sentence had long been recognised."""
        whole = "그럼 모레 저녁에 한강에 나가면 많이 추울 것 같은데"
        for fails, takes, comes in ((False, 0.8, 0.65), (False, 0.8, 0.75), (True, 0.05, 0.2)):
            asked = []

            async def for_her(text, turns, music):
                asked.append(text)
                await asyncio.sleep(takes / 4)
                if fails and text != whole:
                    raise OSError("no line")
                return text == whole

            for mode, voice in (("tap", 99.0), ("tap", 80.0), ("continuous", 99.0), ("continuous", 80.0)):  # right after her answer, or when nothing but the ear can tell
                asked.clear()
                side = SideTalk(
                    SimpleNamespace(
                        id="s",
                        mode=mode,
                        music_playing=False,
                        transcript=[],
                        question=None,
                        question_waits=lambda: False,
                        said="",
                        said_at=-1e9,
                        assistant_last_voice=voice,
                        assistant_text="",
                        invited_at=0.0,
                        has_guests=lambda: False,
                        _spawn=asyncio.ensure_future,
                        turn=SimpleNamespace(user_voice=lambda at: None),
                        deps=SimpleNamespace(clock=lambda: 100.0, for_her=for_her, match_stop=lambda text: False),
                    )
                )
                with mock.patch.object(side_talk, "EAR_S", 0.15):  # everything four times as fast
                    side.hears("그럼 모레", 99.5)
                    await asyncio.sleep(comes / 4)
                    side.hears(whole, 99.5)
                    words = side.handed_over(whole, ("user", whole), lambda: None, lambda: None, typed=False)
                    self.assertTrue(await side.lets_in(words))
                    self.assertTrue(await side.reads(whole, "chat"), (fails, comes, mode, voice))
                self.assertEqual((asked, words.heard, words.denied), (["그럼 모레", whole], True, False), (fails, comes, mode, voice))

    async def test_the_router_does_not_wait_for_a_slow_ear_and_its_no_still_counts(self):
        async def for_her(text, turns, music):
            await asyncio.sleep(0.15)
            return False

        side = SideTalk(
            SimpleNamespace(
                id="s",
                mode="tap",
                music_playing=False,
                transcript=[],
                question=None,
                question_waits=lambda: False,
                said="",
                said_at=-1e9,
                assistant_last_voice=99.0,
                assistant_text="",
                invited_at=0.0,
                has_guests=lambda: False,
                _spawn=asyncio.ensure_future,
                turn=SimpleNamespace(user_voice=lambda at: None),
                deps=SimpleNamespace(clock=lambda: 100.0, for_her=for_her, match_stop=lambda text: False),
            )
        )
        with mock.patch.object(side_talk, "EAR_S", 0.05):
            side.hears("바다코가 지금 바람아", 99.5)
            words = side.handed_over("바다코가 지금 바람아", ("user", "바다코가 지금 바람아"), lambda: None, lambda: None, typed=False)
            self.assertTrue(await side.lets_in(words))
            self.assertFalse(words.asked.done())
            self.assertEqual(side.session.invited_at, 0.0, "nor is she heard yet")
            self.assertFalse(await side.reads("바다코가 지금 바람아", "research"), "the router has read them sooner than the ear")


class SingingTest(unittest.IsolatedAsyncioTestCase):
    """When she holds the microphone out to him, what he sings is no request, and an order is one."""

    MOMENT = {"track_id": "bang", "from": 100.0, "till": 110.0, "words": "뱅 뱅 뱅", "lines": ["오늘 밤 다 같이 뱅 뱅 뱅"], "calls": ["다 같이!", "안 들려!"]}

    def side(self, at=105.0, *, singing=None, mode="continuous", moment=None, track="bang", question=None):
        side = SideTalk(
            SimpleNamespace(
                id="s", mode=mode, question=question, context={"sing": moment or self.MOMENT}, deps=SimpleNamespace(clock=lambda: 50.0, match_stop=lambda text: "대화 끝" in text, singing=singing)
            )
        )
        side.plays({"track_id": track, "position_ms": at * 1000, "playing": True})
        return side

    async def test_the_line_and_shouts_are_no_request(self):
        for text in ("뱅 뱅 뱅", "뱅뱅뱅!", "뱅 뱅 뱅 뱅 예", "예!", "와", "우와 예 예", "Yeah!", "오늘 밤 다 같이", "다 같이 와"):
            self.assertTrue(await self.side().sings(text, 50.0), text)
        self.assertTrue(side_talk.sung("당신이 장이랍니다", {**self.MOMENT, "words": "당신이 짱이랍니다", "lines": ["당신이 짱이랍니다"]}), "a syllable misheard")

    async def test_an_order_is_one_in_that_moment_too(self):
        async def deaf(text, moment):
            return False

        for text in ("노래 꺼", "꺼 줘", "뱅 뱅 뱅 노래 꺼", "그만", "멈춰", "벨로디 뱅 뱅 뱅", "대화 끝", "다음 곡", "다음 곡 틀어 줘", "소리 좀 줄여", "내일 비 와?"):
            for singing in (None, deaf):
                self.assertFalse(await self.side(singing=singing).sings(text, 50.0), text)

    async def test_what_the_rule_cannot_tell_a_model_does_and_without_an_answer_it_is_a_request(self):
        async def hears(text, moment):
            return "오 마이" in text

        async def away(text, moment):
            raise OSError("no line")

        self.assertTrue(await self.side(singing=hears).sings("오 마이 마이 마이", 50.0))
        self.assertFalse(await self.side(singing=hears).sings("내일 우산 챙겨야 하나", 50.0))
        self.assertFalse(await self.side(singing=away).sings("오 마이 마이 마이", 50.0))

    async def test_a_line_that_reads_like_an_order_is_sung_only_as_a_whole(self):
        moment = {**self.MOMENT, "words": "내 손을 잡아 줘", "lines": ["내 손을 잡아 줘"]}
        self.assertTrue(await self.side(moment=moment).sings("내 손을 잡아줘", 50.0))
        self.assertFalse(await self.side(moment=moment).sings("노래 바꿔 줘", 50.0))

    async def test_it_lasts_as_long_as_the_moment_and_a_little_longer(self):
        for at, sings in ((98.0, False), (99.5, True), (109.0, True), (114.0, True), (116.0, False)):
            self.assertEqual(await self.side(at).sings("뱅 뱅 뱅", 50.0), sings, at)
        self.assertTrue(await self.side(118.0).sings("뱅 뱅 뱅", 46.0), "it counts when he began")
        self.assertFalse(await self.side(track="another").sings("뱅 뱅 뱅", 50.0))
        self.assertFalse(await self.side(mode="tap").sings("뱅 뱅 뱅", 50.0), "he has pressed to say something")
        self.assertFalse(await self.side(question=object()).sings("예", 50.0), "it answers her question")
        side = self.side()
        side.plays({"track_id": "bang", "position_ms": 105000, "playing": False})
        self.assertFalse(await side.sings("뱅 뱅 뱅", 50.0), "nothing plays")


class SingingLineTest(GatewayCase, unittest.TestCase):
    """The same through the gateway: from the microphone to whoever carries out what he wants."""

    __test__ = True

    def test_only_the_order_is_handed_over(self):
        heard, holder = [], {}

        async def on_user_text(session, text):
            heard.append(text)

        async def script(ws):
            await ws.send(json.dumps({"type": "set_mode", "mode": "continuous", "reason": "phone"}))
            await self.listen(ws, 0.4)
            session = next(iter(holder["gw"].sessions.values()))
            session.context["sing"] = SingingTest.MOMENT
            for at in (101, 104, 107):
                await ws.send(json.dumps({"type": "playback", "track_id": "bang", "position_ms": at * 1000, "playing": True}))
                await self.speak(ws, 0.8, 0.2, quiet=2.6)
            await self.listen(ws, 1.0)
            self.sounds = set(session.sounds)

        self.run_session(["뱅 뱅 뱅", "예!", "노래 꺼"], script, on_user_text=on_user_text, holder=holder)
        self.assertEqual(heard, ["노래 꺼"])
        self.assertEqual(self.sounds, {"music"}, "the song has gone on")


class MindTest(ActionsCase):
    """What the action lane makes of side talk."""

    def say_one(self, words, plan, **about):
        a = self.make(plan)
        session = self.phone(a, **about)
        run(self.say(a, session, words))
        return a, session

    def test_the_reading_of_the_mind_is_told(self):
        for template, music, told in (("none", False, "none"), ("time", False, "time"), ("chat", False, "chat"), ("chat", True, "none")):
            _, session = self.say_one("그 말이 맞지", {"template": template, "say": "그러게요."}, music_playing=music)
            self.assertEqual(session.judgements, [("그 말이 맞지", told)], "a lyric that reads like small talk is none")

    def test_side_talk_that_reads_like_a_question_is_neither_answered_nor_shown(self):
        plan = {"template": "research", "facts": [fact("look_up", question="양말은 어디 뒀어?")], "wait": "찾아볼게요."}
        a, session = self.say_one("양말은 어디 뒀어", plan, aside=("양말은 어디 뒀어",))
        self.assertEqual((session.reports, session.acks, a.stage.sent), ([], [], []))

    def test_a_remark_over_a_song_does_not_change_its_screen(self):
        for words, hers in (("퓨어 차일드가 잘하는 편이네", False), ("글자가 좀 컸으면 좋겠다 배경은 어둡게", True)):
            plan = {"template": "music", "action": {"do": "wish", "letters": "larger"}, "say": "네, 글자 크기를 키워 드릴게요."}
            a = self.make(plan)
            session = self.phone(a, music_playing=True)
            session.side = SideTalk(
                SimpleNamespace(id="s", mode="continuous", music_playing=True, transcript=[], assistant_last_voice=-1e9, assistant_text="", invited_at=0.0, deps=SimpleNamespace(clock=lambda: 100.0))
            )
            line = ("user", words)
            kept = []
            session.side.waiting.append(side_talk.Words(99.0, 99.0, text=words, line=line, keep=lambda: kept.append(words)))
            run(self.say(a, session, words))
            self.assertEqual((bool(session.reports), any(sent[0] == "wish" for sent in a.stage.sent), bool(kept)), (hers,) * 3, words)

    def test_words_that_only_the_router_calls_his_start_no_job_and_ask_him_for_nothing(self):
        """2026-12-24, 19:29:18: a scrap that the ear had refused became a job, which asked him three times to allow a command."""
        for doubtful in (True, False):
            for plan in (
                {"template": "agent", "action": {"order": "바다코 바람 조사"}, "say": "알아볼게요."},
                {"template": "research", "facts": [fact("look_up", question="바다코 바람")], "action": {"order": "바다코 바람 조사"}, "say": "더 알아볼게요."},
                {"template": "agent", "action": {"order": "빌드 탭에 배포하라고 해"}, "say": "전할게요."},
            ):
                a = self.make(plan, agent=FakeAgent())
                session = self.phone(a, doubtful=("바다코 바람 조사해 줘",) if doubtful else ())
                run(self.say(a, session, "바다코 바람 조사해 줘", settle=0.2))
                self.assertEqual(bool(a.agent.prompts or session.questions), not doubtful, (plan, session.questions))

    def test_the_ear_has_its_say_before_the_router(self):
        """What it has refused is his only when it asks for something by its form."""
        for words, kind, hers in (
            ("바다코가 지금 바람아", "research", False),
            ("올해는 비가 두 번밖에 안 왔대", "chat", False),
            ("올해는 비가 두 번밖에 안 왔대", "recall", False),
            ("요즘 배추값이 왜 이렇게 비싸", "research", True),
            ("그 회사는 누가 세웠어", "recall", True),
            ("서버 좀 봐 두자", "agent", False),
        ):
            side = SideTalk(SimpleNamespace(id="s", mode="continuous", music_playing=False, transcript=[], assistant_last_voice=-1e9, invited_at=0.0, deps=SimpleNamespace(clock=lambda: 100.0)))
            for followed in (False, True):
                side.waiting.append(side_talk.Words(99.0, 99.0, denied=True, followed=followed, text=words, line=("user", words), keep=lambda: None))
                self.assertEqual(side.judged(words, kind), hers, (words, kind, followed))
                self.assertFalse(side.vouches(words) and hers, "nothing but the router speaks for it")

    def test_questions_by_their_form_and_what_was_just_talked_about_are_his(self):
        """2026-12-24, 11:33:50, 14:44:16 and 14:46:15: the ear had refused them, and he had meant her."""
        song, film, way = "ST의 연애 조건 찾아볼게요.", "그 말씀은 쿠키 영상 얘기로 들려요.", "지금 계신 곳은 동구예요."
        for talk, words, kind, hers in (
            (song, "베스팅 연애 조건도 레트로 조건도", "research", True),
            (song, "베스티 연예의 조건은 다시 차트에 올랐습니다", "research", True),
            (film, "쿠키 영상", "recall", True),
            (way, "지금 시청 앞으로 가고 있어", "chat", True),
            ("", "그 회사는 삼성과 관련이 있니", "recall", True),
            ("", "그 배는 얼마야", "research", True),
            ("", "거기 날씨는 어떠니", "recall", True),
            (song, "바다코가 지금 바람아", "research", False),
            ("오늘은 비가 와요.", "올해는 비가 두 번밖에 안 왔대", "chat", False),
            ("오늘은 비가 와요.", "오늘 거기 문 닫았대", "research", False),
            (song, "대문적인", "chat", False),
        ):
            line = ("user", words)
            side = SideTalk(
                SimpleNamespace(
                    id="s",
                    mode="continuous",
                    music_playing=False,
                    transcript=[("assistant", talk), line],
                    assistant_text="",
                    assistant_last_voice=-1e9,
                    invited_at=0.0,
                    deps=SimpleNamespace(clock=lambda: 100.0),
                )
            )
            side.waiting.append(side_talk.Words(99.0, 99.0, denied=True, followed=True, text=words, line=line, keep=lambda: None))
            self.assertEqual(side.judged(words, kind), hers, words)
            self.assertFalse(hers and side.vouches(words), "a job is more than an answer")

    def test_without_any_ear_his_orders_count_but_not_among_people_in_a_tap(self):
        """2026-12-24, 20:21:52: "꽂혀져", and the ear could not be reached."""
        for mode, aside, hers in (("continuous", None, True), ("continuous", 90.0, True), ("tap", None, True), ("tap", 90.0, False)):
            side = SideTalk(
                SimpleNamespace(
                    id="s",
                    mode=mode,
                    music_playing=False,
                    transcript=[],
                    assistant_text="",
                    assistant_last_voice=-1e9,
                    invited_at=0.0,
                    turn=SimpleNamespace(user_voice=lambda at: None),
                    deps=SimpleNamespace(clock=lambda: 100.0),
                )
            )
            side.aside_at = aside
            for kind in ("dev", "agent"):
                words = side_talk.Words(99.0, 99.0, text="꽂혀져", line=("user", "꽂혀져"), keep=lambda: None)
                side.waiting.append(words)
                side._no_ear(words)
                self.assertEqual(side.vouches("꽂혀져"), hers, (mode, aside, kind))
                self.assertEqual(side.judged("꽂혀져", kind) and side.vouches("꽂혀져"), hers, (mode, aside, kind))
                side.aside_at = aside

    def test_a_request_is_his_when_somebody_else_has_said_the_same_before(self):
        side = SideTalk(
            SimpleNamespace(
                id="s",
                mode="tap",
                music_playing=False,
                transcript=[],
                assistant_last_voice=-1e9,
                invited_at=0.0,
                question=None,
                has_guests=lambda: False,
                turn=SimpleNamespace(user_voice=lambda at: None),
                deps=SimpleNamespace(clock=lambda: 100.0, match_stop=lambda text: False),
            )
        )
        side.refused.append("내일 비 와"), side.doubtful.append("내일 비 와")
        side.begins("orb_tap")
        side.handed_over("내일 비 와", ("user", "내일 비 와"), lambda: None, lambda: None, typed=False)
        self.assertTrue(run(side.reads("내일 비 와", "weather")) and side.vouches("내일 비 와"))

    def test_wishes_about_the_screen_of_a_song(self):
        for words in (
            "글자가 너무 커졌어",
            "니가 화면을 가리고 있어",
            "네가 가리고 있잖아",
            "벨로디 좀 비켜 봐",
            "앞을 가리지 마",
            "화면 치워",
            "가사만 보여 줘",
            "글씨가 너무 작아",
            "화면 초기화해 줘",
            "원래대로 돌려 줘",
            "처음처럼 해 줘",
            "배경이 너무 어두워",
            "자막 지워 줘",
            "색을 파란색으로 해 줘",
        ):
            self.assertTrue(side_talk.WISH_RE.search(phrases.normalize(words)), words)
        for words in (
            "너 이제 방에서 나와",
            "앞에 차 좀 치워 달라고 해",
            "앞에 앉은 사람이 다 가리네",
            "너 언제 나와?",
            "옷 색이 너무 예쁘다",
            "이 그림 너무 잘 그렸다",
            "자리 원래대로 해 놔",
            "처음처럼 한 병 더",
            "가사가 참 슬프다",
        ):
            self.assertFalse(side_talk.WISH_RE.search(phrases.normalize(words)), words)

    def test_talk_in_a_cinema_plays_no_song_unless_it_asks_for_one(self):
        """2026-12-24, 14:37: "키모트 들어가죠", the ear had said no, played "키노트(Key Note)"."""
        for playing in (False, True):
            for words, why, denied, followed, aside, hers in (
                ("키모트 들어가죠", "", True, False, None, False),
                ("키노트 들려줘", "an order", True, False, 90.0, True),
                ("키노트 한번 들어볼까", "", True, False, 90.0, True),
                ("베스티 연애의 종합", "", True, True, None, True),
                ("키모트 들어가죠", "", False, False, 90.0, False),
                ("베스티 연애의 종합", "", False, False, None, True),
            ):  # the ear has not answered
                a = self.make(
                    {"template": "music", "facts": [fact("songs", query="키모트")], "action": {"do": "play"}, "say": "네."},
                )
                a.roles.songs, a.roles.named = [{"title": "Snowman", "artist": "Sia"}], True
                session = self.phone(a, music_playing=playing)
                session.side = SideTalk(
                    SimpleNamespace(
                        id="s", mode="continuous", music_playing=playing, transcript=[], assistant_last_voice=-1e9, assistant_text="", invited_at=0.0, deps=SimpleNamespace(clock=lambda: 100.0)
                    )
                )
                session.side.aside_at = aside
                session.side.waiting.append(side_talk.Words(99.0, 99.0, why=why, denied=denied, followed=followed, text=words, line=("user", words), keep=lambda: None))
                run(self.say(a, session, words, settle=0.2))
                self.assertEqual(any(sent.get("action") == "play" for sent in session.sent), hers, (words, playing, denied, followed, aside))

    def test_an_order_beside_side_talk_is_hers(self):
        a = self.make({})
        a.roles.write = lambda messages: [{"requests": 2, "template": "none"}, {"template": "music"}, {"action": {"do": "stop"}, "say": "네, 껐어요."}]
        session = self.phone(a)
        run(self.say(a, session, "그건 네가 먹어 그리고 음악 꺼 줘"))
        self.assertEqual([kind for _, kind in session.judgements], ["music"])


if __name__ == "__main__":
    unittest.main()
