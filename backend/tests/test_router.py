import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import roles
import router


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
    {"text": "오늘 서울 날씨 어때?", "kind": "weather", "args": {"when": "오늘"}},
    {"text": "내일 비 와?", "kind": "weather", "args": {"when": "내일"}},
    {"text": "주말 날씨 알려줘", "kind": "weather", "args": {"when": "주말"}},
    {"text": "모레 기온 어때", "kind": "weather", "args": {"when": "모레"}},
    {"text": "지금 미세먼지 어때?", "kind": "weather", "args": {"when": "지금"}},
    {"text": "우산 챙겨야 할까?", "kind": "weather", "args": {"when": "오늘"}},
    # time
    {"text": "지금 몇 시야?", "kind": "time", "args": {}},
    {"text": "현재 시각 알려줘", "kind": "time", "args": {}},
    {"text": "지금 시간이 몇 시야", "kind": "time", "args": {}},
    # scene
    {"text": "화면 분위기 바꿔줘", "kind": "scene", "args": {"theme": ""}},
    {"text": "크리스마스 분위기로 바꿔줘", "kind": "scene", "args": {"theme": "christmas"}},
    {"text": "비 오는 배경으로 해줘", "kind": "scene", "args": {"theme": "rain"}},
    {"text": "우주 테마 보여줘", "kind": "scene", "args": {"theme": "stars"}},
    {"text": "가을 낙엽 분위기로 해줘", "kind": "scene", "args": {"theme": "leaves"}},
    {"text": "노을 지는 배경으로 바꿔줘", "kind": "scene", "args": {"theme": "sunset"}},
    {"text": "사이버펑크 네온 테마", "kind": "scene", "args": {"theme": "cyber"}},
    # research
    {"text": "최신 AI 뉴스 찾아봐", "kind": "research", "args": {"mode": "search"}},
    {
        "text": "파이썬과 러스트 성능 비교 분석해줘",
        "kind": "research",
        "args": {"mode": "analysis"},
    },
    {"text": "왜 이 오류가 나는지 조사해줘", "kind": "research", "args": {"mode": "search"}},
    {"text": "인터넷에서 오늘 환율 검색해줘", "kind": "research", "args": {"mode": "search"}},
]


class RuleStageTest(unittest.TestCase):
    def test_rule_stage_cases(self):
        self.assertGreaterEqual(len(RULE_CASES), 25)
        for case in RULE_CASES:
            with self.subTest(text=case["text"]):
                intent = router.classify(case["text"], transport=forbidden_transport)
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
                "scene",
                "dev",
                "memory",
                "research",
            },
        )

    def test_ambiguous_utterance_falls_through_to_llm(self):
        calls = []

        def transport(url, payload, headers, timeout):
            calls.append(payload)
            return ok('{"kind": "chat", "query": "그거 좀 봐줘", "args": {}, "confidence": 0.5}')

        intent = router.classify("그거 좀 봐줘", transport=transport)
        self.assertEqual(len(calls), 1)
        self.assertEqual(intent.source, "llm")
        self.assertEqual(intent.kind, "chat")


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
            return ok(
                '```json\n{"kind": "research", "query": "환율 전망", '
                '"args": {"mode": "analysis"}, "confidence": 0.82}\n```'
            )

        context = {
            "pending_offer": "비 오는 날 노래 틀래요?",
            "turns": [
                {"role": "user", "content": "지난번에 뭐 했지"},
                {"role": "assistant", "content": "세션 브리핑이야"},
            ],
        }
        intent = router.classify("그거 좀 봐줘", context=context, transport=transport)
        self.assertEqual(intent.kind, "research")
        self.assertEqual(intent.query, "환율 전망")
        self.assertEqual(intent.args, {"mode": "analysis"})
        self.assertAlmostEqual(intent.confidence, 0.82)
        self.assertEqual(intent.source, "llm")

        self.assertEqual(len(calls), 1)
        url, payload, headers, timeout = calls[0]
        self.assertEqual(url, "http://127.0.0.1:10100/v1/chat/completions")
        self.assertEqual(headers["Authorization"], "Bearer opencodex-loopback")
        self.assertEqual(payload["model"], "anthropic/claude-opus-5-6")
        self.assertEqual(payload["reasoning_effort"], "low")
        self.assertEqual(timeout, 8)
        messages = payload["messages"]
        self.assertEqual(messages[0]["role"], "system")
        self.assertIn("json", messages[0]["content"].lower())
        joined = "\n".join(m["content"] for m in messages)
        self.assertIn("비 오는 날 노래 틀래요?", joined)
        self.assertIn("지난번에 뭐 했지", joined)
        self.assertIn("세션 브리핑이야", joined)
        self.assertIn("그거 좀 봐줘", joined)
        self.assertIn("pending_offer", joined)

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
            return ok(
                '{"kind": "weather", "query": "서울 날씨", '
                '"args": {"when": "내일"}, "confidence": 0.7}'
            )

        intent = router.classify("그거 좀 봐줘", transport=transport)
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

        intent = router.classify("그거 좀 봐줘", transport=transport)
        self.assertEqual(intent.kind, "chat")
        self.assertEqual(intent.source, "fallback")
        self.assertEqual(intent.query, "그거 좀 봐줘")
        self.assertEqual(intent.args, {})
        self.assertEqual(intent.confidence, 0.0)

    def test_llm_stage_unknown_kind_returns_fallback_chat(self):
        def transport(url, payload, headers, timeout):
            return ok('{"kind": "dance", "query": "x", "args": {}, "confidence": 0.9}')

        intent = router.classify("그거 좀 봐줘", transport=transport)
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
                intent = router.classify(text, context=context, transport=forbidden_transport)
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
            return ok('{"kind": "recall", "query": "그 노래 누가 불러?", "args": {}, "confidence": 0.9}')

        intent = router.classify("그 노래 누가 불러?", transport=transport)
        self.assertEqual((intent.kind, intent.query), ("recall", "그 노래 누가 불러?"))

    def test_a_fragment_that_asks_nothing_is_not_a_recall(self):
        def transport(url, payload, headers, timeout):
            return ok('{"kind": "recall", "query": "설정해야 되는 것", "args": {}, "confidence": 0.7}')

        for text, kind in (("설정해야 되는 것", "chat"), ("그 노래 제목이 뭐였더라", "recall"), ("그거 다시 알려줄래?", "recall")):
            self.assertEqual(router.classify(text, transport=transport).kind, kind, text)

    def test_asking_again_about_what_was_said_is_not_a_new_request(self):
        def transport(url, payload, headers, timeout):
            calls.append(payload)
            return ok('{"kind": "chat"}')

        calls = []
        for text in ("아까 날씨 뭐라고 했어?", "방금 말한 체감 온도 다시 말해 줘", "아까 틀어 달라고 한 노래 누가 불렀지?"):
            intent = router.classify(text, transport=transport)
            self.assertEqual(intent.kind, "recall", text)
            self.assertEqual(intent.source, "llm", text)
        self.assertEqual(len(calls), 3)
        self.assertIn("recall", "\n".join(m["content"] for m in calls[0]["messages"]))
        fresh = router.classify("오늘 날씨 어때?", transport=lambda *a: (_ for _ in ()).throw(AssertionError("llm called")))
        self.assertEqual((fresh.kind, fresh.source), ("weather", "rules"))

    def test_rule_kind_runs_the_rules_only(self):
        self.assertEqual(router.rule_kind("오늘 날씨 어때?"), "weather")
        self.assertEqual(router.rule_kind("오늘 기분 어때?"), "chat")
        self.assertIsNone(router.rule_kind("음 그거 있잖아 아까 말한 거 어떻게 됐어"))

    def test_pull_request_words_count_only_while_a_pull_request_waits(self):
        dev = {"pending_offer": {"kind": "dev", "kinds": ["dev", "music"]}}
        for text, kind in (("승인해", "approve"), ("머지해 줘", "approve"), ("반려해", "reject")):
            intent = router.classify(text, context=dev, transport=forbidden_transport)
            self.assertEqual((intent.kind, intent.args.get("target")), (kind, "dev"), text)
        for text in ("벨로디 승인해", "PR 병합하고 릴리즈해", "승인"):
            intent = router.classify(text, context=dev, transport=forbidden_transport)
            self.assertEqual((intent.kind, intent.args.get("target")), ("approve", "dev"), text)
        named = router.classify("승인해", context={"pending_offer": {"kind": "dev", "kinds": ["dev"], "id": "task-7"}},
                                transport=forbidden_transport)
        self.assertEqual(named.args.get("task_id"), "task-7", "the decision names the offer it was made for")
        questions = ["머지하지 마", "승인은 나중에", "응", "좋아 틀어줘", "내가 승인해야 하는 거 있어?",
                     "승인 대기 중인 거 뭐야?", "머지하면 뭐가 바뀌어?", "병합 충돌 없어?", "승인 안 할래",
                     "승인 기다리는 거 브리핑해 줘", "내가 승인할 거 있어?", "PR 반려하면 어떻게 돼?",
                     "릴리즈 언제 돼?", "승인해야 할 게 몇 개야"]
        questions += [f"{t} 알려줘" for t in router._STATUS_TRIGGERS]
        for text in questions:
            intent = router.classify(text, context=dev, transport=lambda *a: ok('{"kind": "chat"}'))
            self.assertNotEqual(intent.args.get("target"), "dev", text)
        music_only = {"pending_offer": {"kind": "music", "kinds": ["music"]}}
        intent = router.classify("승인해", context=music_only,
                                 transport=lambda *a: ok('{"kind": "approve", "args": {"target": "dev"}}'))
        self.assertNotEqual(intent.args.get("target"), "dev")

    def test_new_song_request_with_pending_offer_is_not_approval(self):
        context = {"pending_offer": {"kind": "music", "query": "신나는 겨울"}}
        intent = router.classify("아이유 노래 틀어줘", context=context, transport=forbidden_transport)
        self.assertEqual(intent.kind, "music")

    def test_approval_without_pending_offer_goes_to_llm(self):
        calls = []

        def transport(url, payload, headers, timeout):
            calls.append(payload)
            return ok('{"kind": "chat", "query": "응 그걸로 해", "args": {}, "confidence": 0.6}')

        intent = router.classify("응 그걸로 해", context=None, transport=transport)
        self.assertEqual(len(calls), 1)
        self.assertEqual(intent.kind, "chat")
        self.assertEqual(intent.source, "llm")
        joined = "\n".join(m["content"] for m in calls[0]["messages"])
        self.assertIn("없음", joined)

    def test_list_context_turns_are_included_in_prompt(self):
        calls = []

        def transport(url, payload, headers, timeout):
            calls.append(payload)
            return ok('{"kind": "chat", "query": "그거 좀 봐줘", "args": {}, "confidence": 0.5}')

        context = [
            {"role": "user", "content": "어제 세션 얘기"},
            {"role": "assistant", "content": "브리핑 완료"},
        ]
        router.classify("그거 좀 봐줘", context=context, transport=transport)
        self.assertEqual(len(calls), 1)
        joined = "\n".join(m["content"] for m in calls[0]["messages"])
        self.assertIn("어제 세션 얘기", joined)
        self.assertIn("브리핑 완료", joined)

    def test_empty_text_returns_fallback_chat_without_transport(self):
        intent = router.classify("   ", transport=forbidden_transport)
        self.assertEqual(intent.kind, "chat")
        self.assertEqual(intent.source, "fallback")
        self.assertEqual(intent.query, "")


if __name__ == "__main__":
    unittest.main()
