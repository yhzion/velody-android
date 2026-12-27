"""His archive on the page: what it lists, what a search finds, and the count of the work that has come to an end since he last looked."""

import json
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

BACKEND = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(BACKEND), str(BACKEND / "stage")]

import test_stage_sandbox  # noqa: F401 (first: the stage gets an empty home and not the live one)
import cards
from memory import Memory


def opened(test: unittest.TestCase) -> Memory:
    folder = tempfile.TemporaryDirectory()
    test.addCleanup(folder.cleanup)
    return Memory(Path(folder.name) / "memory.db")


class KeptTest(unittest.TestCase):
    def setUp(self):
        self.memory = opened(self)
        self.now = time.time()

    def task(self, job: str, order: str, state: str = "done", ago: float = 0.0, result: str = "") -> None:
        self.memory.keep_task(job, order, state, self.now - ago - 60, 0.0 if state == "working" else self.now - ago, result)

    def test_work_and_talk_the_latest_first_with_what_she_said(self):
        self.task("a", "제주 날씨 조사", ago=500, result="맑아요.")
        self.task("b", "회의 자료 정리", "working")
        self.task("c", "고쳐 말하기 전의 일", "replaced")
        self.memory.record("user", "해파리는 왜 빛나?", "s")
        self.memory.record("assistant", "몸속의 단백질 때문이에요.", "s")
        self.memory.record("system", "(화면을 눌렀다)", "s")
        self.memory.record("user", "고마워", "s")
        kept = self.memory.kept()
        self.assertEqual([(t["id"], t["state"]) for t in kept["tasks"]], [("b", "working"), ("a", "done")])
        self.assertEqual(kept["tasks"][1]["result"], "맑아요.")
        self.assertAlmostEqual(kept["tasks"][1]["at"], self.now - 500, delta=1)
        self.assertEqual([(t["boss"], t["velody"]) for t in kept["talks"]], [("고마워", ""), ("해파리는 왜 빛나?", "몸속의 단백질 때문이에요.")])

    def test_a_search_finds_what_holds_all_its_words_in_the_order_the_result_or_the_answer(self):
        self.task("a", "제주 날씨 조사", result="주말에 비가 와요.")
        self.task("b", "제주 맛집 조사", result="고기국수")
        self.memory.record("user", "해파리는 왜 빛나?", "s")
        self.memory.record("assistant", "GFP라는 단백질 때문이에요.", "s")
        self.assertEqual([t["id"] for t in self.memory.kept("제주  비가")["tasks"]], ["a"])
        self.assertEqual(self.memory.kept("제주 비가")["talks"], [])
        self.assertEqual([t["boss"] for t in self.memory.kept("gfp")["talks"]], ["해파리는 왜 빛나?"])
        self.assertEqual(self.memory.kept("%"), {"tasks": [], "talks": []})

    def test_a_word_with_a_password_in_it_is_not_listed(self):
        self.memory.record("user", "비밀번호는 password=hunter2secret 이야", "s")
        self.assertEqual(self.memory.kept()["talks"], [])

    def test_new_is_the_work_that_has_come_to_an_end_since_he_last_looked_each_phone_for_itself(self):
        self.task("a", "하나", ago=100)
        self.task("b", "둘", "failed", ago=90)
        self.task("c", "셋", "working")
        self.task("d", "넷", "stopped", ago=80)
        self.assertEqual(self.memory.fresh("fold"), 2)
        self.assertEqual(self.memory.look("fold"), 0.0)
        self.assertEqual(self.memory.fresh("fold"), 0)
        self.assertEqual(self.memory.fresh("other"), 2)
        self.memory.keep_task("c", "셋", "done", self.now - 60, time.time() + 1, "다 됐어요.")  # it was handed over before he looked, and ends after
        self.assertEqual(self.memory.fresh("fold"), 1)
        self.assertGreater(self.memory.look("fold"), self.now - 1)


class Page:
    def __init__(self):
        self.got: list[dict] = []

    async def send(self, raw: str) -> None:
        self.got.append(json.loads(raw))


class TableTest(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        from director import Session

        self.memory = opened(self)
        patch = mock.patch.object(cards, "his_archive", lambda: self.memory)
        patch.start()
        self.addCleanup(patch.stop)
        self.memory.keep_task("a", "제주 날씨 조사", "done", time.time() - 60, time.time(), "맑아요.")
        self.page, self.session = Page(), Session("fold")
        self.table = self.session.table

    async def ask(self, do: str, value: str = "") -> dict:
        await self.table.touched(self.page, {"type": "archive", "do": do, "value": value})
        return self.page.got[-1]

    async def test_counting_and_searching_leave_the_news_new_and_opening_takes_them_as_seen(self):
        self.assertEqual(await self.ask("count"), {"type": "archive", "do": "count", "value": "", "fresh": 1})
        found = await self.ask("list", "날씨")
        self.assertEqual(([t["id"] for t in found["tasks"]], found["talks"], found["fresh"]), (["a"], [], 1))
        shown = await self.ask("show")
        self.assertEqual((shown["since"], shown["fresh"], [t["id"] for t in shown["tasks"]]), (0.0, 0, ["a"]))
        self.assertEqual((await self.ask("count"))["fresh"], 0)


if __name__ == "__main__":
    unittest.main()
