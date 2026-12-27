"""Work he books for later (#350): when it is due, what she does then, and how he sees and cancels it."""

import asyncio
import json
import sys
import unittest
from datetime import datetime
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import actions
import booked
from test_actions import ActionsCase, FakeAgent, run

NOW = datetime(2026, 12, 27, 10, 46)  # a Sunday


def at(*parts: int) -> float:
    return datetime(*parts).timestamp()


def runs(raw: dict, count: int = 3, now: datetime = NOW) -> list[datetime]:
    spec = booked.read(raw, now)
    found, after = [], now.timestamp()
    while len(found) < count and (after := booked.next_after(spec, after)) is not None:
        found.append(datetime.fromtimestamp(after))
    return found


class WhenTest(unittest.TestCase):
    def test_once_at_a_time_means_the_next_time_the_clock_shows_it(self):
        self.assertEqual(runs({"time": "15:00"}), [datetime(2026, 12, 27, 15)])
        self.assertEqual(runs({"time": "09:00"}), [datetime(2026, 12, 28, 9)])

    def test_once_after_a_while_and_on_a_date(self):
        self.assertEqual(runs({"in": 30}), [datetime(2026, 12, 27, 11, 16)])
        self.assertEqual(runs({"date": "2026-12-30", "time": "14:00"}), [datetime(2026, 12, 30, 14)])

    def test_an_interval_goes_on_from_now(self):
        self.assertEqual(runs({"every": 30}), [datetime(2026, 12, 27, 11, 16), datetime(2026, 12, 27, 11, 46), datetime(2026, 12, 27, 12, 16)])
        self.assertEqual(runs({"in": 5, "every": 60}, 2), [datetime(2026, 12, 27, 10, 51), datetime(2026, 12, 27, 11, 51)])

    def test_a_date_repeated_by_the_hour_ends_with_that_day(self):
        hours = runs({"date": "2026-12-30", "time": "09:00", "until": "12:00", "every": 60}, 10)
        self.assertEqual(hours, [datetime(2026, 12, 30, hour) for hour in (9, 10, 11, 12)])
        self.assertEqual(len(runs({"date": "2026-12-30", "every": 120}, 100)), 12)

    def test_hours_without_a_date_are_of_the_one_day_that_still_has_some(self):
        self.assertEqual(runs({"time": "09:00", "until": "12:00", "every": 60}, 10), [datetime(2026, 12, 27, 11), datetime(2026, 12, 27, 12)])
        self.assertEqual(runs({"time": "08:00", "until": "09:00", "every": 60}, 10), [datetime(2026, 12, 28, 8), datetime(2026, 12, 28, 9)])

    def test_hours_may_pass_midnight(self):
        self.assertEqual(runs({"date": "2026-12-27", "time": "23:00", "until": "01:00", "every": 60}, 10),
                         [datetime(2026, 12, 27, 23), datetime(2026, 12, 28, 0), datetime(2026, 12, 28, 1)])

    def test_24_00_is_the_midnight_that_ends_the_day(self):
        self.assertEqual(runs({"time": "24:00"}), [datetime(2026, 12, 28)])
        self.assertEqual(runs({"date": "2026-12-30", "time": "24:00"}), [datetime(2026, 12, 31)])
        self.assertEqual(runs({"days": ["매일"], "time": "24:00"}, 2), [datetime(2026, 12, 28), datetime(2026, 12, 29)])
        self.assertEqual(runs({"date": "2026-12-30", "time": "22:00", "until": "24:00", "every": 60}, 10),
                         [datetime(2026, 12, 30, 22), datetime(2026, 12, 30, 23), datetime(2026, 12, 31)])
        self.assertEqual(len(runs({"date": "2026-12-30", "time": "00:00", "until": "24:00", "every": 60}, 100)), 25)
        for raw, said in (({"time": "24:00"}, "오늘 밤 12시에"), ({"date": "2026-12-30", "time": "24:00"}, "12월 30일 밤 12시에"),
                          ({"date": "2026-12-30", "time": "09:00", "until": "24:00", "every": 60}, "12월 30일 오전 9시부터 밤 12시까지 1시간마다")):
            self.assertEqual(booked.said(booked.read(raw, NOW), NOW), said, raw)

    def test_a_first_time_given_with_an_interval_is_kept_and_said(self):
        spec = booked.read({"in": 5, "every": 60}, NOW)
        self.assertEqual(booked.said(spec, NOW), "5분 뒤부터 1시간마다")
        self.assertEqual(booked.said(spec, datetime(2026, 12, 27, 13)), "1시간마다", "the first run is past")
        self.assertEqual(booked.said(booked.read({"in": 60, "every": 60}, NOW), NOW), "1시간마다", "it says no more than the interval")
        until = {"in": 5, "every": 60, "until": "13:00"}
        self.assertEqual(runs(until, 10), [datetime(2026, 12, 27, hour, 51) for hour in (10, 11, 12)])
        self.assertEqual(booked.said(booked.read(until, NOW), NOW), "오늘 오전 10시 51분부터 오후 1시까지 1시간마다")

    def test_days_of_the_week_and_of_the_month_repeat(self):
        self.assertEqual(runs({"days": ["매일"], "time": "08:00"}, 2), [datetime(2026, 12, 28, 8), datetime(2026, 12, 29, 8)])
        self.assertEqual(runs({"days": ["평일"], "time": "08:00"}, 6)[-1], datetime(2027, 1, 4, 8))
        self.assertEqual(runs({"days": ["월요일", "수"], "time": "08:00"}, 2), [datetime(2026, 12, 28, 8), datetime(2026, 12, 30, 8)])
        self.assertEqual(runs({"days": ["31일"], "time": "08:00"}, 3), [datetime(2026, 12, 31, 8), datetime(2027, 1, 31, 8), datetime(2027, 3, 31, 8)])

    def test_a_first_and_a_last_day_bound_what_repeats(self):
        self.assertEqual(runs({"date": "2027-01-01", "end": "2027-01-02", "time": "08:00"}, 10), [datetime(2027, 1, 1, 8), datetime(2027, 1, 2, 8)])
        self.assertEqual(runs({"days": "매일", "end": "2026-12-29", "time": "08:00"}, 10), [datetime(2026, 12, 28, 8), datetime(2026, 12, 29, 8)])

    def test_what_names_no_time_or_a_past_one_or_is_garbled_is_not_booked(self):
        for raw in ({}, {"days": ["매일"]}, {"date": "2026-12-30"}, {"date": "2026-12-26", "time": "09:00"}, {"time": "25:00"}, {"days": ["someday"], "time": "08:00"},
                    {"every": 0}, {"in": -1}, "내일", {"date": "2026-02-30", "time": "09:00"}):
            with self.assertRaises(ValueError, msg=raw):
                booked.read(raw, NOW)

    def test_hours_that_would_begin_after_their_end_are_not_stretched_over_the_night(self):
        for raw in ({"in": 5, "every": 60, "until": "10:30"}, {"in": 30, "every": 60, "until": "11:00"}, {"in": 5, "every": 60, "until": "10:30", "days": ["매일"]}):
            with self.assertRaises(ValueError, msg=raw):
                booked.read(raw, NOW)
        late = datetime(2026, 12, 27, 23)
        self.assertEqual(runs({"in": 5, "every": 60, "until": "02:00"}, 10, late),
                         [datetime(2026, 12, 27, 23, 5), datetime(2026, 12, 28, 0, 5), datetime(2026, 12, 28, 1, 5)])

    def test_an_end_that_lies_hours_before_the_beginning_is_the_one_past_midnight(self):
        for hour in (6, 10, 13, 14, 23):
            now = datetime(2026, 12, 27, hour)
            found = runs({"in": 5, "every": 60, "until": "02:00"}, 100, now)
            self.assertEqual((found[0], found[-1].day, found[-1].hour), (datetime(2026, 12, 27, hour, 5), 28, 1), hour)

    def test_hours_to_an_end_without_a_beginning_begin_from_now(self):
        self.assertEqual(runs({"every": 30, "until": "12:00"}, 10), [datetime(2026, 12, 27, 11, 16), datetime(2026, 12, 27, 11, 46)])
        self.assertEqual(booked.said(booked.read({"every": 30, "until": "12:00"}, NOW), NOW), "오늘 오전 11시 16분부터 오후 12시까지 30분마다")

    def test_how_she_says_it(self):
        for raw, said in (({"in": 30}, "30분 뒤에"), ({"time": "15:00"}, "오늘 오후 3시에"), ({"date": "2026-12-28", "time": "09:30"}, "내일 오전 9시 30분에"),
                          ({"every": 90}, "1시간 30분마다"), ({"days": ["매일"], "time": "08:00"}, "매일 오전 8시에"), ({"days": ["평일"], "time": "18:00"}, "평일마다 오후 6시에"),
                          ({"days": ["월", "수"], "time": "08:00"}, "매주 월요일, 수요일 오전 8시에"), ({"days": ["25일"], "time": "08:00"}, "매달 25일 오전 8시에"),
                          ({"date": "2026-12-30", "time": "09:00", "until": "18:00", "every": 60}, "12월 30일 오전 9시부터 오후 6시까지 1시간마다")):
            self.assertEqual(booked.said(booked.read(raw, NOW), NOW), said, raw)


def plan(order: str = "", remind: bool = False, **when) -> dict:
    return {"template": "later", "action": {"do": "add", "order": order, "when": when, **({"remind": True} if remind else {})}, "say": "네."}


PILL = "30분 뒤에 약 먹으라고 알려 줘"
SERVER = "매일 아침 9시에 서버 상태 확인해 줘"


class BookedTest(ActionsCase):
    def book(self, words: str, planned: dict, **kw):
        a = self.make(planned, agent=FakeAgent("확인했어요"), **kw)
        session = self.phone(a)
        run(self.say(a, session, words))
        return a, session

    def due(self, a, late: float = 1.0):
        """Time passes until the first booking is due, and the gateway looks."""
        async def look():
            await a.run_due(a.state["booked"][0]["next"] + late)
            await asyncio.sleep(0.05)

        run(look())

    def test_a_reminder_is_booked_and_told_at_its_time(self):
        a, session = self.book(PILL, plan("약 먹기", remind=True, **{"in": 30}))
        self.assertEqual(session.reports, ["네, 30분 뒤에 알려 드릴게요."])
        self.assertEqual([(entry["what"], entry["remind"]) for entry in a.state["booked"]], [("약 먹기", True)])
        a.roles.text = "약 드실 시간이에요."
        run(a.run_due())
        self.assertEqual(len(session.reports), 1, "not before its time")
        self.due(a)
        self.assertEqual(session.reports[-1], "약 드실 시간이에요.")
        self.assertEqual((a.state["booked"], a.agent.prompts), ([], []))

    def test_a_reminder_waits_for_the_phone_to_be_back(self):
        a, session = self.book(PILL, plan("약 먹기", remind=True, **{"in": 30}))
        a.roles.text = "약 드실 시간이에요."
        session.closed = True
        self.due(a)
        self.assertEqual(len(a.state["booked"]), 1)
        session.closed = False
        self.due(a, late=3600)
        self.assertEqual((session.reports[-1], a.state["booked"]), ("약 드실 시간이에요.", []))

    def test_work_that_repeats_is_done_by_the_agent_at_every_time_and_outlives_a_restart(self):
        a, session = self.book(SERVER, plan("서버 상태 확인해 줘", days=["매일"], time="09:00"))
        self.assertEqual(session.reports, ["네, 매일 오전 9시에 해 두고 알려 드릴게요."])
        first = a.state["booked"][0]["next"]
        self.assertEqual(datetime.fromtimestamp(first).strftime("%H:%M"), "09:00")

        again = self.make(plan(), agent=FakeAgent("서버는 정상이에요"))
        phone = self.phone(again)
        again.roles.text = "서버는 정상이에요."
        self.due(again)
        self.assertEqual(again.agent.orders(), [SERVER])
        self.assertIn("지금 한 번 한다", again.agent.prompts[0])
        self.assertEqual((again.agent.jobs[0].tabs, again.agent.jobs[0].agreed, again.agent.jobs[0].device), (False, False, "fold"))
        self.assertEqual(again.state["booked"][0]["next"], first + 86400)
        self.assertEqual(phone.reports, ["서버는 정상이에요."], "what came of it is told")

    def test_a_run_that_has_not_ended_is_not_doubled(self):
        a, _ = self.book(SERVER, plan("서버 상태 확인해 줘", days=["매일"], time="09:00"))
        a.agent.takes_s = 60.0

        async def twice():
            first = a.state["booked"][0]["next"]
            await a.run_due(first)
            await a.run_due(first + 86400)
            self.assertEqual(len(a.agent.jobs), 1)
            self.assertEqual(a.state["booked"][0]["next"], first + 2 * 86400)

        run(twice())

    def test_work_that_cannot_begin_yet_stays_due(self):
        a, _ = self.book(SERVER, plan("서버 상태 확인해 줘", days=["매일"], time="09:00"))
        a.agent.full = lambda: True
        first = a.state["booked"][0]["next"]
        self.due(a)
        self.assertEqual((a.agent.jobs, a.state["booked"][0]["next"]), ([], first))

    def test_what_was_missed_by_hours_is_not_done_late(self):
        a, session = self.book("내일 9시에 서버 상태 확인해 줘", plan("서버 상태 확인해 줘", date=None, time="09:00"))
        self.due(a, late=booked.LATE_S + 60)
        self.assertEqual((a.agent.jobs, a.state["booked"]), ([], []))
        self.assertIn("제때 하지 못했어요", session.reports[-1])

    def test_a_missed_run_of_what_repeats_is_told_too(self):
        for planned, words, late, then in ((plan("서버 상태 확인해 줘", days=["매일"], time="09:00"), SERVER, booked.LATE_S, "할게요"),
                                           (plan("약 먹기", remind=True, days=["매일"], time="09:00"), "매일 9시에 약 먹으라고 알려 줘", actions.JOB_NEWS_S, "알려 드릴게요")):
            a, session = self.book(words, planned)
            first = a.state["booked"][-1]["next"]
            a.state["booked"] = a.state["booked"][-1:]
            self.due(a, late=late + 60)
            self.assertEqual((a.agent.jobs, a.state["booked"][0]["next"]), ([], first + 86400), words)
            self.assertIn("제때 하지 못했어요. 다음은", session.reports[-1], words)
            self.assertTrue(session.reports[-1].endswith(f"{then}."), session.reports[-1])

    def test_he_sees_what_is_booked_and_cancels_it(self):
        a, session = self.book(SERVER, plan("서버 상태 확인해 줘", days=["매일"], time="09:00"))
        a.roles.plan = plan("약 먹기", remind=True, **{"in": 30})
        run(self.say(a, session, PILL))

        a.roles.plan = {"template": "later", "action": {"do": "list"}, "say": "두 개 있어요."}
        run(self.say(a, session, "예약해 둔 거 보여 줘"))
        self.assertIn('1. 매일 오전 9시에 "서버 상태 확인해 줘"', a.roles.minds[-1])
        self.assertEqual(session.reports[-1], "예약해 둔 일이 2개예요.")
        shown = a.stage.of("show")[-1][2]["data"]["booked"]
        self.assertEqual([row.split(": ", 1)[1] for row in shown], ["서버 상태 확인해 줘", "약 먹기"])

        a.roles.plan = {"template": "later", "action": {"do": "cancel", "number": 1}, "say": "취소했어요."}
        run(self.say(a, session, "서버 확인 예약 취소해 줘"))
        self.assertEqual([entry["what"] for entry in a.state["booked"]], ["약 먹기"])
        self.assertEqual(session.reports[-1], "네, 그 예약은 취소했어요.")

        a.roles.plan = {"template": "later", "action": {"do": "cancel", "number": "all"}, "say": "취소했어요."}
        run(self.say(a, session, "예약 전부 취소해 줘"))
        self.assertEqual(a.state["booked"], [])

    def test_the_time_of_a_booking_is_moved_and_its_order_stays(self):
        a, session = self.book(SERVER, plan("서버 상태 확인해 줘", days=["매일"], time="09:00"))
        a.roles.plan = {"template": "later", "action": {"do": "move", "number": 1, "when": {"days": ["매일"], "time": "10:00"}}, "say": "바꿨어요."}
        run(self.say(a, session, "서버 확인 예약 10시로 바꿔 줘"))
        self.assertEqual([(entry["order"], datetime.fromtimestamp(entry["next"]).hour) for entry in a.state["booked"]], [(SERVER, 10)])
        self.assertEqual(session.reports[-1], "네, 이제 매일 오전 10시에 해 두고 알려 드릴게요.")

    def test_a_reminder_of_what_he_has_not_said_is_put_to_him(self):
        a = self.make(plan("약 먹기", remind=True, **{"in": 30}), agent=FakeAgent())
        session = self.phone(a)

        async def flow():
            await self.say(a, session, "그거 나중에 알려 줘")
            self.assertEqual(a.state.get("booked", []), [])
            self.assertEqual(session.questions[-1][0], "30분 뒤에 '약 먹기' 이렇게 예약할까요?")
            await self.press(session, actions.YES["answer"])

        run(flow())
        self.assertEqual([(entry["what"], entry["remind"]) for entry in a.state["booked"]], [("약 먹기", True)])

    def test_a_reminder_in_his_own_words_is_booked_at_once(self):
        for booked_before, (words, order) in enumerate((("세 시에 회의 있다고 알려 줘", "회의 있음"), ("평일 저녁 6시마다 퇴근하라고 말해 줘", "퇴근하기"),
                                                        ("10분 뒤에 빨래 꺼내라고 알려 줘", "빨래 꺼내기"), ("두 시간마다 물 마시라고 해 줘", "물 마시기"))):
            a, session = self.book(words, plan(order, remind=True, **{"in": 30}))
            self.assertEqual(([entry["what"] for entry in a.state["booked"]][booked_before:], session.questions), ([order], []), words)

    def test_the_confirmation_names_the_first_time_of_an_interval(self):
        _, session = self.book("5분 뒤에 1시간마다 물 마시라고 알려 줘", plan("물 마시기", remind=True, **{"in": 5, "every": 60}))
        self.assertEqual(session.reports, ["네, 5분 뒤부터 1시간마다 알려 드릴게요."])

    def move(self, booked_as: dict, to: dict, words: str = SERVER):
        actions.STATE_FILE.unlink(missing_ok=True)  # nothing is booked yet
        a, session = self.book(words, plan("서버 상태 확인해 줘", **booked_as))
        self.assertEqual(len(a.state.get("booked", [])), 1, booked_as)
        a.roles.plan = {"template": "later", "action": {"do": "move", "number": 1, "when": to}, "say": "바꿨어요."}
        run(self.say(a, session, "서버 확인 예약 바꿔 줘"))
        return a, session

    def test_a_move_that_names_the_hour_only_keeps_the_days_and_the_repeating(self):
        daily, window = {"days": ["매일"], "time": "09:00"}, {"date": "2026-12-30", "time": "09:00", "until": "18:00", "every": 60}
        for old, new, said in ((daily, {"time": "10:00"}, "매일 오전 10시에"),
                               ({"date": "2026-12-30", "time": "09:00"}, {"time": "10:00"}, "12월 30일 오전 10시에"),
                               (window, {"every": 120}, "12월 30일 오전 9시부터 오후 6시까지 2시간마다"),
                               (window, {"time": "10:00", "until": None}, "12월 30일 오전 10시부터 오후 6시까지 1시간마다"),
                               ({"every": 30}, {"time": "16:00"}, "오늘 오후 4시부터 30분마다"),
                               ({"in": 60}, {"time": "16:00"}, "오늘 오후 4시에"),
                               (daily, {"date": "2026-12-28", "time": "10:00"}, "내일 오전 10시에")):
            _, session = self.move(old, new)
            self.assertEqual(session.reports[-1], f"네, 이제 {said} 해 두고 알려 드릴게요.", (old, new))

    def test_an_interval_that_is_moved_stays_without_end(self):
        a, session = self.move({"every": 30}, {"time": "16:00"})
        a.roles.plan["action"]["when"] = {"time": "17:00"}
        run(self.say(a, session, "서버 확인 예약 5시로 바꿔 줘"))
        self.assertEqual(booked.next_after(a.state["booked"][0]["spec"], at(2027, 1, 10, 17, 10)), at(2027, 1, 10, 17, 30))

    def test_a_yes_after_the_time_has_passed_does_the_work_at_once(self):
        for when, left in (({"date": None, "time": "15:00"}, []), ({"days": ["매일"], "time": "15:00"}, [at(2026, 12, 28, 15)])):
            actions.STATE_FILE.unlink(missing_ok=True)
            a = self.make(plan("배송 조회해 줘", **when), agent=FakeAgent("됐어요"))
            session = self.phone(a)

            async def flow():
                await self.say(a, session, "그거 3시에 해 줘")
                with mock.patch.object(actions, "datetime", SimpleNamespace(now=lambda: datetime(2026, 12, 27, 16))):
                    await self.press(session, actions.YES["answer"])
                    await a.run_due()
                    await asyncio.sleep(0.05)

            run(flow())
            self.assertEqual((a.agent.orders(), [entry["next"] for entry in a.state["booked"]]), (["배송 조회해 줘"], left), when)

    def test_what_he_says_not_to_do_is_not_booked(self):
        for words, remind in (("내일 9시에 서버 상태 확인해 주지 마", False), ("내일 9시에 약 먹으라고 알려 주지 마", True), ("내일 9시에 서버 상태 확인하지 말아 줘", False),
                              ("내일 9시에 서버 상태 확인해 줘, 취소", False), ("내일 9시에 약 먹으라고 알려 줘. 아니 됐어", True), ("내일 9시에 서버 상태 확인 안 해도 돼", False)):
            actions.STATE_FILE.unlink(missing_ok=True)
            a, session = self.book(words, plan("서버 상태 확인해 줘", remind=remind, date=None, time="09:00"))
            self.assertEqual((a.state.get("booked", []), session.questions, session.reports), ([], [], ["네, 예약하지 않을게요."]), words)

    def test_words_that_only_hold_a_no_are_booked(self):
        for words in ("내일 9시에 약 먹는 거 알려 줘, 잊지 마", "내일 9시에 회의 늦지 말라고 알려 줘", "내일 9시에 약 거르지 마라고 말해 줘", "내일 9시에 식당 예약 취소해 줘",
                      "9시에 하지 말고 10시에 알려 줘"):
            actions.STATE_FILE.unlink(missing_ok=True)
            a, session = self.book(words, plan("약 먹기", remind=True, date=None, time="09:00"))
            if session.question is None:
                self.assertEqual(len(a.state.get("booked", [])), 1, (words, session.reports))
            else:
                self.assertIn("이렇게 예약할까요?", session.questions[-1][0], words)

    def test_what_he_says_to_leave_alone_stays(self):
        a, session = self.book(SERVER, plan("서버 상태 확인해 줘", days=["매일"], time="09:00"))
        before = json.dumps(a.state["booked"])
        for words, action, said in (("서버 확인 예약 취소하지 마", {"do": "cancel", "number": 1}, "네, 예약은 그대로 둘게요."),
                                    ("예약 지우지 마", {"do": "cancel", "number": "all"}, "네, 예약은 그대로 둘게요."),
                                    ("서버 확인 예약 취소해 줘, 아니 그냥 둬", {"do": "cancel", "number": 1}, "네, 예약은 그대로 둘게요."),
                                    ("서버 확인 예약 10시로 바꾸지 마", {"do": "move", "number": 1, "when": {"time": "10:00"}}, "네, 예약은 그대로 둘게요.")):
            a.roles.plan = {"template": "later", "action": action, "say": "네."}
            run(self.say(a, session, words))
            self.assertEqual((json.dumps(a.state["booked"]), session.reports[-1]), (before, said), words)

    def test_to_stop_what_is_booked_is_still_to_cancel_it(self):
        for words in ("서버 상태 확인 이제 하지 마", "매일 서버 확인해 주지 마"):
            actions.STATE_FILE.unlink(missing_ok=True)
            a, session = self.book(SERVER, plan("서버 상태 확인해 줘", days=["매일"], time="09:00"))
            a.roles.plan = {"template": "later", "action": {"do": "cancel", "number": 1}, "say": "네."}
            run(self.say(a, session, words))
            self.assertEqual(a.state["booked"], [], words)

    def test_the_same_booking_said_again_is_booked_once(self):
        a, session = self.book(PILL, plan("약 먹기", remind=True, **{"in": 30}))
        a.state["booked"][0]["spec"]["once"] -= 40  # said again a while later: half an hour from then
        a.state["booked"][0]["next"] -= 40
        run(self.say(a, session, PILL))
        self.assertEqual((len(a.state["booked"]), session.reports[-1]), (1, "네, 30분 뒤에 알려 드릴게요."))
        a.roles.text = "약 드실 시간이에요."
        self.due(a)
        self.assertEqual(session.reports.count("약 드실 시간이에요."), 1)

        a, session = self.book(SERVER, plan("서버 상태 확인해 줘", days=["매일"], time="09:00"))
        a.state["booked"][0]["job"] = "j7"
        run(self.say(a, session, SERVER))
        self.assertEqual([entry.get("job") for entry in a.state["booked"]], ["j7"], "the run that is under way is still known")

    def test_another_time_or_another_thing_is_another_booking(self):
        a, session = self.book(PILL, plan("약 먹기", remind=True, **{"in": 30}))
        for words, planned in (("두 시간 뒤에 약 먹으라고 알려 줘", plan("약 먹기", remind=True, **{"in": 120})),
                               ("30분 뒤에 빨래 꺼내라고 알려 줘", plan("빨래 꺼내기", remind=True, **{"in": 30}))):
            a.roles.plan = planned
            run(self.say(a, session, words))
        self.assertEqual(len(a.state["booked"]), 3)

    def test_a_new_interval_or_end_keeps_the_time_it_began_at(self):
        booked_as = {"in": 5, "every": 60, "until": "18:00"}  # at 14:00: from 14:05
        for new, said in (({"every": 30}, "오늘 오후 2시 5분부터 오후 6시까지 30분마다"), ({"until": "20:00"}, "오늘 오후 2시 5분부터 오후 8시까지 1시간마다")):
            a, session = self.move(booked_as, new)
            self.assertEqual(session.reports[-1], f"네, 이제 {said} 해 두고 알려 드릴게요.", new)
            self.assertEqual(datetime.fromtimestamp(a.state["booked"][0]["next"]), datetime(2026, 12, 27, 14, 5), new)

    def test_an_interval_that_gets_an_end_or_a_new_step_keeps_its_first_time(self):
        for old, new, said, first in (({"in": 5, "every": 60}, {"every": 30}, "5분 뒤부터 30분마다", datetime(2026, 12, 27, 14, 5)),
                                      ({"in": 5, "every": 60}, {"until": "18:00"}, "오늘 오후 2시 5분부터 오후 6시까지 1시간마다", datetime(2026, 12, 27, 14, 5))):
            a, session = self.move(old, new)
            self.assertEqual(session.reports[-1], f"네, 이제 {said} 해 두고 알려 드릴게요.", (old, new))
            self.assertEqual(datetime.fromtimestamp(a.state["booked"][0]["next"]), first, (old, new))

    def test_a_time_he_has_not_given_books_nothing(self):
        a, session = self.book("서버 상태 확인하는 거 예약해 줘", plan("서버 상태 확인해 줘", days=["매일"]))
        self.assertEqual(a.state.get("booked", []), [])
        self.assertIn("몇 시", a.roles.minds[-1])

    def test_work_too_close_together_is_not_booked(self):
        a, _ = self.book("1분마다 서버 상태 확인해 줘", plan("서버 상태 확인해 줘", every=1))
        self.assertEqual(a.state.get("booked", []), [])

    def test_words_she_cannot_vouch_for_book_nothing(self):
        a = self.make(plan("서버 상태 확인해 줘", days=["매일"], time="09:00"), agent=FakeAgent())
        session = self.phone(a, doubtful=(SERVER,))
        run(self.say(a, session, SERVER))
        self.assertEqual(a.state.get("booked", []), [])

    def test_words_the_mind_has_made_up_are_put_to_him_before_they_are_booked(self):
        a = self.make(plan("배송 조회해 줘", days=["매일"], time="09:00"), agent=FakeAgent())
        session = self.phone(a)

        async def flow():
            await self.say(a, session, "매일 아침 9시에 그거 해 줘")
            self.assertEqual(a.state.get("booked", []), [])
            self.assertEqual(session.questions[-1][0], "매일 오전 9시에 '배송 조회해 줘' 이렇게 예약할까요?")
            await self.press(session, actions.YES["answer"])

        run(flow())
        self.assertEqual([entry["order"] for entry in a.state["booked"]], ["배송 조회해 줘"])

    def test_an_order_for_a_tab_needs_his_button_and_carries_it_to_the_run(self):
        words = "내일 5시에 배포 탭에 배포 시작하라고 전해 줘"
        a = self.make(plan("배포 탭에 배포 시작하라고 전해 줘", date=None, time="17:00"), agent=FakeAgent("전했어요"))
        session = self.phone(a)

        async def flow():
            await self.say(a, session, words)
            self.assertEqual(a.state.get("booked", []), [])
            await self.press(session, actions.YES["answer"])

        run(flow())
        self.due(a)
        job = a.agent.jobs[0]
        self.assertEqual((job.order, job.tabs, job.agreed), ("배포 탭에 배포 시작하라고 전해 줘", True, True))

    def test_a_tab_order_about_his_mail_has_his_button_like_any_other(self):
        actions.means.PATH.unlink(missing_ok=True)
        self.addCleanup(actions.means.PATH.unlink, missing_ok=True)
        order = "배포 탭에 새 메일 요약하라고 전해 줘"
        a = self.make(plan(order, date=None, time="17:00"), agent=FakeAgent("전했어요"))
        session = self.phone(a)

        async def flow():
            await self.say(a, session, "내일 5시에 " + order)
            self.assertEqual(session.questions[-1][0].split("에 '", 1)[1], order + "' 이렇게 예약할까요?")
            await self.press(session, actions.YES["answer"])

        run(flow())
        self.assertEqual([(entry["tab"], entry["agreed"]) for entry in a.state["booked"]], [(True, True)])
        self.due(a)
        job = a.agent.jobs[0]
        self.assertEqual((job.tabs, job.agreed, job.private), (True, True, False), "the tab reads it, as when the order goes out at once")

    def test_reading_his_mail_later_needs_his_leave_now(self):
        means_file = actions.means.PATH
        means_file.unlink(missing_ok=True)
        self.addCleanup(means_file.unlink, missing_ok=True)
        words = "매일 아침 9시에 새 메일 요약해 줘"
        a = self.make(plan("새 메일 요약해 줘", days=["매일"], time="09:00"), agent=FakeAgent("메일 두 통"))
        session = self.phone(a)

        async def flow():
            await self.say(a, session, words)
            self.assertEqual(a.state.get("booked", []), [])
            await self.press(session, actions.ALLOW["answer"])

        run(flow())
        self.assertEqual(len(a.state["booked"]), 1)
        self.due(a)
        self.assertTrue(a.agent.jobs[0].private)

        actions.means.allow("mail", False)  # he takes it back: the next one reads nothing
        a.agent.jobs[0].state = "done"
        self.due(a)
        self.assertEqual(len(a.agent.jobs), 1)
        self.assertIn("허용", session.reports[-1])

    def test_the_quick_answer_may_book_without_a_second_look(self):
        a, _ = self.book(SERVER, plan("서버 상태 확인해 줘", days=["매일"], time="09:00"))
        self.assertEqual(a.roles.thought, [False])


if __name__ == "__main__":
    unittest.main()
