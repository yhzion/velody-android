"""RT5 (#88): the boss's words are handed over at once, and nothing is done for half a sentence.

Every sound is sent at the pace it is spoken, as the phone sends it: the voice detector, the pauses and the merge window
are measured in real time. Recognition is played (0.2 s) and knows the pieces of a sentence by their pitch. The tests run
side by side (``side_by_side``), so none of them may change a module or a class.
"""

import asyncio
import contextlib
import random
import sys
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import actions
import answer
import navigation
import consent
import handover
import means
import phrases
import voice_gateway
from handover import Handed, Said
from haru_realtime import FRAME_SAMPLES, SAMPLE_RATE, Frame, f32_to_pcm16, pcm16_to_f32
from roles import RoleError
from test_actions import HOME, LOOK_UP, ActionsCase, FakeAgent, FakeDevLoop, FakeRoles, FakeStage, FakeTabs, fact
from test_company_calendar import Diary
from side_by_side import SideBySide
from test_gateway_faults import FaultSetting, Haru, tone

FRAME_S = FRAME_SAMPLES / SAMPLE_RATE
RECOGNITION_S = 0.2
WINDOW_S = 0.8
NOISE = ""  # a piece of sound without words
COMMAND = "agent"  # the template of an order to a tab


def voice(seconds: float, pitch: float) -> np.ndarray:
    """Like speech: syllables of 0.4 s with a short gap between them; it ends in a syllable."""
    t = np.arange(int(seconds * SAMPLE_RATE)) / SAMPLE_RATE
    return (0.12 * np.sin(2 * np.pi * pitch * t) * ((seconds - t) % 0.533 < 0.4)).astype(np.float32)


class Mind(FakeRoles):
    """Answers every sentence by its own plan (``plans``: words -> template and answer), as soon as it is asked."""

    def __init__(self):
        super().__init__()
        self.plans = {}

    def heard(self, messages):
        return messages[1]["content"].rsplit("His words now: ", 1)[-1]

    def write(self, messages):
        plan = self.plans.get(self.heard(messages), {"template": "recall", "say": "네?"})
        if isinstance(plan, list):
            return plan
        self.plan = plan
        return super().write(messages)

    def sentences(self):
        """The sentences it was asked about, in order; the news of what was handed over are none."""
        return [text.rsplit("His words now: ", 1)[1] for text in self.minds if "His words now: " in text]


def order(words, say="네, 전할게요."):
    return {"template": COMMAND, "action": {"order": words}, "say": say}


class HandoverCase(FaultSetting, SideBySide):
    clip_s = 0.6

    @classmethod
    @contextlib.contextmanager
    def for_all(cls):
        with (mock.patch.object(voice_gateway, "MERGE_GAP_S", WINDOW_S), mock.patch.object(answer, "WAIT_S", 5.0),
              mock.patch.object(actions, "load_state", dict), mock.patch.object(actions, "save_state", lambda state: None),
              # Which orders need a button is tested in ``test_consent`` and below; here every one goes out, in the words the guards read.
              mock.patch.object(consent, "weigh", lambda words, order, kind, **about: consent.Verdict(consent.RUN, words)),
              mock.patch.object(consent, "harmless", lambda kind, order: True)):
            yield

    def shorten(self):
        pass  # ``for_all`` has done it

    async def asyncSetUp(self):
        await super().asyncSetUp()
        self.pitches = {}
        self.handed = []  # (when, what) reached the action lane
        self.orders = []  # (when, what) the agent was told to do
        self.actions.roles = self.mind_ = Mind()
        self.actions.stage = self.stage = FakeStage({"web": "자료"})
        self.actions.agent = agent = FakeAgent()
        agent.heard = SimpleNamespace(append=lambda told: self.orders.append((time.monotonic(), told)))
        agent.recent = list  # each of these orders is one of its own, also when he says the same again
        lane = self.actions.on_user_text

        async def on_user_text(session, text):
            self.handed.append((time.monotonic(), text))
            await lane(session, text)

        self.deps.on_user_text = on_user_text
        self.recognition_s = RECOGNITION_S
        self.recognised = []  # how long each sound was
        self.deps.transcribe = self.recognise

    async def recognise(self, wav):
        await asyncio.sleep(self.recognition_s)
        audio = pcm16_to_f32(wav[44:])
        self.recognised.append(len(audio) / SAMPLE_RATE)
        power = np.abs(np.fft.rfft(audio))

        def loud(pitch):
            at = round(pitch * len(audio) / SAMPLE_RATE)
            return power[at - 3:at + 4].max() > 0.1 * power.max()

        return " ".join(text for text, pitch in self.pitches.items() if text and loud(pitch))

    async def conversation(self, mode="continuous"):
        phone = await self.phone(mode)
        self.actions.phones["fold"] = session = self.session()
        session.location = HOME
        return phone, session

    async def afresh(self, mode="tap"):
        """A conversation that nothing of an earlier one comes along to."""
        await self.until(lambda: not self.actions._background, 6)
        for kept in (self.handed, self.orders, self.pitches, self.mind_.minds, self.actions.phones, self.actions._late):
            kept.clear()
        return await self.conversation(mode)

    async def says(self, phone, *parts, quiet=2.5):
        """He says each text for 1.2 s, or for the seconds given with it (text, seconds); a number is a pause.
        Returns when each text was over, and streams ``quiet`` seconds of silence after them."""
        sound, ends = [], []
        for part in [*parts, float(quiet)]:
            if isinstance(part, float):
                sound.append(np.zeros(int(part * SAMPLE_RATE), np.float32))
                continue
            text, seconds = part if isinstance(part, tuple) else (part, 1.2)
            sound.append(voice(seconds, self.pitches.setdefault(text, 220 + 170 * len(self.pitches))))
            ends.append(sum(map(len, sound)) / SAMPLE_RATE)
        audio, start = np.concatenate(sound), time.monotonic()
        for n in range(len(audio) // FRAME_SAMPLES):
            await asyncio.sleep(start + (n + 1) * FRAME_S - time.monotonic())
            await phone.ws.send(f32_to_pcm16(audio[n * FRAME_SAMPLES:(n + 1) * FRAME_SAMPLES]))
        return [start + end for end in ends]

    def told(self):
        return [text for _, text in self.orders]


class HandoverTest(HandoverCase):
    ORDER, REST = "빌드 탭에 테스트 돌리라고 해", "그리고 배포는 하지 말라고 해"

    def plan_orders(self):
        for words in (self.ORDER, self.REST, f"{self.ORDER} {self.REST}"):
            self.mind_.plans[words] = order(words)

    async def test_his_words_are_handed_over_as_soon_as_they_are_recognised_and_acted_on_once_he_has_stopped(self):
        self.plan_orders()
        for mode in ("tap", "continuous"):
            with self.subTest(mode):
                self.handed.clear(), self.orders.clear()
                phone, _ = await self.conversation(mode)
                ended, = await self.says(phone, self.ORDER)
                (handed, _), = self.handed
                self.assertLess(handed - ended, 0.95, "0.40 to 0.53 s of silence and 0.2 s of recognition, no fixed wait on top")
                (acted, _), = self.orders
                self.assertGreater(acted - handed, WINDOW_S + 2 * FRAME_S - 0.1, "the order waits as long as with the slow detector")
                self.assertLess(acted - handed, WINDOW_S + 2 * FRAME_S + 0.4)
                await phone.drop()

    async def test_a_sentence_with_a_pause_is_one_order_carried_out_once(self):
        polished = []

        async def polish(text, turns):
            polished.append(text)
            return text

        self.deps.polish = polish
        self.deps.memory = self.actions.deps.memory = SimpleNamespace(
            record=lambda role, text, *a, **k: role == "user" and kept.append(text), apply_corrections=lambda t: t,
            recent_transcript=lambda n: "", card_context=lambda *a, **k: "", agent_context=lambda n: "", distill=lambda: None)
        self.plan_orders()
        whole = f"{self.ORDER} {self.REST}"
        for mode, pause in (("tap", 1.0), ("continuous", 1.1)):
            with self.subTest(mode, pause=pause):
                self.handed.clear(), self.orders.clear(), polished.clear(), self.mind_.minds.clear()
                kept = []
                self.actions.phones.clear()
                phone, session = await self.conversation(mode)
                await self.says(phone, self.ORDER, pause, self.REST)
                self.assertEqual([text for _, text in self.handed], [self.ORDER, whole], "the first half went out at once and was taken back")
                self.assertEqual(self.mind_.sentences(), [self.ORDER, whole], "one call of the mind more, no other")
                self.assertEqual(self.told(), [whole], "one order, and never the first half of it")
                self.assertEqual([(e["text"], e["seq"]) for e in phone.events if e["type"] == "user_text"], [(self.ORDER, 1), (whole, 1)],
                                 "the whole sentence takes the place of its half on the screen")
                self.assertEqual([line for role, line in session.transcript if role == "user"], [whole])
                self.assertEqual((kept, polished), ([whole], [whole]), "half a sentence is neither remembered nor worth a call")
                await self.until(lambda: not session.quiet)
                self.assertEqual((session.busy_actions, session.context["working"], session.quiet), (0, [], False), "nothing is left behind")
                await phone.drop()

    async def test_nothing_is_looked_up_for_half_a_sentence(self):
        half, rest = "에펠탑 높이 말고", "남산타워 높이 알려 줘"
        self.mind_.plans[half] = {**LOOK_UP, "say": "330미터예요."}
        self.mind_.plans[f"{half} {rest}"] = {**LOOK_UP, "say": "236미터예요."}
        phone, _ = await self.conversation("tap")
        await self.says(phone, half, 1.0, rest)
        self.assertEqual(self.mind_.sentences()[:2], [half, f"{half} {rest}"])
        self.assertEqual(len(self.stage.of("show")), 1, "one search, for the whole sentence")
        self.assertIn("236미터예요.", phone.said())
        self.assertNotIn("330미터예요.", phone.said())

    async def test_what_only_reads_is_looked_up_in_his_pause_and_drawn_once_he_has_finished(self):
        half, rest = "내일 부산 날씨 말고", "모레 날씨 알려 줘"
        weather = lambda when, say: {"template": "weather", "facts": [fact("weather", when=when)], "say": say}
        self.mind_.plans = {half: weather("내일", "내일은 비가 와요."), rest: weather("모레", "모레는 맑아요."), f"{half} {rest}": weather("모레", "모레는 맑아요.")}
        looks, look = [], self.actions.weather.look
        self.actions.weather.look = lambda *args: looks.append(time.monotonic()) or look(*args)
        self.clip_s = 0.3
        drawn, show = [], self.stage.show
        self.stage.show = lambda *args, **how: drawn.append(time.monotonic()) or show(*args, **how)
        phone, _ = await self.conversation("tap")
        ended, = await self.says(phone, rest)
        self.assertEqual((len(looks), len(drawn), phone.said()), (1, 1, ["모레는 맑아요."]))
        self.assertLess(looks[0] - ended, 1.1, "the forecast is fetched while he may still go on")
        self.assertGreater(drawn[0] - looks[0], WINDOW_S - 0.1, "and the screen waits")
        await phone.drop()
        phone, _ = await self.afresh()
        looks.clear(), drawn.clear()
        self.deps.synthesize = None
        await self.says(phone, half, 0.6, rest)
        self.assertEqual(([ask for _, ask, _ in self.stage.of("show")][1:], len(drawn)), ([f"{half} {rest}"], 1), "nothing is drawn for the half")

    async def test_the_look_up_begins_before_the_mind_has_written_the_word_for_the_wait(self):
        ask = "모레 날씨 알려 줘"
        self.mind_.plans = {ask: {"template": "weather", "facts": [fact("weather", when="모레")], "wait": "하늘을 좀 보고 말씀드릴게요. " * 6, "say": "모레는 맑아요."}}
        self.mind_.piece_s = 0.1
        looks, look = [], self.actions.weather.look
        self.actions.weather.look = lambda *args: looks.append(time.monotonic()) or look(*args)
        phone, _ = await self.conversation("tap")
        ended, = await self.says(phone, ask, quiet=5.0)
        self.assertEqual((len(looks), phone.said()[-1]), (1, "모레는 맑아요."))
        self.assertLess(looks[0] - ended, 2.6, "the word alone takes 2 s to write")
        written = " ".join(str(part) for part in self.mind_.written)
        self.assertNotIn("하늘을", phone.said()[0] + written)

    async def test_an_older_request_is_not_given_up_for_half_a_sentence(self):
        half, rest = "아니 내일", "저녁 약속 있다고 했지"
        self.mind_.plans[half] = {"template": "recall", "instead": 1, "say": "내일이요?"}
        phone, session = await self.conversation("tap")
        older = asyncio.create_task(asyncio.sleep(30))
        turn = actions.Turn(template="weather", ask="날씨", heard="날씨", began=True, task=older)
        turn.steps = [SimpleNamespace(template="weather", answered=False, ask="날씨", voice=mock.Mock())]
        session.context["working"] = [turn]
        await self.says(phone, half, 1.0, rest)
        self.assertEqual(self.mind_.sentences()[:2], [half, f"{half} {rest}"])
        self.assertFalse(older.cancelled())
        older.cancel()

    async def test_a_yes_he_goes_on_with_does_not_answer_the_question(self):
        phone, session = await self.conversation("tap")
        asking = asyncio.create_task(session.ask("전부 지울까요?", [actions.YES, actions.NO]))
        await self.until(lambda: phone.questions())
        await self.says(phone, "네", 1.0, "잠깐 지우지 마")
        self.assertEqual(await asyncio.wait_for(asking, 1), "네 잠깐 지우지 마", "the one who asked gets all of it")

    async def test_a_goodbye_he_goes_on_with_does_not_end_the_conversation(self):
        whole = "대화 종료 라고 빌드 탭에 전해"
        self.deps.match_stop = lambda text: text == "대화 종료"
        self.mind_.plans[whole] = order(whole)
        phone, session = await self.conversation()
        await self.says(phone, "대화 종료", 1.0, "라고 빌드 탭에 전해")
        self.assertEqual((session.mode, self.told()), ("continuous", [whole]))
        await self.says(phone, "대화 종료")
        await self.until(lambda: session.mode == "idle", 2)
        self.assertEqual(session.mode, "idle", "said alone it still does")

    async def test_what_follows_an_answer_already_begun_carries_what_he_said_before_and_nothing_undone_is_done_twice(self):
        half, rest = "시간 알려 주고 빌드 탭에 테스트 돌리라고 해", "그리고 배포는 하지 말라고 해"
        whole = f"{half} {rest}"
        self.mind_.plans[half] = [{"requests": 2, "template": "time"}, {"say": "세 시예요."}, {"template": COMMAND},
                                  {"action": {"order": half}, "say": "네, 전할게요."}]
        self.mind_.plans[whole] = order(whole, "네, 배포는 빼고 전할게요.")
        self.clip_s = 0.25  # over before he goes on
        phone, session = await self.conversation("tap")
        await self.says(phone, half, 1.25, rest, quiet=4.0)
        self.assertEqual([text for _, text in self.handed], [half, rest], "the answer was heard: his further words are a request of their own")
        self.assertEqual(phone.said()[:2], ["세 시예요.", "네, 배포는 빼고 전할게요."])
        followed = next(text for text in self.mind_.minds if text.endswith(whole))
        self.assertIn(f'(When he had said "{half}" you already answered "세 시예요."', followed)
        self.assertEqual(self.told(), [whole], "the order in the first half waited, and runs once, as he finished it")
        self.assertEqual([e["seq"] for e in phone.events if e["type"] == "user_text"], [1, 2], "both captions stay")

    async def test_words_that_may_be_the_song_wait_until_they_are_over(self):
        self.plan_orders()
        phone, session = await self.conversation()
        await session.video_reported(True)
        await self.says(phone, self.ORDER, 1.0, self.REST)
        self.assertEqual(self.mind_.sentences(), [f"{self.ORDER} {self.REST}"], "lyrics are not sent to the mind piece by piece")

    async def test_leaving_cancels_a_request_still_inside_its_window(self):
        self.plan_orders()
        for goes_on in (False, True):
            with self.subTest(goes_on=goes_on):
                self.handed.clear(), self.orders.clear(), self.actions.phones.clear()
                phone, session = await self.conversation("tap")
                speaking = asyncio.create_task(self.says(phone, self.ORDER, *([1.0, self.REST] if goes_on else [])))
                await self.until(lambda: self.handed)
                if goes_on:
                    await self.until(lambda: session.vad.active)
                speaking.cancel()  # the phone stops sending as he leaves
                await phone.send(type="set_mode", mode="idle", reason="orb_tap_cancel")
                await asyncio.sleep(WINDOW_S + 0.5)
                self.assertEqual((self.told(), phone.said(), session.mode), ([], [], "idle"), "cancel means cancel")
                self.assertEqual(session.transcript, [], "and leaves no trace")
                self.assertEqual((session.busy_actions, session.holding), (0, False), "the next conversation is not muted")
                await phone.drop()

    async def test_leaving_right_after_a_goodbye_or_a_yes_sends_neither_to_the_mind(self):
        for words in ("그만할게", "네"):
            with self.subTest(words):
                self.handed.clear(), self.actions.phones.clear()
                phone, session = await self.conversation()
                asking = asyncio.create_task(session.ask("전부 지울까요?", [actions.YES, actions.NO])) if words == "네" else None
                speaking = asyncio.create_task(self.says(phone, words))
                await self.until(lambda: session._sentence and session._sentence.handed)
                await asyncio.sleep(0.2)
                speaking.cancel()
                await phone.send(type="set_mode", mode="idle", reason="orb_tap_cancel")
                await asyncio.sleep(WINDOW_S + 0.3)
                self.assertEqual((self.handed, self.mind_.sentences(), phone.said()), ([], [], []))
                if asking is not None:
                    self.assertIsNone(await asyncio.wait_for(asking, 1), "the question ends without an answer")
                await phone.drop()

    async def test_a_stop_word_takes_back_the_request_before_it(self):
        self.plan_orders()
        phone, _ = await self.conversation("tap")
        await self.says(phone, self.ORDER, 1.0, ("그만", 0.6))
        self.assertEqual([text for _, text in self.handed], [self.ORDER], "what only stops it is no request")
        self.assertEqual(self.told(), [])

    async def test_a_goodbye_that_takes_a_request_back_leaves_the_next_conversation_open(self):
        """He speaks into a report, so the conversation is muted and his request holds it; then he takes it all back."""
        self.mind_.plans["오늘 할 일 뭐였지"] = {"template": "recall", "say": "회의요."}
        self.clip_s = 3.0
        phone, session = await self.conversation()
        session.wake = True
        holds = []
        hold_haru = session.hold_haru

        async def hold():
            holds.append(1)
            await hold_haru()

        session.hold_haru = hold
        telling = asyncio.create_task(self.actions.tell(session, "부탁하신 정리가 끝났어요."))
        await self.until(lambda: session.clip_playing)
        slow = self.deps.synthesize

        async def synthesize(text):
            await asyncio.sleep(0.5)
            return await slow(text)

        self.deps.synthesize, self.clip_s = synthesize, 0.6
        await self.says(phone, "오늘 할 일 뭐였지", 1.0, "아니다 잘자", quiet=3.5)
        await telling
        self.assertTrue(holds, "the first half did mute the conversation")
        self.assertEqual((session.mode, session.holding, session.busy_actions), ("idle", False, 0))
        await self.says(phone, "벨로디", quiet=2.5)
        self.assertEqual((session.mode, session.quiet), ("continuous", False), "the next conversation is not muted")

    async def test_the_conversation_stays_muted_from_one_half_to_the_whole(self):
        self.plan_orders()
        phone, session = await self.conversation("tap")
        unmuted = []
        resume = session.resume_session
        session.resume_session = lambda: (unmuted.append(len(self.orders)), resume())
        await self.says(phone, self.ORDER, 1.0, self.REST)
        self.assertEqual(self.told(), [f"{self.ORDER} {self.REST}"])
        self.assertNotIn(0, unmuted, "it is given back once, after the whole sentence has been acted on")

    async def test_requests_are_taken_up_in_the_order_he_said_them(self):
        """Haru takes long to open after the wake call; what he says next must not overtake what he said with it."""
        class SlowHaru(Haru):
            async def open(self, card, ref, speak_first=False):
                await asyncio.sleep(3.0)

        self.deps.haru_factory = SlowHaru
        phone, session = await self.conversation("idle")
        session.wake = True
        await self.says(phone, "벨로디 부산 날씨 알려줘", 1.9, "모레는 어때", quiet=4.0)
        self.assertEqual([text for _, text in self.handed], ["부산 날씨 알려줘", "모레는 어때"])
        self.assertEqual([line for role, line in session.transcript if role == "user"], ["벨로디 부산 날씨 알려줘", "모레는 어때"])

    async def test_a_line_that_drops_inside_the_window_loses_a_finished_order_as_little_as_it_runs_half_a_one(self):
        self.plan_orders()
        for goes_on in (False, True):
            with self.subTest(goes_on=goes_on):
                self.handed.clear(), self.orders.clear(), self.actions.phones.clear()
                phone, session = await self.conversation("tap")
                speaking = asyncio.create_task(self.says(phone, self.ORDER, *([1.0, self.REST] if goes_on else []), quiet=1.2))
                await self.until(lambda: self.handed)
                await self.until(lambda: session.vad.active) if goes_on else await asyncio.sleep(0.2)
                speaking.cancel()
                self.assertEqual(self.orders, [])
                await phone.drop()
                await asyncio.sleep(0.4)
                self.assertEqual(self.told(), [] if goes_on else [self.ORDER])
                back, again = await self.conversation("tap")
                self.assertEqual([line for role, line in again.transcript if role == "user"], [] if goes_on else [self.ORDER],
                                 "what was not done is no part of the conversation that goes on")
                await back.drop()

    async def test_an_answer_that_waits_for_him_is_told_soon_after_a_drop_in_the_middle_of_his_words(self):
        phone, session = await self.conversation()
        speaking = asyncio.create_task(self.says(phone, ("아주 긴 문장", 6.0)))
        await self.until(lambda: session.vad.active)
        telling = asyncio.create_task(self.actions.tell(session, "다 됐어요."))
        await asyncio.sleep(0.5)
        speaking.cancel()
        await phone.drop()
        back = await self.phone()
        await self.until(back.said, 2)
        self.assertEqual(back.said(), ["다 됐어요."])
        await telling

    async def test_half_a_sentence_still_being_thought_about_is_given_up(self):
        self.plan_orders()
        self.mind_.piece_s = 0.35
        written = {}
        stream_role = self.mind_.stream_role

        def counted(role, messages, *args, **how):
            words = self.mind_.heard(messages)
            for piece in stream_role(role, messages, *args, **how):
                written[words] = written.get(words, "") + piece
                yield piece

        self.mind_.stream_role = counted
        phone, _ = await self.conversation("tap")
        await self.says(phone, self.ORDER, 1.0, self.REST, quiet=6.0)
        await self.until(lambda: self.orders, 10)
        self.assertNotIn(order(self.ORDER)["say"], written[self.ORDER], "the call for the first half ends with it")
        whole = next(text for text in self.mind_.minds if text.endswith(self.REST))
        self.assertNotIn("Requests in progress", whole, "nor is it a request of its own beside the whole sentence")
        self.assertEqual(self.told(), [f"{self.ORDER} {self.REST}"])

    async def test_a_mind_that_does_not_answer_is_told_once(self):
        def fails(*a, **k):
            raise RoleError("down")
            yield

        self.mind_.stream_role = fails
        phone, _ = await self.conversation("tap")
        await self.says(phone, self.ORDER, 1.0, self.REST)
        self.assertEqual(phone.said(), [actions.NO_MODEL])

    async def test_one_voiced_frame_at_the_end_of_the_window_is_waited_for(self):
        phone, session = await self.conversation("tap")
        sentence = session.open_sentence()
        sentence.handed = handed = Handed("빌드 돌려", 0.0, sentence=sentence)
        sentence.heard_at = session.deps.clock() - WINDOW_S
        await session.on_audio(f32_to_pcm16(voice(FRAME_S, 220)))
        await asyncio.sleep(0.15)
        self.assertFalse(session.vad.active)
        self.assertFalse(handed.whole.done(), "he may just be going on")
        await self.until(handed.whole.done, 1)
        self.assertTrue(handed.whole.done(), "a phone that stops sending does not hold the order up")


class QuickEndTest(HandoverCase):
    """The end of what is surely his is found after 0.40 s instead of 0.67 s, and a sentence cut by that is heard whole."""

    async def test_what_is_not_surely_his_is_left_the_longer_pause(self):
        async def ended_after(phone, session):
            speaking = asyncio.create_task(self.says(phone, "그림 보여 줘"))
            await self.until(lambda: session.vad.active)
            await self.until(lambda: not session.vad.active)
            closed = time.monotonic()
            return closed - (await speaking)[0]

        for what, quick in (("a tap", True), ("a video plays", False), ("no playback reference", False), ("listening for the wake call", False)):
            with self.subTest(what):
                self.actions.phones.clear()
                self.aecho = what != "no playback reference"
                phone, session = await self.conversation("tap" if what in ("a tap", "a video plays") else "continuous")
                if what == "a video plays":
                    await session.video_reported(True)
                elif what.startswith("listening"):
                    session.mode = "idle"
                (self.assertLess if quick else self.assertGreater)(await ended_after(phone, session), 0.6)
                await phone.drop()

    async def test_a_sentence_cut_at_a_short_pause_is_recognised_whole_with_its_shortest_piece(self):
        for answered in (False, True):
            with self.subTest(answered_in_the_pause=answered):
                self.mind_.plans = {} if answered else {"빌드 탭에": order("빌드 탭에")}
                self.clip_s = 0.1
                self.actions.phones.clear()
                phone, _ = await self.conversation("tap")
                ended = (await self.says(phone, "빌드 탭에", 0.55 + 0.4 * answered, ("꼭", 0.35)))[-1]
                self.assertEqual(self.handed[-1][1], "꼭" if answered else "빌드 탭에 꼭", "a syllable after a pause is not thrown away")
                self.assertLess(self.handed[-1][0] - ended, 0.95)
                if not answered:
                    self.assertGreater(self.recognised[-1], 1.2 + 0.55 + 0.2, "the second recognition hears all of it")
                await phone.drop()

    async def test_two_orders_said_one_after_the_other_are_two(self):
        first, second = "빌드 탭에 테스트 돌리라고 해", "배포 탭은 멈추라고 해"
        self.mind_.plans = {words: order(words) for words in (first, second)}
        phone, _ = await self.conversation("tap")
        await self.says(phone, first, 2.2, second)
        self.assertEqual(self.told(), [first, second], "what has been carried out is not heard again with what comes next")

    async def test_a_sound_without_words_after_his_order_does_not_hand_it_over_again(self):
        self.mind_.plans = {HandoverTest.ORDER: order(HandoverTest.ORDER)}
        phone, _ = await self.conversation("tap")
        await self.says(phone, HandoverTest.ORDER, 0.9, (NOISE, 0.4))
        self.assertEqual(len(self.recognised), 2)
        self.assertEqual([text for _, text in self.handed], [HandoverTest.ORDER])
        self.assertEqual(self.told(), [HandoverTest.ORDER])

    async def test_a_stop_after_a_pause_is_found_in_the_whole_sentence(self):
        _, session = await self.conversation("tap")
        for text, before, closing in (("빌드 탭에 테스트 돌려 줘 그만", "빌드 탭에 테스트 돌려 줘", ("cancel", "그만")),
                                      ("빌드탭에 테스트를 돌려 줘. 그만해", "빌드 탭에 테스트 돌려 줘", ("cancel", "그만해")),
                                      ("그만", "", ("cancel", "그만")), ("테스트 돌려 줘 취소", "테스트 돌려 줘", ("cancel", "취소")),
                                      ("테스트 돌리라고 전해 줘 잘자", "테스트 돌리라고 전해 줘", ("farewell", "잘자")),
                                      ("테스트 돌려 줘 이만 갈게", "테스트 돌려 줘", ("farewell", "이만 갈게")),
                                      ("테스트 돌려 줘 대화 종료", "테스트 돌려 줘", ("farewell", "대화 종료")),
                                      ("빌드 탭에 테스트 돌리는 거 그만", "", ("", "")), ("빌드 탭에 테스트 그리고 배포도 그만", "빌드 탭에 테스트", ("", "")),
                                      ("빌드 탭에 테스트 돌려 줘 지금", "빌드 탭에 테스트 돌려 줘", ("", ""))):
            self.assertEqual(session.closing(text, before), closing, text)

    async def test_what_is_longer_than_recognition_can_hear_is_recognised_in_parts(self):
        """Nothing falls out when the detector cuts a piece for its length: the 9 frames here (and the quiet ones before them) are 30 s in service."""
        self.mind_.plans = {}
        phone, session = await self.conversation("tap")
        session.vad.max_frames = 9
        parts = "아주 긴 설명", "그 다음 말", "맨 끝 말"
        for words in parts:
            self.pitches[words] = 220 + 170 * len(self.pitches)
        await self.says(phone, *parts)
        whole = self.handed[-1][1]
        self.assertEqual([words for words in parts if words in whole], list(parts))
        self.assertTrue(whole.startswith(parts[0]) and whole.endswith(parts[-1]), whole)
        self.assertLess(max(self.recognised), 1.5, "never more at once")


class OwnerTest(HandoverCase):
    """What is kept of a sentence ends with it: with the window, with a stop, with his leaving."""

    A, B = "빌드 탭에 테스트 돌리라고 해", "배포 탭은 멈추라고 해"

    async def test_an_order_is_carried_out_once_whatever_is_heard_after_it(self):
        self.mind_.plans = {words: order(words) for words in (self.A, self.B, f"{self.A} {self.B}")}
        cough = (NOISE, 0.4)
        for name, after, told in (("two coughs", (0.9, cough, 0.9, cough), [self.A]), ("a cough, and later the next order", (0.9, cough, 2.2, self.B), [self.A, self.B]),
                                  ("a cough, and at once the next order", (0.9, cough, 0.7, self.B), [f"{self.A} {self.B}"])):
            with self.subTest(name):
                phone, _ = await self.afresh()
                await self.says(phone, self.A, *after, quiet=3.5)
                self.assertEqual(self.told(), told)
                self.assertEqual(self.handed[-1][1], told[-1])
                await phone.drop()

    async def test_a_filler_or_a_cough_in_the_middle_of_a_sentence_does_not_end_it(self):
        first, rest = "빌드 탭에 배포하라고 해", "줄 필요 없어"
        for filler in (NOISE, "음", "어,"):
            with self.subTest(filler=filler):
                phone, _ = await self.afresh()
                self.mind_.plans = {first: order(first), f"{first} {rest}": {"template": "recall", "say": "그대로 뒀어요."}}
                await self.says(phone, first, 0.95, (filler, 0.35), 0.95, rest)
                self.assertEqual((self.told(), self.handed[-1][1]), ([], f"{first} {rest}"), "and it is no text of the request")
                await phone.drop()

    async def test_coughs_do_not_hold_an_order_up_until_they_stop(self):
        self.mind_.plans = {self.A: order(self.A)}
        phone, _ = await self.conversation("tap")
        ended = (await self.says(phone, self.A, *[0.9, (NOISE, 0.35)] * 6))[0]
        self.assertEqual(self.told(), [self.A])
        self.assertLess(self.orders[0][0] - ended, 5.5, "two of them may be him looking for words")

    async def test_a_stop_withdraws_all_that_was_said_before_it(self):
        stop, lean = ("그만", 0.5), "하라고 빌드 탭에 전해"
        self.mind_.plans = {self.A: order(self.A), self.B: order(self.B), f"그만 {lean}": order(f"그만 {lean}")}
        for name, self.recognition_s, parts, told in (("he goes on after it", 0.2, (self.A, 1.0, stop, 1.0, self.B), [self.B]),
                                                      ("and before it is recognised", 0.9, (self.A, 1.0, stop, 0.6, self.B), [self.B]),
                                                      ("the order is not recognised yet", 0.9, (self.A, 0.7, stop), []),
                                                      ("it is part of what follows", 0.2, (self.A, 1.0, stop, 0.7, lean), [f"그만 {lean}"])):
            with self.subTest(name):
                phone, session = await self.afresh()
                await self.says(phone, *parts, quiet=3.5)
                self.assertEqual(self.told(), told, "nothing of what was stopped is done or comes along")
                if not told:
                    self.assertIn(phone.said()[0], voice_gateway.STOPPED, "and he is told so")
                    self.assertEqual([line for role, line in session.transcript if role == "user"], ["그만"])
                await phone.drop()

    async def test_good_night_lets_the_order_before_it_stand(self):
        self.mind_.plans = {self.A: order(self.A), "잘자": {"template": "chat", "say": "잘 자요."}}
        for mode in ("tap", "continuous"):
            for pause in (0.6, 1.0):
                with self.subTest(mode, pause=pause):
                    phone, session = await self.afresh(mode)
                    await self.says(phone, self.A, pause, ("잘자", 0.7), quiet=3.0)
                    self.assertEqual(self.told(), [self.A])
                    self.assertEqual(phone.said()[0], order(self.A)["say"], "she says that first")
                    if mode == "continuous":
                        await self.until(lambda: session.mode == "idle")
                        self.assertIn(phone.said()[-1], voice_gateway.GOODBYES)
                    else:
                        self.assertEqual(self.handed[-1][1], "잘자")
                    await self.until(lambda: not session.busy_actions and not session._speak_lock.locked())
                    await phone.drop()

    async def test_a_stop_word_at_the_end_of_half_a_request_belongs_to_it(self):
        for half, pause, music in (("빌드 탭에서 돌고 있는 테스트", 0.7, False), ("노래", 1.0, True)):
            with self.subTest(half):
                self.mind_.plans = {half: order(half)}
                phone, session = await self.afresh()
                if music:
                    await session.music_reported(True)
                await self.says(phone, half, pause, ("그만", 0.9))
                self.assertEqual(self.handed[-1][1], f"{half} 그만", "the mind reads all of it")
                await phone.drop()

    async def test_a_stop_after_a_pause_while_music_plays_stops_the_song_once_he_has_finished(self):
        self.mind_.plans = {"그만": {"template": "none"}, "꺼": {"template": "chat"}}
        for words, rest in (("꺼", ()), ("꺼", (0.7, "지 마"))):
            with self.subTest(words, rest=rest):
                phone, session = await self.afresh()
                await session.music_reported(True)
                await self.says(phone, (words, 0.9), *rest)
                self.assertEqual([e["action"] for e in phone.events if e["type"] == "music"], [] if rest else ["stop"])
                await phone.drop()

    async def test_when_it_cannot_be_told_what_he_stops_nothing_is_done_and_he_is_asked(self):
        words = "테스트 세 번 더 돌린다"
        self.mind_.plans = {words: order(words)}
        phone, _ = await self.afresh()
        await self.says(phone, words, 0.9, ("그만", 0.5))
        self.assertEqual((self.told(), phone.said()), ([], [voice_gateway.STOP_WHAT]))

    async def test_an_order_whose_first_half_she_has_answered_leaves_whole(self):
        half, rest = "빌드 탭에는 배포 말고", "테스트만 돌리라고 해"
        self.mind_.plans = {half: {"template": "recall", "say": "네?"}, f"{half} {rest}": order(rest)}
        self.clip_s = 0.25
        phone, _ = await self.afresh()
        await self.says(phone, half, 1.25, rest)
        self.assertEqual(phone.said()[0], "네?")
        self.assertEqual(self.told(), [f"{half} {rest}"], "the agent is not told half of it")

    async def test_a_sentence_over_a_video_after_one_heard_whole(self):
        (a, b), (c, d) = ("빌드 탭에", "테스트 돌리라고 해"), ("배포 탭에", "멈추라고 해")
        self.mind_.plans = {words: order(words) for words in (a, c, b, d, f"{a} {b}", f"{c} {d}")}
        phone, session = await self.afresh()
        await self.says(phone, a, 1.0, b)
        await session.video_reported(True)
        await self.says(phone, c, 1.0, d)
        self.assertEqual(self.told(), [f"{a} {b}", f"{c} {d}"])

    async def test_a_line_that_drops_while_his_second_half_is_recognised_runs_nothing(self):
        rest = "줄 필요 없어"
        self.mind_.plans = {words: order(words) for words in (self.A, f"{self.A} {rest}")}
        phone, session = await self.afresh()
        speaking = asyncio.create_task(self.says(phone, self.A, 1.0, rest))
        await self.until(lambda: self.handed)
        self.recognition_s = 1.5
        await self.until(lambda: session.vad.active)
        await self.until(lambda: not session.vad.active)
        await asyncio.sleep(0.2)
        speaking.cancel()
        self.assertTrue(session._transcribing)
        await phone.drop()
        await asyncio.sleep(0.6)
        self.assertEqual(self.told(), [], "he had said more, and nobody knows what")

    async def test_words_still_being_recognised_when_he_leaves_belong_to_nobody(self):
        self.recognition_s = 0.6
        for name, words, taps_again in (("he taps again", self.A, True), ("her name was in them", f"벨로디 {self.A}", False)):
            with self.subTest(name):
                self.mind_.plans = {self.A: order(self.A), words: order(self.A)}
                phone, session = await self.afresh()
                session.wake = True
                speaking = asyncio.create_task(self.says(phone, words, quiet=3.5))
                await self.until(lambda: session._transcribing)
                await phone.send(type="set_mode", mode="idle", reason="orb_tap_cancel")
                if taps_again:
                    await asyncio.sleep(0.4)
                    await phone.send(type="set_mode", mode="tap", reason="orb_tap")
                await speaking
                self.assertEqual((self.told(), self.handed, session.transcript), ([], [], []))
                self.assertEqual(session.mode, "tap" if taps_again else "idle")
                await phone.drop()

    async def test_no_piece_is_lost_when_the_detector_may_become_quicker_in_the_middle(self):
        parts = ("빌드 탭에 테스트 돌리고", "배포 탭은 멈추고", "끝나면 알려 달라고 해")
        self.mind_.plans = {words: order(words) for words in (parts[0], " ".join(parts[:2]), " ".join(parts))}
        for what in ("a video ends", "the playback reference appears"):
            with self.subTest(what):
                self.aecho = what == "a video ends"
                phone, session = await self.afresh()
                if self.aecho:
                    await phone.send(type="video", playing=True)
                speaking = asyncio.create_task(self.says(phone, parts[0], 1.0, parts[1], 0.8, parts[2]))
                await self.until(lambda: self.handed)
                await phone.send(**({"type": "video", "playing": False} if self.aecho else {"type": "aecho", "aecho": True}))
                await speaking
                self.assertEqual(self.handed[-1][1], " ".join(parts))
                await phone.drop()

    async def test_a_short_sound_counts_only_as_a_word_that_stands_alone_or_as_a_part_of_his_sentence(self):
        for parts, handed in (([("아멘", 0.3)], []), ([("네", 0.3)], ["네"]), ([("아멘", 0.3), 0.5, self.A], [f"아멘 {self.A}"]),
                              ([self.A, 0.6, ("꼭", 0.35)], [self.A, f"{self.A} 꼭"])):
            with self.subTest(parts=parts):
                self.mind_.plans = {self.A: order(self.A)}
                phone, _ = await self.afresh()
                await self.says(phone, *parts, quiet=1.5)
                self.assertEqual([text for _, text in self.handed], handed)
                await phone.drop()

    async def test_one_sentence_is_acted_on_once_even_if_two_requests_of_it_settle(self):
        first = Handed("빌드 돌려", 0.0)
        second = Handed("빌드 돌려", 0.0, sentence=first.sentence)
        with self.assertLogs("velody.handover", "ERROR"):
            first.settle()
            second.settle()
        self.assertEqual((first.whole.cancelled(), second.whole.cancelled()), (False, True))


class RandomSentencesTest(HandoverCase):
    """Sentences with random pauses, sounds without words between their pieces, and played models of random speed: every piece
    is ordered once and remembered once, and nothing is left held. Before a sentence owned its sound, 18 of 84 of them had an
    order carried out twice."""

    WORDS = ("사과", "바나나", "포도", "수박", "참외", "딸기", "자두", "살구", "키위", "망고", "레몬", "라임")

    async def sentences(self, seed, count=2):
        rng = random.Random(seed)

        def write(messages):
            heard = self.mind_.heard(messages)
            if "news of work he handed over" in heard:
                return [{"say": "끝났어요."}]
            told = [{"template": COMMAND}, {"action": {"order": heard}, "say": "네, 전할게요."}]
            return told if rng.random() < 0.55 else [{"requests": 2, "template": "time"}, {"say": "세 시예요."}, *told]

        stream_role, synthesize = self.mind_.stream_role, self.deps.synthesize

        def slowly_written(*args, **how):
            time.sleep(rng.choice((0, 0, 0.1, 0.3, 0.8)))
            yield from stream_role(*args, **how)

        async def slowly_spoken(text):
            await asyncio.sleep(rng.choice((0, 0.05, 0.3)))
            return await synthesize(text)

        self.mind_.write, self.mind_.stream_role, self.deps.synthesize = write, slowly_written, slowly_spoken
        kept = []
        self.deps.memory = self.actions.deps.memory = SimpleNamespace(
            record=lambda role, text, *a, **k: role == "user" and kept.append(text), apply_corrections=lambda t: t,
            recent_transcript=lambda n: "", card_context=lambda *a, **k: "", agent_context=lambda n: "", distill=lambda: None)
        for _ in range(count):
            names, parts, since = rng.sample(self.WORDS, rng.choice((2, 3))), [], 9.0
            for name in names:
                parts.append((f"빌드 탭에 {name} 전해", rng.choice((0.35, 0.8, 1.2) if since < 1.2 else (0.8, 1.2))))
                since = round(rng.choice((0.45, 0.55, 0.7, 0.9, 1.0, 1.1, 1.3, 1.5, 1.8, 2.1)) + rng.random() * 0.1, 3)
                parts.append(since)
                if rng.random() < 0.5:
                    after = round(rng.uniform(0.4, 1.6), 3)
                    parts += [(NOISE, 0.35), after]
                    since += 0.35 + after
            with self.subTest(seed=seed, parts=parts):
                self.actions.phones.clear(), self.actions._late.clear(), self.pitches.clear(), self.orders.clear(), kept.clear()
                self.recognition_s, self.clip_s = rng.choice((0.1, 0.2, 0.4)), rng.choice((0.3, 0.8, 1.6))
                phone, session = await self.conversation(rng.choice(("tap", "continuous")))
                await self.says(phone, *parts, quiet=2.0)
                await self.until(lambda: not session.busy_actions and session._sentence is None and not session._speak_lock.locked(), 12)
                await asyncio.sleep(0.4)
                for where, texts in (("ordered", self.told()), ("remembered", kept)):
                    self.assertEqual({name: " ".join(texts).count(name) for name in names}, dict.fromkeys(names, 1), f"{where}: {texts}")
                self.assertEqual((session.busy_actions, session.held, session.context["working"], session.question), (0, False, [], None))
                await phone.drop()


for seed in range(6):
    setattr(RandomSentencesTest, f"test_every_piece_is_ordered_once_{seed}", lambda self, seed=seed: self.sentences(seed))


class SpeakingTest(HandoverCase):
    async def test_nothing_is_spoken_while_he_speaks_however_long_nor_between_two_halves(self):
        self.recognition_s = 0.5
        for mode, checked in (("continuous", False), ("tap", True)):  # an early hold ends the look-ahead that knows he is saying words
            with self.subTest(mode, checked=checked):
                phone, session = await self.afresh(mode)
                self.deps.is_check = lambda text: checked  # as in service, a long sentence is recognised while he says it
                speaking = asyncio.create_task(self.says(phone, ("아주 긴 문장", 8.5)))
                await self.until(lambda: session.vad.active)
                telling = asyncio.create_task(session.report("다 됐어요."))
                await self.until(lambda: "다 됐어요." in phone.said(), 14)
                began = time.monotonic()
                ended, = await speaking
                await telling
                self.assertGreater(began - ended, 0.4 + 0.5 + WINDOW_S, "she waits for the end of his sentence, until it is known what "
                                   "he said, and until he has not gone on")
                await phone.drop()

    async def test_the_answer_to_the_whole_is_not_held_up_by_the_one_to_its_half(self):
        half, rest = "오늘 뭐 했더라", "아니 어제 뭐 했더라"
        self.mind_.plans = {half: {"template": "recall", "say": "산책하셨어요."}, f"{half} {rest}": {"template": "recall", "say": "영화 보셨어요."}}
        synthesize = self.deps.synthesize

        async def slowly(text):
            await asyncio.sleep(0.8)
            return await synthesize(text)

        self.deps.synthesize = slowly
        phone, session = await self.conversation("tap")
        speaking = asyncio.create_task(self.says(phone, half, 0.8, rest))
        await self.until(phone.said, 8)
        began = time.monotonic()
        ended = (await speaking)[-1]
        self.assertEqual(phone.said(), ["영화 보셨어요."])
        self.assertLess(began - ended, 1.75, "0.7 s to the hand-over, 0.8 s to synthesize, and nothing else")

    async def test_steady_noise_does_not_silence_her(self):
        phone, session = await self.conversation()
        rng = np.random.default_rng(1)

        async def fan():
            while True:
                await phone.ws.send(f32_to_pcm16((0.05 * rng.standard_normal(FRAME_SAMPLES)).astype(np.float32)))
                await asyncio.sleep(FRAME_S)

        noise = asyncio.create_task(fan())
        await self.until(lambda: session.vad.active)
        start = time.monotonic()
        telling = asyncio.create_task(session.report("다 됐어요."))
        await self.until(lambda: session.clip_playing, 9)
        self.assertTrue(session.vad.active)
        self.assertLess(time.monotonic() - start, 6.0)
        noise.cancel()
        telling.cancel()

    async def test_the_answer_to_half_a_sentence_is_never_said_while_he_goes_on(self):
        half, rest = "오늘 뭐 했더라", "아니 어제 뭐 했더라"
        self.mind_.plans[half] = {"template": "recall", "say": "산책하셨어요."}
        self.mind_.plans[f"{half} {rest}"] = {"template": "recall", "say": "영화 보셨어요."}
        phone, _ = await self.conversation("tap")
        slow = self.deps.synthesize

        async def synthesize(text):
            await asyncio.sleep(0.5)  # it is ready when he has gone on
            return await slow(text)

        self.deps.synthesize = synthesize
        await self.says(phone, half, 1.0, rest)
        self.assertEqual(self.spoken[:1], ["산책하셨어요."], "it was ready to be said")
        self.assertEqual(phone.said(), ["영화 보셨어요."])
        self.assertEqual([ask for _, ask, _ in self.stage.of("show")], [f"{half} {rest}"], "the screen is drawn for the whole sentence only")


    async def test_an_older_answer_is_not_said_between_two_halves(self):
        self.mind_.plans = {words: order(words) for words in ("빌드 돌려", "빌드 돌려 달라고 전해")}
        phone, session = await self.conversation("tap")
        speaking = asyncio.create_task(self.says(phone, "빌드 돌려", 1.0, "달라고 전해"))
        await self.until(lambda: self.handed)
        telling = asyncio.create_task(session.report("다 됐어요."))
        await self.until(lambda: session.clip_playing, 8)
        began = time.monotonic()
        _, ended = await speaking
        await telling
        self.assertGreater(began, ended, "she waits until he has said the whole of it")

    async def test_a_television_holds_one_answer_back_once_and_does_not_end_it(self):
        self.clip_s = 2.0  # the second piece is being said when the talk pauses and goes on
        phone, session = await self.conversation()
        talk = asyncio.create_task(self.says(phone, *[(NOISE, 3.5), 0.8] * 5))
        await self.until(lambda: session.vad.active)
        voice_ = answer.Voice(self.actions, session, passing=True)
        clips, play_clip = [], session.play_clip
        session.play_clip = lambda audio, said: clips.append(said) or play_clip(audio, said)
        start, begins = time.monotonic(), []
        for sentence in ("찾아봤어요.", "내일은 맑아요.", "모레는 비가 와요."):
            voice_.add(sentence)
            await self.until(lambda: sentence in phone.said(), 12)
            begins.append(time.monotonic() - start)
        self.assertTrue(await voice_.done())
        self.assertEqual(phone.said(), ["찾아봤어요.", "내일은 맑아요.", "모레는 비가 와요."])
        self.assertLess(begins[0], 6.0)
        self.assertLess(begins[2], 11.0, "it is waited for once, not again for each piece")
        self.assertEqual(clips, ["찾아봤어요.", "찾아봤어요.", "내일은 맑아요.", "모레는 비가 와요."], "said again only where the talk broke in first")
        self.assertEqual([line.given for role, line in session.transcript if role == "assistant"], [True] * 3, "each is heard to its end")
        talk.cancel()

    async def test_she_speaks_after_15_s_although_somebody_talks_on(self):
        self.mind_.write = lambda messages: [{"template": "none"}]
        phone, session = await self.conversation()
        talk = asyncio.create_task(self.says(phone, *[part for n in range(8) for part in ((f"뉴스 {n}", 2.0), 0.8)], quiet=0.5))
        await self.until(lambda: session.vad.active)
        start = time.monotonic()
        telling = asyncio.create_task(session.report("다 됐어요."))
        await self.until(lambda: session.clip_playing, 19)
        self.assertGreater(time.monotonic() - start, 14.0)
        self.assertLess(time.monotonic() - start, 17.0)
        talk.cancel(), telling.cancel()

    async def test_a_song_with_words_holds_her_back_for_5_s(self):
        phone, session = await self.conversation()
        await session.video_reported(True)
        song = asyncio.create_task(self.says(phone, *[("사랑했던 날들", 2.0), 0.9] * 6, quiet=0.5))
        await self.until(lambda: session.vad.active)
        start = time.monotonic()
        telling = asyncio.create_task(session.report("다 됐어요."))
        await self.until(lambda: session.clip_playing, 16)
        self.assertLess(time.monotonic() - start, 7.5)
        song.cancel(), telling.cancel()

    async def test_his_words_cut_what_she_says_into_a_television(self):
        self.clip_s = 6.0
        phone, session = await self.conversation()
        talk = asyncio.create_task(self.says(phone, (NOISE, 8.0), 0.5, ("잠깐만", 1.0), quiet=4.0))
        await self.until(lambda: session.vad.active)
        telling = asyncio.create_task(session.report("다 됐어요."))
        await self.until(lambda: session.clip_playing, 9)
        await telling
        self.assertFalse(next(line for role, line in session.transcript if role == "assistant").given, "he spoke into it")
        talk.cancel()

    async def test_he_begins_while_she_waits_for_haru(self):
        phone, session = await self.conversation()
        speaking = asyncio.create_task(self.says(phone, 0.5, "잠깐만"))

        async def haru_talks():
            while time.monotonic() < start + 1.0:
                session.assistant_last_voice = session.deps.clock()
                await asyncio.sleep(0.05)

        start = time.monotonic()
        talking = asyncio.create_task(haru_talks())
        await asyncio.sleep(0.05)
        telling = asyncio.create_task(session.report("다 됐어요."))
        await self.until(lambda: session.clip_playing, 8)
        began = time.monotonic()
        ended, = await speaking
        await asyncio.gather(talking, telling)
        self.assertGreater(began, ended)

    async def test_haru_does_not_speak_for_half_a_sentence_in_the_place_of_the_synthesizer(self):
        half, rest = "오늘 뭐 했더라", "아니 어제 뭐 했더라"

        async def fails(text):
            await asyncio.sleep(0.5)
            raise RuntimeError("no voice")

        for synthesize in (fails, None):
            with self.subTest(synthesizer="down" if synthesize else "none"):
                self.mind_.plans = {half: {"template": "recall", "say": "산책하셨어요."}, f"{half} {rest}": {"template": "recall", "say": "영화 보셨어요."}}
                self.actions.phones.clear(), self.mind_.minds.clear()
                self.deps.synthesize = synthesize
                phone, session = await self.conversation("tap")
                reports, open_haru = [], session.open_haru

                async def opened(report=None, **how):
                    if report:
                        reports.append((report, session.boss_goes_on()))
                    await open_haru(report=report, **how)

                session.open_haru = opened
                await self.says(phone, half, 1.0 if synthesize else 1.2, rest)
                if synthesize:
                    self.assertEqual(reports, [("영화 보셨어요.", False)])
                else:
                    self.assertEqual(reports, [("산책하셨어요.", False), ("영화 보셨어요.", False)])
                    self.assertIn("you already answered", self.mind_.minds[-1], "she has answered the first half, and the mind knows it")
                await phone.drop()


class EffectsTest(ActionsCase):
    """The rule of ``handover`` stands on a wait in front of each effect. Here is one answer of every template, so that a
    new template, or an effect without its wait, is noticed."""

    # Said while a song plays, these are its switch and need no action of the mind.
    BARE = ("꺼", "그만", "멈춰")
    HARMLESS = ("working", "floor", "location", "place", "place_at", "words", "words_at")  # the request itself, whose turn it is to speak, where he is, that he has spoken
    SCREEN = {"screen": {"ask": "보여 줄 것", "data": {"값": 1}}}
    ANSWERS = {
        "chat": [{}, {"say": "새 버전이 나왔어요. 지금 업데이트할까요?"}], "recall": [SCREEN, {"say": "새 버전이 나왔어요. 지금 업데이트할까요?"}], "time": [SCREEN], "screen": [SCREEN], "weather": [{"facts": [fact("weather")]}],
        "schedule": [{"facts": [fact("calendar", when="오늘")]}],
        "rex_status": [{"facts": [fact("tabs")]}],
        "unable": [{"question": {"text": text, "buttons": [{"label": "네", "answer": "그렇게 해 줘"}, {"label": "아니요", "answer": "아니"}]}}
                   for text in ("메모로 남길까요?", "새 버전으로 지금 업데이트할까요?")],
        "research": [{"facts": [fact("look_up", question="에펠탑 높이")]}, {"facts": [fact("memory")], "action": {"order": "에펠탑 높이 조사해 줘"}}],
        COMMAND: [{"action": {"order": "빌드 탭에 테스트 돌리라고 해"}}, {"action": {"order": "빌드 탭에 배포하라고 해"}}, {"action": {"order": "다운로드 폴더에서 계약서 찾아 줘"}}],
        "job": [{"action": {"stop": 1}}], "allow": [{"action": {"means": "mail", "on": True}}], "dev": [{"action": {"order": "시계 글자를 키워 줘"}}],
        "music": [{"action": {"do": "stop"}}, {"action": {"do": "play"}}, {"action": {"do": "wish", "text": "글자를 더 크게"}}, {"facts": [fact("songs", query="겨울 노래")], "action": {"do": "play"}}],
        "song": [{"action": {"do": "make"}}], "clear": [{"action": {"do": "clear"}}],
        "memory": [{"action": {"remember": "내일 저녁 약속이 있어"}}, {"action": {"correct": True}}],
        "approve": [{"action": {"target": "update"}}], "reject": [{"action": {"target": "pending"}}],
        "explain": [{"wait": "에펠탑, 설명을 준비할게요.", "facts": [fact("look_up", question="에펠탑이 왜 서 있는지")]}, {"kept": 1}],
        "speech": [{"speech": {"names": [], "to": "우리 팀원들", "occasion": "회의"}}],
        "archive": [{"facts": [fact("archive")]}],
        "later": [{"action": {"do": "add", "order": "약 먹기", "remind": True, "when": {"in": 30}}}, {"action": {"do": "add", "order": "사진 정리해 줘", "when": {"every": 60}}}],
        "navigate": [{"action": {"to": "서울역"}}],
        "none": [],
    }
    WORDS = {"chat": "오늘 좀 피곤하네", COMMAND: "빌드 탭에 테스트 돌리라고 해", "dev": "시계 글자를 키워 줘", "memory": "내일 저녁 약속이 있어 기억해 줘",
             "approve": "지금 업데이트해", "research": "에펠탑 높이 조사해 줘", "job": "그거 그만해", "allow": "이제 메일 읽어도 돼", "speech": "회의 시작하는데 우리 팀원들한테 인사 한마디 해 줘",
             "later": "30분 뒤에 약 먹으라고 알려 줘"}

    def setUp(self):
        super().setUp()
        for name, value in (("destination", {"name": "서울역", "lat": 37.55, "lon": 126.97}), ("fetch", navigation.Route([(37.6, 127.0), (37.55, 126.97)], 600.0))):
            patch = mock.patch.object(navigation, name, return_value=value)
            patch.start()
            self.addCleanup(patch.stop)

    def test_nothing_happens_for_any_template_before_the_sentence_is_over(self):
        self.assertEqual(set(self.ANSWERS), set(answer.TEMPLATES), "a new template needs its answer here")
        cases = [(template, plan, plan["action"]["order"] if template == COMMAND and "탭" not in str(plan) else self.WORDS.get(template, "그거 해 줘"), True) for template, answers in self.ANSWERS.items() for plan in answers]
        cases += [(template, {}, words, False) for words in self.BARE for template in ("none", "chat")]

        async def side_by_side():
            return await asyncio.gather(*(self.waits(*case) for case in cases), return_exceptions=True)

        for (template, plan, words, _), broken in zip(cases, asyncio.run(side_by_side())):
            with self.subTest(template, words=words, **plan):
                if broken is not None:
                    raise broken

    async def waits(self, template, plan, words, acts):
        """``acts``: something does happen once the sentence is over."""
        kept, asked = [], []
        memory = SimpleNamespace(record=lambda *a, **k: kept.append(a), detect_correction=lambda text: ("리센스", "리센느"),
                                 learn_correction=lambda *a: kept.append(a), agent_context=lambda n: "기억", hush=lambda *a: kept.append(a),
                                 keep_task=lambda *a: None, archive=lambda *a: {"talks": [], "tasks": []})
        roles = FakeRoles(**{"template": template, "say": "네, 그래요.", **plan})
        lane = self.make(roles=roles, stage=FakeStage({"web": "자료"}), devloop=FakeDevLoop(), memory=memory,
                         agent=FakeAgent(heard=asked), diary=Diary())
        lane.watch_dev = lambda: None
        lane.agent.running = True
        job = lane.agent.start("사진 정리해 줘", "\n보스의 부탁(음성): 사진 정리해 줘\n")
        if template == "allow":
            means.PATH.unlink(missing_ok=True)
        lane.state["lessons"] = [{"key": "k1", "title": "에펠탑", "ask": "에펠탑이 왜 서 있는지", "day": "2026-12-23"}]
        session = self.phone(lane, held=template != "chat", location=HOME)
        session.music_playing = words in self.BARE or plan.get("action", {}).get("do") == "wish"
        session.called = True
        tracks = [{"id": "snow1aaa", "title": "Snowman", "artist": "Sia", "duration_ms": 1000}]
        lane.offer(session, "action", question="틀까요?", buttons=[actions.YES, actions.NO], tracks=tracks, run=lambda phone: lane.play(phone, tracks, "눈"),
                   again=answer.Question("틀까요?", [actions.YES, actions.NO], [None, None]))

        def effects():
            return repr((lane.stage.sent, session.sent, session.questions, lane.music.prepared, getattr(lane.music, "queries", []), asked, kept,
                         lane.devloop.decisions, lane.devloop.task.request, session.mode, getattr(session, "steered", []), job.state, template == "allow" and means.PATH.exists(),
                         {key: value for key, value in lane.state.items() if key not in self.HARMLESS},
                         {key: value for key, value in session.context.items() if key not in self.HARMLESS}))

        session.transcript.append(("user", words))
        before = effects()
        handed = Handed(words, 0.0, words=words)

        async def work():
            handed.enter()
            await lane.on_user_text(session, words)

        working = asyncio.create_task(work())
        for _ in range(8):  # an effect may come late
            await asyncio.sleep(0.1)
            self.assertEqual(effects(), before)
        self.assertTrue(roles.minds, "the mind has answered")
        handed.settle()
        for _ in range(100):
            if effects() == before:
                await asyncio.sleep(0.02)
        if acts:
            self.assertNotEqual(effects(), before, "and then it is done")
        working.cancel()


    def test_the_word_that_bridges_a_look_up_is_counted_from_its_beginning(self):
        async def look_up():
            lane = self.make({**LOOK_UP, "wait": "찾아볼게요."}, stage=FakeStage({"web": "330미터"}, delay=0.2))
            session = self.phone(lane)
            handed = Handed("에펠탑 높이가 얼마야", 0.0)

            async def work():
                handed.enter()
                await lane.on_user_text(session, handed.text)

            working = asyncio.create_task(work())
            await asyncio.sleep(0.6)
            handed.settle()
            await working
            return session.acks

        with mock.patch.object(answer, "WAIT_S", 0.5):
            self.assertEqual(asyncio.run(look_up()), [], "0.2 s of looking up needs no bridge, however long he might have gone on before")


class SaysMoreTest(HandoverCase):
    """What he adds while his order is being carried out may refine it. It does not end it (his words of 2026-12-23, 19:42)."""

    ORDER, MORE, AGAIN = "쿠바투라는 가수가 있어", "오이 그룹이야.", "호위, 호위 그룹."
    FOUND = {"id": "M9G4guYg-i8", "title": "Angel Bite", "artist": "TXT", "duration_ms": 180000}

    async def asyncSetUp(self):
        await super().asyncSetUp()
        self.search_s, self.finds = 2.5, {self.ORDER: [self.FOUND], self.AGAIN: []}
        self.mind_.plans = {self.ORDER: {"template": "music", "facts": [fact("songs", query="쿠바투 엔젤 바이트")], "action": {"do": "play"}, "say": "네, 틀게요."},
                            self.MORE: {"template": "chat", "instead": 1, "say": "아, 그룹이군요."},
                            self.AGAIN: {"template": "music", "instead": 1, "facts": [fact("songs", query="호위 그룹 쿠바투 엔젤 바이트")], "action": {"do": "play"}, "say": "찾지 못했어요."},
                            "아니 됐어": {"template": "chat", "instead": 1, "say": "네."}}

        async def curate(session, query, text, declined=(), count=6, alone=False):
            tracks = self.finds[text]
            await asyncio.sleep(self.search_s if text == self.ORDER else 0.3)
            return "", bool(tracks), [dict(track) for track in tracks]

        self.actions.curate = curate

    def played(self, phone):
        return phone.music("play")

    async def test_more_about_an_order_does_not_end_it(self):
        for more, songs, self.search_s in ((self.MORE, [self.FOUND["id"]], 2.5), (self.AGAIN, [self.FOUND["id"]], 2.5), ("아니 됐어", [], 4.0)):
            for mode in ("tap", "continuous"):
                with self.subTest(more, mode=mode):
                    phone, _ = await self.afresh(mode)
                    await self.says(phone, self.ORDER, 2.2, more, quiet=5.0)
                    self.assertEqual([text for _, text in self.handed], [self.ORDER, more])
                    self.assertEqual(self.played(phone), songs)
                    if more == self.AGAIN:
                        self.assertLessEqual(set(phone.said()), {"네, 틀게요."}, "what his order has found counts")
                    await phone.drop()

    async def test_a_better_song_takes_the_place_of_the_first(self):
        self.finds[self.AGAIN] = [{**self.FOUND, "id": "better"}]
        phone, _ = await self.afresh()
        await self.says(phone, self.ORDER, 2.2, self.AGAIN, quiet=4.5)
        self.assertEqual(self.played(phone), ["better"])

    async def test_what_he_adds_after_the_song_has_begun_does_not_take_it_away(self):
        self.search_s = 0.2
        phone, session = await self.afresh()
        await self.says(phone, self.ORDER, quiet=3.5)
        await session.music_reported(False)
        await self.says(phone, self.AGAIN, quiet=3.5)
        self.assertEqual((self.played(phone), session.context["now_playing"]), ([self.FOUND["id"]], self.FOUND["id"]))
        self.assertEqual(getattr(self.actions.music, "queries", []), [], "nothing else is looked for with half a name")


class SideTalkTest(HandoverCase):
    """Whom he spoke to is decided about his whole sentence (``side_talk``)."""

    async def test_whose_words_they_were_is_told_once_and_of_all_of_them(self):
        half, rest = "그건 형이", "먼저 먹었잖아"
        whole = f"{half} {rest}"

        async def ear(text, turns, music):
            return False

        self.deps.for_her = ear
        for reason, template, hers in (("orb_long_press", "chat", True), ("phone", "none", False)):
            with self.subTest(reason):
                kept = []
                self.deps.memory = self.actions.deps.memory = SimpleNamespace(
                    record=lambda role, text, *a, **k: role == "user" and kept.append(text), apply_corrections=lambda t: t,
                    recent_transcript=lambda n: "", card_context=lambda *a, **k: "", agent_context=lambda n: "", distill=lambda: None)
                self.mind_.plans = {words: {"template": template} for words in (half, whole)}
                phone, session = await self.afresh("tap")
                await phone.send(type="set_mode", mode="continuous", reason=reason)
                await asyncio.sleep(0.2)
                session.side.for_her_at = session.side.pressed_at = session.deps.clock() - (0 if hers else 99)
                session.side.aside_at = None if hers else session.deps.clock()
                await self.says(phone, half, 1.0, rest)
                self.assertEqual([text for _, text in self.handed], [half, whole])
                self.assertEqual((kept, [line for _, line in session.transcript]), ([whole], [whole]) if hers else ([], []))
                shown = {e["seq"]: e["text"] for e in phone.events if e["type"] == "user_text"}
                self.assertEqual([text for text in shown.values() if text], [whole] if hers else [])
                self.assertEqual((session.side.waiting, session.side.unsettled, session.side.undecided), ([], [], False))
                await phone.drop()


class ButtonTest(HandoverCase):
    """What cannot be undone needs a button, however early or in how many pieces his words arrive. The rules of ``consent`` are the real ones."""

    DEPLOY = "빌드 탭에 배포하라고 해"
    weigh, harmless = staticmethod(consent.weigh), staticmethod(consent.harmless)

    @classmethod
    @contextlib.contextmanager
    def for_all(cls):
        with (mock.patch.object(voice_gateway, "MERGE_GAP_S", WINDOW_S), mock.patch.object(answer, "WAIT_S", 5.0),
              mock.patch.object(actions, "load_state", dict), mock.patch.object(actions, "save_state", lambda state: None)):
            yield

    async def asyncSetUp(self):
        await super().asyncSetUp()
        self.actions.observer = FakeTabs()

    async def test_no_question_is_put_and_nothing_is_done_for_half_an_order_and_words_do_not_approve_the_whole(self):
        self.mind_.plans = {self.DEPLOY: order(self.DEPLOY), "네": {"template": "approve", "action": {"target": "pending"}, "say": "네."}}
        phone, session = await self.afresh()
        speaking = asyncio.create_task(self.says(phone, self.DEPLOY, quiet=1.0))
        await self.until(lambda: self.handed)
        await asyncio.sleep(WINDOW_S - 0.1)
        self.assertEqual((phone.questions(), session.context.get("offers", {})), ([], {}), "he may still go on")
        await speaking
        await self.until(phone.questions)
        self.assertIn(self.DEPLOY, phone.questions()[0]["text"])
        await self.until(lambda: not session.clip_playing and not session.busy_actions)
        await self.says(phone, ("네", 0.5), quiet=2.5)
        self.assertEqual(self.told(), [], "a yes by voice does not deploy")
        await self.press(phone, actions.YES["answer"])
        await self.until(lambda: self.orders)
        self.assertEqual(self.told(), [self.DEPLOY])

    async def test_an_order_taken_back_in_the_pause_leaves_no_question(self):
        rest = "줄 필요 없어"
        self.mind_.plans = {self.DEPLOY: order(self.DEPLOY), f"{self.DEPLOY} {rest}": {"template": "recall", "say": "네, 그대로 뒀어요?"}}
        phone, session = await self.afresh()
        await self.says(phone, self.DEPLOY, 1.0, rest)
        self.assertEqual((self.told(), phone.questions(), session.context.get("offers", {})), ([], [], {}))

    async def test_a_harmless_order_is_weighed_as_he_finished_it(self):
        test, rest = "빌드 탭에 테스트 돌리라고 해", "그리고 배포하라고 해"
        self.mind_.plans = {test: order(test), f"{test} {rest}": order(f"{test} {rest}")}
        phone, _ = await self.afresh()
        await self.says(phone, test, 1.0, rest)
        self.assertEqual(self.told(), [], "harmless is only the first half of it")
        self.assertEqual(len(phone.questions()), 1)

    async def test_an_order_begun_over_a_video_is_put_to_him_first(self):
        """The video may have said it, although it is silent by the time the order is weighed."""
        test = "빌드 탭에 테스트 돌리라고 해"
        for playing, orders, questions in ((False, [test], 0), (True, [], 1)):
            with self.subTest(playing=playing):
                self.mind_.plans = {test: order(test)}
                phone, session = await self.afresh("continuous")
                session.called_at = -voice_gateway.CALL_WINDOW_S  # nobody has called her: then the words would be his
                await session.video_reported(playing)
                speaking = asyncio.create_task(self.says(phone, (test, 1.6)))
                await self.until(lambda: session.vad.active)
                await asyncio.sleep(1.2)  # a second of his words decides, or half of them
                await session.video_reported(False)
                await speaking
                self.assertEqual((self.told(), len(phone.questions())), (orders, questions))
                await phone.drop()


class CutShortTest(HandoverCase):
    """He speaks into what she is saying."""

    async def test_the_mind_sees_what_he_spoke_into_and_how_far_it_got(self):
        phone, session = await self.conversation()
        self.clip_s = 3.0
        telling = asyncio.create_task(session.report("빌드 탭과 배포 탭에서 두 가지 작업이 아직 끝나지 않고 돌아가는 중이에요"))
        await self.until(lambda: session.clip_playing)
        await self.says(phone, 0.8, "그거 다시 말해 줘")
        await telling
        conversation = self.mind_.minds[-1].rsplit("Recent talk:\n", 1)[1]
        self.assertRegex(conversation, r'^벨로디: 빌드 탭과 .*중이에요 \(cut off, he heard only "빌드 탭과[^"]*"\)\nHis words now: 그거 다시 말해 줘$')
        self.assertEqual([role for role, _ in session.transcript][:2], ["assistant", "user"])

    async def test_an_answer_he_has_hardly_heard_does_not_count_as_given(self):
        half, rest = "아까 뭐 한다고 했지", "그리고 지금 몇 시야"
        self.mind_.plans = {half: {"template": "recall", "say": "내일 아침에 병원에 가신다고 하셨어요."}}
        self.clip_s = 2.4
        phone, _ = await self.conversation("tap")
        await self.says(phone, half, 1.2, rest)
        asked = self.mind_.minds[-1]
        self.assertTrue(asked.endswith(f"{half} {rest}"))
        self.assertIn("cut off, he heard only", asked)
        self.assertIn("give it again from the start", asked)
        self.assertNotIn("do not answer it again", asked)

    async def test_an_order_after_a_question_she_has_answered_is_carried_out(self):
        half, rest = "지금 몇 시야", "빌드 탭에 테스트 돌리라고 해"
        self.mind_.plans = {half: {"template": "time", "say": "세 시예요."}, f"{half} {rest}": order(rest)}
        self.clip_s = 0.25
        phone, _ = await self.conversation("tap")
        await self.says(phone, half, 1.25, rest)
        self.assertEqual(phone.said()[0], "세 시예요.")
        self.assertEqual(self.told(), [rest], "the question is no part of the order")

    async def test_a_question_that_comes_up_in_his_pause_is_not_answered_by_his_second_half(self):
        half, rest = "빌드 탭은 끝났고", "그래 그렇게 해"
        self.clip_s = 0.25
        for answered in (True, False):
            with self.subTest(answered=answered):
                self.mind_.plans = {half: {"template": "recall", "say": "네, 끝났어요."} if answered else order(half)}
                self.handed.clear(), self.actions.phones.clear()
                phone, session = await self.conversation("tap")
                speaking = asyncio.create_task(self.says(phone, half, 1.25, rest))
                await self.until(lambda: phone.said() if answered else self.handed)
                asking = asyncio.create_task(session.ask("전부 지울까요?", [actions.YES, actions.NO]))
                await speaking
                self.assertFalse(asking.done(), "he had begun his sentence before he was asked")
                asking.cancel()
                await phone.drop()

    async def test_a_button_is_read_alone_when_its_question_came_from_a_sentence_in_two_halves(self):
        half, rest = "시간 알려 주고", "노래도 골라 줘"
        buttons = [{"label": "첫째", "answer": "첫째 노래로 해 줘"}, {"label": "둘째", "answer": "둘째 노래로 해 줘"}]
        self.mind_.plans = {half: {"template": "time", "say": "세 시예요."},
                            f"{half} {rest}": {"template": "recall", "say": "두 곡이 있어요.", "question": {"text": "무엇으로 할까요?", "buttons": buttons}}}
        self.clip_s = 0.25
        phone, _ = await self.conversation("tap")
        await self.says(phone, half, 1.25, rest)
        await self.until(phone.questions)
        await self.press(phone, "둘째 노래로 해 줘")
        await self.until(lambda: self.mind_.sentences()[-1] != f"{half} {rest}")
        self.assertEqual(self.mind_.sentences()[-1], "둘째 노래로 해 줘")

    async def test_without_a_playback_reference_nothing_is_said_before_he_has_finished(self):
        self.aecho = False
        half, rest = "시간 알려 주고 빌드 탭에 배포하라고 해", "줄 필요 없어"
        self.mind_.plans = {half: [{"requests": 2, "template": "time"}, {"say": "세 시예요."}, {"template": COMMAND},
                                   {"action": {"order": "빌드 탭에 배포하라고 해"}, "say": "네, 전할게요."}],
                            f"{half} {rest}": {"template": "recall", "say": "네, 그대로 둘게요?"}}
        phone, _ = await self.conversation("tap")
        await self.says(phone, half, 1.25, (rest, 0.6))
        self.assertEqual([text for _, text in self.handed], [half, f"{half} {rest}"], "his short second half is not taken for her echo")
        self.assertEqual(self.told(), [], "and takes the order back")

    async def test_a_yes_begun_over_a_video_is_no_answer(self):
        phone, session = await self.conversation()
        await session.video_reported(True)
        asking = asyncio.create_task(session.ask("전부 지울까요?", [actions.YES, actions.NO]))
        await self.until(phone.questions)
        speaking = asyncio.create_task(self.says(phone, "네", 0.9, ("좋아요", 1.6)))
        await self.until(lambda: session._sentence is not None and session._sentence.open)
        await self.until(lambda: session.vad.active)
        await session.video_reported(False)
        await speaking
        self.assertFalse(asking.done(), "the video may have said the yes")
        asking.cancel()

    async def test_a_yes_recognised_late_is_no_answer_to_a_question_in_the_pause(self):
        self.recognition_s = 0.9
        phone, session = await self.conversation("tap")
        speaking = asyncio.create_task(self.says(phone, "네", 0.9, "좋아요"))
        await self.until(lambda: session.vad.active)
        await self.until(lambda: not session.vad.active)
        asking = asyncio.create_task(session.ask("전부 지울까요?", [actions.YES, actions.NO]))
        await speaking
        self.assertFalse(asking.done(), "he began before he was asked")
        asking.cancel()

    async def test_a_stop_after_an_answer_leaves_the_question_and_the_answer_in_place(self):
        half = "지금 몇 시야"
        self.mind_.plans = {half: {"template": "time", "say": "세 시예요."}}
        self.clip_s = 0.25
        phone, session = await self.conversation("tap")
        await self.says(phone, half, 1.25, "그만")
        self.assertEqual(phone.said()[0], "세 시예요.")
        self.assertEqual([(e["text"], e["seq"]) for e in phone.events if e["type"] == "user_text"], [(half, 1), ("그만", 2)])
        self.assertEqual([line for role, line in session.transcript if role == "user"], [half, "그만"])

    async def test_a_clip_lost_with_the_line_is_not_in_the_conversation_twice(self):
        self.clip_s = 3.0
        phone, session = await self.conversation()
        telling = asyncio.create_task(self.actions.tell(session, "다 됐어요."))
        await self.until(lambda: session.clip_playing)
        await asyncio.sleep(0.4)
        await phone.drop()
        self.clip_s = 0.3
        await asyncio.sleep(0.3)
        back = await self.phone()
        await self.until(back.said, 3)
        await asyncio.sleep(0.8)
        self.assertEqual([line for role, line in self.session().transcript if role == "assistant"], ["다 됐어요."])
        self.assertEqual([line for role, line in session.transcript if role == "assistant" and session is not self.session()], [])
        telling.cancel()

    async def test_a_yes_said_as_the_question_begins_is_not_an_answer_to_it(self):
        text = "'빌드 탭에 테스트 돌리라고 해' 이렇게 할까요?"
        for share, agreed in ((0.0, False), (0.4, False), (0.9, True), (1.0, True)):
            question = answer.Question(text, [actions.YES, actions.NO], [mock.Mock(), None], mock.Mock(), kind="order", told="빌드 탭에 테스트 돌리라고 해")
            said = Said(text)
            said.piece, said.share = text, share
            _, session = await self.afresh()
            self.actions.offer(session, "action", question=text, buttons=question.buttons, run=question.does, again=question)
            turn = answer.Turn(template="approve", heard="네", words="네", on=question, turns=answer.merged([("user", "그거 해 줘"), ("assistant", said)]))
            self.assertIs(type(self.actions.decide(session, turn, question, True)), answer.Ready if agreed else answer.Question, share)

    async def test_the_answer_to_what_he_spoke_into_does_not_wait_for_the_window(self):
        self.mind_.plans = {"지금 몇 시야": {"template": "time", "say": "세 시예요."}}
        phone, session = await self.conversation("tap")
        self.clip_s = 3.0
        telling = asyncio.create_task(session.report("빌드 탭과 배포 탭에서 두 가지 작업이 아직 끝나지 않았어요."))
        await self.until(lambda: session.clip_playing)
        said = []
        send_json = session.send_json

        async def watched(data):
            if '"assistant_text"' in data:
                said.append(time.monotonic())
            await send_json(data)

        session.send_json = watched
        ended, = await self.says(phone, 0.8, "지금 몇 시야")
        await telling
        self.assertLess(said[0] - ended, 1.1, "0.7 s to the hand-over; the window would add another")


class HandedTest(unittest.IsolatedAsyncioTestCase):
    async def test_a_sentence_is_as_old_as_its_first_words_and_as_unsure_as_any_of_them(self):
        for answered in (False, True):
            first = Handed("네", 1.0, over_sound=True)
            if answered:
                first.speaks(Said("네?").give())
            whole = first.goes_on("좋아요", False)
            self.assertEqual((whole.began, whole.over_sound), (1.0, True), f"{answered=}")

    async def test_an_answer_cut_off_counts_as_not_given_although_another_was(self):
        request = Handed("하나", 0.0, words="하나")
        request.said = [Said("첫째.").give(), Said("둘째.")]
        self.assertIn("give it again from the start", answer.situation(answer.Turn(heard="하나 둘", ask="하나 둘", follows=request), {}))

    async def test_what_was_taken_back_says_nothing_however_late_its_voice_is_ready(self):
        request = Handed("하나", 0.0)
        request.withdraw()
        with self.assertRaises(asyncio.CancelledError):
            request.speaks(Said("첫째."))
        self.assertEqual(request.said, [])

    async def test_whether_words_are_a_request_by_themselves(self):
        for whole, texts in ((True, ("빌드 탭에 배포하라고 해", "내일 저녁 약속 기억해 줘", "테스트 돌려", "음악 꺼", "지금 몇 시야", "나 피곤해요")),
                             (False, ("빌드 탭에서 돌고 있는 테스트", "빌드 탭에는 배포 말고", "시간 알려 주고", "오늘은 이만", "노래", "이 카메라")),
                             (None, ("내일 비 와", "오늘 좀 피곤하네", "테스트 돌린다", "그리로 가자"))):
            for text in texts:
                self.assertIs(phrases.complete(text), whole, text)

    async def test_a_sentence_in_three_pieces_keeps_every_piece_and_every_answer(self):
        first = Handed("하나", 1.0, words="하나")
        first.speaks(Said("첫째.").give())
        second = first.goes_on("둘", False)
        second.words = "둘"
        second.speaks(Said("둘째."))
        third = second.goes_on("셋", False)
        self.assertEqual((third.follows.all_words, third.follows.answers), ("하나 둘", ["첫째.", "둘째."]))
        self.assertEqual([said.given for said in third.follows.answers], [True, False])


class HaruTest(HandoverCase):
    """Haru's own voice in the live conversation: numbered by its loudness, so that a missing frame is seen."""

    async def asyncSetUp(self):
        await super().asyncSetUp()
        self.voiced = 0  # frames Haru still has to say
        self.number = 0
        test = self

        class CountingHaru(Haru):
            async def step(self, frame):
                self.index += 1
                if not test.voiced:
                    return Frame(np.zeros(FRAME_SAMPLES, np.float32), "", self.index)
                test.voiced -= 1
                test.number += 1
                return Frame(tone(FRAME_S, 0.1 + 0.01 * test.number), "하", self.index)

        self.deps.haru_factory = CountingHaru
        small_talk = ("오늘 좀 피곤하네", "내일은 쉬어야지", "오늘 좀 피곤하네 내일은 쉬어야지")
        self.mind_.plans = {words: {"template": "chat"} for words in small_talk}

    def heard_numbers(self, phone):
        return [round((peak / 32767 - 0.1) * 100) for peak in phone.loud if peak]

    async def begins_to_talk(self, frames):
        self.voiced, self.number = frames, 0

    async def test_an_answer_withheld_during_a_slow_recognition_is_heard_from_its_first_word(self):
        self.recognition_s = 1.7
        phone, session = await self.conversation()
        arrivals = []

        async def send_audio(pcm):
            arrivals.append((time.monotonic(), any(pcm)))
            await type(session).send_audio(session, pcm)

        session.send_audio = send_audio
        speaking = asyncio.create_task(self.says(phone, "오늘 좀 피곤하네", quiet=6.0))
        await self.until(lambda: session.vad.active)
        await self.until(lambda: not session.vad.active)
        await self.begins_to_talk(22)
        await speaking
        self.assertEqual(self.heard_numbers(phone), list(range(1, 23)), "every frame of it, in order")
        # The phone keeps 1.2 s (9 frames) and drops the oldest of more (PcmJitterBuffer).
        waiting = most = 0.0
        last = arrivals[0][0]
        for at, _ in arrivals:
            waiting = max(0.0, waiting - (at - last) / FRAME_S) + 1
            most, last = max(most, waiting), at
        self.assertLessEqual(most, 8, "nothing of it is dropped on the phone")
        first = next(at for at, loud in arrivals if loud)
        self.assertGreater(most, 3, "it was withheld, and is sent a little ahead of its playing")

    async def test_small_talk_in_a_tap_turn_is_answered_by_her_when_haru_is_silent(self):
        self.mind_.plans["오늘 좀 피곤하네"] = {"template": "chat", "say": "푹 쉬세요."}
        for mode, talks, said in (("tap", False, ["푹 쉬세요."]), ("tap", True, []), ("continuous", False, [])):
            with self.subTest(mode, haru_talks=talks):
                phone, session = await self.afresh(mode)
                speaking = asyncio.create_task(self.says(phone, "오늘 좀 피곤하네", quiet=3.0))
                await self.until(lambda: session.vad.active)
                await self.until(lambda: not session.vad.active)
                if talks:
                    await self.begins_to_talk(8)
                spoken = []
                await self.until(lambda: session.clip_playing and not spoken.append(time.monotonic()), 2.0)
                ended, = await speaking
                clips = [text for text in phone.said() if text != "하" * len(text)]
                self.assertEqual((clips, self.heard_numbers(phone)[:8] == list(range(1, 9))), (said, talks))
                if said:
                    self.assertLess(spoken[0] - ended, voice_gateway.HARU_BEGINS_S + 0.4)
                await phone.drop()

    async def test_what_haru_began_before_his_words_is_no_answer_to_them(self):
        self.recognition_s = 0.05
        phone, session = await self.conversation()
        speaking = asyncio.create_task(self.says(phone, (NOISE, 0.3), 0.6, ("오늘 좀 피곤하네", 0.75), quiet=3.0))
        await self.until(lambda: session.vad.active)
        await self.begins_to_talk(30)  # it answers the noise, and is still at it when he is understood
        await self.until(lambda: self.handed, 6)
        self.assertLess(time.monotonic() - session._withheld_since, voice_gateway.WITHHELD_FRAMES * FRAME_S, "not the limit is what drops it")
        await speaking
        self.assertGreater(self.number, 20)
        self.assertEqual(self.heard_numbers(phone), [], "neither from its beginning nor from its middle")

    async def test_haru_does_not_begin_to_answer_while_he_goes_on(self):
        for self.recognition_s in (RECOGNITION_S, 0.9):
            with self.subTest("the first half is recognised " + ("in his pause" if self.recognition_s < 0.5 else "after he has gone on")):
                self.actions.phones.clear(), self.stage.sent.clear()
                phone, session = await self.conversation()
                talking_over = []
                send_audio = session.send_audio

                async def watched(pcm):
                    if any(pcm) and session.vad.active:
                        talking_over.append(pcm)
                    await send_audio(pcm)

                session.send_audio = watched
                speaking = asyncio.create_task(self.says(phone, "오늘 좀 피곤하네", 1.1, "내일은 쉬어야지", quiet=4.0))
                await self.until(lambda: session.vad.active)
                await self.until(lambda: not session.vad.active)
                await self.until(lambda: session.vad.active)
                await asyncio.sleep(0.4)
                await self.begins_to_talk(12)  # invited by the first half, it begins in the middle of the second
                await speaking
                self.assertEqual(talking_over, [], "nothing is heard over his sentence")
                self.assertEqual(self.heard_numbers(phone), list(range(1, 13)), "it is heard once he has finished")
                self.assertEqual(len(self.stage.of("show")), 1, "small talk is drawn once, for the whole sentence")
                await phone.drop()

    async def test_harus_answer_to_the_whole_sentence_is_heard_from_its_first_word(self):
        # Haru answers half a second after he has stopped, before he is understood. He goes on before Haru's answer to the
        # first half may be heard, while it is heard, and while the rest of it, late, still waits.
        for self.recognition_s, pause in ((0.6, 0.95), (0.6, 1.3), (0.9, 1.7)):
            with self.subTest(pause=pause):
                self.actions.phones.clear()
                phone, session = await self.conversation()
                speaking = asyncio.create_task(self.says(phone, "오늘 좀 피곤하네", pause, "내일은 쉬어야지", quiet=4.0))
                for half in (1, 2):
                    await self.until(lambda: session.vad.active)
                    self.voiced = 0  # Haru stops when he goes on
                    await self.until(lambda: not session.vad.active)
                    heard = len(phone.loud)
                    await asyncio.sleep(0.13)
                    await self.begins_to_talk(15)
                await speaking
                after = [round((peak / 32767 - 0.1) * 100) for peak in phone.loud[heard:] if peak]
                self.assertEqual(after, list(range(1, 16)))
                await phone.drop()

    async def test_the_limit_of_what_is_withheld_does_not_silence_harus_next_answer(self):
        _, session = await self.conversation()
        session.vad.active, limit = True, voice_gateway.WITHHELD_FRAMES
        voiced, quiet = Frame(tone(FRAME_S, 0.2), "", 1), Frame(np.zeros(FRAME_SAMPLES, np.float32), "", 1)
        stale, answer_ = [voiced] * 3 + [quiet] * (limit - 2), [Frame(voiced.audio, "", n) for n in range(4)]
        for n, frame in enumerate([*stale, *answer_]):  # he is speaking all the while, and what he says is not known yet
            self.assertEqual(session.heard_from_haru(frame, 100.0 + n * FRAME_S), [])
        session.invited_at = now = 100.0 + (len(stale) + len(answer_)) * FRAME_S
        self.assertEqual(session.heard_from_haru(quiet, now), [*answer_, quiet], "all of it, and nothing of what was stale")

    async def test_a_late_answer_ends_when_he_speaks_into_it(self):
        self.recognition_s = 1.7
        phone, session = await self.conversation()
        speaking = asyncio.create_task(self.says(phone, "오늘 좀 피곤하네", 3.6, "내일은 쉬어야지", quiet=3.0))
        await self.until(lambda: session.vad.active)
        await self.until(lambda: not session.vad.active)
        await self.begins_to_talk(40)
        await self.until(lambda: phone.loud and max(phone.loud) > 0)
        await self.until(lambda: session.vad.active)
        await asyncio.sleep(0.05)
        heard = len(self.heard_numbers(phone))
        self.assertGreater(self.number, heard + 4, "part of what Haru said was still waiting")
        await asyncio.sleep(1.0)
        self.assertEqual(len(self.heard_numbers(phone)), heard, "what was still waiting is not played over him")
        await speaking
        self.assertEqual(len(self.heard_numbers(phone)), heard, "nor after his words")

    async def test_a_sound_without_words_does_not_end_a_late_answer(self):
        self.recognition_s = 0.9
        for self.aecho, sound in ((True, "a door"), (False, "her own echo")):
            with self.subTest(sound):
                self.actions.phones.clear()
                phone, session = await self.conversation()
                speaking = asyncio.create_task(self.says(phone, "오늘 좀 피곤하네", 2.4, (NOISE, 0.3), quiet=6.0))
                await self.until(lambda: session.vad.active)
                await self.until(lambda: not session.vad.active)
                await self.begins_to_talk(30)
                await self.until(lambda: session.vad.active)
                self.assertTrue(session._waiting, "it is late, and part of it is still on its way")
                self.assertEqual(bool(session._paused_at), self.aecho, "she does not fall silent at her own echo")
                await speaking
                self.assertEqual(self.heard_numbers(phone), list(range(1, 31)))
                await phone.drop()

    async def test_his_words_to_haru_are_answered_before_an_older_answer_is_said(self):
        phone, session = await self.conversation()
        speaking = asyncio.create_task(self.says(phone, "오늘 좀 피곤하네", quiet=5.0))
        await self.until(lambda: session.vad.active)
        telling = asyncio.create_task(session.report("다 됐어요."))
        await self.until(lambda: not session.vad.active)
        await self.begins_to_talk(18)
        await self.until(lambda: session.clip_playing, 8)
        self.assertEqual(self.heard_numbers(phone)[:18], list(range(1, 19)), "Haru's reply is heard to its end")
        await speaking
        await telling

    async def test_playing_a_late_answer_does_not_use_up_his_next_invitation(self):
        _, session = await self.conversation()
        voiced = Frame(tone(FRAME_S, 0.2), "", 1)
        session.invited_at = 99.0
        self.assertEqual(session.heard_from_haru(voiced, 100.0), [voiced])
        session.invited_at = 101.0  # he asks something else while that answer is still on its way to the phone
        await session.play_haru(voiced, 102.0)
        self.assertEqual(session.heard_from_haru(voiced, 103.5), [voiced], "Haru's answer to it is heard")

    async def test_nothing_of_a_late_answer_is_heard_over_a_long_sentence_of_his(self):
        self.recognition_s = 0.9
        self.deps.is_check = lambda text: False  # as in service, a long sentence is recognised while he says it
        phone, session = await self.conversation()
        speaking = asyncio.create_task(self.says(phone, "오늘 좀 피곤하네", 2.4, ("내일은 쉬어야지", 7.0), quiet=2.0))
        await self.until(lambda: session.vad.active)
        await self.until(lambda: not session.vad.active)
        await self.begins_to_talk(30)
        await self.until(lambda: session.vad.active)
        self.assertTrue(session._waiting, "it is late, and part of it is still on its way")
        await asyncio.sleep(0.05)
        heard, self.voiced = len(self.heard_numbers(phone)), 0
        await speaking
        self.assertEqual(len(self.heard_numbers(phone)), heard)

    async def test_what_haru_said_before_he_spoke_stands_before_his_words(self):
        phone, session = await self.conversation()
        speaking = asyncio.create_task(self.says(phone, "오늘 좀 피곤하네", 2.0, ("내일은 쉬어야지", 0.8)))
        await self.until(lambda: self.handed)
        await self.begins_to_talk(13)
        await speaking
        self.assertEqual([role for role, _ in session.transcript][:3], ["user", "assistant", "user"])

    async def test_a_sound_that_goes_on_stops_harus_late_answer_for_5_s_at_most(self):
        self.recognition_s = 0.9
        phone, session = await self.conversation()
        speaking = asyncio.create_task(self.says(phone, "오늘 좀 피곤하네", 2.4, (NOISE, 9.0)))
        await self.until(lambda: session.vad.active)
        await self.until(lambda: not session.vad.active)
        await self.begins_to_talk(30)
        await self.until(lambda: session._paused_at)
        start, heard = time.monotonic(), len(self.heard_numbers(phone))
        await self.until(lambda: len(self.heard_numbers(phone)) > heard + 5, 9)
        self.assertLess(time.monotonic() - start, 7.0)
        speaking.cancel()

    async def test_a_late_answer_is_played_to_its_end_when_the_microphone_falls_silent(self):
        self.recognition_s = 1.7
        phone, session = await self.conversation()
        speaking = asyncio.create_task(self.says(phone, "오늘 좀 피곤하네", quiet=2.6))
        await self.until(lambda: session.vad.active)
        await self.until(lambda: not session.vad.active)
        await self.begins_to_talk(12)
        await speaking
        self.assertLess(len(self.heard_numbers(phone)), 12, "part of it still waits when the last frame has been sent")
        await self.until(lambda: len(self.heard_numbers(phone)) == 12, 3)
        self.assertEqual(self.heard_numbers(phone), list(range(1, 13)))

    async def test_a_late_answer_ends_with_its_conversation_and_the_phone_is_told_so(self):
        self.recognition_s = 1.7
        for ends in ("idle", "a new tap", "a mute"):
            with self.subTest(ends):
                self.actions.phones.clear()
                phone, session = await self.conversation()
                speaking = asyncio.create_task(self.says(phone, "오늘 좀 피곤하네", quiet=6.0))
                await self.until(lambda: session.vad.active)
                await self.until(lambda: not session.vad.active)
                await self.begins_to_talk(40)
                await self.until(lambda: self.heard_numbers(phone))
                self.assertTrue(session._waiting, "part of it is still on its way")
                self.voiced = 0  # Haru itself says no more
                if ends == "idle":
                    await phone.send(type="set_mode", mode="idle", reason="orb_tap_cancel")
                elif ends == "a new tap":
                    await phone.send(type="set_mode", mode="tap", reason="orb_tap")
                else:
                    session.busy_actions += 1
                    await session.hold_haru()
                await self.until(lambda: session.mode == {"idle": "idle", "a new tap": "tap", "a mute": session.mode}[ends])
                await asyncio.sleep(0.25)  # what was on its way arrives
                heard = len(self.heard_numbers(phone))
                if ends == "idle":
                    speaking.cancel()  # the phone sends nothing more
                await asyncio.sleep(1.2)
                self.assertEqual(len(self.heard_numbers(phone)), heard, "nothing more of it is sent")
                self.assertEqual([e["state"] for e in phone.events if e["type"] == "state"][-1], session.state)
                self.assertEqual(session.state, {"idle": "idle", "a new tap": "listening", "a mute": "thinking"}[ends])
                speaking.cancel()
                await phone.drop()


if __name__ == "__main__":
    unittest.main()
