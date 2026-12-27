"""The archive of his talks with Velody and of the work he handed over, and the podcast made of it (#303)."""

import json
import sys
import tempfile
import time
import unittest
from datetime import date, datetime
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import actions
import memory as memory_mod
import podcast
from test_actions import ActionsCase, FakeAgent, fact, run
from waits import settled


def at(*when):
    return datetime(*when).timestamp()


class PeriodTest(unittest.TestCase):
    TODAY = date(2026, 12, 26)  # a Saturday

    def span(self, when):
        since, until, _ = memory_mod.period(when, self.TODAY)
        return datetime.fromtimestamp(since).date(), datetime.fromtimestamp(until).date()

    def test_spoken_periods_name_whole_days_up_to_the_next_midnight(self):
        for when, first, after in (("어제", date(2026, 12, 25), date(2026, 12, 26)),
                                   ("이번 주", date(2026, 12, 21), date(2026, 12, 27)),
                                   ("지난주", date(2026, 12, 14), date(2026, 12, 21)),
                                   ("지난 달", date(2026, 11, 1), date(2026, 12, 1)),
                                   ("수요일", date(2026, 12, 23), date(2026, 12, 24)),
                                   ("12월 30일", date(2025, 12, 30), date(2025, 12, 31)),
                                   ("2026-12-03", date(2026, 12, 3), date(2026, 12, 4))):
            with self.subTest(when=when):
                self.assertEqual(self.span(when), (first, after))

    def test_no_period_is_everything_and_an_unknown_one_is_not(self):
        since, until, label = memory_mod.period("", self.TODAY)
        self.assertEqual((since, label), (0.0, "전체"))
        self.assertEqual(until, at(2026, 12, 27), "today is in it to its end")
        with self.assertRaises(ValueError):
            memory_mod.period("언젠가", self.TODAY)


class ArchiveStoreTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.memory = memory_mod.Memory(Path(tmp.name) / "memory.db")

    def said(self, when, role, text):
        with mock.patch.object(memory_mod.time, "time", return_value=when):
            self.memory.record(role, text, "s")

    def test_talks_and_tasks_of_a_period_are_kept_together(self):
        self.said(at(2026, 12, 24, 9), "user", "그제 한 얘기")
        self.said(at(2026, 12, 25, 10), "user", "제주 여행 일정 짜 볼까")
        self.said(at(2026, 12, 25, 10, 0, 5), "assistant", "좋아요, 사흘로 잡아 볼게요.")
        self.said(at(2026, 12, 25, 10, 0, 9), "system", "손님이 한 말")
        self.said(at(2026, 12, 25, 11), "user", "내 비밀번호는 hunter2야")
        self.memory.keep_task("j1", "항공권 알아봐 줘", "working", at(2026, 12, 25, 12))
        self.memory.keep_task("j1", "항공권 알아봐 줘", "done", at(2026, 12, 25, 12), at(2026, 12, 25, 12, 5), "아침 비행기가 가장 싸요.")
        self.memory.keep_task("j2", "바뀐 부탁", "replaced", at(2026, 12, 25, 13))
        found = self.memory.archive(at(2026, 12, 25), at(2026, 12, 26))
        self.assertEqual(found["talks"], [{"at": "12-25 10:00", "boss": "제주 여행 일정 짜 볼까", "velody": "좋아요, 사흘로 잡아 볼게요."}])
        self.assertEqual(found["tasks"], [{"at": "12-25 12:00", "order": "항공권 알아봐 줘", "state": "끝났다", "result": "아침 비행기가 가장 싸요."}])

    def test_what_he_looks_for_narrows_both(self):
        self.said(at(2026, 12, 25, 10), "user", "제주 여행 얘기")
        self.said(at(2026, 12, 25, 11), "user", "점심 뭐 먹지")
        self.memory.keep_task("j1", "보고서 정리해 줘", "working", at(2026, 12, 25, 12))
        self.memory.keep_task("j2", "제주 숙소 찾아 줘", "working", at(2026, 12, 25, 13))
        found = self.memory.archive(0, at(2027, 1, 1), "제주")
        self.assertEqual(([talk["boss"] for talk in found["talks"]], [task["order"] for task in found["tasks"]]),
                         (["제주 여행 얘기"], ["제주 숙소 찾아 줘"]))
        everything = self.memory.archive(0, at(2027, 1, 1), "맡긴 일들")
        self.assertEqual((len(everything["talks"]), len(everything["tasks"])), (2, 2))  # these words name the archive, not a subject


class Roles:
    def __init__(self, script):
        self.script, self.asked = script, []

    def call_role(self, role, messages, max_tokens=600, json_mode=False):
        self.asked.append(messages[-1]["content"])
        return SimpleNamespace(text=json.dumps(self.script, ensure_ascii=False))


FOUND = {"talks": [{"at": "12-25 10:00", "boss": "제주 여행 얘기", "velody": "좋아요."}], "tasks": []}


EPISODE = "velody-pod-" + "ab" * 16


class PodcastTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.folder = Path(tmp.name)

    def voiced(self, lines, out):
        self.lines = lines
        out.write_bytes(b"m4a")
        return 61000

    def test_two_hosts_speak_the_script_and_the_episode_is_a_track(self):
        roles = Roles({"title": "제주 이야기", "topics": ["제주"], "lines": [
            {"who": "a", "text": "안녕하세요."}, {"who": "b", "text": "반가워요."}, {"who": "b", "text": "  "}, {"who": "c", "text": "없는 사람"}]})
        with mock.patch.object(podcast, "voice", self.voiced):
            track = podcast.make(roles, "어제", FOUND, self.folder)
        self.assertEqual(self.lines, [["sam", "안녕하세요."], ["sofia", "반가워요."]])
        self.assertIn("제주 여행 얘기", roles.asked[0])
        self.assertEqual((track["title"], track["duration_ms"], track["topics"]), ("제주 이야기", 61000, ["제주"]))
        self.assertRegex(track["id"], r"^velody-pod-[0-9a-f]{32}$")
        self.assertTrue((self.folder / f"{track['id']}.m4a").is_file())

    def test_a_script_without_lines_is_no_episode(self):
        with mock.patch.object(podcast, "voice", self.voiced), self.assertRaises(ValueError):
            podcast.make(Roles({"title": "빈", "lines": []}), "어제", FOUND, self.folder)
        self.assertEqual(list(self.folder.iterdir()), [])


class ArchiveActionsTest(ActionsCase):
    def setUp(self):
        super().setUp()
        self.memory = memory_mod.Memory(Path(self.tmp.name) / "memory.db")
        key = Path(self.tmp.name) / "key"
        key.write_text("fixture-key")
        self.enterContext(mock.patch.object(actions.podcast_media, "TOKEN_FILE", key))
        self.enterContext(mock.patch.object(actions.podcast_media, "FOLDER", Path(self.tmp.name)))

    def episode(self, roles, label, found, folder):
        self.made = label, found
        (folder / f"{EPISODE}.m4a").write_bytes(b"m4a")
        return {"id": EPISODE, "title": "오늘 이야기", "artist": "벨로디", "duration_ms": 61000, "topics": ["제주"]}

    def music(self, session):
        return [(m["action"], m["track"]["id"]) for m in session.of("music") if m.get("track")]

    def test_the_archive_is_shown_on_the_screen(self):
        self.memory.record("user", "제주 여행 얘기", "s")
        a = self.make({"template": "archive", "facts": [fact("archive", when="오늘")], "say": "오늘 나눈 얘기가 하나 있어요."}, memory=self.memory)
        session = self.phone(a)
        run(self.say(a, session, "보관함 보여 줘"))
        shown = [what["data"]["archive"] for kind, _, _, what in (m for m in a.stage.sent if m[0] == "show") if "archive" in (what.get("data") or {})]
        self.assertEqual([talk["boss"] for talk in shown[0]["talks"]], ["제주 여행 얘기"])
        self.assertEqual(session.reports, ["오늘 나눈 얘기가 하나 있어요."])

    def test_a_podcast_is_made_and_played_and_can_be_heard_again(self):
        self.memory.record("user", "제주 여행 얘기", "s")
        a = self.make({"template": "archive", "action": {"do": "podcast", "when": "오늘"}, "say": "네, 만들어 드릴게요."}, memory=self.memory)
        session = self.phone(a)

        async def flow():
            await self.say(a, session, "오늘 얘기 팟캐스트로 만들어 줘", settle=0.2)
            a.roles.plan["action"] = {"do": "again"}
            session.music_playing = False  # the episode has ended
            a.roles.asked = None
            await self.say(a, session, "그 팟캐스트 다시 틀어 줘", settle=0.2)

        with mock.patch.object(podcast, "make", self.episode):
            run(flow())
        self.assertEqual(self.made[0], "오늘")
        self.assertEqual([talk["boss"] for talk in self.made[1]["talks"]], ["제주 여행 얘기"])
        self.assertEqual(self.music(session), [("play", EPISODE)] * 2)
        first, again = [m["track"]["url"] for m in session.of("music") if m.get("track")]
        self.assertNotEqual(first, again)
        for url in (first, again):
            self.assertNotIn("fixture-key", url)
            self.assertEqual(actions.podcast_media.authorized_file(url).read_bytes(), b"m4a")
        restored = self.make({"template": "archive", "action": {"do": "again"}, "say": "다시 틀게요."}, memory=self.memory)
        back = self.phone(restored)
        run(self.say(restored, back, "그 팟캐스트 다시 틀어 줘", settle=0.2))
        self.assertEqual(self.music(back), [("play", EPISODE)])
        self.assertNotIn(back.of("music")[0]["track"]["url"], (first, again))

    def test_stop_keeps_the_episode_news_but_cancels_autoplay(self):
        async def flow():
            a = self.make(memory=self.memory)
            phone = self.phone(a, closed=True)
            await a._make_episode(phone.device, "부탁", "오늘", FOUND)
            await a.stop_music(phone)
            back = self.phone(a)
            await a._catch_up(back)
            self.assertEqual(back.reports, ["팟캐스트를 만들었어요."])
            self.assertEqual([m["action"] for m in back.of("music")], ["stop"])
        with mock.patch.object(podcast, "make", self.episode):
            run(flow())

    def test_failed_episode_persistence_does_not_announce_success(self):
        a = self.make(memory=self.memory)
        session = self.phone(a)
        with mock.patch.object(podcast, "make", self.episode), mock.patch.object(actions, "save_state", side_effect=OSError()):
            run(a._make_episode(session.device, "부탁", "오늘", FOUND))
        self.assertEqual(self.music(session), [])
        self.assertNotIn("episode", a.state)
        self.assertIn("저장하지 못했어요", session.reports[-1])

    def test_an_empty_period_makes_no_podcast(self):
        a = self.make({"template": "archive", "action": {"do": "podcast", "when": "지난 달"}, "say": "네, 만들어 드릴게요."}, memory=self.memory)
        session = self.phone(a)
        with mock.patch.object(podcast, "make", side_effect=AssertionError("nothing to make it of")):
            run(self.say(a, session, "지난 달 얘기 팟캐스트로 만들어 줘"))
        self.assertEqual((self.music(session), session.reports), ([], [a.roles.refusal]))

    def test_the_song_that_played_does_not_follow_the_podcast(self):
        a = self.make(memory=self.memory)
        session = self.phone(a)
        a.state["episode"] = self.episode(None, "오늘", FOUND, Path(self.tmp.name))

        async def flow():
            await a.air(session, a.state["episode"])
            a.continue_local(session, {"track_id": EPISODE, "remaining": 0})
            a.on_playback(session, EPISODE)
            await settled(0.05)

        run(flow())
        self.assertEqual(self.music(session), [("play", EPISODE)])

    def test_what_he_hands_over_is_kept_with_what_came_of_it(self):
        a = self.make({"template": "agent", "action": {"order": "다운로드 폴더 정리해 줘"}, "say": "네, 맡을게요."},
                      memory=self.memory, agent=FakeAgent(answer="파일 열 개를 정리했어요."))
        session = self.phone(a)
        run(self.say(a, session, "다운로드 폴더 정리해 줘", settle=0.7))
        tasks = self.memory.archive(0, time.time() + 60)["tasks"]
        self.assertEqual([(task["order"], task["state"], task["result"]) for task in tasks],
                         [("다운로드 폴더 정리해 줘", "끝났다", "파일 열 개를 정리했어요.")])

    def test_the_documents_of_a_job_are_kept_with_it_but_not_those_of_his_mail(self):
        a = self.make(memory=self.memory, agent=FakeAgent())
        for job_id, private in (("d1", False), ("m1", True)):
            job = SimpleNamespace(id=job_id, order="보고서 써 줘", at=time.time(), ended=time.time(), state="done", result="다 했어요.", private=private, read=[],
                                  files=["/home/him/Documents/벨로디/보고서.pdf"], places={})
            run(a.file_task(job))
        self.assertEqual({task["id"]: task["files"] for task in self.memory.kept()["tasks"]}, {"d1": ["보고서.pdf"], "m1": []})

    def test_what_stands_in_his_mail_is_not_kept(self):
        a = self.make(memory=self.memory, agent=FakeAgent())
        job = SimpleNamespace(id="m1", order="새 메일 알려 줘", at=time.time(), ended=time.time(), state="done", result="계약 메일이 왔어요.", private=True, read=[], files=[], places={})
        run(a.file_task(job))
        self.assertEqual([(task["order"], task["result"]) for task in self.memory.archive(0, time.time() + 60)["tasks"]],
                         [("새 메일 알려 줘", "")])


if __name__ == "__main__":
    unittest.main()
