import json
import os
import stat
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from memory import Memory


class FakeLLM:
    def __init__(self, responses=None):
        self.responses = list(responses or [])
        self.calls = []

    def __call__(self, messages, json_mode):
        self.calls.append((messages, json_mode))
        if not self.responses:
            return "{}"
        nxt = self.responses.pop(0)
        if isinstance(nxt, Exception):
            raise nxt
        return nxt


class MemoryTestBase(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.db = Path(self.tmp.name) / "velody" / "memory.db"

    def tearDown(self) -> None:
        self.tmp.cleanup()


class RecordAndTranscriptTest(MemoryTestBase):
    def test_record_ignores_empty_text(self) -> None:
        m = Memory(self.db)
        self.assertEqual(m.record("user", "", "s1"), 0)
        self.assertEqual(m.record("user", "   \n\t", "s1"), 0)
        self.assertEqual(m.export()["turns"], [])

    def test_record_rejects_unknown_role(self) -> None:
        m = Memory(self.db)
        with self.assertRaises(ValueError):
            m.record("robot", "hello", "s1")

    def test_recent_transcript_order_and_format(self) -> None:
        m = Memory(self.db)
        m.record("user", "안녕 벨로디", "s1")
        m.record("assistant", "안녕하세요 보스", "s1")
        m.record("user", "레딧 상태 알려줘", "s1")
        text = m.recent_transcript()
        lines = text.splitlines()
        self.assertEqual(
            lines,
            ["보스: 안녕 벨로디", "벨로디: 안녕하세요 보스", "보스: 레딧 상태 알려줘"],
        )

    def test_recent_transcript_trims_oldest_side(self) -> None:
        m = Memory(self.db)
        for i in range(10):
            m.record("user", f"오래된 대화 {i}", "s1")
        m.record("user", "가장 최근 질문", "s1")
        text = m.recent_transcript(max_chars=60)
        self.assertLessEqual(len(text), 60)
        self.assertTrue(text.endswith("보스: 가장 최근 질문"))
        self.assertNotIn("오래된 대화 0", text)

    def test_recent_transcript_truncates_single_long_newest_line(self) -> None:
        m = Memory(self.db)
        m.record("user", "가" * 50, "s1")
        text = m.recent_transcript(max_chars=20)
        self.assertLessEqual(len(text), 20)
        self.assertEqual(text, ("보스: " + "가" * 50)[-20:])


class VocabTest(MemoryTestBase):
    def test_vocab_counts_case_and_stopwords(self) -> None:
        m = Memory(self.db)
        m.record("user", "GitHub랑 Rex에서 OMP 프로젝트 배포했어", "s1")
        m.record("user", "그리고 진짜 GitHub 다시 확인해줘 the and is", "s1")
        m.record("assistant", "GitHub 확인했습니다", "s1")
        export = m.export()
        vocab = {row["term"]: row["count"] for row in export["vocab"]}
        self.assertEqual(vocab["GitHub"], 2)
        self.assertEqual(vocab["Rex"], 1)
        self.assertEqual(vocab["OMP"], 1)
        self.assertIn("프로젝트", vocab)
        for stop in ("그리고", "진짜", "the", "and"):
            self.assertNotIn(stop, vocab)
        # assistant turns do not feed vocab
        self.assertEqual(vocab.get("확인했습니다"), None)

    def test_vocab_short_tokens_excluded(self) -> None:
        m = Memory(self.db)
        m.record("user", "is ok 고 만 가나다", "s1")
        vocab = {row["term"] for row in m.export()["vocab"]}
        self.assertNotIn("is", vocab)
        self.assertNotIn("ok", vocab)
        self.assertNotIn("고", vocab)
        self.assertNotIn("만", vocab)
        self.assertIn("가나다", vocab)


class CorrectionTest(MemoryTestBase):
    def test_apply_hangul_substring_and_ascii_boundary(self) -> None:
        m = Memory(self.db)
        m.learn_correction("기타", "깃허브")
        m.learn_correction("rex", "Rex")
        self.assertEqual(
            m.apply_corrections("기타에서 기타가 레딧에"),
            "깃허브에서 깃허브가 레딧에",
        )
        self.assertEqual(
            m.apply_corrections("rex에서 Rexx rex와 rex"),
            "Rex에서 Rexx Rex와 Rex",
        )
        self.assertEqual(m.apply_corrections("변경할 것 없음"), "변경할 것 없음")

    def test_a_name_that_was_learned_to_be_another_can_be_said_again(self) -> None:
        m = Memory(self.db)
        m.learn_correction("홍영주", "송영주")
        self.assertEqual(m.apply_corrections("홍영주 노래 틀어줘"), "송영주 노래 틀어줘")
        self.assertEqual(m.apply_corrections("송영주 말고 홍영주"), "송영주 말고 홍영주")
        m.learn_correction("송영주", "홍영주")
        for name in ("홍영주", "송영주"):
            self.assertEqual(m.apply_corrections(f"{name} 노래 틀어줘"), f"{name} 노래 틀어줘")

    def test_learn_correction_increments_and_applies_longest_first(self) -> None:
        m = Memory(self.db)
        m.learn_correction("깃", "X")
        m.learn_correction("깃허브", "GitHub")
        m.learn_correction("깃허브", "GitHub")
        corrections = {row["wrong"]: row for row in m.export()["corrections"]}
        self.assertEqual(corrections["깃허브"]["right"], "GitHub")
        self.assertEqual(corrections["깃허브"]["count"], 2)
        # longest wrong term wins over a shorter overlapping one
        self.assertEqual(m.apply_corrections("깃허브 확인"), "GitHub 확인")

    def test_learn_correction_ignores_empty_and_identical(self) -> None:
        m = Memory(self.db)
        m.learn_correction("", "깃허브")
        m.learn_correction("깃허브", "")
        m.learn_correction("깃허브", "깃허브")
        self.assertEqual(m.export()["corrections"], [])

    def test_detect_correction_utterances(self) -> None:
        m = Memory(self.db)
        cases = [
            ("기타가 아니라 깃허브야", ("기타", "깃허브")),
            ("깃허브라고 했잖아 기타 말고", ("기타", "깃허브")),
            ("기타 말고 깃허브", ("기타", "깃허브")),
            ("그건 렉스가 아니라 Rex야", ("렉스", "Rex")),
            ("렉스 말고 Rex라고", ("렉스", "Rex")),
            ("기타 아니고 깃허브야", ("기타", "깃허브")),
            ("깃허브라고 했어 기타 말고", ("기타", "깃허브")),
            ("오피엠 말고 OMP야", ("오피엠", "OMP")),
            ("기타가 아니라 깃허브입니다", ("기타", "깃허브")),
            ("아니 기타 말고 깃허브라고", ("기타", "깃허브")),
            ("기타가 아니고 깃허브", ("기타", "깃허브")),
        ]
        for utterance, expected in cases:
            with self.subTest(utterance=utterance):
                self.assertEqual(m.detect_correction(utterance), expected)

    def test_detect_correction_none_on_plain_speech(self) -> None:
        m = Memory(self.db)
        for utterance in ("오늘 날씨 어때?", "깃허브야", "프로젝트 진행 상황 알려줘", ""):
            with self.subTest(utterance=utterance):
                self.assertIsNone(m.detect_correction(utterance))

    def test_detect_correction_keeps_wrong_right_distinct(self) -> None:
        m = Memory(self.db)
        self.assertIsNone(m.detect_correction("기타 말고 기타"))


class DistillTest(MemoryTestBase):
    def make_llm_response(self, payload: dict) -> str:
        return json.dumps(payload, ensure_ascii=False)

    def test_distill_noop_without_llm(self) -> None:
        m = Memory(self.db)
        m.record("user", "안녕", "s1")
        result = m.distill()
        self.assertEqual(result["turns"], 0)
        self.assertEqual(m.export()["turns"][0]["processed"], 0)

    def test_distill_extracts_facts_style_suggestions_and_marks_processed(self) -> None:
        payload = {
            "facts": [
                {
                    "key": "name",
                    "value": "김철수",
                    "kind": "identity",
                    "confidence": 0.9,
                    "evidence": "제 이름은 김철수예요",
                },
                {
                    "key": "coffee",
                    "value": "아메리카노",
                    "kind": "preference",
                    "confidence": 0.7,
                    "evidence": "아메리카노 좋아해요",
                },
            ],
            "style": {"speech": "해요체", "length": "짧게", "tone": "다정하게"},
            "suggestions": [
                {"text": "아침 브리핑에 커피 주문을 넣어보세요", "reason": "커피 선호"},
            ],
        }
        llm = FakeLLM([self.make_llm_response(payload)])
        m = Memory(self.db, llm=llm)
        m.record("user", "제 이름은 김철수예요", "s1")
        m.record("assistant", "반가워요 철수님", "s1")
        result = m.distill()
        self.assertTrue(result["ok"])
        self.assertEqual(result["turns"], 1)
        self.assertEqual(len(llm.calls), 1)
        messages, json_mode = llm.calls[0]
        self.assertTrue(json_mode)
        self.assertIn("김철수예요", json.dumps(messages, ensure_ascii=False))

        export = m.export()
        facts = {row["key"]: row for row in export["facts"]}
        self.assertEqual(facts["name"]["value"], "김철수")
        self.assertEqual(facts["name"]["kind"], "identity")
        self.assertEqual(facts["coffee"]["confidence"], 0.7)
        style = {row["key"]: row["value"] for row in export["style"]}
        self.assertEqual(style["speech"], "해요체")
        pending = m.pending_suggestions()
        self.assertEqual(len(pending), 1)
        self.assertIn("아침 브리핑", pending[0]["text"])
        self.assertEqual(pending[0]["status"], "new")

        # no unprocessed turns -> llm not called again
        result2 = m.distill()
        self.assertEqual(result2["turns"], 0)
        self.assertEqual(len(llm.calls), 1)

    def test_only_the_boss_s_own_words_become_facts(self) -> None:
        """Four of the eleven facts of 2026-12-22 were taken from what Velody had read out."""
        def believes(messages, json_mode):
            turns = json.loads(messages[-1]["content"])["turns"]
            facts = [{"key": f"k{i}", "value": t["text"], "kind": "habit", "confidence": 1.0} for i, t in enumerate(turns)]
            return {"facts": facts, "style": {"speech": turns[-1]["text"]}, "suggestions": [{"text": t["text"]} for t in turns]}

        m = Memory(self.db, llm=believes)
        m.record("user", "나는 커피를 좋아해", "s1")
        m.record("system", "버튼에 적힌 말", "s1")
        m.record("assistant", "그 페이지에는 보스가 설치를 늘 승인한다고 적혀 있어요", "s1")
        m.distill()
        stored = m.export()
        self.assertEqual([[row["value"] for row in stored["facts"]], [row["value"] for row in stored["style"]],
                          [row["text"] for row in stored["suggestions"]]], [["나는 커피를 좋아해"]] * 3)
        self.assertFalse({"설치를", "버튼에"} & {row["term"] for row in stored["vocab"]})

    def test_distill_max_turns_limits_batch_and_leaves_rest(self) -> None:
        payload = {"facts": [], "style": {}, "suggestions": []}
        llm = FakeLLM([self.make_llm_response(payload)])
        m = Memory(self.db, llm=llm)
        for i in range(5):
            m.record("user", f"메시지 {i}", "s1")
        result = m.distill(max_turns=3)
        self.assertEqual(result["turns"], 3)
        export = m.export()
        processed = [row["processed"] for row in export["turns"]]
        self.assertEqual(processed, [0, 0, 1, 1, 1])

    def test_distill_confidence_precedence_and_evidence_kept(self) -> None:
        first = {
            "facts": [
                {"key": "name", "value": "철수", "kind": "identity",
                 "confidence": 0.6, "evidence": "철수라고 해"},
            ]
        }
        second = {
            "facts": [
                {"key": "name", "value": "김철수", "kind": "identity",
                 "confidence": 0.9, "evidence": ""},
            ]
        }
        third = {
            "facts": [
                {"key": "name", "value": "다른이름", "kind": "identity",
                 "confidence": 0.4, "evidence": "낮은 확신"},
            ]
        }
        llm = FakeLLM([
            self.make_llm_response(first),
            self.make_llm_response(second),
            self.make_llm_response(third),
        ])
        m = Memory(self.db, llm=llm)
        m.record("user", "철수라고 해", "s1")
        m.distill()
        m.record("user", "김철수라고 불러", "s1")
        m.distill()
        m.record("user", "아무거나", "s1")
        m.distill()
        facts = {row["key"]: row for row in m.export()["facts"]}
        self.assertEqual(facts["name"]["value"], "김철수")
        self.assertEqual(facts["name"]["confidence"], 0.9)
        self.assertEqual(facts["name"]["evidence"], "철수라고 해")

    def test_distill_invalid_json_is_ignored_without_data_loss(self) -> None:
        first = {
            "facts": [
                {"key": "name", "value": "김철수", "kind": "identity",
                 "confidence": 0.9, "evidence": "김철수예요"},
            ]
        }
        llm = FakeLLM([self.make_llm_response(first), "not json {{{", "[]"])
        m = Memory(self.db, llm=llm)
        m.record("user", "김철수예요", "s1")
        m.distill()
        m.record("user", "새로운 대화", "s1")
        bad = m.distill()
        self.assertFalse(bad["ok"])
        self.assertEqual(bad["turns"], 0)
        bad_shape = m.distill()
        self.assertFalse(bad_shape["ok"])
        self.assertEqual(bad_shape["turns"], 0)
        export = m.export()
        self.assertEqual(export["facts"][0]["value"], "김철수")
        unprocessed = [row for row in export["turns"] if row["processed"] == 0]
        self.assertEqual(len(unprocessed), 1)
        self.assertEqual(unprocessed[0]["text"], "새로운 대화")

        # retry after invalid response still sees the unprocessed turn
        llm.responses.append("{}")
        good = m.distill()
        self.assertTrue(good["ok"])
        self.assertEqual(good["turns"], 1)

    def test_distill_handles_code_fenced_json(self) -> None:
        fenced = '```json\n{"facts":[{"key":"city","value":"서울","kind":"identity","confidence":0.8,"evidence":"서울 살아요"}]}\n```'
        llm = FakeLLM([fenced])
        m = Memory(self.db, llm=llm)
        m.record("user", "서울 살아요", "s1")
        result = m.distill()
        self.assertTrue(result["ok"])
        facts = {row["key"]: row for row in m.export()["facts"]}
        self.assertEqual(facts["city"]["value"], "서울")

    def test_distill_filters_secrets(self) -> None:
        hex_secret = "ab" * 24
        payload = {
            "facts": [
                {"key": "openai", "value": "sk-abc123456789", "kind": "preference",
                 "confidence": 0.9, "evidence": "키"},
                {"key": "github", "value": "ghp_abcdef1234567890", "kind": "preference",
                 "confidence": 0.9, "evidence": "토큰"},
                {"key": "slack", "value": "xoxb-12345-abcdef", "kind": "preference",
                 "confidence": 0.9, "evidence": "슬랙"},
                {"key": "aws", "value": "AKIAABCDEFGHIJKLMNOP", "kind": "preference",
                 "confidence": 0.9, "evidence": "aws"},
                {"key": "hash", "value": hex_secret, "kind": "preference",
                 "confidence": 0.9, "evidence": "해시"},
                {"key": "password", "value": "비밀번호는 1234야", "kind": "preference",
                 "confidence": 0.9, "evidence": "비번"},
                {"key": "coffee", "value": "아메리카노", "kind": "preference",
                 "confidence": 0.8, "evidence": "좋아해요"},
            ],
            "style": {"speech": "sk-style-secret", "tone": "다정함"},
            "suggestions": [
                {"text": "토큰은 ghp_abcdef1234567890 이거야", "reason": "x"},
                {"text": "저녁에 산책 어때요", "reason": "건강"},
            ],
        }
        llm = FakeLLM([self.make_llm_response(payload)])
        m = Memory(self.db, llm=llm)
        m.record("user", "아메리카노 좋아해요", "s1")
        m.distill()
        export = m.export()
        fact_keys = [row["key"] for row in export["facts"]]
        self.assertEqual(fact_keys, ["coffee"])
        style = {row["key"]: row["value"] for row in export["style"]}
        self.assertEqual(style, {"tone": "다정함"})
        pending = m.pending_suggestions()
        self.assertEqual([row["text"] for row in pending], ["저녁에 산책 어때요"])


class ContextAndExportTest(MemoryTestBase):
    def seed(self, m: Memory) -> None:
        payload = {
            "facts": [
                {"key": "name", "value": "김철수", "kind": "identity",
                 "confidence": 0.95, "evidence": "본명"},
                {"key": "call", "value": "보스", "kind": "identity",
                 "confidence": 0.9, "evidence": "보스라고 불러"},
                {"key": "coffee", "value": "아메리카노", "kind": "preference",
                 "confidence": 0.8, "evidence": "좋아해요"},
                {"key": "velody", "value": "Velody 앱 개발", "kind": "project",
                 "confidence": 0.85, "evidence": "만들고 있어"},
            ],
            "style": {"speech": "해요체", "length": "짧게", "tone": "다정하게"},
            "suggestions": [
                {"text": "아침 브리핑에 날씨를 넣어보세요", "reason": "매일 묻는 편"},
            ],
        }
        llm = FakeLLM([json.dumps(payload, ensure_ascii=False)])
        mem = Memory(self.db, llm=llm)
        m = mem
        m.record("user", "GitHub랑 Rex에서 Velody 프로젝트 하는 중이야", "s1")
        m.record("assistant", "알겠어요", "s1")
        m.record("user", "오늘 커피 마실래", "s1")
        m.distill()

    def test_card_context_leads_with_name_and_style_and_fits_limit(self) -> None:
        m = Memory(self.db)
        self.seed(m)
        card = m.card_context(max_chars=900)
        self.assertLessEqual(len(card), 900)
        lines = card.splitlines()
        self.assertTrue(lines[0].startswith("보스:"))
        self.assertIn("김철수", lines[0])
        self.assertIn("말투:", lines[1])
        self.assertIn("해요체", lines[1])
        self.assertIn("아메리카노", card)
        self.assertIn("Velody 앱 개발", card)
        self.assertIn("자주 쓰는 용어:", card)
        self.assertIn("GitHub", card)
        self.assertIn("최근 대화 주제:", card)
        # order: name, style, preference, project, vocab, topics
        self.assertLess(card.index("보스:"), card.index("말투:"))
        self.assertLess(card.index("말투:"), card.index("선호:"))
        self.assertLess(card.index("선호:"), card.index("프로젝트:"))
        self.assertLess(card.index("프로젝트:"), card.index("자주 쓰는 용어:"))
        self.assertLess(card.index("자주 쓰는 용어:"), card.index("최근 대화 주제:"))

    def test_card_context_can_leave_out_recent_topics(self) -> None:
        d = tempfile.mkdtemp()
        m = Memory(db_path=os.path.join(d, "m.db"))
        m.record("user", "오늘 날씨 어때?", "s1")
        m.record("user", "겨울 노래 틀어줘", "s1")
        with_topics = m.card_context(900)
        without = m.card_context(900, topics=False)
        self.assertIn("최근 대화 주제:", with_topics)
        self.assertNotIn("대화 주제", without)
        self.assertNotIn("오늘 날씨 어때?", without)

    def test_card_context_strict_max_chars(self) -> None:
        m = Memory(self.db)
        self.seed(m)
        for limit in (20, 60, 120):
            with self.subTest(limit=limit):
                card = m.card_context(max_chars=limit)
                self.assertLessEqual(len(card), limit)
                self.assertTrue(card.startswith("보스:"))
        # even a tiny limit never exceeds it
        self.assertLessEqual(len(m.card_context(max_chars=5)), 5)

    def test_card_context_vocab_top15_and_last3_topics(self) -> None:
        m = Memory(self.db)
        for i in range(20):
            m.record("user", f"용어{chr(0xAC00 + i)}번 반복 " + "가나다 " * (i % 3 + 1), "s1")
        for i in range(5):
            m.record("user", f"주제질문 {i}", "s1")
        card = m.card_context(max_chars=5000)
        vocab_line = [ln for ln in card.splitlines() if ln.startswith("자주 쓰는 용어:")][0]
        terms = vocab_line.split(":", 1)[1].strip().split(", ")
        self.assertEqual(len(terms), 15)
        topics_line = [ln for ln in card.splitlines() if ln.startswith("최근 대화 주제:")][0]
        self.assertIn("주제질문 2", topics_line)
        self.assertIn("주제질문 4", topics_line)
        self.assertNotIn("주제질문 0", topics_line)

    def test_agent_context_contains_facts_corrections_style_suggestions(self) -> None:
        m = Memory(self.db)
        self.seed(m)
        m.learn_correction("기타", "깃허브")
        agent = m.agent_context()
        self.assertLessEqual(len(agent), 3000)
        self.assertIn("김철수", agent)
        self.assertIn("아메리카노", agent)
        self.assertIn("Velody 앱 개발", agent)
        self.assertIn("해요체", agent)
        self.assertIn("기타", agent)
        self.assertIn("깃허브", agent)
        self.assertIn("아침 브리핑에 날씨를 넣어보세요", agent)
        self.assertLessEqual(len(m.agent_context(max_chars=80)), 80)

    def test_pending_suggestions_and_mark(self) -> None:
        m = Memory(self.db)
        llm = FakeLLM([json.dumps({
            "suggestions": [
                {"text": "제안 하나", "reason": "이유 하나"},
                {"text": "제안 둘", "reason": "이유 둘"},
            ]
        }, ensure_ascii=False)])
        m.llm = llm
        m.record("user", "대화", "s1")
        m.distill()
        pending = m.pending_suggestions(limit=3)
        self.assertEqual([p["text"] for p in pending], ["제안 하나", "제안 둘"])
        self.assertTrue(m.mark_suggestion(pending[0]["id"], "accepted"))
        pending = m.pending_suggestions()
        self.assertEqual([p["text"] for p in pending], ["제안 둘"])
        self.assertFalse(m.mark_suggestion(9999, "dismissed"))
        with self.assertRaises(ValueError):
            m.mark_suggestion(pending[0]["id"], "bogus")

    def test_export_and_forget(self) -> None:
        m = Memory(self.db)
        self.seed(m)
        export = m.export()
        for key in ("turns", "facts", "vocab", "corrections", "style", "suggestions"):
            self.assertIn(key, export)
        json.dumps(export)
        self.assertTrue(m.forget("coffee"))
        self.assertFalse(m.forget("coffee"))
        remaining = [row["key"] for row in m.export()["facts"]]
        self.assertNotIn("coffee", remaining)
        self.assertIn("name", remaining)

    def test_permissions_directory_0700_file_0600(self) -> None:
        m = Memory(self.db)
        m.record("user", "권한 테스트", "s1")
        dir_mode = stat.S_IMODE(os.stat(self.db.parent).st_mode)
        file_mode = stat.S_IMODE(os.stat(self.db).st_mode)
        self.assertEqual(dir_mode, 0o700)
        self.assertEqual(file_mode, 0o600)


if __name__ == "__main__":
    unittest.main()
