import sqlite3
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import recall
from memory import Memory
from recall import Recall
from support_store import Store

TOPICS = (("가격", "얼마", "비용"), ("휴가", "쉬는", "여행"), ("안경", "글라스"), ("서버", "컴퓨터"))


class Reader:
    """Texts about the same topic mean the same."""

    def __init__(self):
        self.read, self.away = [], False

    def __call__(self, texts, question=False, within=0):
        if self.away:
            raise OSError("away")
        if not question:
            self.read += texts
        rows = np.array([[sum(word in text for word in topic) for topic in TOPICS] for text in texts], np.float32)
        return rows / np.maximum(1e-6, np.linalg.norm(rows, axis=1, keepdims=True))


class RecallTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        at = Path(folder.name)
        self.memory, self.store, self.reader = Memory(at / "memory.db"), Store(at / "support.db"), Reader()
        self.recall = Recall(at / "memory.db", at / "support.db", at / "recall.db", self.reader)

    def turn(self, at, role, text):
        with sqlite3.connect(self.memory.db_path) as db:
            db.execute("INSERT INTO turns (ts, session, role, text, source, processed) VALUES (?, 's', ?, ?, 'voice', 0)", (at, role, text))

    def meeting(self, *said, at=1000.0):
        record = self.store.begin("p", at)
        for n, text in enumerate(said):
            self.store.line(record, at + n, text)
        return record

    def test_a_question_in_other_words_finds_what_was_said(self):
        self.turn(100, "user", "이번 달 휴가 언제로 할까")
        self.turn(105, "assistant", "마지막 주가 비어 있어요")
        self.turn(200, "user", "서버 상태 어때")
        self.meeting("신제품 가격은 삼만 원으로 합시다", "좋습니다")
        (best,) = self.recall.find("그때 비용을 얼마로 정했지?", 1)
        self.assertEqual((best["what"], best["words"]), (recall.KINDS["heard"], "신제품 가격은 삼만 원으로 합시다\n좋습니다"))
        (best,) = self.recall.find("언제 쉬는 걸로 했더라", 1)
        self.assertEqual(best["words"], "보스: 이번 달 휴가 언제로 할까\n벨로디: 마지막 주가 비어 있어요")

    def test_only_what_is_new_or_has_changed_is_read(self):
        self.turn(100, "user", "안경 하나 찾아 줘")
        self.recall.find("안경", 1)
        self.recall.find("안경", 1)
        self.assertEqual(len(self.reader.read), 1)
        self.turn(110, "assistant", "두 가지를 찾았어요")
        self.recall.find("안경", 1)
        self.assertEqual(self.reader.read[1:], ["보스: 안경 하나 찾아 줘\n벨로디: 두 가지를 찾았어요"])

    def test_what_is_forgotten_is_gone_from_the_index_as_well(self):
        record = self.meeting("가격은 비밀로 합시다")
        self.assertEqual(len(self.recall.find("가격", 3)), 1)
        self.store.forget(record)
        self.turn(5, "user", "안녕하세요 벨로디")
        self.assertNotIn("비밀", str(self.recall.find("가격", 3)))
        with sqlite3.connect(self.recall.path) as db:
            self.assertEqual([key for (key,) in db.execute("SELECT key FROM vectors")], ["talk/1"])

    def test_without_the_senses_the_letters_are_compared(self):
        self.reader.away = True
        self.meeting("신제품 가격은 삼만 원으로 합시다")
        self.meeting("다음 휴가는 제주도로 갑시다", at=5000.0)
        self.assertEqual([found["words"] for found in self.recall.find("제주도 휴가 이야기", 3)], ["다음 휴가는 제주도로 갑시다"])

    def test_what_is_known_about_him_is_found_as_well(self):
        with sqlite3.connect(self.memory.db_path) as db:
            db.execute("INSERT INTO facts VALUES ('안경 도수', '왼쪽 -2.5', 'preference', 0.4, '안경점에서', 50)")
        (best,) = self.recall.find("내 글라스 도수가 얼마지", 1)
        self.assertEqual((best["what"], best["words"]), (recall.KINDS["fact"], "안경 도수: 왼쪽 -2.5 (안경점에서)"))

    def test_the_present_talk_is_no_memory(self):
        self.turn(100, "user", "가격이 얼마였지")
        self.turn(900, "user", "가격이 얼마였더라")
        self.assertEqual([found["words"] for found in self.recall.find("가격이 얼마였더라", 5, before=800)], ["보스: 가격이 얼마였지"])

    def test_the_words_of_songs_are_not_remembered(self):
        record = self.meeting("안경을 새로 맞췄습니다")
        self.store.line(record, 1001.0, "안경 너머로 보이는 그대", "song")
        self.assertNotIn("그대", self.recall.find("안경", 1)[0]["words"])

    def test_nothing_is_there_yet(self):
        self.assertEqual(self.recall.find("무엇이든", 3), [])
        self.assertEqual(Recall("/nonexistent/a", "/nonexistent/b", self.recall.path, self.reader).find("무엇이든", 3), [])


if __name__ == "__main__":
    unittest.main()
