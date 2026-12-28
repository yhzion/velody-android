import asyncio
import sys
import threading
import unittest
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import actions
import coordinator
from test_actions import ActionsCase, FakeAgent, FakeDevLoop, run, settled


def task(id, request="보관함 만들어 줘", stage="implementing", number=1):
    return SimpleNamespace(id=id, request=request, stage=stage, waiting=[], summary="", twins=[], issue_number=number)


def says(answer):
    async def think_json(prompt, max_tokens):
        return answer
    return think_json


class RouteTest(unittest.TestCase):
    def route(self, answer, tasks):
        return asyncio.run(coordinator.route("아이콘도 옮겨 줘", tasks, says(answer)))

    def test_the_model_is_taken_only_when_it_names_a_task_of_the_list(self):
        tasks = [task("a"), task("b")]
        self.assertEqual(self.route({"do": "join", "task": 2}, tasks), coordinator.Route("join", "b"))
        self.assertEqual(self.route({"do": "ask", "task": 1}, tasks), coordinator.Route("ask", "a"))
        self.assertEqual(self.route({"do": "new", "task": 1}, tasks), coordinator.Route("new", "a"))
        self.assertEqual(self.route({"do": "join", "task": 3}, tasks), coordinator.Route("new"))
        self.assertEqual(self.route({"do": "join", "task": "1"}, tasks), coordinator.Route("new"))
        self.assertEqual(self.route(["join"], tasks), coordinator.Route("new"))

    def test_no_model_is_asked_when_nothing_is_open(self):
        self.assertEqual(asyncio.run(coordinator.route("아이콘", [], None)), coordinator.Route("new"))

    def test_twins_name_each_other(self):
        found = asyncio.run(coordinator.twins([task("a"), task("b"), task("c")], says({"groups": [[1, 3, 9]]})))
        self.assertEqual(found, {"a": ["c"], "c": ["a"]})


class Loop(FakeDevLoop):
    """A list of changes with one already under way."""

    def __init__(self, stage="implementing", why=""):
        super().__init__(stage)
        self.why, self.task.issue_number, self.task.pr_number, self.task.waiting, self.task.closes = why, 9, 79, [], []
        self.task.request = "보관함 만들어 줘"
        self.started, self.added = [], []

    def open_tasks(self, prs):
        return [self.task]

    def all(self):
        return [self.task]

    def broken(self, pr):
        return self.why

    def start(self, request, title, after=""):
        self.started.append((request, after))
        return SimpleNamespace(id="t2", stage="implementing", request=request)

    def ask(self, request, task_id):
        self.asked = SimpleNamespace(id="q1", request=request, after=task_id)
        return self.asked

    def take(self, task_id):
        asked, self.asked = self.asked, None
        return asked

    def active(self):
        return [t for t in self.open_tasks({}) if t.stage in ("awaiting_approval", "implementing")]

    def follow_up(self, task_id, words):
        self.added.append((task_id, words))
        return self.task

    def refresh(self, task):
        return "unfit", "code collides"

    def repair(self, task, why):
        self.added.append((task.id, why))
        return task


class PlaceTest(ActionsCase):
    def placed(self, answer, loop):
        a = self.make(devloop=loop)
        session = self.phone(a, held=False)
        a.watch_dev = lambda: None

        async def think(prompt, most=300):
            return "title"

        a.think, a.think_json = think, says(answer)
        return a, session

    def test_words_of_the_same_thing_go_to_the_change_that_is_under_way(self):
        loop = Loop()
        a, session = self.placed({"do": "join", "task": 1}, loop)
        run(a._start_dev(session, "보관함 아이콘은 왼쪽에"))
        self.assertEqual((loop.added, loop.started), ([("t1", "보관함 아이콘은 왼쪽에")], []))

    def test_something_else_becomes_a_change_of_its_own(self):
        loop = Loop()
        a, session = self.placed({"do": "new", "task": None}, loop)
        run(a._start_dev(session, "노래 화면을 고쳐 줘"))
        self.assertEqual((loop.added, loop.started), ([], [("노래 화면을 고쳐 줘", "")]))

    def test_when_it_cannot_be_told_he_is_asked_and_his_button_decides(self):
        for answer, added, started in ((actions.JOIN, 1, 0), (actions.APART, 0, 1), (actions.DROP, 0, 0)):
            loop = Loop()
            a, session = self.placed({"do": "ask", "task": 1}, loop)

            async def flow():
                await a._start_dev(session, "아이콘도 옮겨 줘")
                await self.question_is_up(session)
                self.assertEqual((loop.added, loop.started), ([], []), "nothing is done before he has said")
                await self.press(session, answer["answer"])

            run(flow())
            self.assertEqual((len(loop.added), len(loop.started)), (added, started), answer["label"])

    def test_a_no_in_words_to_joining_begins_nothing_and_loses_nothing(self):
        loop = Loop()
        a, session = self.placed({"do": "ask", "task": 1}, loop)

        async def flow():
            await a._start_dev(session, "아이콘도 옮겨 줘")
            await settled(0.05)
            await a.decline(session)
            await settled(0.05)

        run(flow())
        self.assertEqual((loop.added, loop.started, loop.asked.request), ([], [], "아이콘도 옮겨 줘"))

    def test_words_for_a_change_he_has_just_agreed_to_become_a_change_after_it(self):
        loop = Loop(stage="awaiting_approval")
        a, session = self.placed({}, loop)
        a._dev_applying["t1"] = ()
        run(a._join_dev(session, "t1", "배지도 달아 줘"))
        self.assertEqual((loop.added, loop.started), ([], [("배지도 달아 줘", "t1")]))

    def test_a_conflict_that_is_over_sends_no_implementer(self):
        loop = Loop(stage="awaiting_approval")
        loop.broken = lambda pr: "main과 충돌해요" if pr.get("mergeable") else ""
        loop.refresh = lambda task: ("current", "")
        a, session = self.placed({}, loop)
        a._prs = {79: {"mergeable": "CONFLICTING"}}
        self.assertEqual((run(a._unfit(loop.task)), loop.added), ("", []))

    def test_the_question_names_what_it_closes_and_closes_nothing_else(self):
        loop, closed = Loop(stage="awaiting_approval"), []
        twin, later = (SimpleNamespace(**{**vars(loop.task), "id": id, "request": words, "issue_number": number, "twins": []}) for id, words, number in
                       (("t2", "맡긴 일 모아 두기", 3), ("t3", "기록 남기기", 4)))
        loop.open_tasks = lambda prs: [loop.task, twin, later]
        loop.task.twins = ["t2"]
        a, session = self.placed({}, loop)

        async def flow():
            await a.refresh_changes()
            await a.decide_waiting(session, "dev_ask", "t1")
            await self.question_is_up(session)
            self.assertIn("맡긴 일 모아 두기", session.question.text)
            loop.task.twins = ["t2", "t3"]  # found while the question stands
            go = threading.Event()
            loop.approve = lambda task, closes=(): (go.wait(5), closed.extend(closes), setattr(task, "stage", "merged"), task)[3]
            await self.press(session, actions.APPLY["answer"])
            self.assertEqual([t.id for t in a.decisions()], ["t3"], "what is closed with it is no decision any more")
            go.set()
            await self.until(lambda: closed)

        run(flow())
        self.assertEqual(closed, ["t2"])

    def test_an_unsure_change_is_neither_hidden_by_a_newer_one_nor_closed_with_it(self):
        loop = Loop(stage="awaiting_approval")
        loop.task.issue_number, loop.task.twins = 9, ["t0"]
        old = SimpleNamespace(**{**vars(loop.task), "id": "t0", "request": "먼저 맡긴 일", "issue_number": 5, "stage": "failed", "twins": ["t1"], "unsure": True, "error": "적용됐는지 확인하지 못했어요."})
        loop.open_tasks = lambda prs: [old, loop.task]
        a, session = self.placed({}, loop)
        run(a.refresh_changes())
        self.assertEqual([t.id for t in a.decisions()], ["t0", "t1"])
        self.assertNotIn("먼저 맡긴 일", a.dev_question(loop.task).text)
        self.assertNotIn("먼저 맡긴 일", coordinator.card_text(loop.task, [old, loop.task], ""))
        self.assertNotIn("이것을 적용하면 닫아요", coordinator.card_text(old, [old, loop.task], ""), "trying it again closes only what his approval named")
        a._dev_applying = {"t1": ("t0",)}  # an approval from before it was unsure names it
        self.assertEqual([t.id for t in a.decisions()], ["t0"])
        a._dev_applying = {"t0": ()}
        self.assertEqual([t.id for t in a.decisions()], ["t1"], "his press on it is being carried out")
        a._dev_applying = {}
        old.unsure = False
        self.assertEqual([t.id for t in a.decisions()], ["t1"])
        self.assertIn("먼저 맡긴 일", a.dev_question(loop.task).text)

    def test_all_that_he_has_to_decide_stands_there_at_once(self):
        """2026-12-27: six waited and the card showed one of them."""
        loop = Loop(stage="awaiting_approval")
        loop.task.summary = "보관함을 만들었습니다 (1.2.28). 병합 뒤 install.sh를 실행해야 합니다."
        others = [SimpleNamespace(**{**vars(loop.task), "id": id, "request": words, "issue_number": number, "summary": "", "stage": stage, "after": "t1"}) for id, words, number, stage in
                  (("t2", "음성으로도 승인하게 해 줘", 10, "failed"), ("q1", "아이콘도 옮겨 줘", None, "asked"))]
        loop.open_tasks = lambda prs: [loop.task, *others]
        a, session = self.placed({}, loop)

        async def flow():
            await a.refresh_changes()
            a.on_support(session.device, {"do": a.change_pills()[0]["do"], "value": "0"})
            await self.until(lambda: a.stage.of("card"))
            card = a.stage.of("card")[-1][-1]
            self.assertEqual((card["title"], card["rows"]), ("Decisions: 3", True))
            self.assertEqual([(b["label"], b["do"], b["value"]) for b in card["buttons"]],
                             [("보관함을 만들었습니다.", "dev_ask", "t1"), ("음성으로도 승인하게 해 줘", "dev_ask", "t2"), ("아이콘도 옮겨 줘", "dev_next", "q1")])
            a.on_support(session.device, {"do": "dev_next", "value": "gone"})
            await self.until(lambda: len(a.stage.of("card")) == 2)
            self.assertTrue(a.stage.of("card")[-1][-1].get("rows"), "one that has been settled meanwhile brings the list, and no other")
            a.on_support(session.device, {"do": "dev_next", "value": "q1"})
            await self.until(lambda: len(a.stage.of("card")) == 3)
            self.assertEqual([b["do"] for b in a.stage.of("card")[-1][-1]["buttons"]], ["dev_join", "dev_apart", "dev_drop", "dev_list"], "where it belongs is a choice of its own")
            a.on_support(session.device, {"do": "dev_ask", "value": "t1"})
            await self.question_is_up(session)
            self.assertEqual([c[-1]["id"] for c in a.stage.of("card")][-1], "dev-asking", "he sees that his press has been taken, before the question is there")
            self.assertEqual(a.stage.of("card_away")[-1][-1], "dev-asking")
            self.assertEqual(loop.decisions, [], "nothing is applied by looking")

        run(flow())

    def test_work_is_read_only_and_tracks_the_count_until_dismissed(self):
        loop = Loop(stage="awaiting_approval")
        work = [task(f"w{i}", f"작업 {i}", stage) for i, stage in enumerate(
            ("queued", "implementing", "reviewing", "applying", "queued", "implementing"))]
        loop.open_tasks = lambda prs: [loop.task, *work]
        a, session = self.placed({}, loop)
        a.agent = FakeAgent()
        run(a.refresh_changes())
        decision, pill = a.change_pills()
        self.assertEqual((decision["do"], pill["t"]), ("dev_list", "App tasks: 6"))
        a.on_support(session.device, {"do": pill["do"], "value": "0"})
        card = a.stage.of("card")[-1][-1]
        self.assertEqual(card["title"], pill["t"])
        self.assertEqual(card["text"].splitlines(), ["Waiting · 작업 0", "In progress · 작업 1", "In review · 작업 2", "Applying · 작업 3", "Waiting · 작업 4", "In progress · 작업 5"])
        self.assertNotIn("buttons", card)
        self.assertEqual((loop.decisions, loop.started, session.question), ([], [], None))
        session.closed = True
        a._queue(session.device)
        self.assertFalse(a.stage.of("card_away"))
        session.closed = False
        work.pop()
        work[0].stage = "reviewing"
        run(a.refresh_changes())
        a._queue(session.device)
        updated = a.stage.of("card")[-1][-1]
        self.assertEqual(updated["title"], "App tasks: 5")
        self.assertEqual(updated["text"].splitlines()[0], "In review · 작업 0")
        a.on_support(session.device, {"do": "card_away", "value": card["id"]})
        a._queue(session.device)
        self.assertIs(a.stage.of("card")[-1][-1], updated)
        a.on_support(session.device, {"do": pill["do"], "value": "0"})
        work.clear()
        run(a.refresh_changes())
        a._queue(session.device)
        self.assertEqual(a.stage.of("card_away")[-1][-1], "dev-work")
        self.assertEqual(a.change_pills(), [decision])

    def test_the_count_is_there_again_as_soon_as_the_screen_is(self):
        a, session = self.placed({}, Loop(stage="awaiting_approval"))
        a.agent = FakeAgent()
        run(a.refresh_changes())
        a.stage.sent.clear()
        a.stage_is_back()
        self.assertEqual([[pill["id"] for pill in jobs] for _, device, jobs in a.stage.sent if _ == "queue"], [["dev-inbox"]], "without any job at work")

    def test_what_agreement_was_given_to_goes_on_after_a_restart(self):
        loop = Loop(stage="applying")
        loop.task.closes = ["t2"]
        went = []

        def approve(task, closes=()):
            went.append((task.id, list(closes)))
            loop.task.stage = "released"
            return loop.task

        loop.approve, loop.active = approve, lambda: [loop.task] if loop.task.stage == "applying" else []
        a, session = self.placed({}, loop)

        async def flow():
            watch = asyncio.ensure_future(a._dev_loop())
            await settled(0.1)
            watch.cancel()

        run(flow())
        self.assertEqual(went, [("t1", ["t2"])])

    def test_a_change_under_review_is_work_and_no_question_yet(self):
        loop = Loop(stage="reviewing")
        a, session = self.placed({}, loop)

        async def flow():
            await a.refresh_changes()
            await a.announce_dev(session.device, loop.task)
            await settled(0.02)

        run(flow())
        self.assertEqual(([pill["t"] for pill in a.change_pills()], a.decisions(), session.question), (["App tasks: 1"], [], None))
        self.assertIn("검토", actions.CHANGE_STATES["reviewing"])
        self.assertIn("reviewing", coordinator.STATES)

    def test_he_is_told_when_nobody_could_review_it(self):
        loop = Loop(stage="awaiting_approval")
        a, session = self.placed({}, loop)
        self.assertNotIn("검토", a.dev_question(loop.task).text)
        loop.task.unchecked = True
        self.assertTrue(a.dev_question(loop.task).text.startswith("검토하지 못한 변경이에요."))
        self.assertIn("검토하지 못한 변경이에요.", coordinator.card_text(loop.task, [], ""))

    def test_he_is_told_what_was_found_and_not_mended(self):
        loop = Loop(stage="awaiting_approval")
        a, session = self.placed({}, loop)
        loop.task.twins, loop.task.summary, loop.task.error = [], "보관함을 만들었어요.", ""
        loop.task.left = ["아이콘 색은 부탁 밖이에요.", "느린 망은 재현되지 않았어요."]
        self.assertTrue(a.dev_question(loop.task).text.startswith("검토에서 나온 지적 2개는 고치지 않았어요. "))
        self.assertTrue(actions.by_word(a.dev_question(loop.task)))
        card = coordinator.card_text(loop.task, [], "")
        for one in loop.task.left:
            self.assertIn(one, card)
        loop.task.left, loop.task.unaccounted = [], True
        self.assertIn("고쳤는지는 확인하지 못했어요", a.dev_question(loop.task).text)
        self.assertIn("고쳤는지는 확인하지 못했어요", coordinator.card_text(loop.task, [], ""))
        loop.task.unaccounted = False
        self.assertNotIn("검토", a.dev_question(loop.task).text + coordinator.card_text(loop.task, [], ""))

    def test_the_pills_do_not_say_what_he_has_asked_for(self):
        loop = Loop()
        a, session = self.placed({}, loop)
        run(a.refresh_changes())
        self.assertEqual([pill["t"] for pill in a.change_pills()], ["App tasks: 1"])

    def test_what_waits_is_counted_beside_the_sign_and_applied_only_by_the_question_s_own_button(self):
        loop = Loop(stage="awaiting_approval")
        a, session = self.placed({}, loop)

        async def flow():
            await a.refresh_changes()
            pill = a.change_pills()[0]
            self.assertEqual(pill["t"], "Decisions: 1")
            a.on_support(session.device, {"do": pill["do"], "value": "0"})  # as the page tells his press on it
            await self.until(lambda: a.stage.of("card"))
            card = a.stage.of("card")[-1][-1]
            self.assertEqual((card["id"], card["title"]), ("dev-inbox", "Decisions"))
            a.on_support(session.device, {"do": "dev_ask", "value": "t1"})
            await self.question_is_up(session)
            self.assertEqual(loop.decisions, [], "the card's button only brings the question")
            await self.press(session, actions.APPLY["answer"])

        run(flow())
        self.assertEqual(loop.decisions, [("approve", "t1")])

    def test_a_decision_that_cannot_be_applied_is_repaired_before_he_is_asked(self):
        loop = Loop(stage="awaiting_approval", why="main과 충돌해요")
        a, session = self.placed({}, loop)

        async def flow():
            await a.refresh_changes()
            await a.decide_waiting(session, "dev_ask", "t1")
            await settled(0.05)

        run(flow())
        self.assertEqual(loop.added, [("t1", "main과 충돌해요")])
        self.assertIsNone(session.question)
        self.assertEqual(a.stage.of("card_away")[-1][-1], "dev-asking", "no question is announced that does not come")

    def test_what_cannot_be_applied_nor_repaired_is_not_offered_to_be_applied(self):
        for stage in ("awaiting_approval", "failed"):
            for button, decided in ((actions.SEND_BACK, [("reject", "t1")]), (actions.KEEP, [])):
                loop = Loop(stage=stage, why="main과 충돌해요")
                loop.repair = lambda task, why: None
                a, session = self.placed({}, loop)
                read = []
                a.go_on = lambda *a, **k: read.append(a) or asyncio.sleep(0)

                async def flow():
                    await a.refresh_changes()
                    a.spawn(a.decide_waiting(session, "dev_ask", "t1"))
                    await self.question_is_up(session)
                    self.assertNotIn(actions.APPLY, session.question.buttons)
                    self.assertEqual(loop.task.stage, stage)
                    told, deliver = [], a.deliver
                    a.deliver = lambda device, news: told.append(news) or asyncio.sleep(0)
                    await a.announce_dev(session.device, loop.task)
                    a.deliver = deliver
                    self.assertEqual(told, [], "nor is it offered beside that question")
                    await self.press(session, button["answer"])
                    await settled(0.05)

                with self.subTest(stage, button=button["label"]):
                    run(flow())
                    self.assertEqual((loop.decisions, read), (decided, []), "no button of it is read as his words")

    def test_the_spoken_word_is_a_yes_and_never_sends_a_change_back(self):
        """"벨로디, 승인" presses the first button: of "돌려보낼까요?" that would have been the end of the change."""
        a, session = self.placed({}, Loop(stage="awaiting_approval"))
        self.assertTrue(actions.by_word(a.dev_question(a.devloop.task)))
        self.assertFalse(actions.by_word(a.unfit_question(a.devloop.task)))
        self.assertFalse(actions.by_word(a.unsure_question(a.devloop.task)))
        three = actions.Question("'노래 카드 없애 줘' 작업에 더할까요?", [actions.JOIN, actions.APART, actions.DROP], [None, None, None], None, kind="build")
        self.assertFalse(actions.by_word(three), "he picks one of three")

    def test_a_change_taken_up_again_is_asked_about_once(self):
        loop = Loop(stage="failed")
        loop.reopen = lambda task_id: setattr(loop.task, "stage", "awaiting_approval") or loop.task
        a, session = self.placed({}, loop)

        async def flow():
            await a.refresh_changes()
            a.spawn(a.decide_waiting(session, "dev_ask", "t1"))
            await self.question_is_up(session)
            self.assertIn(actions.APPLY, session.question.buttons)
            told = []
            a.deliver = lambda device, news: told.append(news) or asyncio.sleep(0)
            await a.announce_dev(session.device, loop.task)
            self.assertEqual(told, [], "the question stands already")

        run(flow())

    def test_a_conflict_that_needs_no_model_is_settled_and_he_is_asked_at_once(self):
        loop = Loop(stage="awaiting_approval", why="main과 충돌해요")
        loop.refresh = lambda task: ("done", "head")
        a, session = self.placed({}, loop)

        async def flow():
            await a.refresh_changes()
            a.spawn(a.decide_waiting(session, "dev_ask", "t1"))
            await self.question_is_up(session)
            self.assertIn(actions.APPLY, session.question.buttons)

        run(flow())
        self.assertEqual(loop.added, [])


if __name__ == "__main__":
    unittest.main()
