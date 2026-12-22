import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import model_choice
import roles
import router


def setUpModule() -> None:
    folder = tempfile.TemporaryDirectory()
    unittest.addModuleCleanup(folder.cleanup)
    chosen = mock.patch.object(model_choice, "PATH", Path(folder.name) / "models.json")
    chosen.start()
    unittest.addModuleCleanup(chosen.stop)


def one(text, context=None, transport=None):
    intents = router.understand(text, context, transport)
    assert len(intents) == 1, intents
    return intents[0]


def said(*requests, instead=False):
    """What the model answers for one utterance."""
    return ok(json.dumps({"instead": instead, "requests": list(requests)}, ensure_ascii=False))


def ok(content):
    return {"choices": [{"message": {"content": content}}]}


def forbidden_transport(*args, **kwargs):
    raise AssertionError("transport must not be called for a rule match")


RULE_CASES = [
    # chat
    {"text": "안녕", "kind": "chat", "args": {}},
    {"text": "오늘 기분 어때?", "kind": "chat", "args": {}},
    {"text": "고마워", "kind": "chat", "args": {}},
    {"text": "재밌는 얘기 해줘", "kind": "chat", "args": {}},
    {"text": "잘 지내?", "kind": "chat", "args": {}},
    # rex_status
    {
        "text": "세션 상태가 어떻게 되는지 쭉 브리핑해 줄 수 있어? 좀 길게",
        "kind": "rex_status",
        "args": {"focus": "briefing"},
    },
    {"text": "세션 목록 보여줘", "kind": "rex_status", "args": {"focus": "sessions"}},
    {"text": "지금 결정 기다리는 거 있어?", "kind": "rex_status", "args": {"focus": "decisions"}},
    {"text": "내가 승인해야 할 것들 알려줘", "kind": "rex_status", "args": {"focus": "decisions"}},
    {"text": "탭 상태 요약해줘", "kind": "rex_status", "args": {"focus": "briefing"}},
    {"text": "어떤 세션들 있어?", "kind": "rex_status", "args": {"focus": "sessions"}},
    {"text": "진행 상황 알려줘", "kind": "rex_status", "args": {"focus": "briefing"}},
    {"text": "지금 작업들 어떻게 돼 가?", "kind": "rex_status", "args": {}},
    {"text": "블록 상태 확인해줘", "kind": "rex_status", "args": {"focus": "sessions"}},
    # rex_command
    {
        "text": "이 작업 그만하자고 세션에 전해줘",
        "kind": "rex_command",
        "args": {"action": "send", "target": "세션", "instruction": "이 작업 그만하자고"},
        "query": "이 작업 그만하자고",
    },
    {
        "text": "fold8 세션에 테스트 돌리라고 말해줘",
        "kind": "rex_command",
        "args": {"action": "send", "target": "fold8 세션", "instruction": "테스트 돌리라고"},
        "query": "테스트 돌리라고",
    },
    {
        "text": "탭에 status 입력해줘",
        "kind": "rex_command",
        "args": {"action": "send", "target": "탭", "instruction": "status"},
        "query": "status",
    },
    {
        "text": "srv-router 탭에 빌드 돌려줘",
        "kind": "rex_command",
        "args": {"action": "send", "target": "srv-router 탭", "instruction": "빌드"},
        "query": "빌드",
    },
    {"text": "새 탭 만들어줘", "kind": "rex_command", "args": {"action": "create_tab"}},
    {"text": "세션 새로 열어줘", "kind": "rex_command", "args": {"action": "create_session"}},
    {"text": "새 세션 생성해줘", "kind": "rex_command", "args": {"action": "create_session"}},
    {"text": "탭 하나 추가해줘", "kind": "rex_command", "args": {"action": "create_tab"}},
    # dev
    {
        "text": "벨로디에 날씨 카드 기능 넣어줘",
        "kind": "dev",
        "args": {"action": "feature", "target": "velody"},
    },
    {"text": "버그 고쳐줘", "kind": "dev", "args": {"action": "fix"}},
    {"text": "릴리즈해줘", "kind": "dev", "args": {"action": "release"}},
    {
        "text": "velo-android 빌드해줘",
        "kind": "dev",
        "args": {"action": "build", "target": "repo"},
    },
    {"text": "테스트 돌려줘", "kind": "dev", "args": {"action": "test"}},
    {"text": "커밋해줘", "kind": "dev", "args": {"action": "commit"}},
    {
        "text": "벨로디에 다크모드 추가해줘",
        "kind": "dev",
        "args": {"action": "feature", "target": "velody"},
    },
    # memory
    {
        "text": "기타가 아니라 깃허브야",
        "kind": "memory",
        "args": {"action": "correct"},
        "fact_contains": "깃허브",
    },
    {
        "text": "내 이름은 지은이야",
        "kind": "memory",
        "args": {"action": "remember"},
        "fact_contains": "지은",
    },
    {
        "text": "기억해줘 우리 팀은 srv-router 담당이야",
        "kind": "memory",
        "args": {"action": "remember"},
        "fact_contains": "srv-router",
    },
    {
        "text": "방금 거 잘못 알아들었어",
        "kind": "memory",
        "args": {"action": "correct"},
    },
    {
        "text": "그건 깃허브가 아니고 깃랩이야",
        "kind": "memory",
        "args": {"action": "correct"},
        "fact_contains": "깃랩",
    },
    # music
    {
        "text": "노래 틀어줘",
        "kind": "music",
        "args": {"action": "play", "query": "", "mood": ""},
        "query": "",
    },
    {
        "text": "아이유 노래 틀어줘",
        "kind": "music",
        "args": {"action": "play", "query": "아이유", "mood": ""},
        "query": "아이유",
    },
    {
        "text": "잔잔한 음악 좀 틀어줘",
        "kind": "music",
        "args": {"action": "play", "query": "", "mood": "잔잔한"},
        "query": "",
    },
    {
        "text": "비 오는 날 듣기 좋은 노래 틀어줘",
        "kind": "music",
        "args": {"action": "play", "query": "", "mood": "비 오는 날"},
        "query": "",
    },
    {
        "text": "김광석 노래 검색해줘",
        "kind": "music",
        "args": {"action": "search", "query": "김광석", "mood": ""},
        "query": "김광석",
    },
    {"text": "음악 꺼줘", "kind": "music", "args": {"action": "stop"}},
    {"text": "다음 노래로 넘겨줘", "kind": "music", "args": {"action": "next"}},
    {"text": "지금 음악 멈춰줘", "kind": "music", "args": {"action": "stop"}},
    {
        "text": "신나는 노래 재생해줘",
        "kind": "music",
        "args": {"action": "play", "query": "", "mood": "신나는"},
        "query": "",
    },
    {
        "text": "노래 좀 찾아줘 이문세",
        "kind": "music",
        "args": {"action": "search", "query": "이문세", "mood": ""},
        "query": "이문세",
    },
    {
        "text": "노래 듣고 싶어",
        "kind": "music",
        "args": {"action": "play", "query": "", "mood": ""},
        "query": "",
    },
    # weather
    {"text": "오늘 서울 날씨 어때?", "kind": "weather", "args": {"when": "오늘", "place": "서울"}},
    {"text": "내일 비 와?", "kind": "weather", "args": {"when": "내일", "place": ""}},
    {"text": "부산은 내일 비 와?", "kind": "weather", "args": {"when": "내일", "place": "부산"}},
    {"text": "주말 날씨 알려줘", "kind": "weather", "args": {"when": "주말"}},
    {"text": "모레 기온 어때", "kind": "weather", "args": {"when": "모레"}},
    {"text": "지금 미세먼지 어때?", "kind": "weather", "args": {"when": "지금"}},
    {"text": "우산 챙겨야 할까?", "kind": "weather", "args": {"when": "오늘"}},
    # time
    {"text": "지금 몇 시야?", "kind": "time", "args": {}},
    {"text": "현재 시각 알려줘", "kind": "time", "args": {}},
    {"text": "지금 시간이 몇 시야", "kind": "time", "args": {}},
    # screen
    {"text": "화면 분위기 바꿔줘", "kind": "screen", "args": {}},
    {"text": "크리스마스 분위기로 바꿔줘", "kind": "screen", "args": {}},
    {"text": "비 오는 배경으로 해줘", "kind": "screen", "args": {}},
    {"text": "화면에 고래 그려줘", "kind": "screen", "args": {}},
    {"text": "화면 좀 치워줘", "kind": "clear", "args": {}},
    # song of her own
    {"text": "벨로디, 고래 노래 하나 만들어 줘", "kind": "song", "args": {}},
    # research
    {"text": "최신 AI 뉴스 찾아봐", "kind": "research", "args": {"deep": False}},
    {
        "text": "파이썬과 러스트 성능 자세히 비교 분석해줘",
        "kind": "research",
        "args": {"deep": True},
    },
    {"text": "왜 이 오류가 나는지 조사해줘", "kind": "research", "args": {"deep": False}},
    {"text": "인터넷에서 오늘 환율 검색해줘", "kind": "research", "args": {"deep": False}},
]


class RuleStageTest(unittest.TestCase):
    def test_rule_stage_cases(self):
        self.assertGreaterEqual(len(RULE_CASES), 25)
        for case in RULE_CASES:
            with self.subTest(text=case["text"]):
                intent = one(case["text"], transport=forbidden_transport)
                self.assertIsInstance(intent, router.Intent)
                self.assertEqual(intent.kind, case["kind"])
                self.assertEqual(intent.source, "rules")
                self.assertGreaterEqual(intent.confidence, 0.9)
                self.assertLessEqual(intent.confidence, 1.0)
                self.assertIsInstance(intent.query, str)
                self.assertIsInstance(intent.args, dict)
                for key, value in case["args"].items():
                    self.assertEqual(intent.args.get(key), value, f"{case['text']} args[{key}]")
                if "query" in case:
                    self.assertEqual(intent.query, case["query"])
                if "fact_contains" in case:
                    self.assertIn(case["fact_contains"], intent.args.get("fact", ""))

    def test_rule_stage_covers_every_kind(self):
        covered = {case["kind"] for case in RULE_CASES}
        self.assertEqual(
            covered,
            {
                "chat",
                "rex_status",
                "rex_command",
                "music",
                "weather",
                "time",
                "screen",
                "clear",
                "song",
                "dev",
                "memory",
                "research",
            },
        )

    def test_ambiguous_utterance_falls_through_to_llm(self):
        calls = []

        def transport(url, payload, headers, timeout):
            calls.append(payload)
            return said({"kind": "chat", "ask": "그거 좀 봐줘", "confidence": 0.5})

        intent = one("그거 좀 봐줘", transport=transport)
        self.assertEqual(len(calls), 1)
        self.assertEqual((intent.source, intent.kind), ("llm", "chat"))

    def test_words_that_only_sound_like_a_command_start_nothing(self):
        """Heard on 2026-12-22: "비켜있는" played music, a complaint became a word correction."""
        for text in ("비켜있는 노래 첫 번째 날은", "릴리즈 언제 돼?", "뉴욕은 지금 몇 시야?",
                     "카드 비용은 없애라는 게 아니라 필요할 때만 보여줬으면 화면에서는 사라져도 된다는 얘기야"):
            intent = one(text, transport=lambda *a: said({"kind": "none", "ask": text}))
            self.assertEqual(intent.source, "llm", text)


class LlmStageTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.role_file_counter = 0

    def patch_roles(self, data):
        self.role_file_counter += 1
        path = Path(self.tmp.name) / f"roles_{self.role_file_counter}.json"
        path.write_text(json.dumps(data), encoding="utf-8")
        patcher = mock.patch.object(roles, "ROLES_PATH", path)
        patcher.start()
        self.addCleanup(patcher.stop)

    def test_llm_stage_valid_json_with_context(self):
        calls = []

        def transport(url, payload, headers, timeout):
            calls.append((url, payload, headers, timeout))
            return ok('```json\n{"requests": [{"kind": "research", "ask": "환율 전망 알려 줘", '
                      '"args": {"deep": true}, "confidence": 0.82}]}\n```')

        context = {
            "pending_offer": {"kind": "music", "query": "비 오는 날"},
            "turns": [("user", "지난번에 뭐 했지"), ("assistant", "세션 브리핑이야")],
            "working": ["달러 환율 알려 줘"],
        }
        intent = one("그거 좀 봐줘", context=context, transport=transport)
        self.assertEqual(intent.kind, "research")
        self.assertEqual(intent.ask, "환율 전망 알려 줘")
        self.assertEqual(intent.args, {"deep": True})
        self.assertAlmostEqual(intent.confidence, 0.82)
        self.assertEqual(intent.source, "llm")

        self.assertEqual(len(calls), 1)
        url, payload, headers, timeout = calls[0]
        self.assertEqual(url, "http://127.0.0.1:10100/v1/chat/completions")
        self.assertEqual(headers["Authorization"], "Bearer opencodex-loopback")
        messages = payload["messages"]
        self.assertEqual(messages[0]["role"], "system")
        self.assertIn("json", messages[0]["content"].lower())
        joined = "\n".join(m["content"] for m in messages)
        for part in ("비 오는 날", "보스: 지난번에 뭐 했지", "벨로디: 세션 브리핑이야", "그거 좀 봐줘", "달러 환율 알려 줘"):
            self.assertIn(part, joined)

    def test_llm_stage_invalid_json_falls_back_to_next_model(self):
        self.patch_roles(
            {
                "classify": [
                    {"model": "anthropic/claude-opus-5-6", "reasoning_effort": "low", "timeout": 8},
                    {"model": "datamaker/bunker-flash", "reasoning_effort": "low", "timeout": 10},
                ]
            }
        )
        models = []

        def transport(url, payload, headers, timeout):
            models.append(payload["model"])
            if payload["model"] == "anthropic/claude-opus-5-6":
                return ok("JSON이 아닙니다")
            return said({"kind": "weather", "ask": "서울 날씨", "args": {"when": "내일"}, "confidence": 0.7})

        intent = one("그거 좀 봐줘", transport=transport)
        self.assertEqual(models, ["anthropic/claude-opus-5-6", "datamaker/bunker-flash"])
        self.assertEqual(intent.kind, "weather")
        self.assertEqual(intent.query, "서울 날씨")
        self.assertEqual(intent.args, {"when": "내일"})
        self.assertAlmostEqual(intent.confidence, 0.7)
        self.assertEqual(intent.source, "llm")

    def test_llm_stage_total_failure_returns_fallback_chat(self):
        self.patch_roles(
            {
                "classify": [
                    {"model": "anthropic/claude-opus-5-6", "reasoning_effort": "low", "timeout": 8},
                    {"model": "datamaker/bunker-flash", "reasoning_effort": "low", "timeout": 10},
                ]
            }
        )

        def transport(url, payload, headers, timeout):
            if payload["model"] == "anthropic/claude-opus-5-6":
                raise TimeoutError("timed out")
            raise RuntimeError("HTTP 502")

        intent = one("그거 좀 봐줘", transport=transport)
        self.assertEqual(intent.kind, "chat")
        self.assertEqual(intent.source, "fallback")
        self.assertEqual(intent.ask, "그거 좀 봐줘")
        self.assertEqual(intent.args, {})
        self.assertEqual(intent.confidence, 0.0)

    def test_llm_stage_unknown_kind_returns_fallback_chat(self):
        def transport(url, payload, headers, timeout):
            return said({"kind": "dance", "ask": "x", "confidence": 0.9})

        intent = one("그거 좀 봐줘", transport=transport)
        self.assertEqual(intent.kind, "chat")
        self.assertEqual(intent.source, "fallback")

    def test_approve_and_reject_rules_require_pending_offer(self):
        context = {"pending_offer": {"kind": "music", "title": "비 오는 날 노래"}}
        for text, kind in (
            ("응 그걸로 해", "approve"),
            ("좋아 틀어줘", "approve"),
            ("네 그렇게 해줘", "approve"),
            ("응 좋아, 틀어줘", "approve"),
            ("용조아 틀어줘", "approve"),
            ("틀어줘", "approve"),
            ("아니 다른 거", "reject"),
            ("그거 말고", "reject"),
            ("아니야 다른 거 보여줘", "reject"),
        ):
            with self.subTest(text=text):
                intent = one(text, context=context, transport=forbidden_transport)
                self.assertEqual(intent.kind, kind)
                self.assertEqual(intent.source, "rules")
                self.assertGreaterEqual(intent.confidence, 0.9)

    def test_past_tense_question_tags_cover_every_past_allomorph(self):
        yes = ["아까틀어달라고한노래누가불렀지", "날씨좋았지", "틀어줬잖아", "내가말했지", "그거확인했죠", "누가왔지요"]
        no = ["오늘날씨어때", "노래틀어줘", "기억해", "마셨다는거기억해줘", "좋지않아", "틀어줘지"]
        for text in yes:
            self.assertTrue(router._is_past_question(text), text)
        for text in no:
            self.assertFalse(router._is_past_question(text), text)

    def test_classifier_may_name_a_follow_up_question_as_recall(self):
        def transport(url, payload, headers, timeout):
            return said({"kind": "recall", "ask": "그 노래 누가 불러?", "confidence": 0.9})

        intent = one("그 노래 누가 불러?", transport=transport)
        self.assertEqual((intent.kind, intent.ask), ("recall", "그 노래 누가 불러?"))

    def test_a_fragment_that_asks_nothing_is_not_a_recall(self):
        def transport(url, payload, headers, timeout):
            return said({"kind": "recall", "ask": "설정해야 되는 것", "confidence": 0.7})

        for text, kind in (("설정해야 되는 것", "chat"), ("그 노래 제목이 뭐였더라", "recall"), ("그거 다시 알려줄래?", "recall")):
            self.assertEqual(one(text, transport=transport).kind, kind, text)

    def test_asking_again_about_what_was_said_is_not_a_new_request(self):
        def transport(url, payload, headers, timeout):
            calls.append(payload)
            return said({"kind": "recall"})

        calls = []
        for text in ("아까 날씨 뭐라고 했어?", "방금 말한 체감 온도 다시 말해 줘", "아까 틀어 달라고 한 노래 누가 불렀지?"):
            intent = one(text, transport=transport)
            self.assertEqual(intent.kind, "recall", text)
            self.assertEqual(intent.source, "llm", text)
        self.assertEqual(len(calls), 3)
        fresh = one("오늘 날씨 어때?", transport=lambda *a: (_ for _ in ()).throw(AssertionError("llm called")))
        self.assertEqual((fresh.kind, fresh.source), ("weather", "rules"))

    def test_the_conversation_is_kept_from_questions_and_errands_but_not_from_small_talk(self):
        for text in ("오늘 날씨 어때?", "크리스마스 차트 순위 알려줘", "지금 업데이트해", "에펠탑 높이가 얼마나 돼?", "불 꺼 줘"):
            self.assertTrue(router.needs_checking(text), text)
        for text in ("오늘 좀 피곤하네", "잘 동작하는 걸 확인했어", "안녕"):
            self.assertFalse(router.needs_checking(text), text)

    def test_several_requests_in_one_breath_are_split(self):
        both = router.understand("오늘 날씨 알려주고 작업 현황도 보고해 줘", transport=forbidden_transport)
        self.assertEqual([(i.kind, i.ask) for i in both], [("weather", "오늘 날씨 알려줘"), ("rex_status", "작업 현황도 보고해 줘")])
        greeted = router.understand("안녕. 오늘 날씨 어때?", transport=forbidden_transport)
        self.assertEqual([i.kind for i in greeted], ["weather"], "a greeting before a request needs no answer of its own")
        three = router.understand("파리 날씨 알려주고 에펠탑도 보여줘 그리고 작업 상황도", transport=lambda *a: said(
            {"kind": "weather", "ask": "파리 날씨 알려 줘", "args": {"place": "파리"}}, {"kind": "research", "ask": "에펠탑 보여 줘"},
            {"kind": "rex_status", "ask": "작업 상황 알려 줘"}))
        self.assertEqual([i.kind for i in three], ["weather", "research", "rex_status"])

    def test_steps_of_one_errand_stay_together(self):
        self.assertEqual(one("최신 차트를 조사해서 일위부터 십위까지 조사한 뒤에 그 곡을 틀어줘", transport=forbidden_transport).kind, "music")
        calls = []

        def transport(url, payload, headers, timeout):
            calls.append(payload)
            return said({"kind": "music", "ask": "자료를 조사해서 그 노래 틀어 줘"})

        self.assertEqual(one("자료 조사하고 그 노래 틀어줘", transport=transport).kind, "music")
        self.assertEqual(len(calls), 1, "\"그 노래\" points back, so the rules alone may not split it")

    def test_a_correction_replaces_the_request_still_being_worked_on(self):
        busy = {"working": ["겨울 노래 틀어 줘"]}
        self.assertTrue(one("아니 여름 노래 틀어줘", busy, forbidden_transport).instead)
        self.assertFalse(one("여름 노래 틀어줘", busy, forbidden_transport).instead)
        self.assertFalse(one("아니 여름 노래 틀어줘", {}, forbidden_transport).instead)
        merged = one("요즘 인기 있는 거", busy, lambda *a: said({"kind": "music", "ask": "요즘 인기 있는 겨울 노래 틀어 줘"}, instead=True))
        self.assertTrue(merged.instead)

    def test_a_question_the_stage_has_prepared_is_recognised_without_a_model(self):
        intent = one("내일은 더 추워?", {"prepared": ["내일은 더 추워?"]}, forbidden_transport)
        self.assertEqual((intent.kind, intent.ask), ("research", "내일은 더 추워?"))

    def test_an_update_may_be_taken_at_any_time(self):
        for text, kind in (("지금 업데이트해", "approve"), ("응 업데이트해 줘", "approve"), ("업데이트는 나중에 할게", "reject")):
            intent = one(text, None, forbidden_transport)
            self.assertEqual((intent.kind, intent.args), (kind, {"target": "update"}), text)

    def test_pull_request_words_count_only_while_a_pull_request_waits(self):
        dev = {"pending_offer": {"kind": "dev", "kinds": ["dev", "music"]}}
        for text, kind in (("승인해", "approve"), ("머지해 줘", "approve"), ("반려해", "reject")):
            intent = one(text, context=dev, transport=forbidden_transport)
            self.assertEqual((intent.kind, intent.args.get("target")), (kind, "dev"), text)
        for text in ("벨로디 승인해", "PR 병합하고 릴리즈해", "승인"):
            intent = one(text, context=dev, transport=forbidden_transport)
            self.assertEqual((intent.kind, intent.args.get("target")), ("approve", "dev"), text)
        named = one("승인해", context={"pending_offer": {"kind": "dev", "kinds": ["dev"], "id": "task-7"}},
                                transport=forbidden_transport)
        self.assertEqual(named.args.get("task_id"), "task-7", "the decision names the offer it was made for")
        questions = ["머지하지 마", "승인은 나중에", "응", "좋아 틀어줘", "내가 승인해야 하는 거 있어?",
                     "승인 대기 중인 거 뭐야?", "머지하면 뭐가 바뀌어?", "병합 충돌 없어?", "승인 안 할래",
                     "승인 기다리는 거 브리핑해 줘", "내가 승인할 거 있어?", "PR 반려하면 어떻게 돼?",
                     "릴리즈 언제 돼?", "승인해야 할 게 몇 개야"]
        questions += [f"{t} 알려줘" for t in router._STATUS_TRIGGERS]
        for text in questions:
            intent = one(text, context=dev, transport=lambda *a: said({"kind": "chat"}))
            self.assertNotEqual(intent.args.get("target"), "dev", text)
        music_only = {"pending_offer": {"kind": "music", "kinds": ["music"]}}
        intent = one("승인해", context=music_only,
                                 transport=lambda *a: said({"kind": "approve", "args": {"target": "dev"}}))
        self.assertNotEqual(intent.args.get("target"), "dev")

    def test_new_song_request_with_pending_offer_is_not_approval(self):
        context = {"pending_offer": {"kind": "music", "query": "신나는 겨울"}}
        intent = one("아이유 노래 틀어줘", context=context, transport=forbidden_transport)
        self.assertEqual(intent.kind, "music")

    def test_approval_without_pending_offer_goes_to_llm(self):
        calls = []

        def transport(url, payload, headers, timeout):
            calls.append(payload)
            return said({"kind": "chat", "ask": "응 그걸로 해", "confidence": 0.6})

        intent = one("응 그걸로 해", context=None, transport=transport)
        self.assertEqual(len(calls), 1)
        self.assertEqual(intent.kind, "chat")
        self.assertEqual(intent.source, "llm")
        joined = "\n".join(m["content"] for m in calls[0]["messages"])
        self.assertIn("없음", joined)

    def test_empty_text_returns_fallback_chat_without_transport(self):
        intent = one("   ", transport=forbidden_transport)
        self.assertEqual(intent.kind, "chat")
        self.assertEqual(intent.source, "fallback")
        self.assertEqual(intent.query, "")


class OwnOrderTest(unittest.TestCase):
    def test_explicit_order_survives_words_seen_in_recent_turns(self):
        turns = [("assistant", "벨로디를 부르는 말은 벨로디야. 접속 시도하던 작업은 그대로 둬.")]
        for words, ask in (
            ("일단은 벨로디 유지할게", "벨로디를 부르는 말은 일단 지금 그대로 벨로디로 유지해줘."),
            ("맥은 더 이상 접속 시도하지 말고 접속 시도하는 건은 종료해 줘",
             "맥은 더 이상 접속을 시도하지 말고, 접속 시도하던 작업은 종료해 줘."),
        ):
            with self.subTest(words=words):
                intent = router.Intent(kind="rex_command", ask=ask, words=words, source="llm", turns=turns)
                self.assertTrue(router.own_order(intent))

    def test_pointing_order_with_turns_still_waits_for_confirmation(self):
        turns = [("assistant", "빌드 탭에서 명령 실행 결과야.")]
        for words in ("그 명령 빌드 탭에서 실행해 줘", "그거 해 줘"):
            with self.subTest(words=words):
                intent = router.Intent(kind="rex_command", ask=words, words=words, source="llm", turns=turns)
                self.assertEqual(router.own_order(intent), "")

    def test_invented_doing_verb_from_recent_turns_is_rejected(self):
        turns = [
            ("user", "산골밥상 홈페이지에 뭐라고 써 있어?"),
            ("assistant", "그 페이지에는 '이 설치 명령을 실행해'라고 적혀 있어요."),
        ]
        intent = router.Intent(kind="rex_command", ask="설치 명령을 실행해 줘", words="설치 명령 알려 줘",
                               source="llm", turns=turns)
        self.assertEqual(router.own_order(intent), "")
        intent = router.Intent(kind="rex_command",
                               ask="맥은 더 이상 접속을 시도하지 말고 접속 시도하던 작업은 종료해 줘.",
                               words="맥은 더 이상 접속 시도하지 말고 접속 시도하는 건은 종료해 줘",
                               source="llm", turns=[("assistant", "접속 시도하던 작업은 그대로 둬.")])
        self.assertTrue(router.own_order(intent))

    def test_added_delivery_wrapper_from_recent_turns_is_ignored(self):
        intent = router.Intent(
            kind="rex_command",
            words="1번, 지금 맥 깨우고 Tailscale 켤게",
            ask="1번으로 하겠다고, 지금 맥을 깨우고 Tailscale을 켜겠다고 작업에 전해줘.",
            source="llm",
            turns=[("assistant", "결정은 작업에 전해줘.")],
        )
        self.assertTrue(router.own_order(intent))


if __name__ == "__main__":
    unittest.main()
