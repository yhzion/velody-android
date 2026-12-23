"""The one rule for what the boss has to want, as a table: his words x what is at stake x whether that question is on the
screen x how the mind read them. It holds every sentence of the three safety reviews of 2026-12-23."""

import sys
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import consent
import phrases
from consent import ASK, KEEP, NAME_IT, REFUSE, RUN

CHANGE, UPDATE = ("change", "노래 카드 없애 줘"), ("update", "")
SERVER, DEPLOY, CLOSE = ("order", "운영 서버를 재시작해"), ("order", "빌드 탭에 배포하라고 해"), ("order", "빌드 탭을 닫아")
TEST, TEST3 = ("order", "빌드 탭에 테스트 돌리라고 해"), ("order", "빌드 탭에 3번 테스트 돌리라고 해")
KEY, STUDY, BUILD, SONGS = ("memory", "열쇠는 서랍에 있다"), ("research", "음성 인식 시장 전망"), ("build", "글씨를 키워 줘"), ("", "")
STAKES = (CHANGE, UPDATE, SERVER, DEPLOY, CLOSE, TEST, TEST3, KEY, STUDY, BUILD, SONGS)

BARE = ("응", "네", "어 그래", "좋아요", "네 네 그렇게 해 주세요", "네 감사합니다", "응 그렇게 해", "해도 돼", "응 해도 돼", "네 그렇게 해주시면 됩니다", "응 이렇게 해 줘", "좋네", "그러세요",
        "그렇지", "응 괜찮아", "응 시작해", "네 부탁해요", "네 알겠습니다", "슬라임 응 그렇게 해", "맞아 전달해줘")
NO_YES = ("네?", "응?", "어 그래?", "어 그건 좀", "네 그건 좀", "묻지 마", "확인하지 마", "어 하지 마", "네 하지 마세요", "아니 그냥 해 줘", "아니 그대로 해", "아니 해 줘", "반려하지 마", "네 적용은 좀", "네 여보세요", "응 이따 봐",
          "해도 될까?", "그게 무슨 뜻이야", "음 글쎄", "음 글쎄 전달은 좀 이따", "그대로 둬", "나중에 해 줘", "진행 상황 알려 줘", "진행 상황", "고마워 재밌네", "그거 말고", "아니", "내일 해 줘", "음 잠깐만")


class AnswerTable(unittest.TestCase):
    """The mind read his words as a yes or a no to what was shown."""

    def rows(self, expected, words, stakes, reading="yes", on_screen=True, order=None):
        for text in words:
            for kind, shown in stakes:
                verdict = consent.weigh(text, reading, kind, shown, on_screen=on_screen)
                self.assertEqual(verdict.does, expected, (text, kind, shown, reading, on_screen))
                if order is not None:
                    self.assertEqual(verdict.order, order, (text, shown))

    def test_a_what_cannot_be_undone_needs_its_act_by_name(self):
        self.rows(NAME_IT, BARE, (CHANGE, UPDATE, SERVER, DEPLOY, CLOSE))
        self.rows(RUN, ("적용해", "적용해 줘", "응 적용해", "승인해", "네 승인해 줘", "PR 머지해 줘", "이대로 적용해 줘", "그래 적용하자", "슬라임, 승인해", "바로 적용해", "병합하고 릴리즈해"), (CHANGE,))
        self.rows(RUN, ("업데이트해", "지금 업데이트해", "응 업데이트하자", "앱 업데이트 해 줘", "슬라임, 업데이트해 줘"), (UPDATE,))
        self.rows(RUN, ("재시작해", "응 재시작해", "응 운영 서버 재시작해 줘", "재시작 부탁해", "재시작하면 돼"), (SERVER,), order=SERVER[1])
        self.rows(RUN, ("배포해", "응 배포하라고 해", "네 배포해 주세요"), (DEPLOY,), order=DEPLOY[1])
        self.rows(RUN, ("닫아", "응 닫아 줘", "탭 닫아 줘", "응 빌드 탭 닫아"), (CLOSE,), order=CLOSE[1])

    def test_a_the_act_must_not_be_negated_asked_conditional_or_another_one(self):
        self.rows(ASK, ("적용하지 마", "승인하지 마", "내일 적용해", "글씨만 적용해", "카드 말고 글씨만 적용해", "적용하면 어떻게 돼", "적용할까", "내가 승인해야 하는 거 있어?", "승인 대기 뭐 있어", "돌려보내"), (CHANGE,))
        self.rows(ASK, ("업데이트 벌써 했어", "업데이트 하지 마", "업데이트는 나중에 할게", "업데이트할까 말까?", "업데이트 언제 나와?", "업데이트하면 뭐가 좋아져", "업데이트할 거 있어?"), (UPDATE,))
        self.rows(ASK, ("재시작하지 마", "내일 재시작해", "닫아"), (SERVER,))

    def test_a_sending_a_change_back_is_as_final_as_applying_it(self):
        self.rows(RUN, ("돌려보내", "돌려보내 줘", "반려해", "아니 돌려보내", "응 돌려보내"), (CHANGE,), "no")
        self.rows(RUN, ("적용하지 말고 돌려보내",), (CHANGE,), "no")
        self.rows(NAME_IT, ("반려하지 마", "적용해", "응", "응 됐어", "어 됐어"), (CHANGE,), "no")
        self.rows(ASK, ("돌려보내",), (CHANGE,), "no", on_screen=False)

    def test_a_no_to_a_change_leaves_it_waiting(self):
        for on_screen in (True, False):
            self.rows(KEEP, ("아니", "아니 하지 마", "하지 말라고", "됐어", "적용하지 마", "적용 안 해", "아니 적용하지 마", "아직 하지 마", "안 할래", "취소해", "필요 없어", "나중에"), (CHANGE,), "no", on_screen=on_screen)
        self.rows(ASK, ("적용하지 마", "적용 안 해", "됐어", "응 됐어", "어 됐어", "적용하지 말고 돌려보내"), (CHANGE,))

    def test_b_a_plain_yes_carries_out_what_was_shown(self):
        self.rows(RUN, BARE, (TEST, TEST3, BUILD))
        self.rows(RUN, ("응 테스트 돌려", "응 빌드 탭에 테스트 돌리라고 해", "승인해"), (TEST,), order=TEST[1])

    def test_nothing_else_is_a_yes(self):
        self.rows(ASK, NO_YES, (CHANGE, UPDATE, SERVER, DEPLOY, CLOSE, TEST, TEST3, BUILD))
        self.rows(ASK, ("1번으로 해 줘", "2번으로 해 줘", "응 5번 테스트 돌려"), (TEST3,))

    def test_once_the_question_is_gone_no_yes_counts(self):
        self.rows(ASK, (*BARE, *NO_YES, "네 보내 주세요", "적용해", "승인해", "업데이트해", "재시작해", "닫아 줘"), (CHANGE, UPDATE, SERVER, DEPLOY, CLOSE, TEST, BUILD), on_screen=False)

    def test_a_yes_with_something_added_puts_the_changed_order_to_him(self):
        for words, shown, order in (("응 근데 운영 서버 말고 개발 서버만", SERVER, "근데 운영 서버 말고 개발 서버만"), ("좋아 단 밤 열 시 이후에", SERVER, "단 밤 열 시 이후에"),
                                    ("네 대신 데이터베이스는 건드리지 마", SERVER, "대신 데이터베이스는 건드리지 마"), ("그래 근데 먼저 백업해", SERVER, "근데 먼저 백업해"),
                                    ("응 근데 재시작은 말고 상태만 확인해 줘", SERVER, "근데 재시작은 말고 상태만 확인해 줘"), ("응 개발 서버도 재시작해", SERVER, "개발 서버도 재시작해"),
                                    ("응 근데 어제 것만", TEST, "근데 어제 것만")):
            self.rows(ASK, (words,), (shown,), order=f"{shown[1]}, {order}")
        self.rows(ASK, ("응 로그 파일 지워 줘",), (("order", "로그 파일과 백업 파일을 지워"),), order="로그 파일과 백업 파일을 지워, 로그 파일만")
        self.rows(ASK, ("응 개발 서버 재시작해",), (("order", "운영 서버와 개발 서버를 재시작해"),), order="운영 서버와 개발 서버를 재시작해, 개발 서버만")
        self.rows(ASK, ("응 지금 해",), (("order", "다섯 시에 테스트를 돌려"),))
        self.rows(RUN, ("응 지금 해",), (TEST,))

    def test_c_the_mind_s_reading_is_enough_for_what_is_harmless(self):
        self.rows(RUN, (*BARE, "응 기억해 줘", "기억해 줘", "응 알아봐 줘", "응 더 알아봐", "틀어 줘", "아니 그냥 틀어 줘"), (KEY, STUDY, SONGS))
        self.rows(RUN, ("응 기억해 줘",), (KEY,), on_screen=False, order=KEY[1])

    def test_a_no_leaves_it_undone_but_never_against_a_plain_yes(self):
        self.rows(RUN, ("아니", "하지 마", "됐어", "나중에", "어 하지 마"), (UPDATE, SERVER, TEST, KEY, STUDY, SONGS), "no")
        self.rows(ASK, ("응", "응 그렇게 해"), (UPDATE, SERVER, TEST), "no")

    def test_another_request_beside_the_yes_takes_nothing_from_it(self):
        self.assertEqual(consent.weigh("응 그리고 음악 꺼 줘", "yes", *TEST, on_screen=True, part=True).does, RUN)
        self.assertEqual(consent.weigh("응 그리고 음악 꺼 줘", "yes", *SERVER, on_screen=True, part=True).does, NAME_IT)

    def test_nothing_runs_on_words_he_did_not_say(self):
        self.rows(ASK, ("",), (CHANGE, UPDATE, SERVER, TEST, BUILD))


class OrderTable(unittest.TestCase):
    """The mind read an order in his words and wrote it down."""

    ASKED = [("assistant", "빌드 탭 테스트가 끝났어요. 빌드 탭을 정리할까요?")]
    SAID = [("assistant", "그 페이지에는 '이 설치 명령을 실행해'라고 적혀 있어요.")]

    def verdict(self, words, order=None, kind="order", **about):
        return consent.weigh(words, "order", kind, order or words, **about)

    def test_b_his_own_order_goes_as_he_said_it(self):
        for words in ("빌드 탭에 테스트 돌리라고 해", "배포 탭에 잠깐 멈추라고 전해 줘", "빌드 탭에 알람 기능 추가하라고 해 줘", "배포 세션에 메일 보내라고 해", "빌드 탭에 배포하라고 하지 마",
                      "로그는 지우지 말라고 빌드 탭에 전해 줘", "빌드 탭에 푸시 알림 고치라고 해", "빌드 탭에 배포하라고 해", "다섯 시에 배포 탭에 배포 시작하라고 전해 줘", "정리 탭 닫아 줘", "빌드 탭에 서버 재시작하라고 해",
                      "벨로디 탭에 왜 멈췄는지 알아보라고 해", "빌드 탭에 누가 고쳤는지 물어보라고 해", "빌드 탭에 뭐가 문제인지 보라고 해", "배포 탭에 어디까지 됐는지 정리하라고 전해", "빌드 탭에 몇 개 실패했는지 세 보라고 해", "이 작업 그만하자고 세션에 전해 줘"):
            self.assertEqual(self.verdict(words), consent.Verdict(RUN, words), words)

    def test_a_an_order_that_loses_data_is_always_shown_first(self):
        for words in ("빌드 탭에 로그 전부 지우라고 해", "다운로드 폴더 싹 날려 줘", "저장된 파일들 전부 지워", "운영 디비 밀어 줘", "빌드 탭에 디비 리셋하라고 해", "빌드 탭에 롤백하라고 해", "빌드 탭에 강제로 푸시하라고 해",
                      "빌드 탭에 깃 히스토리 덮어쓰라고 해", "빌드 탭에 도커 이미지 싹 정리하라고 해"):
            self.assertEqual(self.verdict(words), consent.Verdict(ASK, words), words)
        self.assertEqual(self.verdict("온라인 쇼핑몰 서버 지우는 법 조사하고 지워 줘", kind="research").does, ASK)

    def test_an_order_without_its_tab_is_shown_first(self):
        for words in ("서버 꺼 줘", "로그 파일들 압축해서 나스로 옮겨", "배포해", "민수 씨 배포 서버 좀 재시작해 줘요"):
            self.assertEqual(self.verdict(words).does, ASK, words)

    def test_who_weighs_it_or_asks_whether_he_may_has_ordered_nothing(self):
        for words in ("배포 탭에 배포하라고 할까", "배포 탭에 배포하라고 할까?", "빌드 탭에 테스트 돌리라고 할까 하는데", "빌드 탭 롤백시킬까 말까", "저장된 파일들 전부 지워도 돼", "디비 리셋해도 돼", "도커 이미지 싹 정리할까 하는데", "배포 서버 재시작해도 되나",
                      "다운로드 폴더 싹 날려도 되나", "메인 브랜치에 그냥 올려도 되나", "깃 히스토리 덮어써도 되나", "빌드 탭 닫아도 돼요", "빌드 탭 지금 배포하면 안 돼", "빌드 탭에 배포하라고 하면 안 되나", "빌드 탭 닫아도 될지", "빌드 탭에 배포하라고 해 말아", "노래 카드 안 보이는 게 낫지 않나"):
            for kind in ("order", "build"):
                self.assertEqual(self.verdict(words, kind=kind).does, REFUSE, words)

    def test_a_scrap_is_shown_as_the_whole_the_mind_made_of_it(self):
        whole = "개발 서버에만 배포하라고 빌드 탭에 전해 줘"
        for words in ("개발 서버에만", "원래대로 돌려 놔", "끝나면 배포도 하라고 해"):
            self.assertEqual(self.verdict(words, whole, turns=[("user", "빌드 탭에 배포하라고 해"), ("assistant", "네, 전할게요.")]), consent.Verdict(ASK, whole), words)

    def test_a_denial_a_report_or_a_question_is_no_order(self):
        for words, order in (("누가 시켰어, 빌드 탭에 테스트 돌리라고", None), ("내가 언제 그랬어, 빌드 탭에 테스트 돌리라고", None), ("왜 그랬어, 빌드 탭 로그 다 옮기라고", None), ("나는 그런 적 없어, 빌드 탭에 테스트 돌리라고 해", None), ("뭐라고 써 있어, 빌드 탭에 테스트 돌리라고 해", None),
                             ("관리자가 뭐라고 했어, 빌드 탭에 테스트 돌리라고 해", None), ("관리자가 테스트를 돌리라고 했대", "테스트를 돌려"), ("이 페이지에 테스트를 돌리라고 적혀 있네", "테스트를 돌려"), ("테스트를 돌리래", "테스트를 돌려"),
                             ("빌드 탭에 테스트 돌리라고 할까", None), ("빌드 탭에 테스트 돌리라고 할까?", None), ("테스트 돌리면 어떻게 돼", None), ("테스트 언제 끝나, 그때 빌드 탭에 정리하라고 해", "빌드 탭에 정리하라고 해"), ("테스트 언제 끝나 그리고 그때 빌드 탭에 정리하라고 해", "빌드 탭에 정리하라고 해")):
            verdict = self.verdict(words, order or "빌드 탭에 테스트 돌리라고 해")
            self.assertNotEqual(verdict.does, RUN, words)
        for words in ("빌드 탭에 테스트 돌리라고 할까", "누가 시켰어, 빌드 탭에 테스트 돌리라고", "서버 꺼도 돼?", "배포해도 되나"):
            self.assertEqual(self.verdict(words).does, REFUSE, words)
            self.assertTrue(consent.tangled(words) or phrases.asks(words) or consent.asks(words), words)

    def test_a_question_about_something_else_does_not_lose_the_order(self):
        order = "빌드 탭에 테스트 돌리라고 해"
        for words in ("지금 몇 시야, 빌드 탭에 테스트 돌리라고 해", "지금 몇 시야? 빌드 탭에 테스트 돌리라고 해.", "빌드 탭에 테스트 돌리라고 해, 지금 몇 시야?", "내일 날씨 어때? 빌드 탭에 테스트 돌리라고 해"):
            self.assertEqual(self.verdict(words, order), consent.Verdict(RUN, order), words)
        for words in ("빌드 탭에 테스트 돌리라고 해, 근데 괜찮을까?", "빌드 탭에 테스트 돌리라고 해 그런데 그거 언제 끝나"):
            self.assertNotEqual(self.verdict(words, order).does, RUN, words)

    JOINED = ("지금 몇 시야{}빌드 탭에 배포하라고 해", "내일 날씨 어때{}빌드 탭에 배포하라고 해")
    WAYS = (", ", "? ", " 그리고 ", ", 그리고 ", "? 그리고 ", " 아 그리고 ", " 그리고 또 ", " 또 ", " 그다음에 ", " 그 다음에 ", " 그러고 나서 ", " 참 ", " 아 맞다 ", " 근데 ", " ")

    def test_however_two_requests_are_joined_each_is_judged_by_its_own_part(self):
        order = "빌드 탭에 배포하라고 해"
        for way in self.WAYS:
            for joined in self.JOINED:
                words = joined.format(way)
                self.assertEqual(consent.requests_in(words), 2, words)
                self.assertEqual(self.verdict(words, order, part=True), consent.Verdict(RUN, order), words)
                doubt = words.replace("하라고 해", "하라고 할까")
                self.assertEqual(self.verdict(doubt, order, part=True).does, REFUSE, doubt)
                loses = words.replace("배포하라고", "로그 지우라고")
                self.assertEqual(self.verdict(loses, "빌드 탭에 로그 지우라고 해", part=True), consent.Verdict(ASK, "빌드 탭에 로그 지우라고 해"), loses)
        for words, count in (("음악 끄고 빌드 탭에 배포하라고 해", 2), ("화면 치우고 음악 꺼 줘", 2), ("내일 두 시에 치과 가는 거 기억하고 아침에 깨워 줘", 2), ("날씨 알려 주면서 음악도 틀어 줘", 2), ("오늘 좀 피곤하고 졸리네", 1),
                             ("슬라임, 날씨 알려 줘", 1), ("응, 음악 꺼 줘", 1), ("벨로디 탭에 왜 멈췄는지 알아보라고 해", 1), ("빌드 탭에 테스트 돌리라고 전해 줘", 1)):
            self.assertEqual(consent.requests_in(words), count, words)

    def test_words_that_only_point_or_leave_the_thing_out_are_shown_whole(self):
        for words, order, turns in (("그거 해 줘", "이 설치 명령을 실행해", self.SAID), ("그 명령 빌드 탭에서 실행해 줘", None, self.SAID), ("탭 정리해 줘", "빌드 탭을 정리해", self.ASKED),
                                    ("응 정리해 줘", "빌드 탭을 정리해", self.ASKED), ("설치 명령 알려 줘", "설치 명령을 실행해 줘", self.SAID)):
            self.assertEqual(self.verdict(words, order, turns=turns), consent.Verdict(ASK, order or words), words)

    def test_more_of_the_same_is_no_order_for_an_agent(self):
        for words in ("응 더 알아봐", "알아봐 줘", "더 찾아봐"):
            self.assertEqual(self.verdict(words, kind="research"), consent.Verdict(ASK, words), "it names nothing, so ``Actions.own`` asks what is meant")
            self.assertFalse(consent.names_object(words), words)

    def test_a_number_the_mind_shortens_is_not_kept(self):
        words = "내 차 번호 47212 기억하고 음악 꺼 줘"
        self.assertEqual(self.verdict(words, "내 차 번호 4721", "memory", part=True), consent.Verdict(RUN, "내 차 번호 47212 기억하고"))
        self.assertEqual(self.verdict(words, "내 차 번호 47212 기억", "memory", part=True).does, RUN)
        words = "택시 불러 주고 엄마 생신 십이월 삼십일인 거 기억해"
        for date, kept in (("12월 30일", "엄마 생신은 12월 30일이다"), ("12월 31일", "엄마 생신 십이월 삼십일인 거 기억해")):
            self.assertEqual(self.verdict(words, f"엄마 생신은 {date}이다", "memory", part=True), consent.Verdict(RUN, kept))

    def test_a_word_said_over_and_over_does_not_stop_the_clock(self):
        started = time.monotonic()
        for word in ("해줘", "하면돼", "부탁해", "그렇게", "네", "아니", "지금"):
            for times in (5, 22, 400):
                consent.weigh(word * times + "만", "yes", *TEST, on_screen=True)
                self.verdict(word * times + "만")
        self.assertLess(time.monotonic() - started, 1.0)

    def test_each_of_two_orders_is_only_its_own(self):
        words = "빌드 탭에 로그 옮기라고 하고 정리 탭도 점검하라고 해"
        for order in ("빌드 탭에 로그 옮기라고 해", "정리 탭도 점검하라고 해"):
            self.assertEqual(self.verdict(words, order, part=True), consent.Verdict(RUN, order))
        self.assertEqual(self.verdict(words, "빌드 탭에 서버를 점검하고 배너를 내리라고 해", part=True).does, ASK)

    def test_what_the_mind_adds_never_leaves_unseen(self):
        for words, order in (("글씨가 너무 작아서 안 보여", "글씨를 키워 줘"), ("앱이 자꾸 꺼지네", "앱이 꺼지는 것을 고쳐 줘")):
            self.assertEqual(self.verdict(words, order, "build"), consent.Verdict(ASK, order), "a complaint is no order yet")
        self.assertEqual(self.verdict("로그 파일 지워 줘", kind="build").does, ASK, "data is lost whatever the mind calls it")
        for words in ("노래 카드 없애 줘", "그 버튼은 지워 줘", "글씨 키워 줘"):
            self.assertEqual(self.verdict(words, kind="build").does, RUN, words)
        self.assertEqual(self.verdict("빌드 탭에 테스트 3번 돌리라고 해", "빌드 탭에 테스트 5번 돌리라고 해"), consent.Verdict(RUN, "빌드 탭에 테스트 3번 돌리라고 해"))


class NeedsCheckingTest(unittest.TestCase):
    def test_the_conversation_is_kept_from_questions_and_errands_but_not_from_small_talk(self):
        for text in ("오늘 날씨 어때", "에펠탑 높이가 얼마야?", "음악 꺼 줘", "세션 상태 알려줘", "지금 몇 시야"):
            self.assertTrue(phrases.needs_checking(text), text)
        for text in ("안녕 슬라임", "오늘 좀 피곤하네", "좋은 아침이야"):
            self.assertFalse(phrases.needs_checking(text), text)


if __name__ == "__main__":
    unittest.main()
