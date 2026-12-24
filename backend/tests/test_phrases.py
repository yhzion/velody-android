import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import phrases


WAKE_POSITIVES = [
    "헤이 벨로디",
    "헤이 벨로디야",
    "에이 벨로디",
    "헤이벨로디",
    "hey velody",
    "Hey, Velody!",
    "HEY VELODY",
    "벨로디야",
    "벨로디 안녕",
    "벨로디",
    "헤이 벨로디, 오늘 날씨 어때?",
    "벨로디! 노래 틀어줘",
    "벨로디야 뭐 해?",
    "벨로디야! 세션 브리핑해줘",
    "헤이 베로디",
    "헤이 벨로지",
    "벨로디 노래 틀어줘",
    "벨로디 기능 넣어줘",
    "야, 헤이 벨로디",
    "날씨 알려줘 벨로디",
    "헤이 멜로디",
    "헤이 멜로디! 노래 틀어줘",
    "에이 멜로디",
    "hey melody",
    "멜로디야 뭐 해?",
    "멜로디, 날씨 알려줘",
    "멜로디",
]

WAKE_NEGATIVES = [
    "이 노래 멜로디가 좋다",
    "멜로디가 참 예뻐",
    "그 노래 멜로디 뭐야?",
    "이거 무슨 멜로디야?",
    "오늘 서울 날씨 어때?",
    "세션 상태 브리핑해줘",
    "노래 틀어줘",
    "멜로디 편곡하는 법 알려줘",
    "멜로디 좋은 노래 틀어줘",
    "헤이",
    "헤이 삼촌",
    "그만하자",
    "잘 자",
    "hey there",
    "에이 삼촌",
    "the melody is nice",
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
    "이제 그만하자",
    "자, 오늘은 그만하자",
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
        for heard in ("멜로디", "밸로디", "베로디", "빌로디", "벨로지", "벨로리", "Velody", "vellody"):
            self.assertEqual(phrases.normalize(heard), "벨로디", heard)
        self.assertEqual(phrases.normalize("Hey, Velody!"), "헤이벨로디")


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

    def test_what_noise_and_television_become_is_no_request(self):
        for text in ("시청해주셔서 감사합니다.", "자막 제공 및 자막 제공 및 광고를 포함하고 있습니다.", "으 으 으 으 으 으", "PUSH PUSH PUSH",
                     "Mm-hmm.", "Oh-ho-ho!", "아...", "탑2.268.278.268.278.268.268.278.275.278.268.27"):
            self.assertTrue(phrases.is_hallucination(text), text)
        for text in ("응", "어", "네", "Kpop", "2 곱하기 3은?", "다음 다음 곡"):
            self.assertFalse(phrases.is_hallucination(text), text)


class SpokenTest(unittest.TestCase):
    def test_identifiers_are_never_said(self):
        """All of these were said aloud on 2026-12-22, or stood in the facts Velody speaks from."""
        cases = {
            "그 외는 찾는 중이고, #41·#39·#37은 PR을 열어 완료했어요.": "그 외는 찾는 중이고, PR을 열어 완료했어요.",
            "벨로디 v1.0.5 확인은 기다리고 있어요.": "벨로디 확인은 기다리고 있어요.",
            "REX_AUDIO_MIC·rexAudioMic 남은 사용처를 정리 중이에요.": "남은 사용처를 정리 중이에요.",
            "backend/tests/test_a.py를 고쳤어요.": "고쳤어요.",
            "커밋 0ee3e39가 들어갔어요.": "커밋 들어갔어요.",
            "**굵게** `코드` https://a.b/c 끝": "굵게 코드 끝",
            "PR 51을 합쳤고 이슈 41번은 남았어요.": "합쳤고 남았어요.",
        }
        for text, expected in cases.items():
            self.assertEqual(phrases.spoken(text), expected)
        for text in ("YouTube와 GitHub, 1/3 정도예요.", "첫 곡은 (여자)아이들의 노래예요.", "영하 3도, 3-4시쯤 A/B 중에요.", "이슈 3가지와 PR 2개가 있어요."):
            self.assertEqual(phrases.spoken(text), text)

    def test_the_same_sentence_is_not_said_twice_in_a_row(self):
        before = "6곡 골라 뒀어요. 첫 곡은 Supernova예요. 틀어 드릴까요?"
        self.assertEqual(phrases.not_yet_said(before, before), "")
        self.assertEqual(phrases.not_yet_said("6곡 골라 뒀어요. 첫 곡은 APT예요. 틀어 드릴까요?", before), "첫 곡은 APT예요. 틀어 드릴까요?")
        self.assertEqual(phrases.another(("네.", "좋아요."), "네."), "좋아요.")

    def test_speech_is_synthesized_a_breath_at_a_time(self):
        text = ("지금 대전은 맑고 7도예요. 그리고 백업 정리가 어디까지 지울지 보스의 결정을 기다리고 있는데, 첫 번째는 바로 지워도 안전한 것만, "
                "두 번째는 검토가 필요한 것까지예요.")
        pieces = phrases.breaths(text)
        self.assertEqual(" ".join(pieces), text)
        self.assertEqual(pieces[0], "지금 대전은 맑고 7도예요.", "the boss waits for the first piece only")
        self.assertLess(max(map(len, pieces)), 60)
        self.assertEqual(phrases.breaths("네, 껐어요."), ["네, 껐어요."])

    def test_a_numbered_choice_is_understood(self):
        for text, nth in (("첫 번째 걸로 해 줘", 0), ("두 번째", 1), ("응 2번으로 할게", 1), ("벨로디, 세 번째!", 2)):
            self.assertEqual(phrases.nth_choice(text), nth, text)
        for text in ("첫 번째 곡 제목이 뭐야", "이번 주 날씨", "두 번 말했어", "이번 걸로 해"):
            self.assertIsNone(phrases.nth_choice(text), text)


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
            "헤이 벨로디 신나는 노래 틀어줘": "신나는 노래 틀어줘",
            "헤이 벨로디": "",
            "에이 벨로디!": "",
        }
        for text, expected in cases.items():
            self.assertEqual(phrases.strip_wake(text), expected, text)
        self.assertIsNone(phrases.strip_wake("날씨 알려줘"))

    def test_telling_velody_not_to_stop_is_not_a_stop(self):
        for text in ("연속 대화 중지하지 마", "그만하지 마", "대화 끝내지 마세요"):
            self.assertFalse(phrases.match_stop(text), text)


class NumbersTest(unittest.TestCase):
    def test_a_number_said_in_another_way_is_the_same_number(self):
        for said, words in (("끝자리 4721이요.", "끝자리 사칠이일이야"), ("4721", "사칠 이일"), ("사칠이일이에요", "4721"), ("6시 10분", "여섯 시 십 분"),
                            ("2만 5천 원", "이만 오천 원"), ("25,000원", "2만 5천원"), ("12시", "열두 시"), ("120개", "백이십 개"), ("010 1234", "공일공 일이삼사"),
                            ("네, 이 일은 기억할게요.", "이거 기억해")):
            self.assertFalse(phrases.misquotes(said, words), (said, words))

    def test_another_number_is_noticed(self):
        for said, words in (("5711으로요", "사칠이일인 거"), ("4711", "4721"), ("사칠일일", "사칠이일"), ("끝자리 사칠인 거", "사칠이일인 거"), ("472", "사칠이일"), ("7시", "여섯 시"), ("3만 원", "이만 원"), ("4721", "내 차 번호")):
            self.assertTrue(phrases.misquotes(said, words), (said, words))


if __name__ == "__main__":
    unittest.main()