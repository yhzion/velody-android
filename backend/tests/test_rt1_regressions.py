"""Regressions from the first review of PR #92.

Each test names a behaviour that the review found wrong or unguarded: the name waking inside other
words, a machine or a screen read as a song, the fast song path taking any search hit, a question asked while
the conversation is live never being looked up, words that did not come through the microphone getting no
answer, and a stale song note staying in the conversation card. No model, no phone and no Haru is started.
"""

import asyncio
import sys
import time
import unittest
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import actions as real_actions
import phrases
import router as real_router
from test_actions import ActionsCase, FakeMusic, FakeRoles, FakeSession, FakeStage, Intent, run
from voice_gateway import PhoneSession, STEER_S


class NameTest(unittest.TestCase):
    def test_other_words_that_fold_onto_the_name_do_not_wake_her(self):
        for text in ("베이스라인이 좋네", "서비스 라인업 공개", "아이스 라인", "온라인 게임"):
            with self.subTest(text=text):
                self.assertFalse(phrases.match_wake(text), text)

    def test_the_name_as_its_own_word_wakes_her(self):
        for text in ("헤이 슬라임", "슬라임", "슬라임이 뭐야?", "안녕 슬라임", "슬라임아 그만하자", "고마워 슬라임", "슬라임가 뭐야?", "슬라임를 불러 줘",
                       "좋아 슬라임, 날씨 알려줘", "헤이 슬라인"):
            with self.subTest(text=text):
                self.assertTrue(phrases.match_wake(text), text)

    def test_speaking_to_her_with_a_particle_is_heard_as_her_name(self):
        self.assertTrue(phrases.match_stop("슬라임아 그만하자"))
        self.assertTrue(phrases.match_stop("슬라임야 이제 그만 하자"))
        self.assertEqual(real_router._strip_wake("슬라임아 날씨 알려줘"), "날씨 알려줘")
        self.assertEqual(phrases.without_call("날씨 알려줘 슬라임"), "날씨 알려줘")
        self.assertEqual(phrases.without_call("좋아 슬라임, 날씨 알려줘"), "좋아, 날씨 알려줘")
        self.assertEqual(phrases.without_call("슬라임"), "")
        self.assertEqual(phrases.without_call("설정에서 슬라임에 버튼 추가해 줘"), "설정에서 슬라임에 버튼 추가해 줘", "a subject is kept")
        self.assertEqual(phrases.without_call("날씨 알려줘 slime"), "날씨 알려줘")
        self.assertEqual(phrases.without_call("날씨 알려줘 스라임"), "날씨 알려줘")
        self.assertEqual(phrases.without_call("좋아 스라임, 날씨 알려줘"), "좋아, 날씨 알려줘")
        self.assertEqual(phrases.without_call("Hey, Slime! 날씨 알려줘"), "날씨 알려줘")
        self.assertEqual(phrases.without_call("오늘 날씨 어때, 슬라임?"), "오늘 날씨 어때?")
        self.assertEqual(phrases.without_call("저기 슬라인, 노래 틀어 줘"), "저기, 노래 틀어 줘")
        self.assertEqual(phrases.without_call("오늘 날씨 어때?"), "오늘 날씨 어때?", "no call: the words stay")
        self.assertEqual(phrases.without_call("초록 슬라임이 나타났다"), "초록 슬라임이 나타났다", "the name inside a sentence is no call")
        self.assertEqual(real_router._strip_wake("슬라임이 뭐야?"), "슬라임이 뭐야?", "a question about her keeps its subject")
        self.assertEqual(real_router._strip_wake("슬라임은 버튼을 추가해 줘"), "슬라임은 버튼을 추가해 줘")

    def test_adding_a_song_is_not_a_request_to_change_the_app(self):
        self.assertIsNone(real_router._rule_dev("슬라임아, 하나 추가해 줘", phrases.normalize("슬라임아, 하나 추가해 줘")))
        self.assertIsNotNone(real_router._rule_dev("슬라임, 슬라임에 버튼을 추가해 줘",
                                                   phrases.normalize("슬라임, 슬라임에 버튼을 추가해 줘")))


class MusicRuleTest(unittest.TestCase):
    def rule(self, text):
        return real_router._rule_music(text, phrases.normalize(text))

    def test_a_machine_a_screen_and_hearing_are_not_songs(self):
        for text in ("소리가 잘 안 들려", "에어컨 틀어 줘", "TV 틀어 줘", "디스플레이 밝기 좀 줄여 줘", "내 말 들려?", "유튜브 틀어 줘",
                     "일정이 틀어졌어", "재생에너지 뉴스 알려 줘", "안 틀어"):
            with self.subTest(text=text):
                self.assertIsNone(self.rule(text), text)

    def test_words_without_a_music_noun_are_left_to_the_model(self):
        # a rule cannot tell a song from a boiler: "밤편지 틀어 줘" and "보일러 틀어 줘" both wait for the model
        for text in ("밤편지 틀어 줘", "보일러 틀어 줘", "가습기 틀어 줘", "물 틀어 놨어", "뉴스 들려줘", "오늘 일정 들려줘",
                     "이야기 하나 들려줘", "게임 플레이 방법 알려 줘", "재생 에너지가 뭐야", "플레이스토어 업데이트 확인해 줘"):
            with self.subTest(text=text):
                self.assertIsNone(self.rule(text), text)
        for text in ("틀어줘", "다시 재생해줘", "노래 틀어줘", "신나는 노래 틀어줘"):
            with self.subTest(text=text):
                self.assertEqual(self.rule(text).args.get("action"), "play", text)


class SongChoiceTest(ActionsCase):
    """Which song plays is the model's decision. An earlier fast path took the first upload whose title held the
    boss's words: it played a news clip for a singer, split 'Shape of You' into a singer and a song, and brought back
    a refused song from another upload."""

    def test_every_play_request_asks_the_model_once_for_the_songs(self):
        class Model(FakeRoles):
            def __init__(self):
                super().__init__()
                self.roles = []

            def call_role(self, role, messages, max_tokens=600, json_mode=False):
                self.roles.append(role)
                return super().call_role(role, messages, max_tokens, json_mode)

        model = Model()
        model.songs = [{"title": "밤편지", "artist": "아이유"}]
        model.named = True
        class Music(FakeMusic):
            def search(self, query, limit=5):
                return [{"id": "iu1aaaaaa", "title": "아이유 밤편지 [가사/Lyrics]", "artist": "fan", "duration_ms": 200000}] if "밤편지" in query else []

        a = self.make(roles=model, music=Music())
        session = FakeSession()
        unknown, named, tracks = run(a.curate(session, "아이유 밤편지", "아이유 밤편지 노래 틀어 줘"))
        self.assertEqual((unknown, named, [t["title"] for t in tracks]), ("", True, ["밤편지"]))
        self.assertEqual(model.roles, ["quick"], "one model call chooses the song: no path skips it")


class EarlyHoldTest(unittest.TestCase):
    def test_nothing_holds_a_continuous_conversation_while_the_boss_is_still_speaking(self):
        for text in ("오늘 날씨 어때?", "작업 현황 보고해 줘"):
            session = PhoneSession.__new__(PhoneSession)
            session.mode, session.early_held, session.held = "continuous", False, False
            session.deps = SimpleNamespace(is_check=lambda said: True)
            run(session.hold_if_checked(text))
            self.assertFalse(session.early_held, text)


class SteeringTest(unittest.TestCase):
    def session(self):
        session = PhoneSession.__new__(PhoneSession)
        session.steering = []
        return session

    def test_a_note_is_news_for_a_while_and_then_dropped(self):
        session = self.session()
        session.steer("노래가 재생되기 시작했다")
        self.assertIn("재생되기 시작했다", session.steered())
        session.steering[0] = (time.time() - STEER_S - 1, session.steering[0][1])
        self.assertEqual(session.steered(), "")


class LiveConversationTest(ActionsCase):
    def live(self):
        session = FakeSession()
        session.haru = object()  # the conversation is live
        return session

    def test_small_talk_while_live_stays_with_the_speech_model(self):
        a = self.make(Intent("chat"))
        session = self.live()
        run(a.on_user_text(session, "오늘 기분이 좋네"))
        self.assertFalse(session.held)
        self.assertEqual(session.reports, [])

    def test_words_that_did_not_come_through_the_microphone_are_answered(self):
        a = self.make(Intent("chat"))
        session = self.live()
        session.context["touched"] = ["재밌네요"]
        session.context["unheard"] = "재밌네요"
        run(a.on_user_text(session, "재밌네요"))
        self.assertTrue(session.reports, "a touched or injected line is answered, Haru never heard it")

    def test_no_action_holds_the_live_conversation_and_tap_mode_still_holds(self):
        session = self.live()
        run(self.make(Intent("music", "노래 틀어 줘", args={"action": "play", "query": "노래"})).on_user_text(session, "노래 틀어 줘"))
        self.assertFalse(session.held, "the conversation stays open while a song is looked for")
        session = FakeSession()
        session.mode = "tap"
        run(self.make(Intent("music", "노래 틀어 줘", args={"action": "play", "query": "노래"})).on_user_text(session, "노래 틀어 줘"))
        self.assertTrue(session.held, "one question and one answer: Haru waits")

    def test_the_mark_of_typed_words_sticks_to_those_words_only(self):
        a = self.make(Intent("none"))
        session = self.live()
        session.context["unheard"] = "버려진 줄"
        run(a.on_user_text(session, "버려진 줄"))
        a = self.make(Intent("chat"))
        run(a.on_user_text(session, "오늘 기분이 좋네"))
        self.assertEqual(session.reports, [], "spoken small talk while live stays with the speech model")


if __name__ == "__main__":
    unittest.main()
