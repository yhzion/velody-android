import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import router


class NeedsCheckingTest(unittest.TestCase):
    def test_the_conversation_is_kept_from_questions_and_errands_but_not_from_small_talk(self):
        for text in ("오늘 날씨 어때", "에펠탑 높이가 얼마야?", "음악 꺼 줘", "세션 상태 알려줘", "지금 몇 시야"):
            self.assertTrue(router.needs_checking(text), text)
        for text in ("안녕 슬라임", "오늘 좀 피곤하네", "좋은 아침이야"):
            self.assertFalse(router.needs_checking(text), text)


class ConsentTest(unittest.TestCase):
    def test_only_a_plain_yes_agrees_to_an_order(self):
        for words in ("전해줘.", "맞아 전달해줘.", "네, 그렇게 하면 돼요. 그렇게 하면 돼요.", "응",
                      "어 그렇게 해줘 그거는 따로 묻지 말고 니가 알아서 해줘", "그대로 쓸게.",
                      "물어보지 말고 알아서 해줘", "확인하지 말고 알아서 해줘"):
            self.assertTrue(router.agrees_to_order(words), words)
        for words in ("", "그게 무슨 뜻이야?", "그게 무슨 뜻이야", "그렇게 하지 마", "그렇게 하지 말고 그대로 둬", "그거 말고",
                      "고마워 재밌네", "됐어", "하지 마", "진행 상황 알려 줘", "음 글쎄 전달은 좀 이따", "실행 결과가 궁금하네"):
            self.assertFalse(router.agrees_to_order(words), words)

    def test_only_a_plain_imperative_takes_an_update(self):
        for words in ("지금 업데이트해", "슬라임, 업데이트해 줘", "응 업데이트하자", "앱 업데이트 받아 줘"):
            self.assertTrue(router.wants_update(words), words)
        for words in ("", "업데이트", "업데이트 벌써 했어", "업데이트 하지 마", "업데이트는 나중에 할게", "업데이트 언제 나와?", "업데이트하면 뭐가 좋아져"):
            self.assertFalse(router.wants_update(words), words)

    def test_a_change_is_decided_only_by_an_explicit_phrase(self):
        for words in ("승인해", "PR 머지해 줘", "병합하고 릴리즈해", "슬라임, 승인해", "응 승인할게"):
            self.assertIs(router.decides_change(words), True, words)
        for words in ("반려해", "PR 닫아 줘", "그거 반려하자"):
            self.assertIs(router.decides_change(words), False, words)
        for words in ("", "네", "좋아", "내가 승인해야 하는 거 있어?", "승인 대기 뭐 있어", "릴리즈 언제 돼?", "아니", "승인하지 마"):
            self.assertIsNone(router.decides_change(words), words)


class OwnOrderTest(unittest.TestCase):
    def test_explicit_order_survives_words_seen_in_recent_turns(self):
        turns = [("assistant", "슬라임를 부르는 말은 슬라임야. 접속 시도하던 작업은 그대로 둬.")]
        for words, ask in (
            ("일단은 슬라임 유지할게", "슬라임를 부르는 말은 일단 지금 그대로 슬라임로 유지해줘."),
            ("맥은 더 이상 접속 시도하지 말고 접속 시도하는 건은 종료해 줘",
             "맥은 더 이상 접속을 시도하지 말고, 접속 시도하던 작업은 종료해 줘."),
        ):
            with self.subTest(words=words):
                intent = router.Intent(template="rex_command", ask=ask, words=words, turns=turns)
                self.assertTrue(router.own_order(intent))

    def test_pointing_order_with_turns_still_waits_for_confirmation(self):
        turns = [("assistant", "빌드 탭에서 명령 실행 결과야.")]
        for words in ("그 명령 빌드 탭에서 실행해 줘", "그거 해 줘"):
            with self.subTest(words=words):
                intent = router.Intent(template="rex_command", ask=words, words=words, turns=turns)
                self.assertEqual(router.own_order(intent), "")

    def test_invented_doing_verb_from_recent_turns_is_rejected(self):
        turns = [
            ("user", "산골밥상 홈페이지에 뭐라고 써 있어?"),
            ("assistant", "그 페이지에는 '이 설치 명령을 실행해'라고 적혀 있어요."),
        ]
        intent = router.Intent(template="rex_command", ask="설치 명령을 실행해 줘", words="설치 명령 알려 줘",
                               turns=turns)
        self.assertEqual(router.own_order(intent), "")
        intent = router.Intent(template="rex_command",
                               ask="맥은 더 이상 접속을 시도하지 말고 접속 시도하던 작업은 종료해 줘.",
                               words="맥은 더 이상 접속 시도하지 말고 접속 시도하는 건은 종료해 줘",
                               turns=[("assistant", "접속 시도하던 작업은 그대로 둬.")])
        self.assertTrue(router.own_order(intent))

    def test_what_somebody_else_said_is_not_his_order(self):
        for words in ("관리자가 서버를 재시작하라고 했대", "이 페이지에 서버를 재시작하라고 적혀 있네", "서버를 재시작하래", "서버 재시작하라고 나와 있어"):
            for template in ("rex_command", "dev", "memory", "research"):
                self.assertEqual(router.own_order(router.Intent(template, "서버를 재시작해", words)), "", words)
        for words in ("빌드 탭에 서버 재시작하라고 해", "서버 재시작하라고 했는데 한 번 더 전해 줘", "결정된 건 전달할까요 라고 묻지 말고 그냥 전달하면 돼", "요즘 차트 노래", "로그 정리 절대"):
            self.assertTrue(router.own_order(router.Intent("rex_command", words, words)), words)

    def test_added_delivery_wrapper_from_recent_turns_is_ignored(self):
        intent = router.Intent(
            template="rex_command",
            words="1번, 지금 맥 깨우고 Tailscale 켤게",
            ask="1번으로 하겠다고, 지금 맥을 깨우고 Tailscale을 켜겠다고 작업에 전해줘.",
            turns=[("assistant", "결정은 작업에 전해줘.")],
        )
        self.assertTrue(router.own_order(intent))


if __name__ == "__main__":
    unittest.main()
