import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import phrases


WAKE_POSITIVES = [
    "헤이 벨로디",
    "헤이 멜로디",
    "헤이 벨로디야",
    "에이 벨로디",
    "헤이벨로디",
    "hey velody",
    "hey melody",
    "벨로디야",
    "벨로디 안녕",
    "헤이 벨로디, 오늘 날씨 어때?",
    "헤이 멜로디! 노래 틀어줘",
    "Hey, Velody!",
    "HEY MELODY",
    "에이 멜로디",
    "벨로디야 뭐 해?",
    "벨로디야! 세션 브리핑해줘",
    "헤이 밸로디",
    "헤이 베로디",
    "헤이 벨로지",
    "야, 헤이 벨로디",
]

WAKE_NEGATIVES = [
    "이 노래 멜로디가 좋다",
    "멜로디가 참 예뻐",
    "그 노래 멜로디 뭐야?",
    "오늘 서울 날씨 어때?",
    "세션 상태 브리핑해줘",
    "노래 틀어줘",
    "벨로디 노래 틀어줘",
    "내가 벨로디야?",
    "멜로디 편곡하는 법 알려줘",
    "헤이",
    "헤이 삼촌",
    "그만하자",
    "잘 자",
    "hey there",
    "에이 삼촌",
    "벨로디",
    "the melody is nice",
    "벨로디 기능 넣어줘",
    "에이 그만해",
    "멜로디스트",
]

STOP_POSITIVES = [
    "그만하자",
    "그만할게",
    "연속 대화 중지",
    "연속 대화 꺼",
    "대화 끝",
    "이따 다시 부를게",
    "나중에 부를게",
    "이제 됐어 고마워",
    "헤이 벨로디 그만하자",
    "잘 자",
    "수고했어 벨로디",
    "그만하자.",
    "헤이 벨로디, 그만할게!",
    "수고했어 멜로디",
    "연속 대화 꺼줘",
    "대화 끝!",
    "이따 다시 부를게.",
    "나중에 부를게!",
    "잘 자.",
    "그만하자 벨로디",
    "벨로디야 그만할게",
    "대화는 여기까지",
]

STOP_NEGATIVES = [
    "그만 좀 기다려",
    "이 작업 그만하자고 세션에 전해줘",
    "멈추지 말고 계속해",
    "그만하자고 세션에 말해줘",
    "노래 그만 틀어줘",
    "세션 상태 브리핑해줘",
    "잘 자는지 확인해줘",
    "잘 자랐네",
    "대화 끝내고 다른 거 하자",
    "연속 대화 시작해",
    "이따 다시 불러줘",
    "나중에 부를게라고 세션에 전해줘",
    "그만두고 다른 거 할래",
    "오늘 수고했어",
    "안녕히 가세요",
    "고마워",
    "이제 됐어 이거 세션에 보내줘",
    "잘 자고 일어나서 브리핑해줘",
    "그만하자고 했잖아",
    "계속해",
    "음악 꺼줘",
]


class NormalizeTest(unittest.TestCase):
    def test_lowercases_and_strips_punctuation_and_whitespace(self):
        self.assertEqual(phrases.normalize("  헤이,  벨로디!! "), "헤이벨로디")
        self.assertEqual(phrases.normalize("그만 좀 기다려."), "그만좀기다려")
        self.assertEqual(phrases.normalize("HEY  VELODY"), "헤이벨로디")
        self.assertEqual(phrases.normalize(""), "")

    def test_maps_common_stt_confusions(self):
        self.assertEqual(phrases.normalize("멜로디"), "벨로디")
        self.assertEqual(phrases.normalize("밸로디"), "벨로디")
        self.assertEqual(phrases.normalize("베로디"), "벨로디")
        self.assertEqual(phrases.normalize("빌로디"), "벨로디")
        self.assertEqual(phrases.normalize("벨로지"), "벨로디")
        self.assertEqual(phrases.normalize("벨로리"), "벨로디")
        self.assertEqual(phrases.normalize("Hey, Melody!"), "헤이벨로디")
        self.assertEqual(phrases.normalize("hey  velody"), "헤이벨로디")
        self.assertEqual(phrases.normalize("velodi"), "벨로디")


class WakeTest(unittest.TestCase):
    def test_wake_positives(self):
        for text in WAKE_POSITIVES:
            with self.subTest(text=text):
                self.assertTrue(phrases.match_wake(text))

    def test_wake_negatives(self):
        for text in WAKE_NEGATIVES:
            with self.subTest(text=text):
                self.assertFalse(phrases.match_wake(text))


class PhantomTest(unittest.TestCase):
    def test_phrases_recognition_invents_from_noise_are_dropped_only_when_said_alone(self):
        for text in ("Thank you.", "감사합니다.", "Okay.", "Whew.", "you", "다음 영상에서 만나요!"):
            self.assertTrue(phrases.is_hallucination(text), text)
        for text in ("감사합니다 벨로디, 음악 꺼 줘", "오늘 날씨 어때?", "Thank you so much for the music"):
            self.assertFalse(phrases.is_hallucination(text), text)


class StopTest(unittest.TestCase):
    def test_stop_positives(self):
        for text in STOP_POSITIVES:
            with self.subTest(text=text):
                self.assertTrue(phrases.match_stop(text))

    def test_stop_negatives(self):
        for text in STOP_NEGATIVES:
            with self.subTest(text=text):
                self.assertFalse(phrases.match_stop(text))


    def test_request_spoken_with_the_wake_call_is_kept(self):
        cases = {
            "헤이 벨로디, 날씨 알려줘": "날씨 알려줘",
            "벨로디야 오늘 기분 어때?": "오늘 기분 어때?",
            "헤이 멜로디 신나는 노래 틀어줘": "신나는 노래 틀어줘",
            "헤이 벨로디": "",
            "에이 벨로디!": "",
        }
        for text, expected in cases.items():
            self.assertEqual(phrases.strip_wake(text), expected, text)
        self.assertIsNone(phrases.strip_wake("날씨 알려줘"))

    def test_telling_velody_not_to_stop_is_not_a_stop(self):
        for text in ("연속 대화 중지하지 마", "그만하지 마", "대화 끝내지 마세요"):
            self.assertFalse(phrases.match_stop(text), text)


if __name__ == "__main__":
    unittest.main()