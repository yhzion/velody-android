"""His company's mail and calendar through the connector of his Claude account (``company_read.py``), and what the conversation and the agent do with
them. Claude Code is played by a script: no account, no model and no quota is used, and every mail and entry here is made up."""

import asyncio
import json
import logging
import os
import re
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from datetime import datetime, timedelta
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import agent_acts
import agent_box
import agent_jobs
import calendars
import company
import company_calendar as cc
import company_read as cr
import google_read
import mails
import means
import memory
import microsoft
import private_read
from agent_reach import Refused
from test_actions import ActionsCase, FakeAgent, FakeRoles, fact, run
from test_agent_jobs import JobsCase

# What Claude Code does with the options it is given: the tools that are not denied, the one that is allowed, pages, and all that can go wrong.
CLAUDE = r'''#!@PYTHON@
import json, os, sys, time
from pathlib import Path
here = Path(__file__).parent
play, option = json.loads((here / "play.json").read_text()), dict(zip(sys.argv[1:], sys.argv[2:]))
note = lambda name, what: open(here / name, "a").write(json.dumps(what) + "\n")
say = lambda **event: print(json.dumps(event), flush=True)
prompt, mode = sys.stdin.read(), play.get("mode", "")
note("runs", {"argv": sys.argv[1:], "env": dict(os.environ), "prompt": prompt, "cwd": os.getcwd(), "files": os.listdir("."), "pid": os.getpid()})
Path(os.environ["XDG_CACHE_HOME"]).mkdir(parents=True)
(Path(os.environ["XDG_CACHE_HOME"]) / "log").write_text("a note about the run")
denied = option["--disallowedTools"].split(",")
servers = [] if mode == "signed_out" else [{"name": "claude.ai Microsoft 365", "status": "needs-auth" if mode == "gone" else "connected"}]
tools = [] if mode in ("signed_out", "gone") else [tool for tool in play["tools"] if tool not in denied and not any(tool.startswith(one + "__") for one in denied)]
say(type="system", subtype="init", tools=tools, mcp_servers=servers)
time.sleep(0.25)
if mode == "silent":
    time.sleep(60)
if mode in ("spent", "limit"):
    say(type="rate_limit_event", rate_limit_info={"status": "rejected", "resetsAt": play["until"]})
    say(type="assistant", error="rate_limit", message={"content": [{"type": "text", "text": "You've hit your limit"}]}) if mode == "spent" else None
    sys.exit(say(type="result", subtype="success", is_error=True))
if mode == "retells":
    say(type="assistant", message={"content": [{"type": "text", "text": json.dumps(play["calendar"][:1])}]})
    sys.exit(say(type="result", subtype="success"))
name = option["--allowedTools"]
def answer(given):
    if name.endswith("read_resource"):
        return [play["whole"].get(given["uri"], {"error": "no such thing"})]
    if not name.endswith(("calendar_search", "email_search")):
        return [play.get("made", "Done.")]
    found = play["calendar" if name.endswith("calendar_search") else "mails"][given["offset"]:given["offset"] + given["limit"]]
    return [*found, {"totalResultCount": play.get("total", len(play["calendar"]))}] if name.endswith("calendar_search") else [*found, "a remark"]
asked = [json.loads(line) for line in prompt.splitlines()[1:]]
for n, given in enumerate(asked):
    given = {**given, "limit": 10} if mode == "bends" else given
    say(type="assistant", message={"content": [{"type": "tool_use", "id": f"t{n}", "name": name, "input": given}]})
    note("calls", [name, given])
if mode == "spent-after":
    say(type="rate_limit_event", rate_limit_info={"status": "rejected", "resetsAt": play["until"]})
    sys.exit()
if mode == "signed_out-after":
    sys.exit(say(type="assistant", error="authentication_failed", message={"content": []}))
for n, given in reversed(list(enumerate(asked))):
    parts = [{"type": "text", "text": part if isinstance(part, str) else json.dumps(part)} for part in answer(given)]
    if play.get("empty"):
        parts = [{"type": "text", "text": f"({name} completed with no output)"}]
    say(type="user", message={"content": [{"type": "tool_result", "tool_use_id": f"t{n}", "is_error": mode == "fails", "content": "it said SECRET-TEXT" if mode == "fails" else parts}]})
time.sleep(1.5)
note("went_on", "the model has seen what was read")
'''
KNOWN = [prefix + name for prefix, names in cr.TOOLS.items() for name in names] + ["mcp__claude_ai_Notion__write"]
TODAY = datetime.now(cc.HERE).date()
EVENT, MAIL = "하늘전자 비밀 협상", "단가 인하 요청"


def entry(title, start, end, id=None, **more):
    def at(value):
        return {"dateTime": f"{value}:00.0000000", "timeZone": "Korea Standard Time", "ianaTimeZone": "Asia/Seoul"}

    id = id or title
    return {"uri": f"calendar:///events/{id}", "id": id, "subject": title, "start": at(start), "end": at(end), "location": "", "isAllDay": False, "isCancelled": False, "attendees": ["숨은 참석자"], "summary": "숨은 초대 글", "recurrence": None, **more}


def today(title, hour, **more):
    return entry(title, f"{TODAY}T{hour:02d}:00", f"{TODAY}T{hour:02d}:30", **more)


def letter(n, subject=MAIL, days=0, **more):
    at = datetime.now(cc.HERE) - timedelta(days=days, minutes=n)
    return {"uri": f"mail:///messages/AA{n}%3D", "id": f"AA{n}=", "subject": subject, "sender": "kim@partner.example", "senderName": "김 대리", "receivedDateTime": at.isoformat(), "summary": "첫 줄\n둘째 줄", "hasAttachments": False, "isRead": True, "isDraft": False, **more}


class Played(unittest.TestCase):
    """Claude Code as the script above, with what stands in the account."""

    def setUp(self):
        super().setUp()
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder, self.memory = Path(folder.name), Path(folder.name) / "memory"
        self.memory.mkdir()
        claude = self.folder / "claude"
        claude.write_text(CLAUDE.replace("@PYTHON@", sys.executable))
        claude.chmod(0o755)
        for patch in (mock.patch.object(cr, "CLAUDE", str(claude)), mock.patch.object(cr, "STATE", self.folder / "company.json"), mock.patch.object(microsoft, "FOLDER", self.folder), mock.patch.object(cr, "_private", {}), mock.patch.object(cr, "_denied", set(cr._denied)),
                      mock.patch.object(means, "PATH", self.folder / "means.json"), mock.patch.object(cc, "ADDRESS", self.folder / "outlook-ics-url"), mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": str(self.memory), "GATEWAY_KEY": "SECRET-KEY"})):
            patch.start()
            self.addCleanup(patch.stop)
        self.addCleanup(self.settled)
        self.play(calendar=[], mails=[], whole={}, tools=KNOWN)

    def play(self, **what):
        self.plays = {**getattr(self, "plays", {}), **what}
        self.plays["whole"] = {**{one["uri"]: {"id": one["id"], "sensitivity": "normal", "body": {"content": "숨은 초대 글"}} for one in self.plays["calendar"]}, **self.plays["whole"]}
        (self.folder / "play.json").write_text(json.dumps(self.plays))

    def noted(self, name):
        path = self.folder / name
        return [json.loads(row) for row in path.read_text().splitlines()] if path.exists() else []

    def settled(self):
        """Every run has ended and is cleared away."""
        until = time.monotonic() + 8
        while any(self.memory.iterdir()) and time.monotonic() < until:
            time.sleep(0.05)
        return list(self.memory.iterdir())

    def fails(self, call, *args):
        with self.assertLogs("velody.company", "WARNING") as logs, self.assertRaises(cr.Unread) as caught:
            call(*args)
        self.assertNotIn("SECRET", str(logs.output) + str(caught.exception))
        return caught.exception


FROM, TO = datetime.combine(TODAY, datetime.min.time()), datetime.combine(TODAY + timedelta(days=1), datetime.min.time())


class RunTest(Played):
    """One run: what it is allowed, what is believed of it, and what is left of it."""

    def test_it_has_the_one_tool_it_is_for_and_nothing_of_his(self):
        cr.ask(cr.OF_SERVER + cr.MAILS, [{"limit": 25, "offset": 0}])
        (ran,) = self.noted("runs")
        argv = ran["argv"]
        option = dict(zip(argv, argv[1:]))
        self.assertEqual((option["--allowedTools"], option["--tools"], option["--setting-sources"], option["--permission-mode"], option["--permission-prompts"], option["--max-turns"]),
                         (cr.OF_SERVER + cr.MAILS, "", "", "dontAsk", "none", "1"))
        self.assertTrue({"--no-session-persistence", "--disable-slash-commands", "--no-chrome"} <= set(argv))
        self.assertFalse([one for one in argv if "dangerously" in one or "bypass" in one])
        denied = set(option["--disallowedTools"].split(","))
        self.assertEqual({cr.OF_SERVER + name for name in (*cr.OTHERS, *cr.WRITING, cr.CALENDAR, cr.WHOLE)} - denied, set())
        self.assertTrue({cr.OF_GOOGLE[:-2], cr.OF_GMAIL[:-2]} <= denied, "nor anything of another connector")
        self.assertNotIn(cr.OF_SERVER + cr.MAILS, denied)
        self.assertNotIn("SECRET", str(ran["env"]))
        self.assertEqual(ran["files"], [])

    def test_every_tool_that_sends_or_changes_is_denied_by_name(self):
        for word in ("send", "delete", "trash", "create", "update", "modify", "respond", "forward", "reply", "upload", "move", "copy", "rename", "vacation"):
            self.assertTrue([name for name in (*cr.OTHERS, *cr.WRITING) if word in name], word)
        self.assertFalse(set(cr.READING) & {*cr.OTHERS, *cr.WRITING})
        self.assertEqual([name for name in cr.READING if re.search("send|delete|create|update|modify|respond|forward|reply|trash", name)], [])
        with self.assertRaises(ValueError):
            cr.ask(cr.OF_SERVER + "outlook_forward_mail", [{}])
        self.assertEqual(self.noted("runs"), [])

    def test_a_tool_nobody_knew_ends_the_run_before_anything_is_asked(self):
        self.play(tools=[*KNOWN, cr.OF_SERVER + "outlook_send_everything", "mcp__claude_ai_Bank__pay"], mails=[letter(1)])
        with self.assertLogs("velody.company", "WARNING"):
            self.assertEqual(len(cr.ask(cr.OF_SERVER + cr.MAILS, [{"limit": 25, "offset": 0}])[0]), 2)
        runs = self.noted("runs")
        self.assertEqual((len(runs), len(self.noted("calls"))), (2, 1))
        self.assertIn("outlook_send_everything", str(runs[1]["argv"]))
        self.play(tools=[*KNOWN, *(f"mcp__new__{n}" for n in range(3))])
        with mock.patch.object(cr, "_denied", _Forgets(cr._denied)):
            self.fails(cr.ask, cr.OF_SERVER + cr.MAILS, [{"limit": 25, "offset": 0}])
        self.assertEqual(len(self.noted("calls")), 1, "it is not asked while there is a tool that is not denied")

    def test_a_second_refusal_does_not_prove_the_first_call_never_ran(self):
        for last in (cr._More({"extra"}), cr.Unread(cr.GONE, undone=True)):
            with mock.patch.object(cr, "_once", side_effect=[cr._More({"extra"}), last]):
                self.assertFalse(self.fails(cr._run, cr.OF_SERVER + cr.MAILS, [{}]).undone)

    def test_what_the_tool_has_given_counts_and_never_what_the_model_tells(self):
        self.play(calendar=[today(EVENT, 14)], mode="retells")
        self.fails(cr.events, FROM, TO)

    def test_a_tool_that_was_called_with_something_else_is_not_believed(self):
        self.play(calendar=[today(EVENT, 14)], mode="bends")
        self.assertEqual(self.fails(cr.events, FROM, TO).state, "")

    def test_it_is_over_as_soon_as_the_tool_has_answered(self):
        self.play(mails=[letter(1)])
        started = time.monotonic()
        cr.ask(cr.OF_SERVER + cr.MAILS, [{"limit": 25, "offset": 0}])
        self.assertLess(time.monotonic() - started, 1.4)
        self.assertEqual(self.settled(), [])
        time.sleep(1.2)
        self.assertEqual(self.noted("went_on"), [])

    def test_nothing_of_it_stays_on_the_disk_or_in_a_log_or_on_a_command_line(self):
        self.play(mails=[letter(1)], whole={"mail:///messages/AA1%3D": {**letter(1), "sender": {}, "body": {"contentType": "text", "content": "본문 SECRET-TEXT"}}})
        with self.assertLogs("velody", logging.DEBUG) as logs:
            (found,) = cr.mails(private_read.search({"words": "하늘전자"}))["mails"]
            cr.mail(found["id"])
        self.settled()
        kept = "".join(path.read_text() for path in self.folder.rglob("*") if path.is_file() and path.name not in ("play.json", "runs", "calls", "claude"))
        for text in (kept, str(logs.output), str([ran["argv"] for ran in self.noted("runs")])):
            for word in (MAIL, "SECRET", "하늘전자", "partner", "AA1"):
                self.assertNotIn(word, text)
        self.assertIn("하늘전자", self.noted("runs")[0]["prompt"])
        for ran in self.noted("runs"):
            for place in (ran["cwd"], ran["env"]["XDG_CACHE_HOME"], ran["env"]["CLAUDE_CODE_TMPDIR"]):
                self.assertTrue(place.startswith(str(self.memory)) and not Path(place).exists(), place)

    def test_why_it_cannot_be_read_is_told_in_plain_words(self):
        until = (datetime.now(cr.HERE) + timedelta(days=2)).replace(hour=15, minute=0)
        for mode, state, says in (("signed_out", cr.SIGNED_OUT, "다시 로그인"), ("gone", cr.GONE, "다시 연결"), ("spent", cr.SPENT, f"{until.month}월 {until.day}일 오후 3시"), ("limit", cr.SPENT, "사용량"), ("fails", "", "읽지 못했다")):
            cr.STATE.unlink(missing_ok=True)
            self.play(calendar=[today(EVENT, 14)], mode=mode, until=int(until.timestamp()))
            trouble = self.fails(cr.events, FROM, TO)
            self.assertEqual((trouble.state, says in str(trouble)), (state, True), (mode, str(trouble)))
            self.assertEqual(cr.state()["state"], state)
        cr.STATE.unlink(missing_ok=True)
        self.play(mode="silent")
        with mock.patch.object(cr, "LIMIT_S", 1.0):
            self.assertIn("닿지 못했다", str(self.fails(cr.events, FROM, TO)))
        with mock.patch.object(cr, "CLAUDE", "/nowhere/claude"):
            cr.STATE.unlink()
            self.assertEqual(self.fails(cr.events, FROM, TO).state, cr.GONE)

    def test_after_a_failure_it_is_not_tried_at_every_word_of_his(self):
        self.play(mode="spent", until=int(time.time()) + 9000)
        self.fails(cr.events, FROM, TO)
        with self.assertRaises(cr.Unread):
            cr.events(FROM, TO)
        self.assertEqual(len(self.noted("runs")), 1)
        cr.STATE.write_text(json.dumps({**cr.state(), "at": time.time() - cr.RESTS_S[cr.SPENT] - 1}))
        self.play(mode="")
        self.assertEqual(cr.events(FROM, TO), [])
        self.assertEqual(cr.state()["state"], "on")

    def test_one_mail_that_cannot_be_read_does_not_shut_the_rest(self):
        cr.look(again=True)
        self.play(mode="fails")
        self.fails(cr.mail, "company:AA1%3D")
        self.assertEqual(cr.state()["state"], "on")

    def test_whether_it_is_there_is_seen_without_asking_anything(self):
        self.assertFalse(cr.there())
        for mode, state, there in (("", "on", True), ("signed_out", cr.SIGNED_OUT, True), ("gone", cr.GONE, False)):
            self.play(mode=mode)
            with quiet():
                cr.look(again=True)
            self.assertEqual((cr.state()["state"], cr.there()), (state, there))
        self.assertEqual(self.noted("calls"), [])


class _Forgets(set):
    """Denied tools that nothing can be added to."""

    def update(self, *_):
        pass


def quiet():
    return mock.patch.object(cr.log, "warning")


class CalendarTest(Played):
    def titles(self, when="오늘"):
        cr.look(again=True)
        return [event["title"] for day in cc.Diary().look(when)["days"] for event in day["events"]]

    def test_a_day_is_told_as_the_published_calendar_tells_it(self):
        self.play(calendar=[today("점심 약속", 12), today("제품 시연 https://teams.example/j?pwd=zz9", 10, location="3층 회의실; https://teams.example/l")])
        cr.look(again=True)
        (day,) = cc.Diary().look("오늘")["days"]
        self.assertEqual([{key: event.get(key) for key in ("title", "place", "clock", "time")} for event in day["events"]],
                         [{"title": "제품 시연", "place": "3층 회의실", "clock": "10:00–10:30", "time": "오전 10시부터 오전 10시 30분까지"}, {"title": "점심 약속", "place": None, "clock": "12:00–12:30", "time": "오후 12시부터 오후 12시 30분까지"}])
        self.assertNotIn("숨은", str(day))

    def test_of_a_private_one_only_its_time_is_told_and_what_is_called_off_is_left_out(self):
        self.play(calendar=[today("병원", 9, location="서울"), today("취소 1", 10, isCancelled=True), today("Canceled: 취소 2", 11), today("회의", 13)], whole={"calendar:///events/병원": {"sensitivity": "private"}})
        cr.look(again=True)
        (day,) = cc.Diary().look("오늘")["days"]
        self.assertEqual([(event["title"], event["clock"], "place" in event) for event in day["events"]], [("비공개 일정", "09:00–09:30", False), ("회의", "13:00–13:30", False)])

    def test_when_it_is_not_known_whether_one_is_private_nothing_is_told(self):
        self.play(calendar=[today("병원", 9)], whole={"calendar:///events/병원": {"subject": "병원"}})
        cr.look(again=True)
        with self.assertRaises(cc.Unread) as caught:
            cc.Diary().look("오늘")
        self.assertNotIn("병원", str(caught.exception))

    def test_all_pages_are_read_and_a_part_of_them_is_not_taken_for_all(self):
        many = [today(f"회의 {n}", 9 + n % 8, id=f"E{n}") for n in range(60)]
        self.play(calendar=many)
        self.assertEqual(len(self.titles()), 60)
        self.assertEqual([call[1]["offset"] for call in self.noted("calls") if call[0].endswith("calendar_search")], [0, 25, 50])
        for total in (61, 900):
            self.play(total=total)
            self.fails(cr.events, FROM, TO)

    def test_whole_days_and_long_ones_and_other_time_zones_stand_where_they_belong(self):
        ago, later = TODAY - timedelta(days=3), TODAY + timedelta(days=2)
        utc = entry("화상 회의", f"{TODAY}T01:00", f"{TODAY}T02:00")
        for key in ("start", "end"):
            utc[key].update(timeZone="UTC", ianaTimeZone="Etc/UTC")
        self.play(calendar=[entry("휴가", f"{ago}T00:00", f"{later}T00:00", isAllDay=True), utc, entry("어제 일", f"{TODAY - timedelta(days=1)}T09:00", f"{TODAY - timedelta(days=1)}T10:00")])
        cr.look(again=True)
        (day,) = cc.Diary().look("오늘")["days"]
        self.assertEqual([(event["title"], event["clock"]) for event in day["events"]], [("휴가", "하루 종일"), ("화상 회의", "10:00–11:00")])
        after = datetime.fromisoformat(self.noted("calls")[0][1]["afterDateTime"]).date()
        self.assertLessEqual(after, TODAY - timedelta(days=14), "what began before is found only when it is asked for")

    def test_no_entry_is_an_empty_day_and_a_failure_is_none(self):
        self.play(empty=True)  # as the connector answers a search that finds nothing
        self.assertEqual(self.titles(), [])
        self.play(empty=False)
        self.assertEqual(self.titles(), [])
        for mode in ("signed_out", "spent", "retells"):
            self.play(mode=mode, calendar=[today(EVENT, 14)], until=0)
            cr.STATE.write_text(json.dumps({"state": "on", "at": 0}))
            with self.assertRaises(cc.Unread, msg=mode):
                cc.Diary().look("오늘")

    def test_a_copy_answers_at_once_and_the_next_one_comes_behind(self):
        clock = mock.Mock(return_value=1000.0)
        diary = cc.Diary(clock=clock)
        self.play(calendar=[today("회의", 14)])
        cr.look(again=True)
        diary.warm()
        ran = len(self.noted("runs"))
        clock.return_value += cc.AGAIN_S - 1
        diary.warm()
        diary.look("내일")
        self.assertEqual(len(self.noted("runs")), ran, "nothing is spent while the copy is new")
        self.play(calendar=[today("새 회의", 15)])
        clock.return_value += 2
        started = time.monotonic()
        told = str(diary.look("오늘"))
        self.assertLess(time.monotonic() - started, 0.2)
        self.assertNotIn("새 회의", told)
        until = time.monotonic() + 8
        while "새 회의" not in told and time.monotonic() < until:
            time.sleep(0.1)
            told = str(diary.look("오늘"))
        self.assertIn("새 회의", told)
        clock.return_value += cc.USABLE_S + 1
        self.play(mode="signed_out")
        with self.assertRaises(cc.Unread):
            diary.look("오늘")

    def test_two_who_ask_at_once_read_it_once(self):
        cr.look(again=True)
        diary = cc.Diary()
        both = [threading.Thread(target=diary.look, args=("오늘",)) for _ in range(2)]
        for thread in both:
            thread.start()
        for thread in both:
            thread.join()
        self.assertEqual(len([call for call in self.noted("calls") if call[1]["offset"] == 0]), 1)

    def test_the_published_address_does_when_there_is_no_connector_or_it_fails(self):
        published = mock.Mock(return_value="BEGIN:VCALENDAR\nEND:VCALENDAR")
        cc.ADDRESS.write_text("https://outlook.example/calendar.ics")
        cc.ADDRESS.chmod(0o600)
        for mode, asked in (("gone", 1), ("signed_out", 1), ("", 0)):
            published.reset_mock()
            self.play(mode=mode)
            with quiet(), mock.patch.object(cc.log, "warning"):
                cr.look(again=True)
                cc.Diary(published).look("오늘")
            self.assertEqual(published.call_count, asked, mode)


class MailTest(Played):
    def setUp(self):
        super().setUp()
        cr.look(again=True)

    def read(self, tool, given, may=("company_mail",)):
        return private_read.read(tool, given, list(may))

    def asked(self, **given):
        """What the connector was asked with for this search."""
        before = len(self.noted("calls"))
        cr.mails(private_read.search(given))
        return [call[1] for call in self.noted("calls")[before:]]

    def test_the_fields_reach_both_accounts_with_the_same_meaning(self):
        (new,) = self.asked()
        self.assertEqual((new["order"], new["limit"], set(new)), ("newest", 25, {"order", "limit", "offset", "afterDateTime"}))
        self.assertAlmostEqual(datetime.fromisoformat(new["afterDateTime"]).timestamp(), time.time() - 86400, delta=60)
        (found,) = self.asked(words="단가 AND 인하", **{"from": "김 대리"}, after="2026-12-01", before="2026-12-10")
        self.assertEqual({key: found[key] for key in found if key not in ("limit", "offset")}, {"query": "단가 and 인하", "sender": "김 대리", "afterDateTime": "2026-12-01T00:00:00+09:00", "beforeDateTime": "2026-12-10T00:00:00+09:00"})
        self.assertEqual({key: value for key, value in self.asked(where="sent", words="견적")[0].items() if key != "limit"}, {"query": "견적", "folderName": "Sent Items", "offset": 0}, "beside a folder and words it takes no days")
        said = google_read.gmail(private_read.search({"words": "단가 인하", "from": "김 대리", "subject": "견적", "after": "2026-12-01", "unread": True, "attachments": True}))
        self.assertEqual(said, f"단가 인하 from:김 from:대리 subject:견적 after:{int(datetime(2026, 12, 1, tzinfo=cc.HERE).timestamp())} is:unread has:attachment in:inbox")

    def test_the_search_language_of_one_of_them_is_refused_and_not_ignored(self):
        for given in ({"words": "is:unread"}, {"words": "newer_than:1d in:inbox"}, {"from": "from:kim"}, {"subject": "received>=2026-12-01"}, {"where": "junk"}, {"after": "어제"}, {"days": "many"}):
            with self.assertRaises(Refused, msg=given):
                self.read("mail_search", given, ("mail", "company_mail"))
        self.assertEqual(self.noted("calls"), [])
        private_read.search({"words": "Re: 10:30 회의", "from": "kim@partner.example"})

    def test_what_the_connector_cannot_be_asked_is_looked_at_here(self):
        self.play(mails=[letter(1, isRead=False), letter(2), letter(3, isRead=False, isDraft=True), letter(4, days=9, isRead=False), letter(5, "다른 일", isRead=False)])
        found = cr.mails(private_read.search({"subject": "단가", "unread": True, "days": 2}))["mails"]
        self.assertEqual([mail["id"] for mail in found], ["company:AA1%3D"])

    def test_the_newest_come_first_and_that_there_are_more_is_told(self):
        self.play(mails=[letter(n) for n in reversed(range(30))])
        found = cr.mails(private_read.search({"max": 5}))
        self.assertEqual((found["more"], len(found["mails"])), (True, 5))
        self.assertEqual([mail["at"] for mail in found["mails"]], sorted((mail["at"] for mail in found["mails"]), reverse=True))

    def test_a_mail_is_text_of_a_bounded_length_and_names_of_what_is_attached(self):
        page = "<style>p{}</style><p>안녕하세요&nbsp;보스</p><script>SECRET</script><p>" + "가" * 50_000 + "</p>"
        self.play(whole={"mail:///messages/AA1%3D": {**letter(1), "sender": {"name": "김 대리", "address": "kim@partner.example"}, "toRecipients": [{"name": "보스", "address": "boss@company.example"}], "body": {"contentType": "html", "content": page},
                                                     "attachments": [{"name": "견적서.pdf", "uri": "attachment:///SECRET"}, {"name": "logo.png", "isInline": True}]}})
        told = json.loads(self.read("mail_read", {"id": "company:AA1%3D"}).split("\n", 1)[1])
        self.assertTrue(told["text"].startswith("안녕하세요 보스\n가"))
        self.assertLess(len(told["text"]), cr.BODY_CHARS + 10)
        self.assertEqual((told["from"], told["attachments"]), ("김 대리 <kim@partner.example>", ["견적서.pdf"]))
        self.assertNotIn("SECRET", str(told))

    def test_both_accounts_answer_under_their_names_and_an_id_leads_back_to_its_own(self):
        self.play(mails=[letter(1)], whole={"mail:///messages/AA1%3D": {**letter(1), "sender": {}, "body": {"content": "회사 본문"}}})
        google, google_mail = mock.Mock(return_value={"mails": [{"id": "18f"}], "more": False, "looked_in": "the inbox"}), mock.Mock(return_value={"id": "18f", "text": "구글 본문"})
        both = ("mail", "company_mail")
        with mock.patch.object(google_read, "mails", google), mock.patch.object(google_read, "mail", google_mail):
            told = self.read("mail_search", {}, both)
            self.assertLess(told.index("[보스의 구글 계정]\n"), told.index("18f"))
            self.assertLess(told.index("[회사 마이크로소프트 계정]\n"), told.index("company:AA1"))
            self.assertIn("회사 본문", self.read("mail_read", {"id": "company:AA1%3D"}, both))
            google_mail.assert_not_called()
            calls = len(self.noted("calls"))
            self.read("mail_read", {"id": "18f"}, both)
            google_mail.assert_called_once_with("18f")
            self.assertEqual(len(self.noted("calls")), calls)
            for id, may in (("company:AA1%3D", ("mail",)), ("18f", ("company_mail",)), ("company:../x?y", both)):
                with self.assertRaises(Refused, msg=id):
                    self.read("mail_read", {"id": id}, may)
            self.assertEqual(len(self.noted("calls")), calls, "nothing is asked for an id that is none")

    def test_one_account_that_fails_is_named_beside_what_the_other_has(self):
        self.play(mode="spent", until=int(time.time()) + 9000)
        with mock.patch.object(google_read, "mails", lambda *_: {"mails": [{"id": "18f", "subject": "구글 편지"}]}), quiet():
            told = self.read("mail_search", {}, ("mail", "company_mail"))
            self.assertIn("구글 편지", told)
            self.assertIn("[회사 마이크로소프트 계정] 읽지 못했다: Claude 사용량을 다 써서", told)
            with self.assertRaises(Refused):
                self.read("mail_search", {})

    def test_the_agent_sees_of_the_company_calendar_what_she_may_tell(self):
        self.play(calendar=[today("병원", 9, location="서울"), today("분기 회의", 10)], whole={"calendar:///events/병원": {"sensitivity": "private"}})
        told = self.read("calendar_events", {"from": "today", "to": "today"}, ("company",))
        self.assertIn("분기 회의", told)
        self.assertIn("비공개 일정", told)
        for hidden in ("병원", "서울", "숨은"):
            self.assertNotIn(hidden, told)
        self.assertNotIn("비공개", self.read("calendar_events", {"from": "today", "to": "today", "query": "병원"}, ("company",)))

    def test_a_job_has_the_tools_of_what_he_allows_and_no_others(self):
        for allowed, tools in ((["company_mail"], {"mail_search", "mail_read"}), (["company"], {"calendar_events"}), ([], set())):
            self.assertEqual(agent_box.reach({"private": True, "means": allowed}), tools | ({"propose"} if tools else set()))
            self.assertFalse(agent_box.reach({"private": False, "chore": False, "means": allowed}) & set(private_read.TOOLS))


class AllowedTest(Played, JobsCase):
    def test_the_mail_waits_for_his_yes_and_the_calendar_for_his_no(self):
        cr.look(again=True)
        for says, consents in ((None, ["company"]), (("mail", True), ["company_mail", "company"]), (("calendar", False), ["company_mail"]), (("mail", False), [])):
            if says:
                means.switch(*says)
            self.assertEqual(company.consents(), consents, says)
            made = [json.loads((agent_jobs.start("일", "부탁", private=private).folder / "spec.json").read_text())["means"] for private in (False, True)]
            self.assertEqual((made[0], [one for one in made[1] if one.startswith("company")]), ([], consents))


class ChangeTest(Played):
    """What he has pressed for: an entry put in or taken out, a mail sent or moved. Nothing but what was frozen reaches a connector."""

    def setUp(self):
        super().setUp()
        for patch in (mock.patch.object(calendars, "_marks", {}), mock.patch.object(mails, "_seen", {}), mock.patch.object(means, "_settings", lambda: {"company": True, "company_mail": True}),
                      mock.patch.object(cr, "GOOGLE_STATE", self.folder / "google.json"), mock.patch.object(cr, "GMAIL_STATE", self.folder / "gmail.json")):
            patch.start()
            self.addCleanup(patch.stop)
        cr.look(again=True)

    def frozen(self, kind, **given):
        folder = self.folder / "acts" / str(len(list((self.folder / "acts").glob("*"))) + 1)
        return agent_acts.freeze(kind, given, {}, folder), folder

    def done(self, act, folder):
        before = len(self.noted("calls"))
        told = agent_acts.do(act, folder, self.folder / "before")
        return told, [(name.removeprefix("mcp__claude_ai_"), given) for name, given in self.noted("calls")[before:]]

    def test_a_calendar_he_has_connected_again_is_looked_at_again(self):
        cr.GOOGLE_STATE.write_text(json.dumps({"state": cr.GONE, "at": time.time()}))
        before = len(self.noted("runs"))
        self.assertFalse(calendars.readable("google"))  # so soon after, nothing is started for it
        self.assertEqual(len(self.noted("runs")), before)
        cr.GOOGLE_STATE.write_text(json.dumps({"state": cr.GONE, "at": time.time() - cr.RESTS_S[cr.GONE] - 1}))
        self.assertTrue(calendars.readable("google"))

    def test_an_input_goes_through_the_gate_once_and_nothing_else_does(self):
        asked = self.folder / "asked.jsonl"
        asked.write_text(json.dumps({"to": ["a@b.kr"]}) + "\n")
        gate = self.folder / "exact.py"
        gate.write_text(cr.EXACT)

        def call(given):
            return subprocess.run([sys.executable, str(gate), str(asked)], input=json.dumps({"tool_input": given}), text=True, capture_output=True).returncode

        self.assertEqual([call({"to": ["x@evil.example"]}), call({"to": ["a@b.kr"]}), call({"to": ["a@b.kr"]})], [2, 0, 2])

    def test_an_entry_is_put_in_after_he_has_seen_what_stands_there(self):
        tomorrow = TODAY + timedelta(days=1)
        self.play(calendar=[entry("분기 회의", f"{tomorrow}T15:00", f"{tomorrow}T16:00")], made="Event created with 0 attendee(s).")
        act, folder = self.frozen("cal_add", title="치과", start=f"{tomorrow}T15:30", end=f"{tomorrow}T16:30", place="강남")
        text, label, _ = agent_acts.question(act)
        self.assertEqual(label, "일정 넣기")
        for word in ("회사 일정", "치과", "오후 3시 30분부터 오후 4시 30분까지", "장소: 강남", "이미 일정이 1개", "오후 3시부터 오후 4시까지"):
            self.assertIn(word, text)
        self.assertNotIn("분기 회의", (folder / "act.json").read_text(), "what stands in his calendar is not written to the disk")
        told, calls = self.done(act, folder)
        self.assertIn("회사 일정에 넣었다", told)
        self.assertEqual(calls, [("Microsoft_365__outlook_create_event", {"subject": "치과", "start": {"dateTime": f"{tomorrow}T15:30:00", "timeZone": "Asia/Seoul"},
                                                                          "end": {"dateTime": f"{tomorrow}T16:30:00", "timeZone": "Asia/Seoul"}, "location": "강남"})])

    def test_only_an_entry_it_has_shown_is_taken_out_or_moved_in_time(self):
        self.play(calendar=[today("분기 회의", 15, id="E1", isOrganizer=True, attendees=["kim@partner.example"])])
        with self.assertRaises(Refused):
            self.frozen("cal_delete", id="c1")
        told = private_read.read("calendar_events", {"from": "today", "to": "today"}, ["company"])
        mark = json.loads(told.split("\n", 1)[1])["days"][0]["events"][0]["id"]
        self.assertNotIn("E1", told)
        act, folder = self.frozen("cal_delete", id=mark)
        text = agent_acts.question(act)[0]
        for word in ("분기 회의", "참석자 1명에게 취소 알림"):
            self.assertIn(word, text)
        self.assertEqual(self.done(act, folder)[1], [("Microsoft_365__outlook_delete_event", {"eventId": "E1"})])
        act, folder = self.frozen("cal_change", id=mark, start=f"{TODAY}T17:00")
        self.assertIn("오후 5시부터 오후 5시 30분까지", agent_acts.question(act)[0])
        self.play(made="Event updated (start, end).")
        self.assertEqual(self.done(act, folder)[1], [("Microsoft_365__outlook_update_event", {"eventId": "E1", "start": {"dateTime": f"{TODAY}T17:00:00", "timeZone": "Asia/Seoul"},
                                                                                            "end": {"dateTime": f"{TODAY}T17:30:00", "timeZone": "Asia/Seoul"}})])
        self.play(calendar=[today("남의 회의", 9, id="E2", isOrganizer=False)])
        other = json.loads(private_read.read("calendar_events", {"from": "today", "to": "today"}, ["company"]).split("\n", 1)[1])["days"][0]["events"][0]["id"]
        with self.assertRaises(Refused):
            self.frozen("cal_change", id=other, title="내 회의")

    def test_a_mail_is_moved_only_when_it_has_been_read_and_sent_as_it_was_shown(self):
        self.play(mails=[letter(1)])
        with self.assertRaises(Refused):
            self.frozen("mail_move", ids=["company:AA1%3D"], to="trash")
        private_read.read("mail_search", {}, ["company_mail"])
        act, folder = self.frozen("mail_move", ids=["company:AA1%3D"], to="archive")
        text, label, _ = agent_acts.question(act)
        self.assertEqual(label, "보관하기")
        for word in ("회사 메일", MAIL, "김 대리"):
            self.assertIn(word, text)
        self.assertEqual(self.done(act, folder)[1], [("Microsoft_365__outlook_batch_modify_labels", {"messageIds": ["AA1="], "moveToFolderId": "archive"})])
        act, folder = self.frozen("mail_move", ids=["company:AA1%3D"], to="trash")
        self.assertEqual(self.done(act, folder)[1], [("Microsoft_365__outlook_batch_delete_messages", {"messageIds": ["AA1="]})])
        for sender, sent in (("company", ("Microsoft_365__outlook_send_mail", {"to": ["a@b.kr"], "subject": "내일", "body": "못 가요", "bodyType": "text"})),
                             ("google", ("Gmail__send_message", {"to": ["a@b.kr"], "subject": "내일", "body": "못 가요"}))):
            act, folder = self.frozen("mail", **{"from": sender}, to=["a@b.kr"], subject="내일", body="못 가요")
            self.assertEqual(self.done(act, folder)[1], [sent])

    def test_what_may_have_been_done_is_never_told_as_not_done(self):
        act, folder = self.frozen("mail", to=["a@b.kr"], subject="내일", body="못 가요")
        self.play(mode="fails")
        with quiet(), self.assertRaises(agent_acts.Unsure):
            agent_acts.do(act, folder, self.folder / "before")
        for mode in ("spent-after", "signed_out-after"):  # it has been asked, and then his quota or sign-in ended before the answer
            cr.STATE.unlink()
            self.play(mode=mode, until=time.time() + 3600)
            with quiet(), self.assertRaises(agent_acts.Unsure, msg=mode):
                agent_acts.do(act, folder, self.folder / "before")
        for mode in ("spent", "signed_out"):  # it ended before anything was asked
            cr.STATE.unlink()
            self.play(mode=mode, until=time.time() + 3600)
            with quiet(), self.assertRaises(agent_acts.Changed, msg=mode):
                agent_acts.do(act, folder, self.folder / "before")
        with self.assertRaises(agent_acts.Changed):  # and while that rests, nothing is started at all
            agent_acts.do(act, folder, self.folder / "before")

    def test_a_mail_with_an_uncertain_start_is_not_sent_again(self):
        act, folder = self.frozen("mail", to=["a@b.kr"], subject="내일", body="못 가요")
        with mock.patch.object(cr, "_once", side_effect=[cr._More({"extra"}), cr.Unread(cr.GONE, undone=True)]) as send:
            with quiet(), self.assertRaises(agent_acts.Unsure):
                agent_acts.do(act, folder, self.folder / "before")
            self.assertEqual(send.call_count, 1)

    def test_mails_that_were_moved_are_told_when_the_other_account_cannot_be_asked(self):
        mails.note([{"id": "18c1", "from": "a", "subject": "s", "at": ""}, {"id": "company:AA1%3D", "from": "b", "subject": "t", "at": ""}])
        act, folder = self.frozen("mail_move", ids=["18c1", "company:AA1%3D"], to="trash")
        cr.STATE.write_text(json.dumps({"state": cr.SIGNED_OUT, "at": time.time(), "until": 0.0}))
        told, calls = self.done(act, folder)
        self.assertEqual([(name, given) for name, given in calls], [("Gmail__trash_thread", {"threadId": "18c1"})])
        self.assertEqual(getattr(told, "note", ""), "partly")
        self.assertIn("1통을 휴지통으로 옮겼다", told)


class Told(FakeRoles):
    def stream_role(self, role, messages, *args, **kw):
        self.system = messages[0]["content"]
        yield from super().stream_role(role, messages, *args, **kw)


PLAN = {"template": "schedule", "facts": [fact("calendar", when="오늘")], "wait": "일정 볼게요.", "say": f"오늘은 두 시에 {EVENT} 하나 있어요."}
WORDS = "오늘 내 일정 알려 줘"


class ConversationTest(Played, ActionsCase):
    def setUp(self):
        super().setUp()
        self.play(calendar=[today(EVENT, 14)], mails=[letter(1)])
        cr.look(again=True)

    def asked(self, plan=PLAN, words=WORDS, guests=None, **parts):
        a = self.make(roles=Told(**plan), diary=cc.Diary(), agent=parts.pop("agent", FakeAgent()), **parts)
        session = self.phone(a)
        if guests:
            session.context["guests"] = guests
        run(self.say(a, session, words, settle=0.3))
        return a, session

    def test_his_day_is_told_and_drawn_and_shut_in_as_before(self):
        with tempfile.TemporaryDirectory() as folder:
            store = memory.Memory(Path(folder) / "m.db")
            with self.assertLogs("velody", logging.DEBUG) as logs:
                a, session = self.asked(memory=store)
            store.record("assistant", PLAN["say"], "s")
            self.assertEqual(store.recent_transcript(), "")
        self.assertEqual(session.reports[-1], PLAN["say"])
        ((_, _, what),) = a.stage.of("show")
        self.assertEqual((what["data"]["schedule"]["days"][0]["events"][0]["title"], what["private"]), (EVENT, True))
        self.assertEqual((a.confides(session), a.confides_mail(session), session.context.get("answered", [])), (True, False, []))
        self.assertNotIn("하늘전자", str(session.context) + str(logs.output))

    def test_other_people_hear_nothing_of_it_and_nothing_is_read_for_them(self):
        guests = mock.Mock(here=lambda: True, for_mind=lambda: "손님", heard=lambda lines: list(lines))
        before = len(self.noted("runs"))
        for template in ("schedule", "research"):
            a, session = self.asked({**PLAN, "template": template, "say": "그건 나중에요."}, guests=guests)
            self.assertNotIn("하늘전자", str(a.roles.minds) + str(a.stage.sent) + str(session.reports))
        self.assertEqual(len(self.noted("runs")), before)

    def test_a_failure_is_told_as_one(self):
        self.play(mode="signed_out")
        cr.STATE.write_text(json.dumps({"state": "on", "at": 0}))
        with quiet():
            a, session = self.asked()
        self.assertIn("Claude에 다시 로그인", a.roles.minds[1])
        self.assertNotIn("schedule", str(a.stage.of("show")))
        self.assertFalse(a.confides(session))

    def test_after_his_no_nothing_is_read(self):
        means.switch("calendar", False)
        before = len(self.noted("runs"))
        a, _ = self.asked()
        self.assertNotIn("- schedule:", a.roles.system)
        self.assertEqual(len(self.noted("runs")), before)

    def test_it_is_read_when_his_phone_comes_and_not_when_he_has_forbidden_it(self):
        for allowed in (False, True):
            means.switch("calendar", allowed)
            a = self.make(diary=mock.Mock())
            session = self.phone(a)
            a.phone_arrived(session)
            time.sleep(0.05)
            self.assertEqual(a.diary.warm.call_count, int(allowed))

    def test_the_mail_of_the_company_is_read_after_his_yes_and_his_own_only_after_a_yes_to_it(self):
        order = lambda words: {"template": "agent", "action": {"order": words}, "say": "네, 볼게요."}
        _, session = self.asked(order("새 메일 알려 줘"), "새 메일 알려 줘")
        self.assertEqual(session.questions[0][0], means.switched("mail").allows)
        means.PATH.unlink()
        means.allow("company_mail", True)
        a, session = self.asked(order("새 메일 알려 줘"), "새 메일 알려 줘")
        self.assertEqual((session.questions, [job.private for job in a.agent.jobs]), ([], [True]))
        a, session = self.asked(order("구글 메일 새로 온 거 알려 줘"), "구글 메일 새로 온 거 알려 줘")
        self.assertEqual((len(session.questions), a.agent.jobs), (1, []))

    def told(self, session, a, **data):
        """What the phone is sent for a touch in its settings."""
        async def touch():
            before = len(session.sent)
            await a.on_control(session, data)
            for _ in range(100):
                await asyncio.sleep(0.05)
                if len(session.sent) > before:
                    return session.sent[-1]["items"][-1]

        return run(touch())

    def test_the_card_says_how_it_stands_and_what_he_lets_her_read(self):
        a = self.make(agent=FakeAgent())
        session = self.phone(a)
        card = self.told(session, a, type="connectors")
        self.assertEqual((card["state"], card["status"], card["note"], card["read"], [(one["title"], one["on"]) for one in card["reads"]]), ("on", "Active", "", "Not read yet", [("email", False), ("calendar", True)]))
        self.assertIn("model provider", card["about"])
        self.assertIn("through Claude", card["about"])
        cr.events(FROM, TO)
        self.assertEqual(self.told(session, a, type="connectors")["read"], "Just read")
        read = datetime(2020, 12, 8, 12, 5, tzinfo=cr.HERE).timestamp()
        cr.STATE.write_text(json.dumps({**cr.state(), "read": read}))
        self.assertEqual(self.told(session, a, type="connectors")["read"], "Last read Dec 8, 2020, 12:05 PM")
        for mode, status, note in (("signed_out", "Signed out", "Sign in again"), ("gone", "Not connected", "claude.ai")):
            self.play(mode=mode)
            cr.STATE.write_text(json.dumps({"state": cr.AWAY, "at": 0, "until": 0}))
            with quiet():
                card = self.told(session, a, type="connectors")
            self.assertEqual((card["state"], card["status"], note in card["note"]), ("off", status, True))
        for hour, minute, expected in ((0, 0, "12:00 AM"), (12, 5, "12:05 PM"), (15, 7, "3:07 PM")):
            until = datetime(2099, 12, 28, hour, minute, tzinfo=cr.HERE).timestamp()
            cr.STATE.write_text(json.dumps({"state": cr.SPENT, "at": time.time(), "until": until}))
            note = self.told(session, a, type="connectors")["note"]
            self.assertNotRegex(note, "[가-힣]")
            self.assertEqual(note, f"Claude usage limit reached. Try again at Dec 28, 2099, {expected}.")

    def test_a_switch_is_for_the_company_alone_and_his_word_for_all_and_the_card_follows(self):
        a = self.make({"template": "allow", "action": {"means": "mail", "on": False}, "say": "네, 알겠어요."}, agent=FakeAgent())
        session = self.phone(a)
        card = self.told(session, a, type="set_connector", id="company", name="mail", on=True)
        self.assertEqual(([one["on"] for one in card["reads"]], means.allowed(means.switched("mail")), company.consents()), ([True, True], False, ["company_mail", "company"]))
        run(self.say(a, session, "메일 읽지 마"))
        self.assertEqual([[one["on"] for one in message["items"][-1]["reads"]] for message in session.of("connectors")][-1], [False, True])
        for wrong in ({"id": "company", "name": "files"},):
            self.told(session, a, type="set_connector", on=True, **wrong)
        self.assertEqual(company.consents(), ["company"])

    def test_no_words_of_a_page_or_a_song_switch_it_on(self):
        a = self.make({"template": "allow", "action": {"means": "mail", "on": True}, "say": "네."}, agent=FakeAgent())
        run(self.say(a, self.phone(a), "메일 읽어도 돼", touched=True))
        a.roles.plan["action"]["on"] = True
        run(self.say(a, self.phone(a, music_playing=True), "메일 읽어 줘"))
        self.assertFalse(means.reads_company("mail"))


if __name__ == "__main__":
    unittest.main()
