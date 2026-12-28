"""The company's account at Microsoft 365 with a sign-in of Velody's own (``microsoft.py``), against a Microsoft that is played on this machine, and which
way is taken when there are two (``company.py``). No account is used, and every name, mail and entry here is made up."""

import asyncio
import base64
import hashlib
import json
import logging
import re
import subprocess
import sys
import threading
import time
import unittest
from datetime import datetime, timedelta
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from types import SimpleNamespace
from unittest import mock
from urllib.parse import parse_qs, parse_qsl, unquote, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))

import agent_box
import company
import company_calendar as cc
import company_read as cr
import connectors
import means
import microsoft as ms
import private_read
import protocol
import voice_gateway
from agent_reach import Refused
from test_actions import ActionsCase, FakeAgent, FakeMemory, run
from test_company_read import FROM, PLAN, TO, TODAY, WORDS, Played, Told, letter, quiet, today

CLIENT, TENANT, BOSS = "12345678-1234-1234-1234-123456789abc", "company.example", "boss@company.example"
SHUT = {"error": "invalid_grant", "suberror": "consent_required", "error_codes": [65001], "error_description": "AADSTS65001: SECRET-words"}


class Microsoft:
    """The sign-in service and Graph. Every token, code and word it gives that must go nowhere has SECRET in it."""

    def __init__(self):
        self.approved, self.account = {"Mail.Read", "Calendars.Read"}, BOSS
        self.challenges, self.live, self.spent, self.access = {}, set(), [], {}
        self.asked, self.tokens, self.n = [], [], 0
        self.graph, self.waits, self.slow, self.away, self.reuse = {}, [], 0.0, False, 0
        play = self

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                self.reply(*play.get(self.path, dict(self.headers)))

            def do_POST(self):
                form = dict(parse_qsl(self.rfile.read(int(self.headers["Content-Length"])).decode()))
                self.reply(*(play.token(form) if self.path == f"/login/{TENANT}/oauth2/v2.0/token" else (405, {}, {"error": "no writing"})))

            do_PATCH = do_PUT = do_DELETE = do_POST

            def reply(self, code, headers, body):
                self.send_response(code)
                for name, value in headers.items():
                    self.send_header(name, value)
                self.end_headers()
                self.wfile.write(json.dumps(body).encode())

            def log_message(self, *_):
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_port}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def signs_in(self, url, **instead):
        """He opens the page and signs in there: what comes back to the phone."""
        asked = dict(parse_qsl(urlsplit(url).query))
        self.n += 1
        code = f"SECRET-code-{self.n}"
        self.challenges[code] = asked["code_challenge"], asked["redirect_uri"]
        return {"type": "signed_in", "state": asked["state"], "code": code, **instead}

    def token(self, form):
        self.tokens.append(form)
        time.sleep(self.slow)
        if self.away:
            return 503, {}, {"error": "invalid_grant", "error_description": "SECRET"}  # whatever it says, it is out of order
        if form["grant_type"] == "authorization_code":
            challenge, redirect = self.challenges.pop(form["code"], ("", ""))
            if base64.urlsafe_b64encode(hashlib.sha256(form["code_verifier"].encode()).digest()).decode().rstrip("=") != challenge or form["redirect_uri"] != redirect:
                return 400, {}, {"error": "invalid_grant", "error_codes": [501481], "error_description": "SECRET"}
        elif form["refresh_token"] not in self.live:
            self.reuse += form["refresh_token"] in self.spent
            return 400, {}, {"error": "invalid_grant", "error_codes": [50173], "error_description": "AADSTS50173: SECRET"}
        wanted = {scope for scope in form["scope"].split() if "." in scope}
        if not wanted <= self.approved:
            return 400, {}, SHUT
        if "refresh_token" in form:
            self.live.discard(form["refresh_token"])
            self.spent.append(form["refresh_token"])
        self.n += 1
        access, refresh = f"SECRET-access-{self.n}", f"SECRET-refresh-{self.n}"
        self.live.add(refresh)
        self.access[access] = wanted
        name = base64.urlsafe_b64encode(json.dumps({"preferred_username": self.account, "sub": "SECRET-sub"}).encode()).decode().rstrip("=")
        return 200, {}, {"access_token": access, "refresh_token": refresh, "expires_in": 3599, "id_token": f"SECRET.{name}.SECRET", "scope": " ".join([*(f"https://graph.microsoft.com/{one}" for one in sorted(wanted)), "openid", "profile"])}

    def get(self, path, headers):
        place, query = unquote(urlsplit(path).path), {key: value[0] for key, value in parse_qs(urlsplit(path).query).items()}
        self.asked.append((place, query, headers))
        if self.waits:
            code, after = self.waits.pop(0)
            return code, {"Retry-After": str(after)} if after is not None else {}, {"error": {"message": "SECRET"}}
        if headers.get("Authorization", "").removeprefix("Bearer ") not in self.access:
            return 401, {}, {"error": {"message": "SECRET"}}
        found = self.graph.get(place.removeprefix("/graph/v1.0"), {"value": []})
        return found if isinstance(found, tuple) else (200, {}, found(query) if callable(found) else found)


def event(title, hour, **more):
    return {"subject": title, "start": {"dateTime": f"{TODAY}T{hour:02d}:00:00.0000000", "timeZone": "Asia/Seoul"}, "end": {"dateTime": f"{TODAY}T{hour:02d}:30:00.0000000", "timeZone": "Asia/Seoul"},
            "isAllDay": False, "isCancelled": False, "sensitivity": "normal", "location": {"displayName": ""}, **more}


def post(n, subject="단가 인하 요청", days=0, **more):
    at = datetime.now(cc.HERE) - timedelta(days=days, minutes=n)
    return {"id": f"AQ{n}==", "subject": subject, "from": {"emailAddress": {"name": "김 대리", "address": "kim@partner.example"}}, "receivedDateTime": at.astimezone(ms.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"), "isRead": True, "isDraft": False,
            "hasAttachments": False, "bodyPreview": "첫 줄\r\n둘째 줄", "parentFolderId": "in", **more}


class Signed(Played, ActionsCase):
    def setUp(self):
        super().setUp()
        self.there = Microsoft()
        self.addCleanup(self.there.server.server_close)
        self.addCleanup(self.there.server.shutdown)
        for patch in (mock.patch.object(ms, "LOGIN", f"{self.there.url}/login"), mock.patch.object(ms, "GRAPH", f"{self.there.url}/graph"), mock.patch.object(ms, "_began", {}),
                      mock.patch.object(connectors, "_told", {})):
            patch.start()
            self.addCleanup(patch.stop)
        self.names_app()

    def names_app(self, client=CLIENT):
        (self.folder / "microsoft.json").write_text(json.dumps({"client_id": client, "tenant": TENANT}))

    def kept(self):
        return json.loads((self.folder / "microsoft-token.json").read_text())

    def sign_in(self, device="fold"):
        kind, what = connectors.answer(device, {"type": "connect", "id": "microsoft"})
        self.assertEqual(kind, "sign_in", what)
        return connectors.answer(device, self.there.signs_in(what["url"]))[1]["items"][0]

    def official(self, device="fold", **data):
        return connectors.answer(device, {"type": "connectors", **data})[1]["items"][0]


class SignInTest(Signed):
    def test_a_press_a_page_and_he_is_connected_and_nobody_hears_a_secret(self):
        """The whole way as the gateway goes it: what the phone is sent, what is logged, what is kept."""
        a = self.make(agent=FakeAgent(), memory=FakeMemory())
        session = self.phone(a)

        async def touch(**data):
            before = len(session.sent)
            await a.on_control(session, data)
            while len(session.sent) == before:
                await asyncio.sleep(0.02)
            return session.sent[-1]

        async def flow():
            card = (await touch(type="connectors"))["items"][0]
            self.assertEqual((card["status"], card["connect"], card["reads"]), ("Not connected", "Connect", []))
            for word in ("Read only", "model provider"):
                self.assertIn(word, card["about"])
            page = await touch(type="connect", id="microsoft")
            return page["url"], (await touch(**self.there.signs_in(page["url"])))["items"][0]

        with self.assertLogs("velody", logging.DEBUG) as logs:
            url, card = run(flow())
        asked = dict(parse_qsl(urlsplit(url).query))
        self.assertEqual((asked["scope"], asked["code_challenge_method"], asked["response_type"], asked["client_id"], asked["redirect_uri"]),
                         ("openid profile offline_access", "S256", "code", CLIENT, "msauth://io.github.yhzion.velody/kV2GU8xT7ZPyjzpLzuv8%2F%2B9mDoA%3D"))
        self.assertEqual((card["status"], card["account"], card["disconnect"], [(one["title"], one["on"]) for one in card["reads"]]), ("Active", BOSS, "Disconnect", [("email", True), ("calendar", True)]))
        self.assertEqual({scope for form in self.there.tokens for scope in form["scope"].split()}, {"openid", "profile", "offline_access", "Mail.Read", "Calendars.Read"})
        self.assertFalse([form for form in self.there.tokens if "client_secret" in form])
        verifier = self.there.tokens[0]["code_verifier"]
        for text in (json.dumps(session.sent), str(logs.output)):
            self.assertNotIn("SECRET", text)
            self.assertNotIn(verifier, text)
        self.assertNotIn(asked["state"], str(logs.output))
        self.assertEqual((self.folder / "microsoft-token.json").stat().st_mode & 0o777, 0o600)
        self.assertNotIn("id_token", self.kept(), "of who he is only the address is kept")
        self.assertEqual([path.name for path in self.folder.glob("microsoft-token.json.*")], [])

    def test_an_answer_counts_once_in_time_and_only_from_the_phone_that_began(self):
        url = ms.begin("fold")
        good = self.there.signs_in(url)
        with quiet_microsoft():
            for device, answer in (("velvet", good), ("fold", good)):  # what has been in other hands is worth nothing any more
                with self.assertRaises(ms.Trouble, msg=device):
                    ms.finish(device, answer)
            for answer in ({}, {"state": "microsoft.made-up", "code": "x"}):
                with self.assertRaises(ms.Trouble):
                    ms.finish("fold", answer)
            self.assertEqual(self.there.tokens, [])
            good = self.there.signs_in(ms.begin("fold"))
            ms.finish("fold", good)
            count = len(self.there.tokens)
            with self.assertRaises(ms.Trouble):
                ms.finish("fold", good)
            late = self.there.signs_in(ms.begin("fold"))
            with mock.patch.object(ms.time, "monotonic", lambda real=time.monotonic: real() + ms.SIGN_IN_S + 1), self.assertRaises(ms.Trouble):
                ms.finish("fold", late)
            older = self.there.signs_in(ms.begin("fold"))
            ms.begin("fold")
            with self.assertRaises(ms.Trouble):
                ms.finish("fold", older)
        self.assertEqual(len(self.there.tokens), count)

    def test_what_is_not_approved_is_told_and_the_rest_works_and_approval_needs_nothing_else(self):
        self.there.approved = {"Calendars.Read"}
        card = self.sign_in()
        self.assertEqual((card["status"], [one["title"] for one in card["reads"]], card["again"]), ("Partially active", ["calendar"], "Check approval"))
        self.assertIn("Admin approval pending for email", card["note"])
        self.assertEqual(
            card["share"].partition("\n\n")[0],
            "제가 쓰는 비서 앱 '벨로디'가 제 회사 메일과 일정을 읽을 수 있게 승인해 주세요. 읽기 권한이고, 로그인한 사람 본인의 메일과 일정만 볼 수 있어요. "
            "회사 관리자 계정으로 아래 링크를 열고 '수락'을 누르시면 돼요. 누른 뒤에 페이지를 열 수 없다고 나와도 승인은 끝난 거예요.",
        )
        link = urlsplit(re.search(r"\S+adminconsent\S+", card["share"])[0])
        about = dict(parse_qsl(link.query))
        self.assertEqual((link.path, about["client_id"], about["redirect_uri"]), (f"/login/{TENANT}/v2.0/adminconsent", CLIENT, ms.REDIRECT))
        self.assertEqual({one.rpartition("/")[2] for one in about["scope"].split()}, {"Mail.Read", "Calendars.Read", "openid", "profile", "offline_access"})
        self.assertEqual(company.way("calendar"), ms)
        page = connectors.answer("fold", {"type": "connect", "id": "microsoft"})[1]["url"]
        self.assertEqual(set(dict(parse_qsl(urlsplit(page).query))["scope"].split()), {"openid", "profile", "offline_access", "Mail.Read", "Calendars.Read"}, "there he can ask for it")
        with quiet_microsoft():
            card = self.official(**self.there.signs_in(page, code=None, error="access_denied", error_description="AADSTS90095: SECRET"))
        self.assertEqual((card["status"], company.way("calendar")), ("Partially active", ms), "what works goes on")
        self.assertEqual(card["trouble"], "")
        self.there.approved.add("Mail.Read")
        self.assertEqual(self.official()["status"], "Active")
        self.assertEqual(len([form for form in self.there.tokens if form["grant_type"] == "authorization_code"]), 1)

    def test_nothing_approved_is_a_state_of_its_own_whoever_says_so(self):
        self.there.approved = set()
        self.assertEqual((self.sign_in()["status"], company.way("mail")), ("Approval required", None))
        for error, text in (("access_denied", "AADSTS90094: SECRET an admin"), ("access_denied", "AADSTS90095: SECRET"), ("consent_required", "SECRET"), ("invalid_client", "AADSTS900941: SECRET")):
            ms.forget()
            with self.assertLogs("velody.microsoft", "WARNING") as logs:
                answer = self.there.signs_in(ms.begin("fold"), code=None, error=error, error_description=text)
                card = self.official(**answer)
            self.assertEqual((card["status"], card["connect"], "adminconsent" in card["share"]), ("Approval required", "Connect", True), error)
            self.assertEqual(card["trouble"], "", error)
            self.assertNotIn("SECRET", str(card) + str(logs.output))
        self.there.approved = {"Mail.Read", "Calendars.Read"}
        self.assertEqual(self.sign_in()["status"], "Active")

    def test_the_card_distinguishes_phone_and_connection_failures(self):
        card = self.official("", type="connect", id="microsoft")
        self.assertEqual(card["trouble"], "Could not identify this phone. Try again.")
        with quiet_microsoft():
            card = self.official("velvet", **self.there.signs_in(ms.begin("fold")))
            self.assertEqual(card["trouble"], "This sign-in expired or started on another phone. Select Connect again.")
            self.there.away = True
            self.assertEqual(self.sign_in()["trouble"], "Could not reach Microsoft. Select Connect again in a moment.")

    def test_a_second_phone_hears_that_its_sign_in_was_refused_while_the_first_works(self):
        with quiet_microsoft():
            second = ms.begin("velvet")
            self.assertEqual(self.sign_in()["status"], "Active")
            card = self.official("velvet", **self.there.signs_in(second, code=None, error="access_denied", error_description="AADSTS90095: SECRET"))
        self.assertEqual((card["status"], card["trouble"]), ("Active", "This sign-in needs admin approval. The account that is already connected still works."))

    def test_why_a_sign_in_failed_stays_when_the_app_asks_again_as_its_browser_closes(self):
        with quiet_microsoft():
            told = self.official(**self.there.signs_in(ms.begin("fold"), code=None, error="access_denied", error_description="AADSTS65004"))["trouble"]
        self.assertTrue(told)
        self.assertEqual((self.official()["trouble"], self.official("velvet")["trouble"]), (told, ""))
        connectors.answer("fold", {"type": "connect", "id": "microsoft"})
        self.assertEqual(self.official()["trouble"], "", "he tries again")

    def test_he_has_turned_back_on_the_page(self):
        with quiet_microsoft():
            card = self.official(**self.there.signs_in(ms.begin("fold"), code=None, error="access_denied", error_description="the user canceled the authentication"))
        self.assertEqual(card["status"], "Not connected")
        self.assertEqual(card["trouble"], "Could not complete sign-in. If Microsoft requested admin approval, contact your administrator.")

    def test_who_never_comes_back_from_the_page_can_press_again(self):
        """The page itself says that an administrator is needed, and there he stays."""
        ms.begin("fold")
        card, other = self.official(), self.official("velvet")
        self.assertEqual((card["status"], card["connect"], "waiting for admin approval" in card["note"], "adminconsent" in card["share"]), ("Not connected", "Connect", True, True))
        self.assertEqual((other["status"], other["note"], other["share"]), ("Not connected", "", ""))
        self.assertEqual(self.sign_in()["status"], "Active")

    def test_without_the_app_of_the_company_the_card_says_so(self):
        for text in (None, "{", '{"client_id": "x", "tenant": "y"}', json.dumps({"client_id": CLIENT})):
            path = self.folder / "microsoft.json"
            path.unlink() if text is None else path.write_text(text)
            with quiet_microsoft():
                card = self.official()
                self.assertEqual((card["status"], card["connect"], "not registered" in card["note"]), ("Not set up", "", True), text)
                self.assertEqual(self.official(type="connect", id="microsoft")["trouble"], "Your organization has not registered this app yet. Connect here after registration.", text)

    def test_who_signs_out_leaves_nothing_behind(self):
        self.sign_in()
        card = self.official(type="disconnect", id="microsoft")
        self.assertEqual((card["status"], card["account"], company.way("mail")), ("Not connected", "", None))
        self.assertEqual([path.name for path in self.folder.glob("microsoft-token*")], [])

    def test_a_sign_in_with_another_app_is_none(self):
        self.sign_in()
        self.names_app(CLIENT.replace("1", "2"))
        self.assertEqual((ms.state(), ms.reads("mail")), ("off", False))

    def test_neither_words_nor_a_page_begin_a_sign_in(self):
        a = self.make({"template": "agent", "action": {"order": "마이크로소프트 계정 연결해 줘", "connect": "microsoft", "type": "connect", "id": "microsoft"}, "say": "네."}, agent=FakeAgent())
        session = self.phone(a)
        for touched in (True, False):
            run(self.say(a, session, "마이크로소프트 계정 연결해 줘", touched=touched))
        self.assertEqual((ms._began, session.of("sign_in")), ({}, []))

    def test_the_gateway_lets_these_messages_through_and_its_traces_do_not_show_the_code(self):
        heard = mock.AsyncMock()
        phone = voice_gateway.PhoneSession(None, voice_gateway.Deps(haru_factory=None, reference_wav=None, transcribe=None, match_wake=None, match_stop=None, on_control=heard))
        for kind in protocol.CONNECTING:
            run(phone.on_control({"type": kind}))
        self.assertEqual([call.args[1]["type"] for call in heard.await_args_list], list(protocol.CONNECTING))
        frame = lambda text: logging.LogRecord("websockets.server", logging.DEBUG, "", 0, "< %s", (mock.Mock(data=text.encode()),), None)
        self.assertFalse(voice_gateway.no_code(frame('{"code":"SECRET","type":"signed_in"}')))
        self.assertTrue(voice_gateway.no_code(frame('{"type":"ping"}')))


def quiet_microsoft():
    return mock.patch.object(ms.log, "warning")


class TokenTest(Signed):
    def setUp(self):
        super().setUp()
        self.sign_in()

    def grows_old(self):
        (self.folder / "microsoft-token.json").write_text(json.dumps({**self.kept(), "until": time.time() - 1}))

    def test_two_who_need_a_new_token_at_once_spend_one_refresh_token(self):
        """The gateway and a broker of the agent: threads here, and another process."""
        self.grows_old()
        self.there.slow, before = 0.4, len(self.there.tokens)
        script = f"import microsoft as ms; ms.LOGIN, ms.GRAPH = {ms.LOGIN!r}, {ms.GRAPH!r}; ms.events(__import__('datetime').datetime.now(), __import__('datetime').datetime.now())"
        other = subprocess.Popen([sys.executable, "-c", script], cwd=Path(ms.__file__).parent, env={"PATH": "/usr/bin:/bin", "HOME": str(self.folder), "VELODY_MICROSOFT": str(self.folder)})
        threads = [threading.Thread(target=ms.events, args=(FROM, TO)) for _ in range(3)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        self.assertEqual(other.wait(20), 0)
        self.assertEqual((len(self.there.tokens) - before, self.there.reuse), (1, 0))

    def test_the_new_refresh_token_is_on_the_disk_before_anything_uses_the_new_access_token(self):
        self.grows_old()
        seen = []
        self.there.graph["/me/calendarView"] = lambda query: seen.append(self.kept()["refresh"]) or {"value": []}
        ms.events(FROM, TO)
        self.assertEqual(seen, [f"SECRET-refresh-{self.there.n}"])
        with mock.patch.object(ms.Path, "replace", side_effect=OSError("disk full")), self.assertRaises(OSError):
            self.grows_old()
            ms.events(FROM, TO)
        self.assertEqual(len(seen), 1, "a token that could not be kept is not used")

    def test_a_sign_in_that_was_ended_there_is_a_state_of_its_own(self):
        self.grows_old()
        self.there.live.clear()
        with self.assertLogs("velody.microsoft", "WARNING") as logs, self.assertRaises(ms.Shut) as caught:
            ms.events(FROM, TO)
        self.assertNotIn("SECRET", str(logs.output) + str(caught.exception))
        self.assertIn("다시 로그인", str(caught.exception))
        card = self.official()
        self.assertEqual((card["status"], card["connect"], card["account"]), ("Signed out", "Sign in again", BOSS))
        self.assertNotIn("SECRET", json.dumps(self.kept()))
        self.assertEqual(self.sign_in()["status"], "Active")

    def test_a_line_that_is_down_is_no_end_of_the_sign_in(self):
        self.grows_old()
        self.there.away = True
        with quiet_microsoft(), self.assertRaises(ms.Trouble):
            ms.events(FROM, TO)
        self.there.away = False
        self.assertEqual((ms.state(), ms.events(FROM, TO)), ("on", []))

    def test_a_token_graph_does_not_take_is_renewed_once_and_then_he_has_to_sign_in(self):
        self.there.access.clear()
        self.assertEqual(ms.events(FROM, TO), [])
        self.there.waits = [(401, None), (401, None)]
        with self.assertRaises(ms.Shut):
            ms.events(FROM, TO)
        self.assertEqual(ms.state(), "expired")


class GraphTest(Signed):
    def setUp(self):
        super().setUp()
        self.sign_in()

    def test_it_only_reads_and_a_token_goes_nowhere_else(self):
        for next_page in ("http://127.0.0.1:1/graph/v1.0/me", f"{self.there.url}/elsewhere", f"{ms.GRAPH}.evil.example/x"):
            self.there.graph["/me/calendarView"], self.there.asked = {"value": [], "@odata.nextLink": next_page}, []
            with quiet_microsoft(), self.assertRaises(ms.Trouble):
                ms.events(FROM, TO)
            self.assertEqual([place for place, _, _ in self.there.asked], ["/graph/v1.0/me/calendarView"])
        self.there.graph["/me/calendarView"], self.there.asked = (302, {"Location": f"{self.there.url}/elsewhere"}, {}), []
        with quiet_microsoft(), self.assertRaises(ms.Trouble):
            ms.events(FROM, TO)
        self.assertEqual(len(self.there.asked), 1)
        source = Path(ms.__file__).read_text()
        self.assertEqual(re.findall(r'method="(\w+)"', source), ["GET"])
        self.assertEqual([scope for scope in ms.SCOPES.values() if not scope.endswith(".Read")], [])

    def test_when_graph_asks_to_wait_it_is_waited_for_within_reason(self):
        with mock.patch.object(ms.time, "sleep") as slept, quiet_microsoft():
            self.there.waits = [(429, 2)]
            ms.events(FROM, TO)
            slept.assert_called_once_with(2.0)
            slept.reset_mock()
            self.there.waits = [(429, 600)]
            with self.assertRaises(ms.Trouble) as caught:
                ms.events(FROM, TO)
            self.assertIn("잠시 뒤에", str(caught.exception))
            slept.assert_not_called()
            self.there.waits = [(503, None)] * 50
            with self.assertRaises(ms.Trouble):
                ms.events(FROM, TO)
            self.assertLess(slept.call_count, 5)

    def test_the_calendar_comes_whole_with_private_ones_shut_and_called_off_ones_left_out(self):
        first = [event("분기 회의", 9, location={"displayName": "3층 회의실"}), event("병원", 10, sensitivity="private", location={"displayName": "서울"}), event("면담", 11, sensitivity="confidential"), event("취소", 12, isCancelled=True)]
        self.there.graph["/me/calendarView"] = lambda query: {"value": [event("Canceled: 옛 회의", 13), event("저녁", 18)]} if "$skip" in query else {"value": first, "@odata.nextLink": f"{ms.GRAPH}/v1.0/me/calendarView?$skip=4"}
        (day,) = cc.Diary().look("오늘")["days"]
        self.assertEqual([(one["title"], one.get("place"), one["clock"]) for one in day["events"]], [("분기 회의", "3층 회의실", "09:00–09:30"), ("비공개 일정", None, "10:00–10:30"), ("비공개 일정", None, "11:00–11:30"), ("저녁", None, "18:00–18:30")])
        _, query, headers = self.there.asked[0]
        self.assertEqual(headers["Prefer"], 'outlook.timezone="Asia/Seoul"')
        self.assertTrue(query["startDateTime"].endswith("+09:00"))
        self.assertEqual(set(query["$select"].split(",")), {"subject", "start", "end", "isAllDay", "isCancelled", "sensitivity", "location"}, "what others write into an invitation is not even asked for")
        self.assertEqual(self.noted("runs"), [], "Claude is not asked at all")

    def test_an_entry_whose_sensitivity_is_not_told_is_shut(self):
        shut = event("병원", 10)
        del shut["sensitivity"]
        self.there.graph["/me/calendarView"] = {"value": [shut]}
        self.assertNotIn("병원", str(cc.Diary().look("오늘")))

    def test_mail_is_asked_for_in_the_words_of_graph(self):
        asked = lambda **given: ms.mails(private_read.search(given)) and next((place, query) for place, query, _ in reversed(self.there.asked) if "messages" in place)
        place, new = asked(unread=True)
        self.assertEqual((place, new["$orderby"]), ("/graph/v1.0/me/mailFolders/inbox/messages", "receivedDateTime desc"))
        self.assertRegex(new["$filter"], r"^receivedDateTime ge \d{4}-\d\d-\d\dT[\d:]+Z and isRead eq false$")
        place, found = asked(words="단가 인하", **{"from": "김 대리"}, after="2026-12-05", where="sent")
        self.assertEqual((place, found["$search"]), ("/graph/v1.0/me/mailFolders/sentitems/messages", '"단가 AND 인하 AND from:김 AND from:대리 AND received>=2026-12-04"'))
        self.assertFalse({"$filter", "$orderby"} & set(found), "Graph takes neither beside a search")

    def test_the_list_holds_what_fits(self):
        self.there.graph |= {"/me/mailFolders/junkemail": {"id": "junk"}, "/me/mailFolders/deleteditems": {"id": "bin"},
                             "/me/messages": {"value": [post(1), post(2, parentFolderId="junk"), post(3, parentFolderId="bin"), post(4, isDraft=True), post(5, days=9), post(6, isRead=False), post(7)]}}
        found = ms.mails(private_read.search({"where": "all", "words": "단가", "days": 2, "max": 2}))
        self.assertEqual(([one["id"] for one in found["mails"]], found["more"]), (["microsoft:AQ1==", "microsoft:AQ6=="], True))
        self.assertEqual({key: found["mails"][1][key] for key in ("from", "unread", "begins")}, {"from": "김 대리 <kim@partner.example>", "unread": True, "begins": "첫 줄 둘째 줄"})

    def test_a_mail_has_its_text_bounded_and_of_what_is_attached_only_names(self):
        self.there.graph |= {"/me/messages/AQ1==": post(1, hasAttachments=True, body={"contentType": "text", "content": "가" * 50_000}, toRecipients=[{"emailAddress": {"address": BOSS}}]),
                             "/me/messages/AQ1==/attachments": {"value": [{"name": "견적서.pdf", "contentBytes": "SECRET"}, {"name": "logo.png", "isInline": True}]}}
        told = ms.mail("microsoft:AQ1==")
        self.assertEqual((told["attachments"], told["to"]), (["견적서.pdf"], [BOSS]))
        self.assertLess(len(told["text"]), cr.BODY_CHARS + 10)
        self.assertNotIn("SECRET", str(told))
        self.assertIn('outlook.body-content-type="text"', str(self.there.asked))
        before = len(self.there.asked)
        for id in ("microsoft:../../users/x", "microsoft:a'b", "microsoft:"):
            with self.assertRaises(ms.Trouble, msg=id):
                ms.mail(id)
        self.assertEqual(len(self.there.asked), before)


class WayTest(Signed):
    """Which of the two ways is taken."""

    def setUp(self):
        super().setUp()
        self.play(calendar=[today("클로드로 읽은 회의", 14)], mails=[letter(1)])
        self.there.graph["/me/calendarView"] = {"value": [event("직접 읽은 회의", 15)]}
        self.there.graph["/me/mailFolders/inbox/messages"] = {"value": [post(1)]}
        cr.look(again=True)
        self.before = len(self.noted("runs"))

    def titles(self, diary=None):
        return [one["title"] for one in (diary or cc.Diary()).look("오늘")["days"][0]["events"]]

    def test_the_official_one_goes_first_and_the_other_goes_on_when_it_lapses(self):
        self.assertEqual(self.titles(), ["클로드로 읽은 회의"])
        runs = len(self.noted("runs"))
        self.sign_in()
        cr.STATE.write_text(json.dumps({"state": cr.SIGNED_OUT, "at": 0, "until": 0}))  # it would be looked at again if it were needed
        diary = cc.Diary()
        diary.warm()
        self.assertEqual((self.titles(diary), len(company.mails(private_read.search({}))["mails"]), len(self.noted("runs"))), (["직접 읽은 회의"], 1, runs))
        items = connectors.answer("fold", {"type": "connectors"})[1]["items"]
        self.assertEqual([(one["status"], len(one["reads"])) for one in items], [("Active", 2), ("On standby", 0)])
        self.assertEqual(len(self.noted("runs")), runs)
        cr.look(again=True)
        self.there.live.clear()
        (self.folder / "microsoft-token.json").write_text(json.dumps({**self.kept(), "until": 0}))
        with quiet_microsoft(), mock.patch.object(company.log, "warning"):
            self.assertEqual(self.titles(), ["클로드로 읽은 회의"])
        items = connectors.answer("fold", {"type": "connectors"})[1]["items"]
        self.assertEqual([(one["status"], len(one["reads"])) for one in items], [("Signed out", 0), ("Active", 2)])
        self.play(mode="gone")
        with quiet():
            cr.look(again=True)
            items = connectors.answer("fold", {"type": "connectors"})[1]["items"]
        self.assertEqual([(one["status"], len(one["reads"])) for one in items], [("Signed out", 2), ("Not connected", 0)], "neither can read, and neither says that the other does")

    def test_each_thing_takes_its_own_way(self):
        self.there.approved = {"Calendars.Read"}
        self.sign_in()
        self.assertEqual((company.way("calendar"), company.way("mail")), (ms, cr))
        items = connectors.answer("fold", {"type": "connectors"})[1]["items"]
        self.assertEqual([[one["title"] for one in card["reads"]] for card in items], [["calendar"], ["email"]])
        found = company.mails(private_read.search({}))["mails"]
        self.assertTrue(found[0]["id"].startswith("company:"))

    def test_an_id_is_read_the_way_it_was_found(self):
        self.sign_in()
        self.play(whole={"mail:///messages/AA1%3D": {**letter(1), "sender": {}, "body": {"content": "클로드의 본문"}}})
        self.there.graph["/me/messages/AQ1=="] = post(1, body={"content": "직접 읽은 본문"})
        for id, text in (("company:AA1%3D", "클로드의 본문"), ("microsoft:AQ1==", "직접 읽은 본문")):
            self.assertIn(text, private_read.read("mail_read", {"id": id}, ["mail", "company_mail"]))

    def test_both_give_the_same_shapes(self):
        self.sign_in()
        self.play(whole={"mail:///messages/AA1%3D": {**letter(1), "sender": {}, "body": {"content": "본문"}}})
        self.there.graph["/me/messages/AQ1=="] = post(1, body={"content": "본문"})
        asked = private_read.search({})
        for first, second in ((ms.mails(asked), cr.mails(asked)), (ms.mails(asked)["mails"][0], cr.mails(asked)["mails"][0]), (ms.mail("microsoft:AQ1=="), cr.mail("company:AA1%3D"))):
            self.assertEqual(set(first), set(second))
        needs = {"subject", "start", "end", "isAllDay", "location", "private"}
        self.assertTrue(needs <= set(ms.events(FROM, TO)[0]) and needs <= set(cr.events(FROM, TO)[0]))

    def test_a_copy_does_when_graph_is_away_for_a_moment_and_is_read_again_soon(self):
        self.sign_in()
        clock = mock.Mock(return_value=1000.0)
        diary = cc.Diary(clock=clock)
        self.titles(diary)
        self.there.graph["/me/calendarView"] = {"value": [event("새 회의", 16)]}
        clock.return_value += cc.QUICK_S + 1
        self.assertEqual(self.titles(diary), ["새 회의"])
        clock.return_value += cc.QUICK_S + 1
        self.there.waits = [(500, None)]
        with quiet_microsoft(), mock.patch.object(cc.log, "warning"):
            self.assertEqual(self.titles(diary), ["새 회의"])

    def test_signing_in_is_his_yes_to_the_company_and_a_no_after_it_holds(self):
        self.sign_in()
        self.assertEqual((company.consents(), means.allowed(means.switched("mail"))), (["company_mail", "company"], False))
        means.switch("calendar", False)
        self.sign_in()
        self.assertEqual(company.consents(), ["company_mail"])
        self.assertEqual([one["on"] for one in self.official()["reads"]], [True, False])

    def test_a_no_before_he_signs_in_holds_too(self):
        means.switch("mail", False)
        self.sign_in()
        self.assertEqual(company.consents(), ["company"])
        self.assertEqual([one["on"] for one in self.official()["reads"]], [False, True])

    def test_what_waits_for_approval_is_not_read_another_way_by_his_signing_in(self):
        self.there.approved = {"Calendars.Read"}
        self.sign_in()
        self.assertEqual(company.consents(), ["company"])
        self.there.approved.add("Mail.Read")
        self.official()
        self.assertEqual(company.consents(), ["company_mail", "company"], "he has signed in to it already")

    def test_other_people_hear_nothing_of_it_and_nothing_is_asked_for_them(self):
        self.sign_in()
        self.there.asked = []
        for guests in (mock.Mock(here=lambda: True, for_mind=lambda: "손님", heard=lambda lines: list(lines)), None):
            for template in ("schedule", "research"):
                a = self.make(roles=Told(**{**PLAN, "template": template}), diary=cc.Diary(), agent=FakeAgent(), memory=FakeMemory())
                session = self.phone(a)
                session.context |= {"guests": guests} if guests else {}
                run(self.say(a, session, WORDS, settle=0.2))
                self.assertEqual("직접 읽은 회의" in str(a.roles.minds), guests is None)
                if guests:
                    self.assertEqual(self.there.asked, [])
                self.assertNotIn("SECRET", str(a.roles.minds) + str(a.stage.sent) + str(session.context))

    def test_no_secret_reaches_the_agent(self):
        self.sign_in()
        broker = SimpleNamespace(spec={"means": ["company_mail", "company"]}, reach=set(private_read.TOOLS))
        look = lambda tool, given: agent_box.Broker.look(broker, tool, given)
        said = look("mail_search", {}) + look("calendar_events", {})
        self.assertIn("직접 읽은 회의", said)
        self.there.live.clear()
        self.there.access.clear()
        with quiet_microsoft(), quiet(), mock.patch.object(company.log, "warning"), mock.patch.object(cr, "there", lambda: False), self.assertRaises(Refused) as caught:
            look("mail_search", {})
        self.assertNotIn("SECRET", said + str(caught.exception))


if __name__ == "__main__":
    unittest.main()
