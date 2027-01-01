"""A lesson is checked before it is performed: what is not so never reaches him."""
import copy
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from test_stage_sandbox import director, model_choice  # noqa: F401 - puts the stage on the path

import lesson
from lesson import Script


def setUpModule():
    """The model the boss has chosen on this machine must not decide these tests."""
    choice = mock.patch.object(model_choice, "current", lambda: dict(model_choice.DEFAULTS))
    choice.start()
    unittest.addModuleCleanup(choice.stop)


SIZE = (730, 600)
GOOD = {"title": "넓이", "steps": [
    {"say": "예를 들어 {t|이 삼각형}은 밑변이 4, 높이가 3이에요.", "board": ["A = point(0, 0)", "B = point(4, 0)", "C = point(0, 3)", "t = polygon(A, B, C)", "label(t, '?')"], "claims": ["length(A, B) == 4"]},
    {"say": "{u|똑같은 것}을 하나 더 붙이면 네모가 돼요. {t|처음 것}의 넓이는 얼마일까요?", "board": ["u = copy(t, mid(B, C), mid(B, C), 180)"],
     "claims": ["fills(polygon(A, B, point(4, 3), C), t, u)"],
     "ask": {"about": "area(t)", "choices": ["12", "6"], "right": "맞아요. 12의 반이니 {t|여기}는 6이에요.", "mistakes": [{"answer": "12", "say": "그건 {u|둘}을 합친 넓이예요."}],
             "else": "{u|둘}이 똑같으니 반만 생각해 보세요."}},
    {"say": "4 곱하기 3은 12, 그 반이니 {t|이 넓이}는 6이에요.", "board": ["label(t, '6')"], "claims": ["area(t) == 6"]},
    {"say": "밑변과 높이를 곱해 반으로 나눠요. {v|밑변 6, 높이 5}면 얼마일까요?", "board": ["scene()", "v = polygon(point(0, 0), point(6, 0), point(0, 5))", "label(v, '?')", "a = 6", "b = 5"], "claims": [],
     "ask": {"about": "area(v)", "choices": ["15", "30"], "right": "맞아요, {v|여기}는 15예요.", "mistakes": [], "else": "{v|이것}을 두 개 붙인 네모부터 보세요."}},
    {"say": "6 곱하기 5는 30, 그 반인 {v|15}예요. 삼각형은 언제나 네모의 반이에요.", "board": ["label(v, '15')"], "claims": ["area(v) == 15"]}]}
HELLO = {"w": 821, "h": 1088, "safe": {"x": 32, "y": 48, "w": 757, "h": 936}}


def changed(step: int, **what) -> dict:
    raw = copy.deepcopy(GOOD)
    raw["steps"][step - 1].update(what)
    return raw


class CheckTest(unittest.TestCase):
    def faults(self, raw: dict) -> str:
        return "\n".join(why for _, why in Script(raw, "", SIZE).faults)

    def test_a_lesson_that_is_right_passes(self) -> None:
        self.assertEqual(self.faults(GOOD), "")

    def test_what_is_wrong_is_found(self) -> None:
        for raw, why in ((changed(3, say="4 곱하기 3은 14, 그 반이니 {t|이 넓이}는 6이에요."), "it is 12"),
                         (changed(3, say="{t|이 넓이}는 1897년에 6으로 밝혀졌어요."), "1897, which is neither"),
                         (changed(3, say="{x|이 원}의 넓이는 6이에요."), "points at x"),
                         (changed(3, say="넓이는 6이에요."), "points at nothing"),
                         (changed(3, claims=["area(t) == 7"]), "it is not so"),
                         (changed(3, board=["label(t, '7')"]), "do not agree with what is measured"),
                         (changed(3, board=["label(t, '2 × 4 = 6')"]), "does not come out"),
                         (changed(1, board=[*GOOD["steps"][0]["board"], "label(t, '6')"]), "stands on the board already"),
                         (changed(2, ask={**GOOD["steps"][1]["ask"], "choices": ["12", "24"]}), "the right answer is 6"),
                         (changed(2, ask=None), 'without "ask"'),
                         (changed(4, ask=None), "a task of his own"),
                         ({**GOOD, "steps": GOOD["steps"][:4]}, "nobody tells him the answer")):
            with self.subTest(why):
                self.assertIn(why, self.faults(raw))

    def test_a_claim_holds_for_the_board_of_its_own_step(self) -> None:
        raw = changed(3, board=["label(t, '6')", "move(u, B, point(9, 9))"])
        self.assertEqual(self.faults(raw), "", "what is moved later was in its place when it was claimed")

    def test_numbers_are_read_as_they_are_said(self) -> None:
        for text, value in (("16조각이에요", 16), ("5만큼 커요", 5), ("3만 명", 30000), ("1.5억 킬로미터", 1.5e8), ("1,234원", 1234), ("2조 원", 2e12)):
            self.assertEqual([v for v, _ in lesson.numbers(text)], [value], text)

    def test_names_are_pointed_at_where_their_words_are(self) -> None:
        said = lesson.line(10, "여기 {a|짧은 변}과 {b|긴 변}을 보세요.")
        self.assertEqual(said.say, "여기 짧은 변과 긴 변을 보세요.")
        self.assertEqual(said.marks, [(3, "a"), (9, "b")])


APPROVED = {"faults": [], "heart": True}


class PrepareTest(unittest.IsolatedAsyncioTestCase):
    async def prepare(self, *answers) -> Script:
        answers = list(answers)

        async def say(system, user, limit=0):
            answer = answers.pop(0)
            if isinstance(answer, Exception):
                raise answer
            return answer
        async def say_with_model(system, user, limit=0):
            answer = await say(system, user, limit)
            return answer, "test/model"
        with mock.patch.object(lesson, "_say", say), mock.patch.object(lesson, "_say_with_model", say_with_model):
            return await lesson.prepare("삼각형 넓이", {}, SIZE)

    async def test_what_stays_wrong_is_left_out(self) -> None:
        bad = changed(3, say="{t|이 넓이}는 1897년에 6으로 밝혀졌어요.")
        script = await self.prepare(bad, *[APPROVED, bad] * lesson.MENDS, APPROVED)
        self.assertEqual(len(script.steps), 4)
        self.assertNotIn("1897", " ".join(l.say for l in script.lines.values()))
        self.assertIn(">6</text>", script.svg, "what the board needs later is still put there")

    async def test_what_a_model_writes_after_its_answer_is_not_read(self) -> None:
        def writes(model, system, user, on_text, stop, max_tokens, effort):
            for piece in ('Here: {"faults": [], ', '"heart": true}\n{"faults": 1}\nDone.'):
                on_text(piece)
        with mock.patch.object(lesson.models, "stream_model", writes):
            self.assertEqual(await lesson._say("", "", 5), {"faults": [], "heart": True})

    async def test_what_nobody_has_read_is_not_said(self) -> None:
        script = await self.prepare(GOOD, TimeoutError(), APPROVED)
        self.assertEqual(len(script.steps), 5, "the second reader is asked twice")
        with self.assertRaises(TimeoutError):
            await self.prepare(GOOD, TimeoutError(), TimeoutError())

    async def test_a_broken_review_never_approves_a_lesson(self):
        fault = {"step": 1, "what": "claim", "why": "unsupported"}
        invalid = [{}, {"heart": True}, {"faults": []}, {**APPROVED, "heart": 1}, {**APPROVED, "faults": {}}]
        for change in ({"step": True}, {"step": 0}, {"step": 6}, {"step": 1.5}, {"what": " "}, {"why": ""}):
            invalid.append({**APPROVED, "faults": [{**fault, **change}]})
        for review in invalid:
            with self.subTest(review=review), self.assertRaises(ValueError):
                await self.prepare(GOOD, review, review)
        script = await self.prepare(GOOD, {}, APPROVED)
        self.assertEqual(script.raw, GOOD)

    async def test_when_the_line_is_lost_the_same_one_is_asked_once_more(self) -> None:
        asked = []

        def writes(model, system, user, on_text, *args, **kw):
            asked.append(model)
            on_text('{"steps": ')
            if len(asked) == 1:
                raise TimeoutError("timed out")
            on_text("[]}")
        with mock.patch.object(lesson.models, "stream_model", writes), self.assertLogs("lesson", "WARNING"):
            self.assertEqual(await lesson._say("", ""), {"steps": []}, "nothing of the first try is left in it")
        self.assertEqual(asked, ["anthropic/claude-sonnet-5-6"] * 2)

    async def test_lesson_falls_back_through_dmvm_nano(self) -> None:
        asked, told = [], []

        def refuses(model, *args, **kw):
            asked.append(model)
            raise lesson.models.Refused(529, "overloaded")
        session = mock.Mock(hello=HELLO, send=mock.AsyncMock(), tell=mock.AsyncMock(side_effect=told.append), singing=lambda: False)
        lecture = lesson.Lecture(session, "q1", "m1")
        with mock.patch.object(lesson.models, "stream_model", refuses), self.assertLogs("lesson", "ERROR"):
            await lecture.prepare("삼각형의 넓이", {}, mock.AsyncMock(return_value={}))
        self.assertEqual(asked, ["anthropic/claude-sonnet-5-6", "zai/glm-5.4", "local/dmvm-flash", "local/dmvm-nano"])
        self.assertEqual(told[-1]["cannot"], lesson.NOT_NOW)
        self.assertIn(lesson.NOT_NOW, session.send.await_args.args[0]["xml"], "the screen says so, too")

    async def test_what_a_filter_declines_goes_to_nobody_else(self) -> None:
        asked = []

        def declines(model, *args, **kw):
            asked.append(model)
            raise lesson.models.Declined("declined")

        with mock.patch.object(lesson.models, "stream_model", declines), self.assertRaises(lesson.models.Declined):
            await lesson._say("", "")
        self.assertEqual(asked, ["anthropic/claude-sonnet-5-6"])

    async def test_it_goes_back_to_its_author_until_it_is_right(self) -> None:
        bad = changed(3, board=["label(t, '7')"])
        script = await self.prepare(bad, APPROVED, bad, APPROVED, GOOD, APPROVED)
        self.assertEqual((len(script.steps), script.faults), (5, []))

    async def test_she_blames_her_sources_only_when_they_are_the_reason(self) -> None:
        bad = {**GOOD, "steps": [{**step, "board": ["segment(A, Z)"]} for step in GOOD["steps"]]}
        with self.assertRaisesRegex(lesson.Unknown, lesson.NOT_NOW):
            await self.prepare(bad, *[APPROVED, bad] * lesson.MENDS, APPROVED)

    async def test_without_its_heart_there_is_no_lesson(self) -> None:
        with self.assertRaises(lesson.Unknown):
            await self.prepare(GOOD, {"faults": [{"step": 2, "what": "x", "why": "y"}], "heart": True}, GOOD, {"faults": [], "heart": False})

    async def test_she_says_what_she_does_not_know(self) -> None:
        with self.assertRaisesRegex(lesson.Unknown, "모르겠어요"):
            await self.prepare({"cannot": "그 공장 일은 자료가 없어 모르겠어요."})


class LectureTest(unittest.IsolatedAsyncioTestCase):
    async def test_a_generated_assembly_uses_its_own_spoken_parts_and_survives_a_resize(self):
        for ask, name, label, motion in (("펌프의 작동 원리는?", "plunger", "피스톤", "slideY"), ("선풍기의 구조를 설명해 줘", "rotor", "날개", "spinZ")):
            with self.subTest(ask=ask):
                recipe = {"title": "모형", "parts": [
                    {"id": name, "label": label, "motion": motion, "pieces": [["box", 0, 0, 0, 1, 0.1, 0.1, 0, 0, 0]]},
                    {"id": "body", "label": "몸체", "pieces": [["cylinder", 0, 0, -0.3, 0.6, 1, 0.6, 90, 0, 0]]}],
                    "steps": [{"say": "{body|몸체}를 봐요."}, {"say": f"{label}가 움직여요."}, {"say": "{body|몸체}가 지지해요."}]}
                session = mock.Mock(hello=HELLO, send=mock.AsyncMock(), tell=mock.AsyncMock(), watched=lambda: True)
                lecture = lesson.Lecture(session, "q1", "test")
                with mock.patch.object(lesson, "_say_with_model", side_effect=[(recipe, "test/model"), (APPROVED, "test/model")]), tempfile.TemporaryDirectory() as home, mock.patch.object(lesson, "KEPT", Path(home)):
                    await lecture.prepare(ask, {}, mock.AsyncMock(return_value={}))
                    self.assertEqual(session.tell.await_args.args[0]["steps"][1]["say"], f"{label}가 움직여요.")
                    session.hello = {"w": 821, "h": 1088}
                    await lecture.begin()
                    board = next(c.args[0]["xml"] for c in session.send.await_args_list if "data-assembly" in c.args[0].get("xml", ""))
                    self.assertIn("805px", board)
                    self.assertIn(motion, board)
                    await lecture.saying({"n": 20, "from": 0, "to": 8, "wait": 0.38, "lasts": 2.25})
                    self.assertEqual(session.send.await_args.args[0]["marks"], [[0, name]])

    def test_a_missing_mark_is_not_guessed_from_order_or_ambiguous_labels(self):
        part = {"id": "a", "label": "축", "pieces": [["box", 0, 0, 0, 1, 1, 1, 0, 0, 0]]}
        for text in ("축받이가 움직여요.", "고리가 돌아요.", "{b|축}이 돌아요.", "축이 {a|돌아요}."):
            recipe = {"parts": [part, {**part, "id": "b", "label": "축받이"}],
                      "steps": [{"say": "{a|축}이에요."}, {"say": "{b|축받이}예요."}, {"say": text}]}
            with self.subTest(text=text), self.assertRaises(ValueError):
                Script(recipe, "", SIZE)

    async def test_an_invalid_mechanism_falls_back_to_a_checked_board(self):
        part = {"id": "a", "label": "축", "pieces": [["box", 0, 0, 0, 1, 1, 1, 0, 0, 0]]}
        for bad in ({"id": "a"}, {"motion": "unknown"}, {"zoom": 99}, {"label": "<svg>"}, {"pieces": part["pieces"] * 65}):
            recipe = {"parts": [part, {**part, "id": "b", "label": "끈", **bad}], "steps": [{"say": "{a|축}이에요."}, {"say": "{b|끈}이에요."}, {"say": "{a|축}이 돌아요."}]}
            with mock.patch.object(lesson, "_say_with_model", side_effect=[(r, "test/model") for r in (recipe, GOOD, APPROVED)]):
                script = await lesson.prepare("장치 구조를 설명해 줘", {}, SIZE)
                self.assertEqual(script.raw, GOOD)

    def test_the_buttons_under_a_lesson_have_english_names(self) -> None:
        self.assertRegex(lesson.BUTTONS, 'data-do="back" title="Back".*<span>Back</span>.*data-do="pause" title="Pause".*<span>Pause</span>.*data-do="next" title="Next".*<span>Next</span>')

    async def answers(self, words: str) -> tuple[str, str, list[str]]:
        sent, told = [], []
        session = mock.Mock(hello=HELLO, send=mock.AsyncMock(side_effect=lambda msg, *of: sent.append(msg)), tell=mock.AsyncMock(side_effect=told.append))
        lecture = lesson.Lecture(session, "q1", "m1")
        lecture.script = Script(GOOD, "", SIZE)
        await lecture.answered(20, words)
        return told[0]["verdict"], told[0]["steps"][0]["say"], [m["xml"] for m in sent if m["type"] == "cue"]

    async def test_his_answer_is_taken_up(self) -> None:
        self.assertEqual((await self.answers("음 육이요"))[:2], ("right", "맞아요. 12의 반이니 여기는 6이에요."))
        self.assertEqual((await self.answers("모르겠어"))[:2], ("else", "둘이 똑같으니 반만 생각해 보세요."))
        verdict, say, _ = await self.answers("12")
        self.assertEqual((verdict, say), ("wrong", "그건 둘을 합친 넓이예요."))

    async def test_a_wrong_answer_is_drawn_to_scale_beside_the_true_one(self) -> None:
        _, _, cues = await self.answers("24")
        self.assertEqual(len(cues), 1)
        self.assertIn("말씀하신 24", cues[0])
        self.assertNotIn("display:none", cues[0], "it is seen")
        import re
        areas = []
        for d in re.findall(r'<path d="M([^"]*)" fill="none"', cues[0]):
            points = [complex(*map(float, p.split())) for p in d.split("L")]
            areas.append(abs(points[1] - points[0]) ** 2)
        self.assertAlmostEqual(areas[0] / areas[1], 24 / 6, places=1)

    async def test_a_lesson_that_was_right_is_there_at_once_the_next_time(self) -> None:
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(lesson, "KEPT", Path(folder)):
            key = lesson.keep("삼각형의 넓이", Script(GOOD, "", SIZE), "fake/one")
            told = []
            session = mock.Mock(hello=HELLO, send=mock.AsyncMock(), tell=mock.AsyncMock(side_effect=told.append))
            lecture = lesson.Lecture(session, "q1", "m1")
            await lecture.prepare("삼각형의 넓이", {"kept": key}, mock.AsyncMock(side_effect=AssertionError("nothing is looked up")))
            self.assertEqual((told[-1]["key"], len(told[-1]["steps"])), (key, 5))
            session.send.assert_not_awaited()  # the screen stays as it is until the voice begins it
            await lecture.begin()
            self.assertTrue(told[-1]["began"])
            for gone in ("20260101-000000-abcdef01", "../../secret"):
                await lecture.prepare("삼각형의 넓이", {"kept": gone}, None)
                self.assertEqual(told[-1]["gone"], gone)

    async def test_the_oldest_are_let_go(self) -> None:
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(lesson, "KEPT", Path(folder)), mock.patch.object(lesson, "KEEP", 2):
            with mock.patch.object(lesson.time, "strftime", side_effect=("20261223-100000", "20261223-100001", "20261224-090000")):
                keys = [lesson.keep(ask, Script(GOOD, "", SIZE), "fake/one") for ask in "가나다"]
            self.assertEqual(sorted(p.stem for p in Path(folder).iterdir()), keys[1:])

    async def test_each_length_has_its_own_name_beside_it_on_every_screen(self) -> None:
        import re
        for w, h in ((821, 1088), (411, 960), (1088, 821)):
            hello = {"w": w, "h": h, "safe": {"w": w - 28, "h": h - 126}}
            for his, truth in ((17, 13), (100, 10), (3, 5), (1, 40)):
                with self.subTest(w=w, his=his, truth=truth):
                    svg = lesson.beside(Script(GOOD, "", SIZE), "length(A, B)", his, truth, hello)
                    lines = [float(y) for y in re.findall(r'<path d="M[\d.-]+[ ,]([\d.-]+)', svg)]
                    names = {text[:2]: float(y) - 6 for y, text in re.findall(r'<text x="[\d.-]+" y="([\d.-]+)"[^>]*>([^<]*)<', svg)}
                    self.assertEqual((len(lines), set(names)), (2, {"말씀", "실제"}))
                    self.assertLess(abs(names["말씀"] - lines[0]), abs(names["말씀"] - lines[1]))
                    self.assertLess(abs(names["실제"] - lines[1]), abs(names["실제"] - lines[0]))

    async def test_what_is_counted_by_an_angle_is_not_drawn_as_one(self) -> None:
        script = Script(GOOD, "", SIZE)
        paths = {about: lesson.beside(script, about, 4, 2, HELLO).count('fill="none" stroke=') for about in ("degrees(A, B, C)", "degrees(A, B, C) / 45", "length(A, B)")}
        self.assertEqual(paths["degrees(A, B, C) / 45"], paths["length(A, B)"])
        self.assertGreater(paths["degrees(A, B, C)"], paths["length(A, B)"])

    async def test_without_a_page_the_voice_hears_that_there_is_no_lesson(self) -> None:
        session = director.Session("nobody")
        with mock.patch.object(director, "PAGE_S", 0.01), mock.patch.object(session, "tell", mock.AsyncMock()) as tell:
            await session.ask({"id": "m1", "ask": "삼각형의 넓이", "lesson": True})
        self.assertIn("failed", tell.await_args.args[0])

    async def test_the_board_is_told_which_words_sound_and_what_they_name(self) -> None:
        session = mock.Mock(hello=HELLO, send=mock.AsyncMock())
        lecture = lesson.Lecture(session, "q1", "m1")
        lecture.script = Script(GOOD, "", SIZE)
        say = lecture.script.lines[10].say
        await lecture.saying({"n": 10, "from": 0, "to": len(say), "wait": 0.2, "lasts": 4.0})
        sent = session.send.await_args_list[-1].args[0]
        self.assertEqual((sent["type"], sent["n"], sent["wait"], sent["whole"]), ("saying", 10, 0.2, 4.0))
        self.assertEqual([name for _, name in sent["marks"]], ["t"])
        self.assertAlmostEqual(sent["marks"][0][0], say.index("이 삼각형") / len(say) * 4.0, places=2)


if __name__ == "__main__":
    unittest.main()
