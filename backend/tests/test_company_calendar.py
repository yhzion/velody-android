"""His company calendar (``company_calendar.py``): what is read of it, and that it is drawn while mail and every other calendar stay shut in.
Every entry here is made up. No calendar, no agent and no model is asked."""

import asyncio
import logging
import os
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.error
from datetime import date, datetime
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import answer
import company_calendar as cc
import means
import memory
from test_actions import ActionsCase, FakeAgent, FakeMemory, FakeRoles, fact, run

ADDRESS = "https://outlook.office365.com/owa/calendar/made-up/s3cr3t-part/calendar.ics"
DAY = date(2027, 1, 13)  # a Wednesday
NOW = datetime(2027, 1, 13, 11, 30)
ZONES = """BEGIN:VTIMEZONE
TZID:Korea Standard Time
BEGIN:STANDARD
DTSTART:16010101T000000
TZOFFSETFROM:+0900
TZOFFSETTO:+0900
END:STANDARD
END:VTIMEZONE
BEGIN:VTIMEZONE
TZID:Pacific Standard Time
BEGIN:STANDARD
DTSTART:16010101T020000
TZOFFSETFROM:-0700
TZOFFSETTO:-0800
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=1SU;BYMONTH=11
END:STANDARD
BEGIN:DAYLIGHT
DTSTART:16010101T020000
TZOFFSETFROM:-0800
TZOFFSETTO:-0700
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=2SU;BYMONTH=3
END:DAYLIGHT
END:VTIMEZONE
"""


def event(title, start, end="", *more, uid="", zone="Korea Standard Time"):
    def at(name, value):
        return f"{name};VALUE=DATE:{value}" if len(value) == 8 else f"{name}:{value}" if value.endswith("Z") else f"{name};TZID={zone}:{value}"

    return "\n".join(["BEGIN:VEVENT", f"UID:{uid or title}", f"SUMMARY:{title}", at("DTSTART", start), *([at("DTEND", end)] if end else []), *more, "END:VEVENT", ""])


def calendar(*events):
    """As Outlook on the web publishes it."""
    return ("BEGIN:VCALENDAR\nMETHOD:PUBLISH\nPRODID:Microsoft Exchange Server 2010\nVERSION:2.0\nX-WR-CALNAME:일정\n" + ZONES + "".join(events) + "END:VCALENDAR\n").replace("\n", "\r\n")


def told(*events, days=(DAY,), now=NOW):
    return cc.look(calendar(*events), list(days), now)["days"]


def titles(*events, day=DAY):
    return [entry["title"] for entry in told(*events, days=[day])[0]["events"]]


class ReadingTest(unittest.TestCase):
    def test_a_day_is_told_in_its_order_with_times_for_the_ear_and_for_the_eye(self):
        (day,) = told(event("점심 약속", "20270113T120000", "20270113T130000"), event("제품 시연", "20270113T101500", "20270113T110000", "LOCATION:3층 회의실"),
                      event("내일 회의", "20270114T100000", "20270114T110000"))
        self.assertEqual((day["day"], day["date"], day["weekday"]), ("오늘", "2027-01-13", "수요일"))
        self.assertEqual(day["events"], [{"title": "제품 시연", "place": "3층 회의실", "time": "오전 10시 15분부터 오전 11시까지", "clock": "10:15–11:00", "state": "지났다"},
                                         {"title": "점심 약속", "time": "오후 12시부터 오후 1시까지", "clock": "12:00–13:00", "state": "아직 안 했다"}])

    def test_every_way_to_write_a_time_comes_out_as_the_time_here(self):
        for start, end, zone, clock in (("20270113T000000Z", "20270113T010000Z", "", "09:00–10:00"), ("20270112T170000", "20270112T180000", "Pacific Standard Time", "10:00–11:00"),
                                        ("20270113T140000", "20270113T150000", "Asia/Seoul", "14:00–15:00"), ("20270113T140000", "", "Korea Standard Time", "14:00")):
            self.assertEqual(told(event("회의", start, end, zone=zone))[0]["events"][0]["clock"], clock, zone)
        self.assertEqual(told(event("회의", "20270113T140000", "", "DURATION:PT1H30M"))[0]["events"][0]["clock"], "14:00–15:30")

    def test_folded_and_escaped_lines_are_read_whole(self):
        self.assertEqual(titles(event("분기 리뷰\\, 데이터\\; 품\n 질", "20270113T140000", "20270113T150000")), ["분기 리뷰, 데이터; 품질"])

    def test_what_lasts_all_day_or_over_midnight_stands_on_each_of_its_days(self):
        fair = event("전시회", "20270112", "20270114")
        night = event("점검", "20270112T230000", "20270113T020000")
        self.assertEqual([titles(fair, night, day=date(2027, 1, n)) for n in (11, 12, 13, 14)], [[], ["전시회", "점검"], ["전시회", "점검"], []])
        whole, late = told(fair, night)[0]["events"]
        self.assertEqual((whole["time"], whole["clock"], late["clock"]), ("하루 종일", "하루 종일", "00:00–02:00"))

    def test_a_repeated_entry_stands_where_it_was_not_moved_or_called_off(self):
        weekly = event("주간 회의", "20270106T100000", "20270106T110000", "RRULE:FREQ=WEEKLY;UNTIL=20270203T010000Z;BYDAY=WE", "EXDATE;TZID=Korea Standard Time:20270120T100000", uid="w")
        moved = event("주간 회의(변경)", "20270128T160000", "20270128T170000", "RECURRENCE-ID;TZID=Korea Standard Time:20270127T100000", uid="w")
        found = [titles(weekly, moved, day=date(2027, month, n)) for month, n in ((1, 5), (1, 6), (1, 13), (1, 20), (1, 27), (1, 28), (2, 3), (2, 10))]
        self.assertEqual(found, [[], ["주간 회의"], ["주간 회의"], [], [], ["주간 회의(변경)"], ["주간 회의"], []])

    def test_a_repeated_entry_of_a_whole_day_or_a_count(self):
        birthday = event("창립일", "20200113", "20200114", "RRULE:FREQ=YEARLY;BYMONTH=1;BYMONTHDAY=13")
        twice = event("교육", "20270112T090000", "20270112T100000", "RRULE:FREQ=DAILY;COUNT=2")
        self.assertEqual([titles(birthday, twice, day=date(2027, 1, n)) for n in (12, 13, 14)], [["교육"], ["창립일", "교육"], []])

    def test_what_is_called_off_is_left_out_and_of_a_private_one_only_its_time_is_told(self):
        off = [event("취소 1", "20270113T140000", "20270113T150000", "STATUS:CANCELLED"), event("Canceled: 취소 2", "20270113T140000", "20270113T150000"),
               event("취소됨: 취소 3", "20270113T140000", "20270113T150000")]
        shut = event("병원", "20270113T160000", "20270113T170000", "CLASS:PRIVATE", "LOCATION:서울")
        (only,) = told(*off, shut)[0]["events"]
        self.assertEqual((only["title"], only["clock"], "place" in only), ("비공개 일정", "16:00–17:00", False))

    def test_only_title_place_and_time_are_taken(self):
        """What others write into an invitation: numbers to dial, codes, orders."""
        text = str(told(event("고객 미팅 https://teams.example/j/1?pwd=abc", "20270113T140000", "20270113T150000", "DESCRIPTION:회의 ID 123 암호 zz9", "ORGANIZER;CN=김:mailto:kim@example.com",
                              "ATTENDEE:mailto:lee@example.com", "LOCATION:Microsoft Teams 모임\\; https://teams.example/l/2", "URL:https://x.example")))
        self.assertIn("Microsoft Teams 모임", text)
        for hidden in ("http", "zz9", "123", "@", "pwd"):
            self.assertNotIn(hidden, text)
        self.assertLessEqual(len(titles(event("가" * 500, "20270113T140000", "20270113T150000"))[0]), 80)

    def test_an_entry_nobody_can_read_does_not_hide_the_others(self):
        self.assertEqual(titles(event("엉터리", "2027년"), event("반복 엉터리", "20270106T100000", "20270106T110000", "RRULE:FREQ=SOMETIMES"), event("회의", "20270113T140000", "20270113T150000")), ["회의"])

    def test_the_days_he_means(self):
        for when, days in (("오늘", [13]), ("", [13]), (None, [13]), ("내일", [14]), ("금요일", [15]), ("주말", [16, 17]), ("이번 주", [13, 14, 15, 16, 17]), ("다음 주", [18, 19, 20, 21, 22, 23, 24]),
                           ("2027-01-20", [20]), ("2027-99-99", [13])):
            self.assertEqual([day.day for day in cc.days_of(when, DAY)], days, when)

    def test_a_large_calendar_is_read_in_a_moment(self):
        many = [event(f"회의 {n}", f"2026{n % 12 + 1:02d}{n % 28 + 1:02d}T{n % 9 + 9:02d}0000", f"2026{n % 12 + 1:02d}{n % 28 + 1:02d}T{n % 9 + 10:02d}0000") for n in range(3000)]
        many += [event(f"매일 {n}", "20150105T090000", "20150105T093000", "RRULE:FREQ=DAILY") for n in range(20)]
        text, started = calendar(*many), time.monotonic()
        cc.look(text, [DAY], NOW)
        self.assertLess(time.monotonic() - started, 1.5)


class AddressCase(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        patch = mock.patch.object(cc, "ADDRESS", Path(folder.name) / "outlook-ics-url")
        patch.start()
        self.addCleanup(patch.stop)

    def place(self, text=ADDRESS, mode=0o600):
        cc.ADDRESS.write_text(text)
        cc.ADDRESS.chmod(mode)


class AddressTest(AddressCase):
    def test_it_is_looked_for_where_he_was_told_to_put_it(self):
        bare = {name: value for name, value in os.environ.items() if name != "VELODY_CALENDAR_FILE"} | {"HOME": "/home/made-up"}
        place = subprocess.run([sys.executable, "-c", "import company_calendar; print(company_calendar.ADDRESS)"], cwd=Path(cc.__file__).parent,
                               env=bare, capture_output=True, text=True, check=True).stdout.strip()
        self.assertEqual(place, "/home/made-up/.config/velody/outlook-ics-url")

    def test_without_the_file_there_is_no_calendar(self):
        self.assertFalse(cc.there())
        self.place()
        self.assertTrue(cc.there())

    def test_an_address_others_can_read_or_that_goes_out_in_the_open_is_not_used(self):
        for text, mode, why in ((ADDRESS, 0o644, "600"), (ADDRESS, 0o640, "600"), (ADDRESS.replace("https", "http"), 0o600, "주소"), ("file:///etc/passwd", 0o600, "주소"), ("", 0o600, "주소")):
            self.place(text, mode)
            got = mock.Mock(return_value=calendar())
            with self.assertRaises(cc.Unread) as caught:
                cc.Diary(got).look("오늘")
            self.assertIn(why, str(caught.exception))
            got.assert_not_called()

    def test_the_way_outlook_offers_it_to_programs_is_understood(self):
        self.place(f"\n {ADDRESS.replace('https', 'webcal')} \n")
        got = mock.Mock(return_value=calendar())
        cc.Diary(got).look("오늘")
        got.assert_called_once_with(ADDRESS)

    def test_the_address_is_in_no_error_and_in_no_log(self):
        self.place()
        for trouble in (urllib.error.HTTPError(ADDRESS, 404, "Not Found", {}, None), ValueError(f"unknown url type: {ADDRESS}"), TimeoutError(), OSError(ADDRESS)):
            with self.assertLogs("velody", logging.DEBUG) as logs:
                try:
                    cc.Diary(mock.Mock(side_effect=trouble)).look("오늘")
                except cc.Unread:
                    logging.getLogger("velody").exception("failed")
            self.assertNotIn("s3cr3t", str(logs.output))
            self.assertNotIn("outlook.office365", str(logs.output))

    def test_a_page_that_is_no_calendar_is_not_an_empty_day(self):
        self.place()
        for page in ("<html>Sign in</html>", ""):
            with self.assertRaises(cc.Unread):
                cc.Diary(mock.Mock(return_value=page)).look("오늘")

    def test_it_is_fetched_again_after_a_while_and_an_old_copy_helps_when_the_line_is_down(self):
        self.place()
        got, clock = mock.Mock(return_value=calendar()), mock.Mock(return_value=1000.0)
        diary = cc.Diary(got, clock)
        diary.look("오늘")
        clock.return_value += cc.FRESH_S - 1
        diary.look("내일")
        self.assertEqual(got.call_count, 1)
        clock.return_value += 2
        got.side_effect = OSError("down")
        with self.assertLogs("velody.calendar", "WARNING"):
            self.assertEqual(diary.look("오늘")["days"][0]["events"], [])
        self.assertEqual(got.call_count, 2)
        clock.return_value += cc.KEPT_S
        with self.assertRaises(cc.Unread):
            diary.look("오늘")

    def test_another_address_is_another_calendar(self):
        self.place()
        got = mock.Mock(return_value=calendar())
        diary = cc.Diary(got)
        diary.look("오늘")
        self.place(ADDRESS + "?2")
        diary.look("오늘")
        self.assertEqual(got.call_count, 2)

    def test_who_has_just_put_it_there_hears_whether_it_works_and_nothing_of_what_stands_in_it(self):
        self.assertIn("파일이 없습니다", cc.checked(cc.Diary(mock.Mock()))[1])
        self.place()
        today = datetime.now(cc.HERE).strftime("%Y%m%d")
        good, words = cc.checked(cc.Diary(mock.Mock(return_value=calendar(event("비밀 회의", f"{today}T090000", f"{today}T100000")))))
        self.assertEqual((good, "오늘 일정 1개" in words, "비밀" in words), (True, True, False))
        with self.assertLogs("velody.calendar", "WARNING"):
            good, words = cc.checked(cc.Diary(mock.Mock(side_effect=OSError(ADDRESS))))
        self.assertEqual((good, "닿지 못했다" in words, "s3cr3t" in words), (False, True, False))

    def test_two_who_ask_at_once_fetch_it_once(self):
        self.place()
        got = mock.Mock(side_effect=lambda _: time.sleep(0.1) or calendar())
        diary = cc.Diary(got)
        both = [threading.Thread(target=diary.look, args=("오늘",)) for _ in range(2)]
        for thread in both:
            thread.start()
        for thread in both:
            thread.join()
        self.assertEqual(got.call_count, 1)


class FetchTest(unittest.TestCase):
    """The real way to it, to a server on this machine."""

    def serve(self, *answers):
        left, seen = list(answers), []

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                seen.append((self.command, self.path, dict(self.headers)))
                code, headers, body = left.pop(0)
                self.send_response(code)
                for name, value in headers.items():
                    self.send_header(name, value)
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_):
                pass

        server = HTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return f"http://127.0.0.1:{server.server_port}/calendar.ics", seen

    def test_it_only_reads_and_says_nothing_about_him(self):
        url, seen = self.serve((200, {}, calendar(event("회의", "20270113T140000", "20270113T150000")).encode()))
        self.assertIn("회의", cc.fetch(url))
        ((command, _, headers),) = seen
        self.assertEqual(command, "GET")
        self.assertEqual({name.lower() for name in headers} - {"host", "user-agent", "accept-encoding", "connection"}, set())

    def test_it_is_not_led_away_to_an_open_line(self):
        url, seen = self.serve((302, {"Location": "http://example.com/calendar.ics"}, b""))
        with self.assertRaises(Exception):  # noqa: B017  in what way it refuses is all the same
            cc.fetch(url)
        self.assertEqual(len(seen), 1)


EVENT = "하늘전자 비밀 협상"


class Diary:
    """The calendar as the actions see it, with one entry."""

    def __init__(self, events=None, trouble=None):
        self.events = [{"title": EVENT, "time": "오후 2시부터 오후 3시까지", "clock": "14:00–15:00"}] if events is None else events
        self.trouble, self.asked, self.warmed = trouble, [], 0

    def there(self):
        return True

    def warm(self):
        self.warmed += 1

    def look(self, when):
        self.asked.append(when)
        if self.trouble:
            raise cc.Unread(self.trouble)
        return {"days": [{"day": "오늘", "date": "2027-01-13", "weekday": "수요일", "events": self.events}]}


class Told(FakeRoles):
    """The mind, played; it keeps what it was told to be."""

    def stream_role(self, role, messages, *args, **kw):
        self.system = messages[0]["content"]
        yield from super().stream_role(role, messages, *args, **kw)


PLAN = {"template": "schedule", "facts": [fact("calendar", when="오늘")], "wait": "일정 볼게요.", "say": f"오늘은 두 시에 {EVENT} 하나 있어요."}
WORDS = "오늘 내 일정 알려 줘"


class ScheduleTest(ActionsCase):
    def setUp(self):
        super().setUp()
        self.addCleanup(means.PATH.unlink, missing_ok=True)

    def asked(self, plan=PLAN, words=WORDS, diary=None, **parts):
        a = self.make(plan, roles=Told(**plan), diary=diary or Diary(), agent=parts.pop("agent", FakeAgent()), memory=parts.pop("memory", FakeMemory()), **parts)
        session = self.phone(a)
        run(self.say(a, session, words))
        return a, session

    def test_his_day_is_told_and_drawn_without_the_agent_and_without_a_question(self):
        a, session = self.asked()
        self.assertEqual((session.reports, a.agent.jobs, session.questions), ([PLAN["say"]], [], []))
        ((_, ask, what),) = a.stage.of("show")
        self.assertEqual((ask, what["data"]["schedule"]["days"][0]["events"][0]["title"]), (WORDS, EVENT))
        self.assertTrue(what["private"], "the stage draws it, and looks nothing up from it, nor keeps it")
        self.assertIn(EVENT, a.roles.minds[1])

    def test_what_stands_in_it_is_neither_kept_nor_looked_up(self):
        with tempfile.TemporaryDirectory() as folder:
            store = memory.Memory(Path(folder) / "m.db")
            a, session = self.asked(memory=store)
            store.record("assistant", PLAN["say"], "s")
            self.assertEqual(store.recent_transcript(), "")
        self.assertEqual((a.confides(session), a.confides_mail(session)), (True, False))
        self.assertNotIn("하늘전자", str(session.context))

    def test_what_he_asks_next_is_still_looked_up_and_drawn_in_his_own_words(self):
        """The mind has the entry before its eyes and writes it into its search."""
        a, session = self.asked()
        a.roles.plan = {"template": "research", "ask": f"{EVENT} 인사이트", "facts": [fact("look_up", question=f"{EVENT} 2027년 전망")], "say": "자동화가 중요해요.", "screen": {"ask": EVENT, "data": {"key": "자동화"}}}
        a.stage.found, before = {"web": "자료"}, len(a.stage.sent)
        words = "2027년 데이터메이커에 필요한 인사이트를 알려 줘"
        run(self.say(a, session, words))
        sent = a.stage.sent[before:]
        self.assertEqual([(item[2], item[3]["look_up"]) for item in sent if item[0] == "show"], [(words, True)])
        self.assertNotIn("하늘전자", str(sent))
        self.assertEqual(session.reports[-1], "자동화가 중요해요.")
        self.assertIn({"key": "자동화"}, [item[2] for item in sent if item[0] == "facts"], "the answer adds to the screen")

    def test_and_a_song_is_found_and_played(self):
        a, session = self.asked()
        a.roles.plan = {"template": "music", "ask": f"{EVENT} 노래", "facts": [fact("songs", query=f"{EVENT} 노래")], "action": {"do": "play", "songs": [1]}, "say": "스노우맨 틀게요."}
        a.roles.songs, a.roles.named = [{"title": "Snowman", "artist": "Sia"}], True

        async def flow():
            await self.say(a, session, "시아의 스노우맨 틀어 줘")
            await asyncio.sleep(0.2)

        run(flow())
        self.assertEqual([m["track"]["id"] for m in session.of("music") if m["action"] == "play"], ["snow1aaa"])
        self.assertNotIn("하늘전자", str(a.roles.prompts))

    def test_a_job_with_the_web_does_not_get_it(self):
        a, session = self.asked()
        a.roles.plan = {"template": "agent", "action": {"order": "경쟁사 다섯 곳을 비교해서 표로 정리해 줘"}, "say": "네, 알아볼게요."}
        run(self.say(a, session, "경쟁사 다섯 곳을 비교해서 표로 정리해 줘"))
        self.assertEqual(len(a.agent.prompts), 1)
        self.assertNotIn("하늘전자", a.agent.prompts[0])

    def test_right_after_his_mail_only_what_the_calendar_itself_says_is_drawn(self):
        """The mind has his mail before its eyes, and writes it on the screen beside the day."""
        a = self.make({**PLAN, "ask": "카드 대금 일정", "screen": {"ask": "카드 대금", "data": {"mail": "카드 대금 안내"}}}, diary=Diary(), agent=FakeAgent())
        session = self.phone(a)
        session.context["private_until"] = time.time() + 60
        run(self.say(a, session, WORDS))
        self.assertIn(EVENT, str(a.stage.sent))
        self.assertNotIn("카드 대금", str(a.stage.sent))
        self.assertTrue(a.confides_mail(session), "the wall around his mail stands")

    def test_every_other_calendar_is_asked_for_and_shut_in_as_before(self):
        order = {"template": "agent", "action": {"order": "구글 캘린더 일정 알려 줘"}, "say": "네, 볼게요."}
        a, session = self.asked(order, "구글 캘린더 일정 알려 줘")
        self.assertEqual((session.questions[0][0], a.agent.prompts, a.diary.asked), (means.switched("calendar").allows, [], []))
        means.allow("calendar", True)

        async def flow():
            await self.say(a, session, "구글 캘린더 일정 알려 줘")
            await asyncio.sleep(0.1)

        a = self.make(order, diary=Diary(), agent=FakeAgent(PRIVATE), memory=None)
        a.roles.text = PRIVATE
        session = self.phone(a)
        run(flow())
        self.assertTrue(a.agent.jobs[0].private)
        self.assertTrue(a.confides_mail(session))
        self.assertNotIn("치과", str(a.stage.sent))

    def test_the_google_calendar_he_names_is_not_answered_from_this_one(self):
        a, session = self.asked(words="구글 캘린더 일정 알려 줘")
        self.assertEqual((a.diary.asked, a.confides(session)), ([], False))
        self.assertNotIn("schedule", str(a.stage.of("show")))
        self.assertIn("구글", a.roles.minds[1])

    def test_a_day_nobody_has_looked_up_is_not_told(self):
        """The mind answers at once, from nothing."""
        for words, when in (("내일 일정 뭐 있어?", "내일"), ("다음 주 일정 알려 줘", "다음 주"), ("금요일에 회의 있어?", "금요일"), (WORDS, "오늘"), ("다음 회의 어디서 해?", "오늘")):
            a, session = self.asked({"template": "schedule", "say": "일정이 하나도 없어요."}, words)
            self.assertEqual((a.diary.asked, len(session.reports)), ([when], 1), words)
            self.assertIn(EVENT, a.roles.minds[1])

    def test_he_can_tell_her_to_stop_reading_it_and_to_read_it_again(self):
        diary = Diary()
        for words, on, read in (("이제 일정 읽지 마", False, []), ("이제 일정 읽어도 돼", True, ["오늘"])):
            a = self.make({"template": "allow", "action": {"means": "calendar", "on": on}, "say": "네, 알겠어요."}, diary=diary, agent=FakeAgent())
            run(self.say(a, self.phone(a), words))
            a, _ = self.asked(diary=diary)
            self.assertEqual(diary.asked, read, words)

    def test_that_she_has_asked_about_the_other_calendar_does_not_shut_this_one(self):
        means.allow("calendar", False)  # as ``may_read`` leaves it when nobody has pressed yet
        a, _ = self.asked()
        self.assertEqual(a.diary.asked, ["오늘"])

    def test_when_it_cannot_be_read_she_says_so_and_draws_no_empty_day(self):
        a, session = self.asked(diary=Diary(trouble="회사 일정에 닿지 못했다"))
        self.assertIn("회사 일정에 닿지 못했다", a.roles.minds[1])
        self.assertNotIn("schedule", str(a.stage.of("show")))
        self.assertFalse(a.confides(session))

    def test_an_empty_day_is_told_and_leaves_nothing_to_guard(self):
        a, session = self.asked({**PLAN, "say": "오늘은 일정이 없어요."}, diary=Diary(events=[]))
        self.assertEqual((session.reports, a.confides(session)), (["오늘은 일정이 없어요."], False))
        self.assertTrue(a.stage.of("show"))

    def test_the_mind_hears_of_it_only_when_it_is_there(self):
        a, _ = self.asked()
        self.assertIn("- schedule:", a.roles.system)
        self.assertEqual(a.diary.warmed, 1, "it is fetched while the mind still reads his words")
        for diary in (None, mock.Mock(there=lambda: False)):
            a = self.make({"say": "네."}, roles=Told(say="네."), diary=diary)
            run(self.say(a, self.phone(a), "안녕"))
            self.assertEqual(a.roles.system, answer.SYSTEM)
            self.assertNotIn("schedule", answer.SYSTEM)

    def test_a_button_of_a_page_may_ask_for_it_since_it_only_shows_it_to_him(self):
        a = self.make(PLAN, diary=Diary(), agent=FakeAgent())
        session = self.phone(a)
        run(self.say(a, session, "내일 일정은?", touched=True))
        self.assertEqual(session.reports, [PLAN["say"]])


PRIVATE = "내일 세 시에 치과 예약이 있어요."


if __name__ == "__main__":
    unittest.main()
