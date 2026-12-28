"""The archive of his talks with Velody and of the work he handed over, and the podcast made of it (#303)."""

import asyncio
import importlib.util
import json
import sys
import tempfile
import time
import unittest
import wave
from datetime import date, datetime
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import actions
import job_queue
import memory as memory_mod
import podcast
from test_actions import ActionsCase, FakeAgent, fact, run
from waits import settled


# by its path: in this folder's import order "podcast" is the module it uses, not this worker
_spec = importlib.util.spec_from_file_location("podcast_worker", Path(__file__).resolve().parents[1] / "workers/podcast.py")
worker = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(worker)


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
        self.attempt = self.folder / "job/a1"
        self.attempt.mkdir(parents=True)
        self.order = {"job": "q-" + "1" * 32, "revision": 1, "request": {}, "episode_dir": str(self.folder / "episodes")}
        self.enterContext(mock.patch.object(worker, "material", return_value=("어제", FOUND)))

    def programs(self, command, **how):
        """The voices and ffmpeg: 61 seconds of silence, and an episode where ffmpeg is told to write it."""
        if command[0] != "ffmpeg":
            self.lines = json.loads(how["input"])
            with wave.open(command[2], "wb") as file:
                file.setnchannels(1)
                file.setsampwidth(2)
                file.setframerate(100)
                file.writeframes(bytes(2 * 6100))
        else:
            Path(command[-1]).write_bytes(b"m4a")
        return SimpleNamespace(returncode=0, stderr="")

    def test_two_hosts_speak_the_script_and_the_episode_is_a_track(self):
        roles = Roles({"title": "제주 이야기", "topics": ["제주"], "lines": [
            {"who": "a", "text": "안녕하세요."}, {"who": "b", "text": "반가워요."}, {"who": "b", "text": "  "}, {"who": "c", "text": "없는 사람"}]})
        with mock.patch.object(worker, "roles", roles), mock.patch.object(podcast.subprocess, "run", self.programs):
            track = worker.make(self.attempt, self.order)
        self.assertEqual(self.lines, [["sam", "안녕하세요."], ["sofia", "반가워요."]])
        self.assertIn("제주 여행 얘기", roles.asked[0])
        self.assertEqual((track["title"], track["duration_ms"], track["topics"]), ("제주 이야기", 61000, ["제주"]))
        self.assertRegex(track["id"], r"^velody-pod-[0-9a-f]{32}$")
        self.assertEqual([file.name for file in (self.folder / "episodes").iterdir()], [f"{track['id']}.m4a"])

    def test_a_script_without_lines_is_no_episode(self):
        with mock.patch.object(worker, "roles", Roles({"title": "빈", "lines": []})), self.assertRaises(worker.Failed) as failed:
            worker.make(self.attempt, self.order)
        self.assertEqual(failed.exception.code, "no_lines")
        self.assertEqual([path.name for path in self.folder.rglob("*")], ["job", "a1"])


class Queue:
    """Takes every order in; the end of a job is handed to the gateway by the test."""

    def __init__(self):
        self.orders, self.marks = [], []

    def jobs(self):
        return []

    def pending(self, device):
        return []

    def unseen(self, device):
        return []

    def making(self, device, kind):
        return False

    def submit(self, order):
        self.orders.append(order)
        answered = asyncio.get_running_loop().create_future()
        answered.set_result(job_queue.Answer(id=JOB))
        return answered

    def told(self, *mark):
        self.marks.append(mark)

    def taken_back(self, id):
        return False


JOB = "q-" + "1" * 32
PODCAST = {"template": "archive", "action": {"do": "podcast", "when": "오늘"}, "say": "네, 만들어 드릴게요."}


class ArchiveActionsTest(ActionsCase):
    def setUp(self):
        super().setUp()
        self.memory = memory_mod.Memory(Path(self.tmp.name) / "memory.db")
        key = Path(self.tmp.name) / "key"
        key.write_text("fixture-key")
        self.enterContext(mock.patch.object(actions.podcast_media, "TOKEN_FILE", key))
        self.enterContext(mock.patch.object(actions.podcast_media, "FOLDER", Path(self.tmp.name)))

    def episode(self):
        (Path(self.tmp.name) / f"{EPISODE}.m4a").write_bytes(b"m4a")
        return {"id": EPISODE, "title": "오늘 이야기", "artist": "벨로디", "duration_ms": 61000, "topics": ["제주"]}

    def made(self):
        """The queue's news that the episode is made."""
        return job_queue.Ended(JOB, "fold", "오늘 팟캐스트", "succeeded", "podcast", False, time.time(), 1, self.episode(), "", ())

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
        queue = Queue()
        a = self.make(PODCAST, memory=self.memory, queue=queue)
        session = self.phone(a)

        async def flow():
            await self.say(a, session, "오늘 얘기 팟캐스트로 만들어 줘", settle=0.2)
            await a._queue_end(self.made())
            a.roles.plan["action"] = {"do": "again"}
            session.music_playing = False  # the episode has ended
            a.roles.asked = None
            await self.say(a, session, "그 팟캐스트 다시 틀어 줘", settle=0.2)

        run(flow())
        order, = queue.orders
        request = order["request"]
        self.assertEqual({key: order[key] for key in order if key != "request"},
                         {"kind": "podcast", "title": "오늘 팟캐스트", "device": "fold", "gpu": 0, "match_key": "podcast:fold", "replaces": []})
        today = date.today().isoformat()
        self.assertEqual({key: request[key] for key in request if key != "asked"}, {"since": today, "until": today, "about": "", "label": "오늘"})
        with mock.patch.object(worker.memory, "Memory", return_value=self.memory):
            label, found = worker.material(request)
        self.assertEqual((label, [talk["boss"] for talk in found["talks"]]), ("오늘", ["제주 여행 얘기"]))
        self.assertEqual(queue.marks, [(JOB, EPISODE, 1)])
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
        a = self.make(PODCAST, memory=self.memory, queue=Queue())
        self.memory.record("user", "제주 여행 얘기", "s")
        phone = self.phone(a)

        async def flow():
            await self.say(a, phone, "오늘 얘기 팟캐스트로 만들어 줘", settle=0.2)
            phone.closed = True
            await a.stop_music(phone)
            news = asyncio.create_task(a._queue_end(self.made()))
            await settled(0.05)
            back = self.phone(a)
            await a._catch_up(back)
            await news
            self.assertEqual(back.reports, ["팟캐스트를 만들었어요."])
            self.assertEqual([m["action"] for m in back.of("music")], ["stop"])

        run(flow())

    def test_failed_episode_persistence_does_not_announce_success(self):
        queue = Queue()
        a = self.make(memory=self.memory, queue=queue)
        session = self.phone(a)
        ended = self.made()
        with mock.patch.object(actions, "save_state", side_effect=OSError()), self.assertRaises(OSError):
            run(a._queue_end(ended))
        self.assertEqual((self.music(session), session.reports, queue.marks), ([], [], []))
        self.assertNotIn("episode", a.state)

    def test_waiting_is_said_only_while_it_is_still_so(self):
        order = {"kind": "podcast", "device": "fold", "title": "팟캐스트", "match_key": "podcast:fold"}
        for stopped, heard in ((False, [actions.PODCAST_WAITS]), (True, [])):
            with self.subTest(stopped=stopped):
                queue = job_queue.JobQueue(Path(self.tmp.name) / f"queue-{stopped}.json")  # not running: the order waits
                a = self.make(memory=self.memory, queue=queue)
                gone = self.phone(a, closed=True)

                async def flow():
                    handing = asyncio.create_task(a._hand_in(gone.device, order))
                    await settled(0.05)
                    if stopped:
                        await queue.stop(queue.pending("fold")[0]["id"])
                    back = self.phone(a)
                    await a._catch_up(back)
                    await handing
                    return back.reports

                self.assertEqual(run(flow()), heard)

    def test_a_newer_episode_of_this_phone_is_not_followed_by_an_older_one(self):
        queue = Queue()
        a = self.make(memory=self.memory, queue=queue)
        session = self.phone(a, closed=True)
        newer = self.made()

        async def flow():
            news = asyncio.create_task(a._queue_end(newer))
            await settled(0.05)
            a.state["episode_orders"] = {"fold": 2}  # saved while the news of the first waited
            back = self.phone(a)
            await a._catch_up(back)
            await news
            return back

        back = run(flow())
        self.assertEqual((back.reports, self.music(back), self.music(session)), ([actions.PODCAST_MADE], [], []))

    def test_an_older_order_replaces_the_episode_of_another_phone_only(self):
        a = self.make(memory=self.memory, queue=Queue())
        newest = dict(self.episode(), id="velody-pod-" + "2" * 32)
        a.state.update(episode=newest, episode_order=2, episode_orders={"fold": 2})

        def older(device):
            track = dict(newest, id="velody-pod-" + "1" * 32)
            return job_queue.Ended(JOB, device, "팟캐스트", "succeeded", "podcast", False, time.time(), 1, track, "", ())

        self.assertFalse(run(a._save_queue_episode(older("fold"), older("fold").result)))
        self.assertEqual(a.state["episode"], newest)
        self.assertTrue(run(a._save_queue_episode(older("velvet"), older("velvet").result)))
        self.assertEqual((a.state["episode"]["id"], a.state["episode_order"]), ("velody-pod-" + "1" * 32, 2))

    def test_an_empty_period_makes_no_podcast(self):
        queue = Queue()
        a = self.make({"template": "archive", "action": {"do": "podcast", "when": "지난 달"}, "say": "네, 만들어 드릴게요."}, memory=self.memory, queue=queue)
        session = self.phone(a)
        run(self.say(a, session, "지난 달 얘기 팟캐스트로 만들어 줘"))
        self.assertEqual((queue.orders, self.music(session), session.reports), ([], [], [a.roles.refusal]))

    def test_no_podcast_is_ordered_that_could_not_be_played(self):
        self.memory.record("user", "제주 여행 얘기", "s")
        queue = Queue()
        a = self.make(PODCAST, memory=self.memory, queue=queue)
        session = self.phone(a)
        with mock.patch.object(actions.podcast_media, "TOKEN_FILE", Path(self.tmp.name) / "no key"):
            run(self.say(a, session, "오늘 얘기 팟캐스트로 만들어 줘", settle=0.2))
        self.assertEqual((queue.orders, session.reports[-1]), ([], actions.PODCAST_FAILED))

    def test_the_song_that_played_does_not_follow_the_podcast(self):
        a = self.make(memory=self.memory)
        session = self.phone(a)
        a.state["episode"] = self.episode()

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
