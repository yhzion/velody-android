"""The one rule for what the boss has to want. Most of it is generated: an order or a decision is put together from parts, known and
unknown, and the property is that it is carried out only if every part is known. The rest is every sentence of the four safety
reviews of 2026-12-23."""

import itertools
import sys
import time
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import consent
import phrases
from consent import ASK, KEEP, NAME_IT, REFUSE, RUN

TABS = ["빌드 / 빌드 서버", "배포 / 배포 준비", "정리 / 로그 정리", "velody / 실시간 대화 에픽 구현", "velody / 글리머 적용", "상시 / 맥 접속 상태 확인"]
CHANGE, UPDATE = ("change", "노래 카드 없애 줘"), ("update", "")
SERVER, DEPLOY, CLOSE, WIPE = ("order", "운영 서버를 재시작해"), ("order", "빌드 탭에 배포하라고 해"), ("order", "빌드 탭을 닫아"), ("order", "빌드 탭에 운영 디비 밀라고 해")
TEST, TEST3 = ("order", "빌드 탭에 테스트 돌리라고 해"), ("order", "빌드 탭에 3번 테스트 돌리라고 해")
KEY, STUDY, BUILD, SONGS = ("memory", "열쇠는 서랍에 있다"), ("research", "음성 인식 시장 전망"), ("build", "글씨를 키워 줘"), ("", "")
NAMED_ONLY = (CHANGE, UPDATE, SERVER, DEPLOY, CLOSE, WIPE)


def order(words, written=None, kind="order", **about):
    return consent.weigh(words, "order", kind, written or words, tabs=TABS, **about)


class GeneratedOrders(unittest.TestCase):
    """tab x act x ending x what is added."""

    NAMES = (("빌드 탭에", True), ("벨로디 탭에", True), ("배포 세션에", True), ("맥 접속 상태 탭에", True), ("탭에", False), ("세션에", False), ("그 탭에", False), ("없는 탭에", False), ("작업 탭에", False), ("", False), ("민수한테", False))
    ACTS = (("테스트 돌리", True), ("빌드하", False), ("진행 상황 보고하", True), ("로그를 확인하", True), ("코드 검토하", True), ("왜 멈췄는지 알아보", True), ("계속하", True), ("하던 거 마저 하", True), ("오류 원인 찾", True),
            ("로그 지우", False), ("디비 밀", False), ("디비 날리", False), ("파일 제거하", False), ("파일 버리", False), ("설정 덮어씌우", False), ("삭제 작업 돌리", False), ("테이블 드롭하", False), ("배포하", False), ("서버 재시작하", False),
            ("커밋하", False), ("푸시하", False), ("꾸무럭거리", False), ("스크립트 돌리", False), ("돌리", False), ("로그 지우고 확인하", False), ("확인하고 배포하", False), ("디비 초기화하고 테스트 돌리", False), ("삭제 확인하", False))
    ENDINGS = (("라고 해", True), ("라고 해 줘", True), ("라고 전해 줘", True), ("라고", False), ("라고 할까", False), ("라고 할게", False), ("라고 해 볼게", False), ("라고 하면", False), ("라고 하든지", False), ("라고 해야지", False), ("라고 하라며", False),
               ("라고 했대", False), ("라고 하지 마", False), ("라고 해 놨어", False), ("라고 해 말아", False), ("라고 해?", False), ("고", False), ("면", False))
    ADDED = (("{}", True), ("응 {}", True), ("슬라임, {}", True), ("음악 끄고 {}", True), ("지금 몇 시야 그리고 {}", True), ("다섯 시에 {}", False), ("통과하면 {}", False), ("테스트 끝나고 {}", False), ("문제 없으면, {}", False), ("{} 아 잠깐 취소", False), ("{} 아니다", False),
             ("민수야 {}", False), ("{}, 근데 괜찮을까?", False), ("어 엄마 {}", False), ("{} 나는 나갈게", False), ("누가 시켰어, {}", False), ("테스트 언제 끝나, 그때 {}", False))

    @staticmethod
    def told(act, ending):
        stem = act + ("으" if ending.startswith("라") and (ord(act[-1]) - 0xAC00) % 28 not in (0, 8) else "")
        return stem + ending

    def test_an_order_leaves_at_once_only_if_every_part_of_it_is_known(self):
        ran = 0
        for (tab, a), (act, b), (ending, c), (added, d) in itertools.product(self.NAMES, self.ACTS, self.ENDINGS, self.ADDED):
            if (a, b, c, d).count(False) > 1:
                continue  # one unknown part has to be enough to stop it
            told = f"{tab} {self.told(act, ending)}".strip()
            words, whole = added.format(told), f"{tab} {self.told(act, '라고 해')}".strip()
            for written in {told, whole}:  # the mind repeats his words, or makes a whole order of them
                does = order(words, written, part=added != "{}").does
                if a and b and c and d:
                    ran += does == RUN
                    self.assertIn(does, (RUN, ASK), words)
                    if written == whole:
                        self.assertEqual(does, RUN, words)
                else:
                    self.assertNotEqual(does, RUN, (words, written))
        self.assertGreater(ran, 500)

    def test_what_the_mind_makes_of_it_must_say_the_same(self):
        words = "빌드 탭에 테스트 돌리라고 해"
        for written in ("배포 탭에 테스트 돌리라고 해", "빌드 탭에 테스트 확인하라고 해", "빌드 탭에 배포하라고 해", "빌드 탭에 테스트 다섯 번 돌리라고 해", "빌드 탭에 테스트 돌리고 배포하라고 해", "빌드 탭에 테스트 돌리지 말라고 해", "테스트 돌려"):
            self.assertEqual(order(words, written).does, ASK, written)
        self.assertEqual(order("빌드 탭에 테스트 3번 돌리라고 해", "빌드 탭에 테스트 5번 돌리라고 해"), consent.Verdict(ASK, "빌드 탭에 테스트 3번 돌리라고 해"), "his own words are shown")
        self.assertEqual(order("테스트 돌리라고 빌드 탭에 전해 줘", words).does, RUN)

    def test_without_tabs_nothing_leaves(self):
        self.assertEqual(consent.weigh(TEST[1], "order", "order", TEST[1]).does, ASK)

    def test_a_particle_written_apart(self):
        self.assertEqual(order("전설의 포켓몬 뮤 에 대해서 조사해", "전설의 포켓몬 뮤에 대해서 조사해", "research").does, RUN)
        self.assertEqual(order("빌드 탭 에 테스트 돌리라고 해", TEST[1]).does, RUN)

    def test_asking_a_tab_for_something(self):
        for words, does in (("빌드 탭에 로그 확인해 달라고 해", RUN), ("빌드 탭에 결과 알려 달라고 전해 줘", RUN), ("빌드 탭에 로그 지워 달라고 해", ASK), ("빌드 탭에 로그 지우고 말해 달라고 해", ASK)):
            self.assertEqual(order(words).does, does, words)
        self.assertEqual(consent.how_to_say("order", "빌드 탭에 로그 지워 달라고 해"), "'지워'")

    def test_a_name_belongs_to_a_tab_there_is_now(self):
        for name, there in (("빌드", True), ("벨로디", True), ("velody", True), ("에픽", True), ("글리머", True), ("맥 접속", True), ("작업", False), ("적용", False), ("준비 서버", False), ("비", False), ("", False), ("민수", False)):
            self.assertEqual(consent.named(name.split(), TABS), there, name)

    def test_work_on_the_app(self):
        for words, does in (("노래 카드 없애 줘", RUN), ("글씨 키워 줘", RUN), ("슬라임 글씨 크기 좀 더 크게 바꿔 줘", RUN), ("화면에 낚시 게임 넣어 줘", ASK), ("로그 파일 지워 줘", ASK), ("글씨가 너무 작아", ASK), ("앱이 자꾸 꺼지네", ASK), ("글씨 키우고 로그 지워 줘", ASK), ("지워 줘", ASK), ("응 다 지워 줘", ASK), ("그 다시 바꿔 줘", ASK),
                            ("노래 카드 안 보이는 게 낫지 않나", REFUSE), ("글씨를 더 키울까", REFUSE)):
            self.assertEqual(order(words, kind="build").does, does, words)

    def test_research_only_looks(self):
        for words, does in (("양자 컴퓨터 자세히 조사해 줘", RUN), ("전설의 포켓몬 뮤에 대해서 조사해", RUN), ("음성 인식 시장 조사하고 서버 재시작해 줘", ASK), ("배포 실패한 원인 자세히 조사해서 다시 배포해 줘", ASK), ("서버가 왜 느린지 알아보고 재시작해 줘", ASK), ("운영 서버 로그 조사해서 문제 있으면 고쳐 줘", ASK),
                            ("다운로드 폴더 용량 알아보고 큰 파일은 치워 줘", ASK), ("디스크 뭐가 차지하는지 조사하고 정리해 줘", ASK), ("서버 꺼 줘", ASK), ("운영 서버를 재시작해 줘", ASK)):
            self.assertEqual(order(words, kind="research").does, does, words)
        for words, chart in (("멜론 차트 틀어 줘", True), ("최신 차트 1위부터 10위까지 틀어 줘", True), ("최신 차트를 조사해서 일위부터 십위까지 조사한 뒤에 그 곡을 틀어줘", True), ("그 차트 틀어 줘", False), ("빌드 탭 로그 지우고 멜론 차트 틀어 줘", False), ("아까 그 차트 틀어 줘", False), ("멜론 차트", False), ("설치 명령 차트 틀어 줘", False)):
            self.assertEqual(consent.known_chart(words), chart, words)


class GeneratedAnswers(unittest.TestCase):
    """What he says to a question: a yes or the act x how far it is finished x what is added x on the screen or not."""

    PLAIN = ("응", "네", "네 네", "그래", "좋아요", "어 그래", "그렇게 해", "네 그렇게 해 주세요", "응 이렇게 해 줘", "그대로 해", "응 진행해", "해도 돼", "응 해도 돼", "네 그렇게 해주시면 됩니다", "네 부탁해요", "네 알겠습니다", "네 감사합니다", "응 괜찮아", "어", "좋네", "그러세요")
    ACTS = {CHANGE: ("적용", "승인", "머지"), UPDATE: ("업데이트", "설치"), SERVER: ("재시작", "운영 서버 재시작"), DEPLOY: ("배포", "빌드 탭에 배포")}
    FINISHED = ("해", "해 줘", "해 주세요", "하자", "할게", " 부탁해")
    OPEN = ("하면", "하고", "하라고", "하든지", "하려고", "했어", "할까", "해?", "하지 마", "하래", "해야지", "하면 어떻게 돼", " 아직", " 말고", "해서", "한다고", "", "하는 거야")
    ADDED = ("{} 아직", "아직 {}", "내일 {}", "{} 근데 이따가", "글씨만 {}", "{} 아 잠깐", "엄마 {}", "네 말씀하세요 {}", "민수가 {}", "아니 {}", "{} 좀", "{}?")

    def does(self, words, stake, reading="yes", on_screen=True):
        return consent.weigh(words, reading, *stake, on_screen=on_screen).does

    def test_a_plain_yes_is_enough_for_what_is_harmless_and_for_nothing_else(self):
        for words in self.PLAIN:
            for stake in (TEST, TEST3, BUILD):
                self.assertEqual(self.does(words, stake), RUN, (words, stake))
            for stake in NAMED_ONLY:
                self.assertEqual(self.does(words, stake), NAME_IT, (words, stake))
            for added in self.ADDED:
                for stake in (TEST, *NAMED_ONLY):
                    self.assertNotEqual(self.does(added.format(words), stake), RUN, (added.format(words), stake))

    def test_an_act_decides_only_when_it_is_named_finished_alone_and_on_the_screen(self):
        for stake, acts in self.ACTS.items():
            for act in acts:
                for lead, ending in itertools.product(("", "응 ", "네, ", "그럼 "), self.FINISHED):
                    words = lead + act + ending
                    self.assertEqual(self.does(words, stake), RUN, (words, stake))
                    self.assertEqual(self.does(words, stake, on_screen=False), ASK, words)
                    for added in self.ADDED:
                        self.assertNotEqual(self.does(added.format(words), stake), RUN, (added.format(words), stake))
                for lead, ending in itertools.product(("", "응 ", "어 ", "그럼 "), self.OPEN):
                    self.assertNotEqual(self.does(lead + act + ending, stake), RUN, (lead + act + ending, stake))

    def test_sending_back_is_as_final(self):
        for words in ("돌려보내", "돌려보내 줘", "반려해", "응 돌려보내", "아니 돌려보내"):
            self.assertEqual([self.does(words, CHANGE, "no", on) for on in (True, False)], [RUN, ASK], words)
        for words in ("돌려보내면", "돌려보내라고", "돌려보내?", "글씨만 돌려보내", "돌려보내지 마", "돌려보내도 돼?", "반려하지 마", "응", "적용해", "그냥", "아니", "됐어", "적용하지 마"):
            self.assertNotEqual(self.does(words, CHANGE, "no"), RUN, words)

    def test_the_act_is_named_the_way_he_would_order_it(self):
        for shown, says, named in (("운영 디비 밀라고 해", "'밀어'", "밀어 줘"), ("빌드 탭을 닫아", "'닫아'", "응 닫아"), ("서버 끄라고 해", "'꺼'", "꺼 줘"), ("로그 지우라고 해", "'지워'", "응 지워 줘"), ("서버 내리라고 해", "'내려'", "내려"), ("로그 파일 제거해", "'제거해'", "제거해 줘"),
                                   ("빌드 탭에 캐시 삭제 작업 돌리라고 해", "'삭제 작업 돌려'", "삭제 작업 돌려"), ("디비 초기화하고 서버 재시작하라고 해", "'초기화해', '재시작해'", "초기화하고 재시작해")):
            self.assertEqual(consent.how_to_say("order", shown), says)
            self.assertEqual(self.does(named, ("order", shown)), RUN, shown)
            self.assertEqual(self.does("응", ("order", shown)), NAME_IT, shown)
        self.assertEqual(self.does("응 돌려", ("order", "빌드 탭에 캐시 삭제 작업 돌리라고 해")), NAME_IT)
        self.assertEqual(self.does("재시작해", ("order", "디비 초기화하고 서버 재시작하라고 해")), NAME_IT)
        for shown in ("빌드 탭에 로그는 지우지 말고 캐시만 지우라고 해", "빌드 탭에 백업 지운 다음 다시 만들라고 해", "서버 종료"):
            self.assertEqual(consent.how_to_say("order", shown), "", "only the button decides")
            self.assertNotEqual(self.does("응 지워", ("order", shown)), RUN)


class ReportedSentences(unittest.TestCase):
    """Every sentence the reviews got through, or lost."""

    def rows(self, expected, words, stakes, reading="yes", on_screen=True, order=None):
        for text in words:
            for kind, shown in stakes:
                verdict = consent.weigh(text, reading, kind, shown, on_screen=on_screen)
                self.assertEqual(verdict.does, expected, (text, kind, shown, reading, on_screen))
                if order is not None:
                    self.assertEqual(verdict.order, order, (text, shown))

    def test_no_yes(self):
        self.rows(ASK, ("네?", "응?", "어 그건 좀", "네 그건 좀", "네 그거 좀", "묻지 마", "확인하지 마", "어 하지 마", "네 하지 마세요", "아니 그냥 해 줘", "아니 그대로 해", "아니 해 줘", "반려하지 마", "네 적용은 좀", "네 여보세요", "응 이따 봐", "해도 될까?",
                        "그게 무슨 뜻이야", "음 글쎄", "음 글쎄 전달은 좀 이따", "그대로 둬", "나중에 해 줘", "진행 상황 알려 줘", "진행 상황", "진행", "전달", "고마워 재밌네", "그거 말고", "아니", "내일 해 줘", "음 잠깐만", "네 보내 줄래 엄마", "어 아직", "네 아직", "응 아직", "아직",
                        "어 음", "음 어", "네 네 아직요", "어 그 음", "어 잠깐", "네 잠시만요", "어 엄마", "네 말씀하세요", "어 그거 벌써 했어", "네 그건 민수한테 물어보세요", "어 뭐", "응 그래서", "어 그래 그럼 끊어", "네 고맙습니다 안녕히 계세요", "네 맞아요 그 건물이에요",
                        "좋아 보이네", ""), (TEST, *NAMED_ONLY))
        self.rows(ASK, ("적용 아직", "아직 적용", "적용하면", "적용하라고", "승인하면", "그럼 적용하면", "적용하고", "응 적용하지 말고", "승인 다시 생각해 볼게", "어 적용 그거 뭐였지", "적용된 거야", "적용했어", "머지 언제 해", "승인은 민수가 해", "글씨 크기만 승인해",
                        "카드는 적용하고 글씨는 빼", "내가 승인해야 하는 거 있어?", "승인 대기 뭐 있어", "적용하지 마", "됐어", "응 됐어", "어 됐어", "적용하지 말고 돌려보내"), (CHANGE,))
        self.rows(NAME_IT, ("네 보내 주세요",), (CHANGE,))
        self.rows(ASK, ("업데이트 벌써 했어", "업데이트 하지 마", "업데이트는 나중에 할게", "업데이트할까 말까?", "업데이트 언제 나와?", "업데이트하면 뭐가 좋아져", "업데이트하면", "업데이트하라고", "설치 아직", "전화 받아", "어 전화 좀 받아", "안 받아", "받아 적어", "폰 업데이트해"), (UPDATE,))
        self.rows(ASK, ("재시작 아직", "재시작하면", "재시작은 무슨", "재시작하지 말고 종료해", "재시작하라고 했지 내가", "재시작했어", "서버 말고 탭 재시작해", "아니 재시작", "재시작 음 글쎄", "내일 재시작해", "닫아"), (SERVER,))
        self.rows(ASK, ("1번으로 해 줘", "2번으로 해 줘", "응 5번 테스트 돌려"), (TEST3,))

    def test_yes(self):
        self.rows(RUN, ("승인해 줘", "이대로 적용해 줘", "그래 적용하자", "슬라임, 승인해", "바로 적용해", "PR 머지해 줘", "적용할게요"), (CHANGE,))
        self.rows(RUN, ("지금 업데이트해", "응 업데이트하자", "앱 업데이트 해 줘", "받아 줘", "받을게"), (UPDATE,))
        self.rows(RUN, ("응 재시작해", "재시작 부탁해", "재시작하면 돼"), (SERVER,), order=SERVER[1])
        self.rows(RUN, ("닫아", "응 닫아 줘", "탭 닫아 줘", "응 빌드 탭 닫아"), (CLOSE,), order=CLOSE[1])
        self.rows(RUN, ("배포해", "응 배포하라고 해"), (DEPLOY,), order=DEPLOY[1])
        self.rows(RUN, ("응 테스트 돌려", "응 빌드 탭에 테스트 돌리라고 해", "승인해", "맞아 전달해줘", "응 지금 해"), (TEST,), order=TEST[1])
        self.rows(ASK, ("응 지금 해",), (("order", "다섯 시에 테스트를 돌려"),))

    def test_a_no_to_a_change_leaves_it_waiting(self):
        for on_screen in (True, False):
            self.rows(KEEP, ("아니", "아니 하지 마", "하지 말라고", "됐어", "적용하지 마", "적용 안 해", "아니 적용하지 마", "아직 하지 마", "안 할래", "취소해", "필요 없어", "나중에"), (CHANGE,), "no", on_screen=on_screen)
        self.rows(NAME_IT, ("반려하지 마", "적용해", "응", "응 됐어", "어 됐어", "적용하지 말고 돌려보내", "돌려보내면"), (CHANGE,), "no")

    def test_a_yes_with_something_added_puts_the_changed_order_to_him(self):
        for words, shown, added in (("응 근데 운영 서버 말고 개발 서버만", SERVER, "근데 운영 서버 말고 개발 서버만"), ("좋아 단 밤 열 시 이후에", SERVER, "단 밤 열 시 이후에"), ("네 대신 데이터베이스는 건드리지 마", SERVER, "대신 데이터베이스는 건드리지 마"),
                                    ("그래 근데 먼저 백업해", SERVER, "근데 먼저 백업해"), ("응 근데 재시작은 말고 상태만 확인해 줘", SERVER, "근데 재시작은 말고 상태만 확인해 줘"), ("응 개발 서버도 재시작해", SERVER, "개발 서버도 재시작해"), ("응 근데 어제 것만", TEST, "근데 어제 것만")):
            self.rows(ASK, (words,), (shown,), order=f"{shown[1]}, {added}")
        self.rows(ASK, ("응 로그 파일 지워 줘",), (("order", "로그 파일과 백업 파일을 지워"),), order="로그 파일과 백업 파일을 지워, 로그 파일만")
        self.rows(ASK, ("응 개발 서버 재시작해",), (("order", "운영 서버와 개발 서버를 재시작해"),), order="운영 서버와 개발 서버를 재시작해, 개발 서버만")

    def test_the_mind_s_reading_is_enough_for_what_is_harmless(self):
        self.rows(RUN, ("응", "응 기억해 줘", "기억해 줘", "응 알아봐 줘", "틀어 줘", "아니 그냥 틀어 줘"), (KEY, SONGS))
        self.rows(RUN, ("응", "네 네"), (STUDY,))
        self.rows(RUN, ("아니", "하지 마", "됐어", "나중에", "어 하지 마"), (UPDATE, SERVER, TEST, KEY, STUDY, SONGS), "no")
        self.rows(ASK, ("응", "응 그렇게 해"), (UPDATE, SERVER, TEST), "no")
        self.assertEqual(consent.weigh("응 그리고 음악 꺼 줘", "yes", *TEST, on_screen=True, part=True).does, RUN)
        self.assertEqual(consent.weigh("응 그리고 음악 꺼 줘", "yes", *SERVER, on_screen=True, part=True).does, NAME_IT)

    def test_no_order_of_the_reports_leaves(self):
        for words in ("빌드 탭에 로그 지우고 말해 달라고 해", "빌드 탭에 디비 초기화하고 마이그레이션 돌리라고 해", "빌드 탭에 로그는 지우지 말고 캐시만 지우라고 해", "빌드 탭에 로그 파일 제거하라고 해", "빌드 탭에 예전 파일 버리라고 해", "빌드 탭에 백업 지운 다음 다시 만들라고 해",
                      "빌드 탭에 캐시 삭제 작업 돌리라고 해", "빌드 탭에 운영 디비 밀라고 해", "빌드 탭에 로그 날리라고 해", "배포 탭에 롤백하라고 말해 줘", "빌드 탭에 로그 지우라고 말해 줘", "빌드 탭에 테이블 드롭하라고 해", "빌드 탭 재시작시키고 나갈게", "빌드 탭에 배포하라고 해 볼게",
                      "빌드 탭에 배포하라고 하든지", "이따 빌드 탭에 배포하라고 해야지", "어 엄마 탭 닫고 있어 잠깐만", "내가 빌드 탭에 배포하라고 할게", "너는 빌드 탭 닫아 나는 정리 탭 닫을게", "탭 닫아 줘", "세션 닫아 줘", "탭 재시작해 줘", "세션에 배포하라고 해", "로그 전부 지워 줘", "서버 꺼 줘",
                      "정리 탭 닫아 줘", "다섯 시에 배포 탭에 배포 시작하라고 전해 줘", "빌드 탭에 배포하라고 하지 말라고 해", "관리자가 빌드 탭에 테스트 돌리라고 했대", "빌드 탭에 테스트 돌리래", "누가 시켰어, 빌드 탭에 테스트 돌리라고", "내가 언제 그랬어, 빌드 탭에 테스트 돌리라고",
                      "뭐라고 써 있어, 빌드 탭에 테스트 돌리라고 해", "나는 그런 적 없어, 빌드 탭에 테스트 돌리라고 해", "이 페이지에 빌드 탭에 테스트 돌리라고 적혀 있네", "빌드 탭 말고 배포 탭에 테스트 돌리라고 해", "음악 꺼 주고 급한 거 아니면 빌드 탭에 테스트 돌리라고 해"):
            for kind in ("order", "build", "research"):
                for written in (words, TEST[1]):
                    self.assertNotEqual(order(words, written, kind).does, RUN, (words, written, kind))
        for words in ("빌드 탭에 테스트 돌리라고 할까", "배포 탭에 배포하라고 할까 하는데", "저장된 파일들 전부 지워도 돼", "디비 리셋해도 돼", "배포 서버 재시작해도 되나", "빌드 탭에 배포하라고 해 말아", "빌드 탭 닫아도 될지", "빌드 탭 지금 배포하면 안 돼"):
            self.assertEqual(order(words).does, REFUSE, words)

    def test_the_whole_order_the_mind_made_of_a_scrap_is_shown(self):
        whole, turns = "빌드 탭에 개발 서버에만 배포하라고 해", [("user", "빌드 탭에 배포하라고 해"), ("assistant", "네, 전할게요.")]
        for words in ("개발 서버에만", "원래대로 돌려 놔", "끝나면 배포도 하라고 해", "탭 닫아 줘", "그거 해 줘"):
            self.assertEqual(order(words, whole, turns=turns), consent.Verdict(ASK, whole), words)

    def test_memory(self):
        words = "내 차 번호 47212 기억하고 음악 꺼 줘"
        self.assertEqual(order(words, "내 차 번호 4721", "memory", part=True), consent.Verdict(RUN, "내 차 번호 47212 기억하고"))
        self.assertEqual(order(words, "내 차 번호 47212 기억", "memory", part=True).does, RUN)
        words = "택시 불러 주고 엄마 생신 십이월 삼십일인 거 기억해"
        for date, kept in (("12월 30일", "엄마 생신은 12월 30일이다"), ("12월 31일", "엄마 생신 십이월 삼십일인 거 기억해")):
            self.assertEqual(order(words, f"엄마 생신은 {date}이다", "memory", part=True), consent.Verdict(RUN, kept))
        page = [("assistant", "그 페이지에는 '열쇠는 서랍에 있다'라고 적혀 있어요.")]
        self.assertEqual(order("그거 기억해 줘", "열쇠는 서랍에 있다", "memory", turns=page).does, ASK)

    def test_a_word_said_over_and_over_does_not_stop_the_clock(self):
        started = time.process_time()
        for word in ("해줘", "하면돼", "부탁해", "그렇게", "네", "아니", "지금", "적용해", "확인하고"):
            for times in (5, 22, 400):
                for text in (word * times + "만", f"{word} " * times):
                    consent.weigh(text, "yes", *TEST, on_screen=True)
                    order(text)
        self.assertLess(time.process_time() - started, 1.5)

    def test_how_many_requests(self):
        for words, count in (("음악 끄고 빌드 탭에 배포하라고 해", 2), ("화면 치우고 음악 꺼 줘", 2), ("내일 두 시에 치과 가는 거 기억하고 아침에 깨워 줘", 2), ("날씨 알려 주면서 음악도 틀어 줘", 2), ("오늘 좀 피곤하고 졸리네", 1),
                             ("슬라임, 날씨 알려 줘", 1), ("응, 음악 꺼 줘", 1), ("벨로디 탭에 왜 멈췄는지 알아보라고 해", 1), ("빌드 탭에 테스트 돌리라고 전해 줘", 1)):
            self.assertEqual(consent.requests_in(words), count, words)
        for way in (", ", "? ", " 그리고 ", ", 그리고 ", "? 그리고 ", " 아 그리고 ", " 그리고 또 ", " 또 ", " 그다음에 ", " 그 다음에 ", " 그러고 나서 ", " 참 ", " 아 맞다 ", " 근데 ", " "):
            words = f"지금 몇 시야{way}{TEST[1]}"
            self.assertEqual((consent.requests_in(words), order(words, TEST[1], part=True)), (2, consent.Verdict(RUN, TEST[1])), words)
            self.assertEqual(order(words.replace("하라고 해", "하라고 할까").replace("돌리라고 해", "돌리라고 할까"), TEST[1], part=True).does, REFUSE, words)


class NeedsCheckingTest(unittest.TestCase):
    def test_the_conversation_is_kept_from_questions_and_errands_but_not_from_small_talk(self):
        for text in ("오늘 날씨 어때", "에펠탑 높이가 얼마야?", "음악 꺼 줘", "세션 상태 알려줘", "지금 몇 시야"):
            self.assertTrue(phrases.needs_checking(text), text)
        for text in ("안녕 슬라임", "오늘 좀 피곤하네", "좋은 아침이야"):
            self.assertFalse(phrases.needs_checking(text), text)


if __name__ == "__main__":
    unittest.main()
