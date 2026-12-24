"""In an open conversation Velody answers what is said to her, and stays out of what is said to somebody else."""
import asyncio
import json
import sys
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import side_talk
import voice_gateway
from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE
from side_talk import SideTalk
from test_actions import ActionsCase, fact, run
from test_voice_gateway import FakeHaru, GatewayCase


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


class Haru(FakeHaru):
    """Answers whatever it hears, as Haru does, so many frames after the last word."""

    quiet, begins = 99, 3

    async def step(self, frame):
        self.quiet = 0 if np.abs(frame).max() > 0 else self.quiet + 1
        self.speak_frames = 8 if self.quiet == self.begins else self.speak_frames
        return await super().step(np.zeros_like(frame))


class Talk(GatewayCase):
    """``self.talk`` says sentences into an open conversation; the router and the ear answer as told."""

    router_s = 0.6
    reason = "phone"  # how it was opened: without the orb

    def talk(self, *said, ear=None, spell=True, before=None):
        """``said``: (words, what the router makes of them). ``spell``: somebody beside him has been spoken to lately.
        Returns for each sentence: whether Haru was heard, how long after the words were recognised, the captions."""
        out, holder = [], {}
        self.notebook, self.requests = Notebook(), []
        verdicts = dict(said)

        async def on_user_text(session, text):
            await asyncio.sleep(self.router_s)
            self.requests.append((text, [line for _, line in session.transcript[:-1]]))
            session.side.judged(text, verdicts[text])  # small talk stays with Haru: nothing else is done here

        async def script(ws):
            deps = holder["deps"]
            deps.memory, deps.for_her, deps.haru_factory = self.notebook, ear, Haru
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
            captions = []

            async def send_json(payload):
                message = json.loads(payload)
                if message["type"] == "user_text":
                    captions.append(message["text"])
                await sent(payload)

            async def send_audio(pcm):
                if np.abs(np.frombuffer(pcm, "<i2")).max() > 0:
                    sounds.append(session.deps.clock())

            session.send_json, session.send_audio = send_json, send_audio
            for words, _ in said:
                sounds.clear(), captions.clear()
                heard = []
                with mock.patch.object(session.side, "hears", side_effect=lambda text, began, real=session.side.hears: (
                        heard.append(session.deps.clock()), real(text, began))):
                    await self.speak(ws, 0.8, 0.2, quiet=2.0 + self.router_s)
                    await self.listen(ws, 1.4)
                self.assertTrue(heard, words)
                out.append(SimpleNamespace(sounds=len(sounds), after=sounds[0] - heard[0] if sounds else None, first=[at - sounds[0] for at in sounds],
                                           captions=list(captions)))

        self.run_session([words for words, _ in said], script, on_user_text=on_user_text, holder=holder)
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

    def test_an_order_in_the_middle_of_side_talk_is_answered_before_the_router_has_read_it(self):
        self.router_s = 1.5
        order, = self.talk(("신나는 노래 틀어줘", "music"), ear=self.ear())
        self.assertLess(order.after, 0.4)

    def test_what_the_ear_takes_for_hers_is_answered_at_once(self):
        self.router_s = 1.5
        chat, = self.talk(("오늘 좀 피곤하네", "chat"), ear=self.ear("오늘 좀 피곤하네"))
        self.assertLess(chat.after, 0.5)
        self.assertEqual(self.notebook.turns[0], ("user", "오늘 좀 피곤하네"))

    def test_what_only_the_router_takes_for_hers_is_answered_late_but_whole(self):
        chat, = self.talk(("자장가 하나 골라 볼까", "music"), ear=self.ear())
        self.assertGreater(chat.after, 0.6)
        self.assertGreaterEqual(chat.sounds, 8, "all that Haru had begun to say")
        self.assertLessEqual(sum(at < 0.1 for at in chat.first), voice_gateway.AHEAD_FRAMES + 1, "the phone would drop the beginning of a burst")
        self.assertEqual(chat.captions, ["자장가 하나 골라 볼까"])

    def test_a_question_about_the_world_is_his_even_when_the_ear_takes_it_for_kitchen_talk(self):
        for kind in ("research", "recall", "unable"):
            asked, = self.talk(("대파 값이 왜 이렇게 올랐어", kind), ear=self.ear())
            self.assertGreater(asked.sounds, 0, kind)
            self.assertEqual(self.notebook.turns[:1], [("user", "대파 값이 왜 이렇게 올랐어")], kind)

    def test_a_remark_is_hers_only_when_something_besides_the_router_says_so(self):
        async def away(text, turns, music):
            raise OSError("no line")

        for ear, hers in ((self.ear(), False), (away, True), (self.ear("양말은 어디 뒀어"), True)):
            words, = self.talk(("양말은 어디 뒀어", "chat"), ear=ear)
            self.assertEqual((words.sounds > 0, bool(words.captions), ("user", "양말은 어디 뒀어") in self.notebook.turns), (hers,) * 3)

    def test_her_name_counts_whatever_the_models_say(self):
        call, = self.talk(("벨로디 그거 말이야", "none"), ear=self.ear())
        self.assertGreater(call.sounds, 0)
        self.assertEqual(self.notebook.turns[0], ("user", "벨로디 그거 말이야"))

    def test_an_ear_that_does_not_answer_changes_nothing_unless_they_are_talking_among_themselves(self):
        async def away(text, turns, music):
            raise OSError("no line")

        for spell, sounds in ((False, True), (True, False)):
            aside, = self.talk(("그건 형이 먼저 먹었잖아", "none"), ear=away, spell=spell)
            self.assertEqual(aside.sounds > 0, sounds, spell)
            self.assertEqual([turn for turn in self.notebook.turns if turn[0] == "user"], [], "remembered it is in neither case")

    def test_right_after_her_answer_the_ear_may_still_tell_that_he_has_turned_to_somebody_else(self):
        self.addCleanup(setattr, Haru, "begins", 3)
        for begins, ear, least, most in ((9, self.ear(), 0, 0), (3, self.ear(), 0, voice_gateway.AHEAD_FRAMES + 1), (3, None, 8, 8)):  # frames of her answer that are heard
            Haru.begins = begins
            follow, = self.talk(("양말은 어디 뒀어", "none"), ear=ear, spell=False,
                                before=lambda session: setattr(session, "assistant_last_voice", session.deps.clock()))
            self.assertTrue(least <= follow.sounds <= most, (begins, follow.sounds))

    def test_a_follow_up_to_her_answer_is_answered_at_once_and_taken_back_when_it_was_none(self):
        follow, aside = self.talk(("양말은 어디 뒀어", "none"), ("그건 형이 먼저 먹었잖아", "none"), ear=self.ear("양말은 어디 뒀어"), spell=False,
                                  before=lambda session: setattr(session, "assistant_last_voice", session.deps.clock()))
        self.assertGreater(follow.sounds, 0)
        self.assertEqual(follow.captions, ["양말은 어디 뒀어", ""], "the caption is taken down")
        self.assertEqual((aside.sounds, aside.captions), (0, []), "from then on she stays out of it")
        self.assertEqual([turn for turn in self.notebook.turns if turn[0] == "user"], [])
        self.assertEqual(self.session.transcript, [], "nor is what she said to it part of the conversation")

    def test_words_after_the_orb_are_hers(self):
        self.reason = "orb_long_press"
        pressed, = self.talk(("그건 형이 먼저 먹었잖아", "none"), ear=self.ear(), spell=False)
        self.assertGreater(pressed.sounds, 0)

    def test_side_talk_is_not_distilled(self):
        with mock.patch.object(voice_gateway, "DISTILL_EVERY", 1):
            self.talk(("그건 형이 먼저 먹었잖아", "none"), ear=self.ear())
            self.assertEqual(self.notebook.distilled, 0)
            self.talk(("신나는 노래 틀어줘", "music"), ear=self.ear())
            self.assertEqual(self.notebook.distilled, 1)


class EvidenceTest(unittest.TestCase):
    def test_what_counts_without_a_model(self):
        def evidence(text, *, mode="continuous", voice=-1e9, said="", waits=False, offered=False, aside=None, orb=None, music=False, spoken=-1e9):
            session = SimpleNamespace(mode=mode, deps=SimpleNamespace(clock=lambda: 100.0, match_stop=lambda t: "대화 끝" in t), said=said, said_at=voice,
                                      assistant_last_voice=voice, music_playing=music, question=waits or None, question_waits=lambda: offered)
            side = SideTalk(session)
            side.aside_at, side.for_her_at = aside, spoken
            if orb is not None:
                side.pressed_at = side.for_her_at = orb
            why, sure = side.evidence(text, 100.0)
            return bool(why), sure

        self.assertEqual(evidence("바지는"), (False, False))
        self.assertEqual(evidence("바지는", mode="tap"), (True, True))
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


class EarTest(unittest.IsolatedAsyncioTestCase):
    async def test_the_ear_is_asked_again_only_when_there_are_more_words(self):
        asked, ended = [], []

        async def for_her(text, turns, music):
            asked.append(text)
            await asyncio.sleep(0.02)
            ended.append(text)
            return False

        side = SideTalk(SimpleNamespace(
            id="s", mode="continuous", music_playing=False, transcript=[], question=None, question_waits=lambda: False, said="", said_at=-1e9,
            assistant_last_voice=-1e9, invited_at=0.0, haru_speaks=lambda now: False, _spawn=asyncio.ensure_future,
            deps=SimpleNamespace(clock=lambda: 100.0, for_her=for_her, match_stop=lambda text: False)))
        side.for_her_at = -1e9
        for text in ("저 배는", "저 배는 얼마야", "저 배는 얼마야?"):  # twice while he speaks, then the finished sentence
            side.hears(text, 99.0)
            await asyncio.sleep(0.01)
        await asyncio.sleep(0.03)
        self.assertEqual((asked, ended), (["저 배는", "저 배는 얼마야"], ["저 배는 얼마야"]))


class SingingTest(unittest.IsolatedAsyncioTestCase):
    """When she holds the microphone out to him, what he sings is no request, and an order is one."""

    MOMENT = {"track_id": "bang", "from": 100.0, "till": 110.0, "words": "뱅 뱅 뱅", "lines": ["오늘 밤 다 같이 뱅 뱅 뱅"], "calls": ["다 같이!", "안 들려!"]}

    def side(self, at=105.0, *, singing=None, mode="continuous", moment=None, track="bang", question=None):
        side = SideTalk(SimpleNamespace(id="s", mode=mode, question=question, context={"sing": moment or self.MOMENT},
                                        deps=SimpleNamespace(clock=lambda: 50.0, match_stop=lambda text: "대화 끝" in text, singing=singing)))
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
            session.side = SideTalk(SimpleNamespace(id="s", music_playing=True, transcript=[], assistant_last_voice=-1e9, assistant_text="", invited_at=0.0,
                                                    deps=SimpleNamespace(clock=lambda: 100.0)))
            line = ("user", words)
            kept = []
            session.side.waiting.append(side_talk.Words(99.0, 99.0, text=words, line=line, keep=lambda: kept.append(words)))
            run(self.say(a, session, words))
            self.assertEqual((bool(session.reports), any(sent[0] == "wish" for sent in a.stage.sent), bool(kept)), (hers,) * 3, words)

    def test_talk_in_a_cinema_plays_no_song_unless_it_asks_for_one(self):
        """2026-12-24, 14:37: "키모트 들어가죠", the ear had said no, played "키노트(Key Note)"."""
        for playing in (False, True):
            for words, why, denied, followed, aside, hers in (("키모트 들어가죠", "", True, False, None, False), ("키노트 들려줘", "an order", True, False, 90.0, True),
                                                              ("키노트 한번 들어볼까", "", True, False, 90.0, True), ("베스티 연애의 종합", "", True, True, None, True),
                                                              ("키모트 들어가죠", "", False, False, 90.0, False), ("베스티 연애의 종합", "", False, False, None, True)):  # the ear has not answered
                a = self.make({"template": "music", "facts": [fact("songs", query="키모트")], "action": {"do": "play"}, "say": "네."}, )
                a.roles.songs, a.roles.named = [{"title": "Snowman", "artist": "Sia"}], True
                session = self.phone(a, music_playing=playing)
                session.side = SideTalk(SimpleNamespace(id="s", music_playing=playing, transcript=[], assistant_last_voice=-1e9, assistant_text="", invited_at=0.0,
                                                        deps=SimpleNamespace(clock=lambda: 100.0)))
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
