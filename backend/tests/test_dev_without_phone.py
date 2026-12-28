"""Changes of the app are worked on whether a phone is connected or not, and what came of them is told once, as soon as one is there.

2026-12-27, 11:01: the gateway was restarted, three implementers were done by 11:19, and nothing went on until he opened the app at 13:02."""

import asyncio
import json
import tempfile
import time
import unittest
from datetime import datetime
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import actions
import dev_loop
from test_actions import ActionsCase, FakeDevLoop, FakeSession, run
from test_dev_loop import MERGED, FakeRunner, added, make_loop, released, remote, setUpModule  # noqa: F401  (the model he has chosen decides nothing here)
from waits import settled


class Work(FakeDevLoop):
    """Changes by their ids, each with the stages that it goes through, one with every look at it."""

    def __init__(self, **ways):
        super().__init__()
        self.rounds = 0  # of the coordinator
        self.ways = {id: list(way) for id, way in ways.items()}
        self.tasks = {id: SimpleNamespace(**{**vars(self.task), "id": id, "issue_number": n, "request": f"{id} 부탁", "summary": f"{id} 했어요.", "error": f"{id} 막혔다",
                                             "stage": self.ways[id].pop(0), "closes": [], "waiting": []}) for n, id in enumerate(ways, 1)}

    def all(self):
        return [SimpleNamespace(**vars(task)) for task in self.tasks.values()]  # read from the disk anew, as the real ones

    def load(self, id):
        return next((task for task in self.all() if task.id == id), None)

    def open_tasks(self, prs):
        return [t for t in self.all() if t.stage not in ("released", "closed")]

    def active(self):
        return [t for t in self.all() if t.stage not in ("released", "failed", "closed")]

    def poll(self, task):
        if self.ways[task.id]:
            self.tasks[task.id].stage = self.ways[task.id].pop(0)
        return self.load(task.id)

    release_status = poll

    def approve(self, task, closes=()):
        self.decisions.append(("approve", task.id))
        return self.poll(task)

    def open_prs(self):
        self.rounds += 1
        return {}

    def reconcile(self, prs):
        pass

    def tidy(self):
        pass

    def set_twins(self, twins):
        pass


ENDS = {"awaiting_approval": ("implementing", "awaiting_approval"), "released": ("merged", "released"), "failed": ("implementing", "failed")}


class WithoutPhoneTest(ActionsCase):
    def setUp(self):
        super().setUp()
        patch = mock.patch.object(actions, "WATCH_S", 0.01)
        patch.start()
        self.addCleanup(patch.stop)

    def at(self, hour):
        patch = mock.patch.object(actions, "datetime", SimpleNamespace(now=lambda: datetime(2026, 12, 27, hour)))
        patch.start()
        self.addCleanup(patch.stop)

    def life(self, work, *acts):
        """One life of the gateway, from its start: it looks over the changes by itself, and then ``acts`` happen one after the other."""
        a = self.make({"template": "chat"}, devloop=work)

        async def settles():
            """Rounds are waited for and no time: on a busy computer everything takes longer."""
            enough = work.rounds + 12
            while work.rounds < enough:
                await asyncio.sleep(0.005)

        async def flow():
            going = asyncio.create_task(a.coordinate(0.01))
            await settles()
            for act in acts:
                if asyncio.iscoroutine(done := act(a)):
                    await done
                await settles()
            going.cancel()

        run(flow())
        return a

    def comes(self, session):
        def act(a):
            session.actions = a
            a.phone_arrived(session)

        return act

    # it goes on

    def test_the_work_goes_on_from_the_start_of_the_gateway_and_nothing_is_applied(self):
        work = Work(t1=["implementing", "reviewing", "implementing", "awaiting_approval"], t2=["queued", "implementing", "failed"], t3=["merged", "released"])
        self.life(work)
        self.assertEqual(([t.stage for t in work.all()], work.decisions), (["awaiting_approval", "failed", "released"], []))

    def test_what_he_had_agreed_to_is_carried_out(self):
        work = Work(t1=["applying", "released"], t2=["awaiting_approval"])
        self.life(work)
        self.assertEqual((work.decisions, work.tasks["t1"].stage, work.tasks["t2"].stage), ([("approve", "t1")], "released", "awaiting_approval"))

    def test_one_watch_is_enough(self):
        a = self.make({"template": "chat"}, devloop=Work(t1=["implementing"]))

        async def flow():
            seen = []
            for _ in range(3):
                a.watch_dev()
                a.phone_arrived(FakeSession())
                seen.append(a._dev_watch)
                await settled(0.02)
            self.assertEqual(len(set(seen)), 1)
            a._dev_watch.cancel()

        run(flow())

    def test_a_telling_that_waits_for_others_to_leave_holds_up_no_other_change(self):
        work, session = Work(t1=["implementing"], t2=["implementing"]), FakeSession()
        session.context["guests"] = SimpleNamespace(here=lambda: True)

        def both_go_on(a):
            work.ways.update(t1=["awaiting_approval"], t2=["implementing", "implementing", "reviewing", "implementing", "awaiting_approval"])

        self.life(work, self.comes(session), both_go_on)
        self.assertEqual((work.tasks["t1"].stage, work.tasks["t2"].stage, session.reports), ("awaiting_approval", "awaiting_approval", []))

    # and he hears of it

    def test_he_hears_of_it_when_he_comes_also_after_a_restart(self):
        for stage, way in ENDS.items():
            for restarted in (False, True):
                with self.subTest(stage, restarted=restarted):
                    actions.STATE_FILE.unlink(missing_ok=True)
                    work, session = Work(t1=way), FakeSession()
                    if restarted:
                        self.life(work)
                        self.life(work)
                    self.life(work, self.comes(session))
                    self.assertEqual(work.tasks["t1"].stage, stage)
                    self.assertEqual(len(session.questions), 0 if stage == "failed" else 1)
                    self.assertEqual(len(session.reports), 1 if stage == "failed" else 2, session.reports)
                    if stage == "awaiting_approval":
                        self.assertEqual(session.question.buttons, [actions.APPLY, actions.SEND_BACK])

    def test_a_phone_that_was_away_longer_than_other_results_are_kept_hears_of_it_too(self):
        for stage, way in ENDS.items():
            with self.subTest(stage):
                actions.STATE_FILE.unlink(missing_ok=True)
                work, session, back = Work(t1=[way[0], way[0]]), FakeSession(), FakeSession()

                def leaves(a):
                    session.closed = True

                def ends(a):
                    work.ways["t1"] = [way[1]]

                def late(a):
                    a._late = {device: [(0.0, tell) for _, tell in results] for device, results in a._late.items()}

                self.life(work, self.comes(session), leaves, ends, late, self.comes(back))
                self.assertEqual((session.reports, len(back.reports)), ([], 1 if stage == "failed" else 2), back.reports)

    def test_a_gateway_that_dies_right_after_a_step_loses_no_news(self):
        for stage, way in ENDS.items():
            with self.subTest(stage):
                actions.STATE_FILE.unlink(missing_ok=True)
                work, session = Work(t1=way), FakeSession()
                step = work.poll

                def dies(task):
                    step(task)
                    raise RuntimeError("the stage is on record, and nothing after it was done")

                work.poll = work.release_status = dies
                with mock.patch.object(actions.Actions, "announce_dev", mock.AsyncMock()):
                    self.life(work)
                work.poll = work.release_status = step
                self.life(work, self.comes(session))
                self.assertEqual((work.tasks["t1"].stage, len(session.reports)), (stage, 1 if stage == "failed" else 2))

    def test_it_is_told_once(self):
        for stage, way in ENDS.items():
            with self.subTest(stage):
                actions.STATE_FILE.unlink(missing_ok=True)
                work, session = Work(t1=way), FakeSession()

                def flaps(a):
                    for _ in range(3):
                        a.phone_arrived(session)

                self.life(work, flaps, flaps, flaps)
                once = 1 if stage == "failed" else 2
                self.assertEqual((len(session.reports), len(session.questions)), (once, once - 1), session.reports)
                later = FakeSession()
                self.life(work, self.comes(later), self.comes(later))
                self.assertEqual((later.reports, later.questions), ([], []), "nor after a restart")

    def test_what_is_no_longer_so_is_not_told(self):
        for now in ("closed", "implementing", "reviewing"):
            with self.subTest(now):
                actions.STATE_FILE.unlink(missing_ok=True)
                work, session = Work(t1=["implementing", "failed"]), FakeSession()
                self.life(work)
                work.tasks["t1"].stage = now
                self.life(work, self.comes(session))
                self.assertEqual(session.reports, [])

    def test_what_has_changed_while_somebody_was_with_him_is_told_as_it_is_then(self):
        work, session, guests = Work(t1=["implementing", "failed"]), FakeSession(), []
        guests.append(1)
        session.context["guests"] = SimpleNamespace(here=lambda: bool(guests))

        def goes_on(a):
            a._forget_dev("t1")
            work.tasks["t1"].stage = "implementing"
            work.ways["t1"] = ["awaiting_approval"]

        self.life(work, self.comes(session), goes_on, lambda a: guests.clear(), lambda a: asyncio.sleep(1.1))
        self.assertEqual((len(session.reports), len(session.questions)), (2, 1), session.reports)
        self.assertEqual(session.question.buttons, [actions.APPLY, actions.SEND_BACK])

    def test_what_he_has_asked_for_himself_is_not_told_again(self):
        work, session, back = Work(t1=["awaiting_approval"]), FakeSession(), FakeSession()
        with mock.patch.object(actions.Actions, "announce_dev", mock.AsyncMock()):  # he is quicker than the news
            self.life(work, self.comes(session), lambda a: a.on_support("fold", {"do": "dev_ask", "value": "t1"}))
        self.assertEqual(len(session.questions), 1)
        self.life(work, self.comes(back))
        self.assertEqual((back.reports, back.questions), ([], []))

    def test_a_decision_that_waits_long_is_not_put_to_him_again_because_others_came_after_it(self):
        work, session, back = Work(t0=["awaiting_approval"]), FakeSession(), FakeSession()

        def others(a):
            for n in range(1, 25):
                a._record_told("fold", SimpleNamespace(id=f"t{n}", stage="released"))

        self.life(work, self.comes(session), others)
        self.life(work, self.comes(back))
        self.assertEqual((len(session.questions), back.reports, back.questions), (1, [], []))
        self.assertLess(len(json.loads(actions.STATE_FILE.read_text())["dev_told"]), 25)

    def test_nothing_is_owed_for_a_change_that_is_closed(self):
        work = Work(t1=["implementing", "closed"], t2=["implementing"])
        self.life(work)
        self.life(work, self.comes(FakeSession()))
        self.assertEqual(json.loads(actions.STATE_FILE.read_text())["dev_owed"], ["t2"])

    def test_by_night_it_is_laid_down_without_a_sound(self):
        self.at(1)
        work, session = Work(t1=["implementing", "failed"], t2=["implementing", "awaiting_approval"]), FakeSession()
        a = self.life(work, self.comes(session))
        self.assertEqual((session.reports, session.questions), ([], []))
        self.assertTrue(a.stage.of("card"))
        self.at(9)
        morning = FakeSession()
        self.life(work, self.comes(morning))
        self.assertEqual((morning.reports, morning.questions), ([], []), "it has been laid, and lies there")

    def test_what_came_by_night_without_a_phone_is_spoken_in_the_morning(self):
        self.at(1)
        work, session = Work(t1=["implementing", "failed"]), FakeSession()
        self.life(work)
        self.at(9)
        self.life(work, self.comes(session))
        self.assertEqual(len(session.reports), 1)

    def test_of_two_phones_the_one_he_used_last_tells_him(self):
        for last in ("fold", "velvet"):
            for gone in (False, True):
                with self.subTest(last=last, gone=gone):
                    actions.STATE_FILE.unlink(missing_ok=True)
                    work, phones = Work(t1=["implementing"]), {device: FakeSession(device=device) for device in ("fold", "velvet")}

                    def used(a):
                        for device, phone in phones.items():
                            phone.last_active = time.monotonic() - 60 * (device != last)
                        phones[last].closed = gone
                        work.ways["t1"] = ["failed"]

                    self.life(work, *map(self.comes, phones.values()), used)
                    self.assertEqual({device: len(phone.reports) for device, phone in phones.items()}, {device: int((device == last) != gone) for device in phones})

    def test_a_change_that_is_mended_again_leaves_its_card_as_long_as_that_is_so(self):
        for still in (True, False):
            with self.subTest(still=still):
                actions.STATE_FILE.unlink(missing_ok=True)
                work, session = Work(t1=["applying"]), FakeSession()
                work.ways["t1"] = ["implementing"]
                self.life(work)
                if not still:
                    work.tasks["t1"].stage = "reviewing"
                a = self.life(work, self.comes(session))
                self.assertEqual([card["title"] for _, card in a.stage.of("card")], ["다시 손보는 중"] if still else [])


class RealLoopTest(ActionsCase):
    """The same with the real ``DevLoop``; only the programs that it calls are fakes."""

    def setUp(self):
        super().setUp()
        patch = mock.patch.object(actions, "WATCH_S", 0.01)
        patch.start()
        self.addCleanup(patch.stop)
        self.home = Path(tempfile.mkdtemp())
        self.runner, self.rex = FakeRunner(), FakeRunner()
        self.loop, checkout, *_ = make_loop(self.home, self.runner, self.rex)
        numbers = iter(range(9, 99))
        self.runner.on(["gh", "issue", "create"], lambda argv: (0, f"https://github.com/yhzion/velody-android/issues/{next(numbers)}\n", ""))
        self.runner.on(["gh", "run", "list"], (0, json.dumps([released("v1.2.3")]), ""))
        self.runner.on(["git", "-C", str(checkout), "ls-remote"], remote("v1.2.3"))

        def worktree_add(argv):
            (added(argv) / ".git" / "info").mkdir(parents=True, exist_ok=True)
            return 0, "", ""

        def tab(argv):
            if "omp" not in argv:  # the reviewers, and they are quick
                out = next(self.loop.wt_root.glob("review-*")) / dev_loop.FAULTS
                out.write_text(json.dumps({"head": "seen", "reviews": [[], []]}))
            return 0, "{}", ""

        self.runner.on(["git", "-C", str(checkout), "worktree", "add"], worktree_add)
        self.rex.on(["rex", "session", "new"], tab)

    def test_from_the_implementer_to_the_question_and_from_the_tag_to_the_release(self):
        built = self.loop.start("보관함 만들어 줘", title="Add archive")
        waits = self.loop.start("보관함에 배지도", title="Add badge", after=built.id)
        self.assertEqual(waits.stage, "queued")
        tagged = self.loop.start("알람 넣어 줘", title="Add alarm")
        tagged.stage, tagged.version, tagged.pr_number = "merged", "1.2.3", 80
        tagged.merged_sha, tagged.tag = MERGED, "v1.2.3"
        tagged.rollout, tagged.roll_started = "waiting", True
        self.loop._save(tagged)
        (Path(built.worktree) / ".velody-result.json").write_text(json.dumps({"ok": True, "pr_number": 79, "summary": "했어요."}))
        a = self.make({"template": "chat"}, devloop=self.loop)

        async def until(task, *stages):
            for _ in range(200):
                if self.loop.load(task.id).stage in stages:
                    return
                await asyncio.sleep(0.02)
            self.fail(f"{self.loop.load(task.id).stage}, not {stages}")

        async def flow():
            going = asyncio.create_task(a.coordinate(0.02))
            await until(built, "awaiting_approval")
            await until(tagged, "released")
            await settled(0.2)
            going.cancel()

        run(flow())
        done = self.loop.load(built.id)
        self.assertEqual((a.phones, done.stage, done.reviewed, done.unchecked), ({}, "awaiting_approval", "seen", False))
        self.assertEqual(self.loop.load(waits.id).stage, "queued", "it follows the one that waits for him")
        self.assertEqual([argv for argv in self.runner.args() if argv[:3] == ["gh", "pr", "merge"]], [], "nothing is applied that he has not agreed to")
        self.assertEqual((self.loop.load(tagged.id).rollout, self.loop.load(tagged.id).trial), ("waiting", "none"))
        self.assertFalse(any(argv[0] == "systemd-run" for argv in self.runner.args()), "watching cannot request a duplicate deployment")


if __name__ == "__main__":
    unittest.main()
