"""Regressions from the first review of PR #92.

Each test names a behaviour that the review found wrong or unguarded: the name waking inside other
words, the fast song path taking any search hit, a live conversation held while the boss still speaks,
and a stale song note staying in the conversation card. No model, no phone and no Haru is started.
"""

import sys
import time
import unittest
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import phrases
from test_actions import ActionsCase, FakeMusic, FakeRoles, FakeSession, run
from voice_gateway import PhoneSession, STEER_S


class NameTest(unittest.TestCase):
    def test_other_words_that_fold_onto_the_name_do_not_wake_her(self):
        for text in ("멜로디가 좋네", "이 멜로디 어디서 들었는데", "멜로디 라인 공개", "주멜로디"):
            with self.subTest(text=text):
                self.assertFalse(phrases.match_wake(text), text)

    def test_the_name_as_its_own_word_wakes_her(self):
        for text in ("헤이 벨로디", "벨로디", "벨로디가 뭐야?", "안녕 벨로디", "벨로디야 그만하자", "고마워 벨로디", "벨로디가 뭐야?", "벨로디를 불러 줘",
                       "좋아 벨로디, 날씨 알려줘", "헤이 멜로디"):
            with self.subTest(text=text):
                self.assertTrue(phrases.match_wake(text), text)

    def test_speaking_to_her_with_a_particle_is_heard_as_her_name(self):
        self.assertTrue(phrases.match_stop("벨로디야 그만하자"))
        self.assertTrue(phrases.match_stop("벨로디야 이제 그만 하자"))
        self.assertEqual(phrases.without_call("날씨 알려줘 벨로디"), "날씨 알려줘")
        self.assertEqual(phrases.without_call("좋아 벨로디, 날씨 알려줘"), "좋아, 날씨 알려줘")
        self.assertEqual(phrases.without_call("벨로디"), "")
        self.assertEqual(phrases.without_call("설정에서 벨로디에 버튼 추가해 줘"), "설정에서 벨로디에 버튼 추가해 줘", "a subject is kept")
        for whole in ("벨로디 탭에 테스트 돌리라고 해", "벨로디 프로젝트에서 웹 어셈블리 쓸 데 있어", "우리 벨로디 앱 어때"):
            self.assertEqual((phrases.without_call(whole), phrases.strip_wake(whole)), (whole, None), "the thing of that name")
        self.assertEqual(phrases.without_call("헤이 벨로디 탭 닫아 줘"), "탭 닫아 줘")
        self.assertEqual(phrases.without_call("날씨 알려줘 velody"), "날씨 알려줘")
        self.assertEqual(phrases.without_call("날씨 알려줘 벨로지"), "날씨 알려줘")
        self.assertEqual(phrases.without_call("좋아 베로디, 날씨 알려줘"), "좋아, 날씨 알려줘")
        self.assertEqual(phrases.without_call("Hey, Velody! 날씨 알려줘"), "날씨 알려줘")
        self.assertEqual(phrases.without_call("오늘 날씨 어때, 벨로디?"), "오늘 날씨 어때?")
        self.assertEqual(phrases.without_call("저기 벨로리, 노래 틀어 줘"), "저기, 노래 틀어 줘")
        self.assertEqual(phrases.without_call("오늘 날씨 어때?"), "오늘 날씨 어때?", "no call: the words stay")
        self.assertEqual(phrases.without_call("초록 벨로디가 나타났다"), "초록 벨로디가 나타났다", "the name inside a sentence is no call")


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
        self.assertEqual((unknown, named, [t["title"] for t in tracks if "id" in t]), ("", True, ["밤편지"]))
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


if __name__ == "__main__":
    unittest.main()
