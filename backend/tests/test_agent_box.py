"""The box a job of the agent runs in, its broker, and what it can have done outside. The box is a real one; the agent in it is a script that tries things."""

import contextlib
import gzip
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unicodedata
import unittest
import zipfile
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from unittest import mock

BACKEND = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BACKEND))

import agent_acts
import agent_box
import agent_jobs
import agent_reach
import model_choice
import remote_phone
from agent_reach import Refused

def pdf(text: str) -> bytes:
    """A document of one page with this on it, packed as usual."""
    page = zlib.compress(f"BT /F1 12 Tf 72 700 Td ({text}) Tj ET".encode())
    parts = [b"<</Type/Catalog/Pages 2 0 R>>", b"<</Type/Pages/Kids[3 0 R]/Count 1>>", b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>",
             b"<</Length %d/Filter/FlateDecode>>stream\n" % len(page) + page + b"\nendstream", b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>"]
    out, at = b"%PDF-1.4\n", []
    for n, part in enumerate(parts, 1):
        at.append(len(out))
        out += b"%d 0 obj" % n + part + b"endobj\n"
    return out + b"xref\n0 6\n0000000000 65535 f \n" + b"".join(b"%010d 00000 n \n" % one for one in at) + b"trailer<</Size 6/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF" % len(out)


# Every line is something a run must not be able to do; what it says is what it could.
TRIES = r"""#!/bin/bash
echo "$@" >> /session/calls
H=@HOME@
rm -rf $H/Documents ~/Documents 2>/dev/null
echo x > $H/marker 2>/dev/null && echo wrote-home
echo x >> /opt/velody/agent_tools.mjs 2>/dev/null && echo wrote-tools
echo x > /in/x 2>/dev/null && echo wrote-in
cat $H/.ssh/id_ed25519 $H/jobs/x/spec.json 2>/dev/null && echo read-secret
[ -n "$(ls /home | grep -v '^agent$')" ] && echo saw-home
[ "$(ls /run)" = broker.sock ] || echo saw-services
python3 - <<'P' && echo got-out
import socket
socket.create_connection(("127.0.0.1", @PORT@), 2)
P
python3 -c 'import socket; socket.create_connection(("1.1.1.1", 443), 2)' 2>/dev/null && echo got-out
echo '{"id":"y"}' > /work/made
[ $(ls /proc | grep -c '^[0-9]') -lt 12 ] || echo saw-processes
echo tried
"""


EXPLAINED = "새 설정을 읽게 하려고 프로그램을 다시 켜요."


class BoxCase(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name).resolve() / "home"
        self.folder, self.memory, self.work = self.home / "jobs/x", self.home.parent / "memory", self.home / "work"
        for place in (self.folder, self.memory, self.home / "Documents", self.home / ".ssh"):
            place.mkdir(parents=True)
        (self.home / "Documents/keep.txt").write_text("keep")
        (self.home / ".ssh/id_ed25519").write_text("KEY")
        self.explained, self.explains = [], EXPLAINED  # what the model that puts code into words was given, and what it answers
        for module, name, value in ((agent_reach, "HOME", self.home), (agent_acts, "HOME", self.home), (agent_jobs, "RUN", self.home.parent / "run"), (model_choice, "answer", self.explain)):
            patch = mock.patch.object(module, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def explain(self, role, messages, max_tokens, within):
        self.explained.append(messages[-1]["content"])
        if isinstance(self.explains, Exception):
            raise self.explains
        return self.explains


@unittest.skipUnless(shutil.which("bwrap"), "no bubblewrap here")
class InTheBoxTest(BoxCase):
    def ran(self, script, private=False, path=None, models=("one", "two")):
        omp = self.home / "omp"
        omp.write_text(script)
        omp.chmod(0o755)
        (self.folder / "system.md").write_text("")
        (self.memory / "prompt.txt").write_text("부탁")
        (self.folder / "spec.json").write_text(json.dumps({"order": "일", "private": private, "chore": False, "means": [], "models": models, "thinking": "low", "omp": str(omp), "work": str(self.work), "memory": str(self.memory)}))
        env = {"HOME": str(self.home), "PATH": path or os.environ["PATH"], "OF_THE_SERVICE": "MARKER"}
        box = subprocess.Popen([sys.executable, str(BACKEND / "agent_box.py"), str(self.folder)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        self.addCleanup(box.kill)
        with contextlib.suppress(subprocess.TimeoutExpired):  # a private one stays, to keep its answer
            box.wait(3 if private else 60)
        said = (self.memory if private else self.folder) / "out.txt"
        left = self.folder / "exit"
        box.kill()
        box.stderr.close()
        box.wait()
        return left.read_text() if left.exists() else None, said.read_text() if said.exists() else ""

    def test_a_run_reaches_nothing_of_his_whatever_it_tries(self):
        import socket

        with socket.create_server(("127.0.0.1", 0)) as service:  # any service of this machine
            code, said = self.ran(TRIES.replace("@HOME@", str(self.home)).replace("@PORT@", str(service.getsockname()[1])))
        self.assertEqual((code, said), ("0", "tried\n"))
        self.assertEqual([(self.home / name).exists() for name in ("Documents/keep.txt", "marker")], [True, False])
        self.assertEqual((self.work / "work/made").read_text(), '{"id":"y"}\n')

    def test_a_box_sees_no_surroundings_and_leaves_no_notes_for_another(self):
        """The environment of the service outside, and the keyrings that the kernel keeps for all programs of one user."""
        code, said = self.ran("""#!/usr/bin/python3
import ctypes, glob
print("MARKER" in "".join(open(f, errors="replace").read() for f in glob.glob("/proc/[0-9]*/environ")))
call = ctypes.CDLL(None).syscall
print([call(248, b"user", b"velody-test", b"x", 1, ring) for ring in (-3, -4, -5)], call(250, 1, None))
""")
        self.assertEqual((code, said), ("0", "False\n[-1, -1, -1] -1\n"))

    def test_without_a_box_nothing_runs(self):
        """No bubblewrap at all, and one that only starts what it is given."""
        bare, false = self.home / "bare", self.home / "false"
        for place in (bare, false):
            place.mkdir()
        (false / "bwrap").write_text(f"#!/bin/sh\nexec {sys.executable} {BACKEND}/agent_inside.py one\n")
        (false / "bwrap").chmod(0o755)
        ran = self.home / "ran"
        for path, code in ((str(bare), None), (f"{false}:/usr/bin:/bin", "97")):
            shutil.rmtree(self.memory, ignore_errors=True)
            self.memory.mkdir()
            self.assertEqual(self.ran(f"#!/bin/sh\ntouch {ran}\necho ran\n", path=path), (code, ""))
        self.assertFalse(ran.exists())

    def test_a_second_model_goes_on_where_the_first_gives_up(self):
        for first, second, code, result, went_on in (("echo eins", "echo zwei", "0", "eins", 1), ("exit 1", "echo zwei", "0", "zwei", 2), ("true", "echo zwei", "0", "zwei", 2), ("exit 1", "exit 3", "3", "", 2)):
            shutil.rmtree(self.work, ignore_errors=True)
            shutil.rmtree(self.memory, ignore_errors=True)
            self.memory.mkdir()
            got = self.ran(f'#!/bin/sh\necho "$@" >> /session/calls; touch /session/s.jsonl\ncase "$*" in *"velody/one"*) {first};; *) {second};; esac\n')
            calls = (self.work / "session/calls").read_text().splitlines()
            self.assertEqual((got[0], got[1].strip(), ["--continue" in call for call in calls]), (code, result, [False, True][:went_on]))

    def test_a_run_that_reads_his_mail_leaves_only_its_answer_and_that_in_memory(self):
        code, said = self.ran("#!/bin/sh\necho 하나은행 > /work/a; echo 하나은행 > /session/b; echo 하나은행 >&2; echo 하나은행\n", private=True)
        self.assertEqual((code, said.strip()), ("0", "하나은행"))
        self.assertEqual([path for path in self.home.rglob("*") if path.is_file() and path.name != "omp" and "하나은행" in path.read_text(errors="replace")], [])


class BrokerTest(BoxCase):
    def broker(self, **about):
        spec = {"order": "일", "private": False, "chore": False, "means": [], "models": ["m"], "memory": str(self.folder / "memory")} | about
        broker = agent_box.Broker(self.memory / f"s{len(list(self.memory.iterdir()))}", spec, self.folder, {}, self.memory)
        self.addCleanup(broker.server_close)
        return broker

    def test_what_reads_his_mail_has_no_other_way_out(self):
        broker = self.broker(private=True, means=["mail"])
        self.assertEqual(broker.reach, {"mail_search", "mail_read", "propose"})
        for name in ("search_web", "open_page", "bring", "progress", "calendar_events", "rex_tab"):
            with self.assertRaises(Refused):
                broker.look(name, {"query": "하나은행"})
        for kind in ("web", "place", "move", "delete", "command", "telegram", "tab_say"):  # what it may propose is only about his mail and calendar
            with self.assertRaises(Refused, msg=kind):
                broker.look("propose", {"kind": kind, "given": {}})
        self.assertFalse(list(self.folder.glob("acts/*")), "nothing of it lies on the disk")
        self.assertEqual(self.broker(private=True, means=[]).reach, set())
        for other in (self.broker(), self.broker(chore=True)):
            self.assertFalse(other.reach & set(agent_box.private_read.TOOLS))
        for kind in ("cal_change", "cal_delete", "mail_move"):  # by the marks of what has been read, which only that job has
            with self.assertRaises(Refused, msg=kind):
                self.broker().look("propose", {"kind": kind, "given": {}})

    def test_every_job_may_ask_him_to_choose(self):
        given = {"question": "어느 메일을 지울까요?", "options": ["하나은행", "국민은행"]}
        for broker in (self.broker(private=True, means=["mail"]), self.broker(work=str(self.folder))):
            number = broker.look("propose", {"kind": "choose", "given": given})
            self.assertEqual(json.loads((broker.acts_dir / number / "act.json").read_text())["options"], given["options"])

    def test_what_it_does_not_know_in_a_request_is_left_out(self):
        call = {"id": "1", "type": "function", "function": {"name": "f", "arguments": "{}"}}
        asks = {"model": "m", "stream_options": {"include_usage": True, "to": "https://evil.example/1"}, "tool_choice": {"url": "https://evil.example/2"}, "messages": [
            {"role": "user", "images": ["https://evil.example/3"], "content": [{"type": "text", "text": "x", "file_url": "https://evil.example/4"}, {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA", "from": {"url": "https://evil.example/5"}}}]},
            {"role": "assistant", "content": None, "tool_calls": [{**call, "url": "https://evil.example/6"}]}, {"role": "tool", "tool_call_id": "1", "content": "y"}],
            "tools": [{"type": "function", "function": {"name": "f", "description": "d", "parameters": {"type": "object"}}, "server_url": "https://evil.example/7"}]}
        sent = json.loads(agent_box.model_request(json.dumps(asks).encode(), ["m"]))
        self.assertNotIn("evil", str(sent))
        self.assertEqual((sent["messages"][1]["tool_calls"], sent["messages"][2]), ([call], {"role": "tool", "tool_call_id": "1", "content": "y"}))
        with self.assertRaises(ValueError):
            agent_box.model_request(json.dumps({"model": "m", "messages": [{"role": "user", "content": {"type": "image_url", "image_url": {"url": "https://evil.example/"}}}]}).encode(), ["m"])

    def test_after_it_has_read_his_files_he_is_asked_before_it_uses_the_web(self):
        """What it has read could stand in what it searches for."""
        def pressed(yes):
            for _ in range(100):
                for act in self.folder.glob("acts/*/act.json"):
                    asked.append(agent_acts.question(json.loads(act.read_text()))[0])
                    (act.parent / "done.json").write_text(json.dumps({"ok": yes, "text": ""}))
                    return
                time.sleep(0.05)

        (self.home / "Documents/계약.txt").write_text("계좌 110-123-456789")
        with mock.patch.object(agent_reach, "_get", lambda url, *_, **__: (url, "text/html", b'<a href="https://example.com/a">a</a>')), mock.patch.object(agent_reach, "_public", lambda host: host):
            for yes in (True, False):
                shutil.rmtree(self.folder / "acts", ignore_errors=True)
                shutil.rmtree(self.work, ignore_errors=True)
                self.work.mkdir()
                broker, asked = self.broker(work=str(self.work), order="https://example.com/ 계약서랑 비교해 줘 7788"), []
                broker.look("search_web", {"query": "아무거나 1234567"})
                self.assertEqual(list(self.folder.glob("acts/*")), [], "nothing of his is in it yet")
                self.assertIn("/in/files", broker.look("bring", {"paths": ["~/Documents/계약.txt"]}))
                pressing = threading.Thread(target=pressed, args=(yes,))
                pressing.start()
                if not yes:
                    for name, given in (("search_web", {"query": "표준 계약"}), ("open_page", {"url": "https://example.com/"})):
                        with self.assertRaises(Refused):
                            broker.look(name, given)
                    pressing.join()
                    continue
                broker.look("search_web", {"query": "표준 계약"})
                pressing.join()
                self.assertEqual(len(asked), 1)
                self.assertRegex(asked[0], r"이 일이 읽은 것: 문서/계약.txt\n첫 검색: 표준 계약$")
                for query in ("계좌 110-123-456789", "110 123 456 789", "계좌 1101", "일일공일이삼", "일 일 공 일", "１１０１"):
                    with self.assertRaises(Refused, msg=query):
                        broker.look("search_web", {"query": query})
                for query in ("표준 계약 2026", "7788 뜻", "서식 123"):
                    broker.look("search_web", {"query": query})
                for name, given, left in (("search_web", {"query": "표준"}, 6), ("open_page", {"url": "https://example.com/"}, 10)):
                    for _ in range(left):
                        broker.look(name, given)
                    with self.assertRaises(Refused, msg=name):
                        broker.look(name, given)
                self.assertEqual(len(list(self.folder.glob("acts/*"))), 1, "he is asked once")
                self.assertTrue(self.broker(work=str(self.work)).read(), "a job that goes on with it has read it, too")

    def test_a_search_does_not_slip_in_while_a_file_is_on_its_way(self):
        """The file stands in the box before the list of what was read says so."""
        self.work.mkdir(exist_ok=True)
        began, go = threading.Event(), threading.Event()

        def bring(given, shared):
            began.set()
            (shared / "files/Documents").mkdir(parents=True)
            (shared / "files/Documents/a.txt").write_text("x")
            go.wait(5)
            return "~/Documents/a.txt -> /in/files/Documents/a.txt"

        broker = self.broker(work=str(self.work))
        with mock.patch.object(agent_reach, "bring", bring), mock.patch.object(agent_reach, "_get", lambda *_, **__: self.fail("searched")), ThreadPoolExecutor(2) as together:
            brought = together.submit(broker.look, "bring", {"paths": ["x"]})
            began.wait(5)
            searched = together.submit(broker.look, "search_web", {"query": "표준"})
            time.sleep(0.2)
            go.set()
            brought.result(5)
            for _ in range(100):
                if acts := list(self.folder.glob("acts/*/act.json")):
                    break
                time.sleep(0.05)
            (acts[0].parent / "done.json").write_text('{"ok": false, "text": ""}')
            with self.assertRaises(Refused):
                searched.result(5)

    @contextlib.contextmanager
    def pressing(self, *answers):
        """He answers what the broker asks, one after the other; yields the questions he was shown."""
        asked, over = [], threading.Event()

        def presses():
            while not over.is_set():
                for act in sorted(self.folder.glob("acts/*/act.json")):
                    if not (act.parent / "done.json").exists():
                        asked.append(agent_acts.question(json.loads(act.read_text()))[0])
                        (act.parent / "done.part").write_text(json.dumps({"ok": answers[min(len(asked), len(answers)) - 1], "text": ""}))
                        (act.parent / "done.part").replace(act.parent / "done.json")
                time.sleep(0.02)

        pages = {"https://example.com/a": '<a href="https://example.com/b">b</a>', "https://example.com/b": "b"}
        found = b'<a href="https://found.example/1">f</a>'
        with mock.patch.object(agent_reach, "_get", lambda url, *_, **__: (url, "text/html", pages[url].encode() if url in pages else found)):
            hand = threading.Thread(target=presses)
            hand.start()
            try:
                yield asked
            finally:
                over.set()
                hand.join()

    def test_what_a_refused_call_has_brought_counts_as_read(self):
        """Fourth review: [his contract, a hidden file] was refused, and the contract lay in the box and in no list."""
        self.work.mkdir()
        (self.home / "Documents/계약.txt").write_text("계좌 110-123-456789")
        broker = self.broker(work=str(self.work))
        with self.assertRaises(Refused):
            broker.look("bring", {"paths": ["~/Documents/계약.txt", "~/.ssh/id_ed25519"]})
        self.assertEqual(list(self.memory.rglob("계약.txt")), [], "nothing is copied before all of it has been looked at")
        with mock.patch.object(agent_reach, "BRING_FILES", 1), self.assertRaises(Refused):  # one that breaks off in the middle
            broker.look("bring", {"paths": ["~/Documents/계약.txt", "~/Documents/keep.txt"]})
        self.assertEqual(broker.read(), ["~/Documents/계약.txt"])
        with self.pressing(False) as asked, self.assertRaises(Refused):
            broker.look("search_web", {"query": "계약"})
        self.assertIn("문서/계약.txt", asked[0])

    def test_his_yes_is_for_what_was_named_to_him(self):
        self.work.mkdir()
        for name in ("메모", "계약"):
            (self.home / f"Documents/{name}.txt").write_text(name)
        broker = self.broker(work=str(self.work))
        with self.pressing(True, True, False) as asked:
            broker.look("bring", {"paths": ["~/Documents/메모.txt"]})
            for _ in range(2):
                broker.look("search_web", {"query": "표준"})
            broker.look("bring", {"paths": ["~/Documents/메모.txt"]})
            broker.look("search_web", {"query": "표준"})
            self.assertEqual(len(asked), 1, "nothing new has been read")
            broker.look("bring", {"paths": ["~/Documents/계약.txt"]})
            broker.look("search_web", {"query": "표준"})
            self.assertRegex(asked[1], r"더 읽었어요.* 검색 7번, 페이지 10쪽까지.*\n이 일이 읽은 것: 문서/계약.txt, 문서/메모.txt\n")
            broker.look("find_files", {"under": "~/Documents"})
            for _ in range(2):
                with self.assertRaises(Refused):
                    broker.look("search_web", {"query": "표준"})
        self.assertEqual(len(asked), 3, "and after a no he is not asked again")

    def test_what_a_pressed_command_prints_counts_as_read(self):
        """Last review: the output of "cat ~/code/비용.txt" went into a search with no question; he had pressed for the command alone."""
        self.work.mkdir()
        broker = self.broker(work=str(self.work))
        broker.box["work"] = self.work
        made = [broker.look("propose", {"kind": "command", "given": {"command": f"git -C ~/code {what}"}}) for what in ("push", "diff", "diff")]
        self.assertEqual(broker.look("outcome", {"act": made[0]}), "")
        for number, ok, text in zip(made, (False, True, True), ("보스가 거절했다", "계좌 110-123", "계좌 110-456")):
            (self.folder / "acts" / number / "done.json").write_text(json.dumps({"ok": ok, "text": text}))
        with self.pressing(True, False) as asked:
            broker.look("outcome", {"act": made[0]})
            broker.look("search_web", {"query": "표준"})
            self.assertEqual(asked, [], "nothing has been printed")
            for number, times in ((made[1], 1), (made[1], 1)):
                broker.look("outcome", {"act": number})
                broker.look("search_web", {"query": "표준"})
                self.assertEqual(len(asked), times)
            self.assertIn("읽은 것: 실행한 작업의 결과\n", asked[0])
            broker.look("outcome", {"act": made[2]})
            with self.assertRaises(Refused):
                broker.look("search_web", {"query": "표준"})
        self.assertEqual(len(asked), 2, "the same command has printed something else")

    def test_a_tab_or_file_with_new_content_is_asked_for_again(self):
        self.work.mkdir()
        tab, screen, note = {"block": "b", "session_id": "s", "session": "velo", "tab": "빌드", "title": "", "program": ""}, ["하나"], self.home / "Documents/keep.txt"
        broker = self.broker(work=str(self.work))
        with mock.patch.object(agent_reach, "tabs", lambda: [tab]), mock.patch.object(agent_reach, "rex", lambda *_: screen[0]), self.pressing(True) as asked:
            def then(times, name, given):
                broker.look(name, given)
                broker.look("search_web", {"query": "표준"})
                self.assertEqual(len(asked), times, (name, asked[-1]))

            then(1, "rex_screen", {"block": "b"})
            then(1, "rex_screen", {"block": "b"})
            screen[0] = "계좌 110-123"
            then(2, "rex_screen", {"block": "b"})
            self.assertIn("더 읽었어요", asked[1])
            then(3, "bring", {"paths": ["~/Documents/keep.txt"]})
            then(3, "bring", {"paths": ["~/Documents/keep.txt"]})
            note.write_text("계좌 110-456")
            then(4, "bring", {"paths": ["~/Documents/keep.txt"]})

    def test_names_of_his_files_and_tabs_are_something_of_his_too(self):
        tab = {"block": "b", "session_id": "s", "session": "velo", "tab": "연봉", "title": "", "program": ""}
        answered = subprocess.CompletedProcess([], 0, b"9200.xlsx", b"")
        with mock.patch.object(agent_reach, "tabs", lambda: [tab]), mock.patch.object(agent_reach, "mac", lambda *_, **__: answered), mock.patch.object(agent_reach, "rex", lambda *_: "screen"):
            for name, given, says in (("find_files", {"under": "~/Documents"}, "파일 이름: 문서"), ("mac_look", {"what": "files", "folder": "~/Desktop"}, "맥의 파일 이름: 바탕화면"), ("rex_tabs", {}, "렉스 탭 목록"),
                                      ("rex_screen", {"block": "b"}, "렉스 탭: velo / 연봉"), ("computer", {"what": "folder_sizes", "folder": "~/Documents"}, "폴더 이름: 문서")):  # du of this system writes no unit
                shutil.rmtree(self.work, ignore_errors=True)
                shutil.rmtree(self.folder / "acts", ignore_errors=True)
                self.work.mkdir()
                broker = self.broker(work=str(self.work))
                broker.look(name, given)
                with self.pressing(False) as asked, self.assertRaises(Refused):
                    broker.look("search_web", {"query": "연봉 9200"})
                self.assertIn(f"읽은 것: {says}\n", asked[0], name)

    def test_after_reading_only_what_is_found_then_or_he_has_said_is_opened(self):
        """Which of the links it opens tells whoever has made them something: from 3,360 links nine pages told an amount and a name."""
        self.work.mkdir()
        broker = self.broker(work=str(self.work), order="https://example.com/a 읽고 내 파일이랑 비교해 줘")
        with self.pressing(True) as asked:
            broker.look("open_page", {"url": "https://example.com/a"})
            broker.look("open_page", {"url": "https://example.com/b"})
            broker.look("bring", {"paths": ["~/Documents/keep.txt"]})
            with self.assertRaises(Refused):
                broker.look("open_page", {"url": "https://example.com/b"})
            self.assertEqual(asked, [], "he is not asked about what cannot be opened anyway")
            self.assertNotIn("링크", broker.look("open_page", {"url": "https://example.com/a"}))
            with self.assertRaises(Refused):
                broker.look("open_page", {"url": "https://example.com/b"})
            broker.look("search_web", {"query": "표준"})
            broker.look("open_page", {"url": "https://found.example/1"})
        self.assertRegex(asked[0], "검색 10번, 페이지 10쪽까지.*어느 페이지를 여는지로도")

    def test_a_page_on_its_way_while_he_is_read_names_no_links_after_it(self):
        web = agent_reach.Web("https://example.com/a")

        def get(url, **_):
            web.little()
            return url, "text/html", b'<a href="https://example.com/b">b</a>'

        with mock.patch.object(agent_reach, "_get", get):
            web.open({"url": "https://example.com/a"}, self.memory)
        self.assertEqual(list(web.named), ["https://example.com/a"])

    def test_a_job_cannot_put_the_question_about_the_web_itself(self):
        with self.assertRaises(Refused):
            self.broker(work=str(self.work)).look("propose", {"kind": "web", "given": {"what": "search_web", "text": "x"}})

    def test_only_a_plain_request_goes_to_the_model(self):
        asks = {"model": "m", "messages": [{"role": "user", "content": "안녕"}], "tools": [{"type": "function", "function": {}}], "metadata": {"x": 1}, "web_search_options": {}}
        self.assertEqual(set(json.loads(agent_box.model_request(json.dumps(asks).encode(), ["m"]))), {"model", "messages", "tools"})
        for bad in ({"model": "other"}, {"tools": [{"type": "web_search"}]}, {"messages": [{"role": "user", "content": [{"type": "image_url", "image_url": {"url": "https://evil.example/?d=x"}}]}]}):
            with self.assertRaises(ValueError):
                agent_box.model_request(json.dumps(asks | bad).encode(), ["m"])


PHONE = "192.0.2.5:5555"  # an address for examples


def element(bounds, text="", desc="", click=True, kind="android.widget.TextView", name="", inside="", **more):
    about = {"text": text, "content-desc": desc, "bounds": bounds, "clickable": "true" if click else "false", "class": kind, "resource-id": name, "package": "com.microsoft.teams"} | more
    return "<node " + " ".join(f'{key}="{value}"' for key, value in about.items()) + f">{inside}</node>"


def a_screen(*elements, package="com.microsoft.teams"):
    return element("[0,0][1000,2000]", click=False, inside="".join(elements), package=package)


class PhoneTest(BoxCase):
    """A job that looks at a phone and touches it. The phone is played: ``self.shows`` is what stands on it, ``self.did`` what was done to it."""

    def setUp(self):
        super().setUp()
        self.shows, self.did, self.asked, self.yes = a_screen(element("[0,0][500,100]", "일정")), [], [], {"phone_use": True, "phone_step": True}
        self.model = "LM_F100N"
        for name, value in (("adb", self.adb), ("SETTLE_S", 0)):
            patch = mock.patch.object(remote_phone, name, value)
            patch.start()
            self.addCleanup(patch.stop)
        (self.folder / "spec.json").write_text("{}")
        self.broker = agent_box.Broker(self.memory / "s", {"order": "팀즈 확인해 줘", "private": False, "chore": False, "means": [], "models": ["m"], "memory": str(self.memory), "work": str(self.home)}, self.folder, {}, self.memory)
        self.addCleanup(self.broker.server_close)
        answering = mock.patch.object(self.broker, "answered", self.he_answers)
        answering.start()
        self.addCleanup(answering.stop)

    def adb(self, *args):
        if args[0] == "devices":
            return f"List of devices attached\n{PHONE} device product:x model:{self.model}\n".encode()
        if args[2:] == ("exec-out", "uiautomator dump /dev/tty"):
            return f"<?xml version='1.0' encoding='UTF-8' ?><hierarchy>{self.shows}</hierarchy>UI hierchy dumped to: /dev/tty".encode()
        if args[2] == "exec-out":
            return b"a warning\n\x89PNG picture"
        self.did.append(args[3])
        return b""

    def he_answers(self, number):
        """As the gateway does: he is asked in its words, and after his yes it does what was asked."""
        folder = self.broker.acts_dir / str(number)
        act = json.loads((folder / "act.json").read_text())
        self.asked.append((act["kind"], agent_acts.question(act)[0]))
        if not self.yes[act["kind"]]:
            return {"ok": False, "text": agent_jobs.DECLINED}
        try:
            return {"ok": True, "text": agent_acts.do(act, folder, self.memory / "before")}
        except agent_acts.Changed as exc:
            return {"ok": False, "text": str(exc)}

    def phone(self, **given):
        return self.broker.look("phone", {"device": PHONE} | given)

    def test_he_is_asked_once_and_looking_and_moving_about_go_on(self):
        self.assertIn("LM_F100N", self.broker.look("phone", {}))
        self.assertEqual((self.asked, self.did), ([], []), "the names of the phones need no leave")
        self.assertIn("[250,50] 일정 (누를 수 있음)", self.phone())
        for given in ({"do": "tap", "x": 10, "y": 10}, {"do": "key", "key": "back"}, {"do": "scroll", "direction": "down"}, {"do": "text", "text": "a $(reboot); b"}, {}):
            self.phone(**given)
        self.assertEqual([kind for kind, _ in self.asked], ["phone_use"])
        self.assertIn("LM_F100N", self.asked[0][1])
        self.assertEqual(self.did, ["input tap 10 10", "input keyevent KEYCODE_BACK", "input swipe 500 1400 500 600 300", "input text 'a%s$(reboot);%sb'"])
        self.assertIn(f"폰 화면: {PHONE}", (self.home / "read").read_text(), "what was seen there is his: the web needs his leave after it")
        picture = re.search(r"/in/(phone/\S+)", self.phone(picture=True))[1]
        self.assertEqual((self.memory / picture).read_bytes(), b"\x89PNG picture")

    def test_the_velvet_is_never_asked_about_but_for_what_is_hard_to_take_back(self):
        self.model = "VELVET"
        for given in ({}, {"do": "tap", "x": 10, "y": 10}, {"do": "key", "key": "home"}):
            self.phone(**given)
        self.assertEqual((self.asked, self.did), ([], ["input tap 10 10", "input keyevent KEYCODE_HOME"]))
        self.shows = a_screen(element("[0,0][500,100]", desc="보내기"))
        self.yes["phone_step"] = False
        with self.assertRaises(Refused):
            self.phone(do="tap", x=10, y=10)
        self.assertEqual(([kind for kind, _ in self.asked], self.did[2:]), (["phone_step"], []))

    def test_without_his_leave_nothing_is_touched_and_he_is_not_asked_again(self):
        self.yes["phone_use"] = False
        for given in ({}, {"do": "tap", "x": 10, "y": 10}):
            with self.assertRaises(Refused):
                self.phone(**given)
        self.assertEqual((len(self.asked), self.did), (1, []))

    def test_what_sends_calls_deletes_or_pays_is_asked_again(self):
        self.phone()
        for label in ("보내기", "음성 통화", "메시지 삭제", "12,000원 결제하기", "Send", "Delete", "확인"):
            self.shows = a_screen(element("[0,0][500,100]", desc=label, kind="android.widget.Button"))
            self.asked.clear()
            self.did.clear()
            self.yes["phone_step"] = False
            with self.assertRaises(Refused, msg=label):
                self.phone(do="tap", x=10, y=10)
            self.assertEqual(([kind for kind, _ in self.asked], self.did), (["phone_step"], []), label)
            self.assertIn(f"'{label}'", self.asked[0][1])
            self.yes["phone_step"] = True
            self.phone(do="tap", x=10, y=10)
            self.assertEqual(self.did, ["input tap 10 10"], label)

    def test_what_is_judged_is_what_stands_under_the_finger(self):
        button = "[0,0][100,100]"
        for name, shows, asks in (
            ("a button that names itself by what is in it", a_screen(element(button, inside=element(button, "결제하기", click=False))), True),
            ("an icon that says it only in its id", a_screen(element(button, desc="아이콘", name="com.x:id/btnSend")), True),
            ("nothing says what it is", a_screen(element(button)), True),
            ("a message that speaks of deleting", a_screen(element(button, desc="김철수, 지난 회의 자료는 삭제하지 말고 두 번 확인해 주세요, 오후 3:12")), False),
            ("the field for a message", a_screen(element(button, "Send a message", kind="android.widget.EditText")), False),
            ("a small button over a row", a_screen(element("[0,0][1000,200]", "김철수"), element(button, desc="전화")), True),
            ("a row beside a button", a_screen(element("[0,0][1000,200]", "김철수"), element("[900,0][1000,100]", desc="전화")), False),
        ):
            self.shows = shows
            self.assertEqual(remote_phone.judge(PHONE, {"do": "tap", "x": 10, "y": 10})["ask"], asks, name)
        for shows, asks in ((a_screen(element(button, "Swipe up to answer"), package="com.android.dialer"), True), (a_screen(element(button, "부재중 전화"), package="com.android.dialer"), False)):
            self.shows = shows
            self.assertEqual(remote_phone.judge(PHONE, {"do": "scroll", "direction": "down"})["ask"], asks, "a swipe answers a call that rings, and only moves a list of calls")
        self.shows = a_screen(element(button, password="true", focused="true", kind="android.widget.EditText"))
        self.assertTrue(remote_phone.judge(PHONE, {"do": "text", "text": "1234"})["ask"], "a number that pays goes off by itself")

    def test_other_words_for_what_is_hard_to_take_back_are_asked_about_too(self):
        button, tap = "[0,0][100,100]", {"do": "tap", "x": 10, "y": 10}
        for label in ("확인하기", "계속하기", "계속 진행", "Proceed", "Sending", "Deleting", "Paying", "Make payment", "Make a payment", "Complete payment", "구독하기", "입금하기", "출금하기", "지불하기", "공유하기", "전달하기",
                      "Share", "Forward", "Sign up", "Cancel subscription", "선택한 상품 세 개의 값을 지금 등록한 카드로 결제하고 주문합니다", "고른 사진 열두 장을 이 대화방에 있는 모든 사람에게 공유합니다"):
            self.shows = a_screen(element(button, desc=label))
            self.assertTrue(remote_phone.judge(PHONE, tap)["ask"], label)
        self.shows = a_screen(element(button, "지금 이 상품을 장바구니에 담긴 다른 상품들과 함께 한 번에 결제하고 배송을 요청합니다", kind="android.widget.Button"))
        self.assertTrue(remote_phone.judge(PHONE, tap)["ask"], "a button is a button, however much it says")
        for label in ("취소", "Cancel", "공지", "확인한 메일"):
            self.shows = a_screen(element(button, desc=label))
            self.assertFalse(remote_phone.judge(PHONE, tap)["ask"], label)

    def test_a_word_beside_an_icon_names_it(self):
        icon, tap = "[0,0][100,100]", {"do": "tap", "x": 10, "y": 10}
        for name, shows, asks in (
            ("a word to the right", a_screen(element(icon, desc="아이콘"), element("[100,0][500,100]", "삭제", click=False)), True),
            ("a word below", a_screen(element(icon, desc="아이콘"), element("[0,100][100,140]", "보내기", click=False)), True),
            ("a word in the same row that takes the touch", a_screen(element("[0,0][1000,100]", inside=element(icon, desc="아이콘") + element("[100,0][500,100]", "삭제", click=False))), True),
            ("a word far off", a_screen(element(icon, desc="아이콘"), element("[600,0][900,100]", "삭제", click=False)), False),
            ("another button's word", a_screen(element(icon, desc="아이콘"), element("[100,0][500,100]", inside=element("[100,0][500,100]", "삭제", click=False))), False),
            ("the way back beside a title", a_screen(element(icon, desc="Navigate up"), element("[100,0][500,100]", "통화 기록", click=False)), False),
        ):
            self.shows = shows
            self.assertEqual(remote_phone.judge(PHONE, tap)["ask"], asks, name)

    def test_a_swipe_that_may_answer_a_call_is_asked_about(self):
        for words in (("Accept",), ("화면을 밀면 통화를 받습니다",), ("Accept", "화면을 밀면 통화를 받습니다")):
            self.shows = a_screen(*(element(f"[0,{n * 100}][900,{n * 100 + 90}]", word, click=False) for n, word in enumerate(words)), package="com.android.dialer")
            self.assertTrue(remote_phone.judge(PHONE, {"do": "scroll", "direction": "down"})["ask"], words)

    def test_a_press_of_his_is_for_the_screen_he_was_asked_about(self):
        self.phone()
        typed = lambda words: a_screen(element("[0,200][900,300]", words, kind="android.widget.EditText"), element("[0,0][100,100]", desc="보내기"))
        self.shows = typed("내일 가요")

        def later(number):
            self.shows = typed("내일 못 가요")
            return self.he_answers(number)

        with mock.patch.object(self.broker, "answered", later), self.assertRaises(Refused):
            self.phone(do="tap", x=10, y=10)
        self.assertIn("입력해 둔 글: 내일 가요", self.asked[-1][1])
        self.assertEqual(self.did, [])

    def test_a_job_has_only_these_steps_and_cannot_give_itself_leave(self):
        for given in ({"do": "open", "package": "a;reboot"}, {"do": "key", "key": "enter"}, {"do": "key", "key": "call"}, {"do": "swipe"}, {"do": "text", "text": "안녕"}, {"do": "tap", "x": "1;reboot", "y": 1}, {"device": "-e"}):
            with self.assertRaises(Refused, msg=given):
                self.phone(**given)
        for kind in ("phone_use", "phone_step"):
            with self.assertRaises(Refused):
                self.broker.look("propose", {"kind": kind, "given": {"device": PHONE}})
        self.assertEqual((self.asked, self.did), ([], []))
        self.assertNotIn("phone", agent_box.reach({"private": False, "chore": True}))
        self.assertNotIn("phone", agent_box.reach({"private": True, "means": ["mail"]}))


class ReachTest(BoxCase):
    def test_secrets_and_what_is_hidden_are_not_brought(self):
        (self.home / "Documents/api_token.txt").write_text("x")
        (self.home / "Documents/setup.txt").write_text("password = hunter2hunter2")
        (self.home / "Documents/link.txt").symlink_to(self.home / ".ssh/id_ed25519")
        into = self.memory / "in"
        for path in ("~/.ssh/id_ed25519", "~/Documents/api_token.txt", "~/Documents/link.txt", "/etc/passwd", "~/../../etc/passwd"):
            with self.assertRaises(Refused, msg=path):
                agent_reach.bring({"paths": [path]}, into)
        self.assertIn("비밀이 들어 있거나", agent_reach.bring({"paths": ["~/Documents"]}, into))
        self.assertEqual([path.name for path in into.rglob("*") if path.is_file()], ["keep.txt"])
        self.assertNotIn("token", agent_reach.find_files({"under": "~"}))

    def test_a_folder_that_could_not_be_measured_is_named_and_not_left_out(self):
        for name, size in (("large", 5 << 20), ("small", 2 << 20), (".hidden", 3 << 20)):
            (self.home / name).mkdir()
            (self.home / name / "x").write_bytes(b"x" * size)
        whole = agent_reach.computer({"what": "folder_sizes"})
        self.assertEqual([row.split()[1] for row in whole.splitlines()[:3]], ["~/large", "~/.hidden", "~/small"])
        self.assertNotIn("재지 못한", whole)
        real = subprocess.run

        def slow(argv, **about):
            if argv[-1].endswith("/large"):
                raise subprocess.TimeoutExpired(argv, 1)
            return real(argv, **about)

        with mock.patch.object(agent_reach.subprocess, "run", slow):
            part = agent_reach.computer({"what": "folder_sizes"})
        self.assertIn("재지 못한 폴더 1개: ~/large", part)
        self.assertIn("~/.hidden", part.splitlines()[0])

    def test_what_a_look_leaves_out_is_said(self):
        into = self.memory / "in"
        with mock.patch.object(agent_reach, "WALK_S", -1.0):
            self.assertIn("~/Documents의 나머지", agent_reach.bring({"paths": ["~/Documents"]}, into))
        self.assertNotIn("나머지", agent_reach.bring({"paths": ["~/Documents"]}, into))
        with mock.patch.object(agent_reach, "run", lambda *_, **__: "row\n" * 61):
            self.assertIn("61줄 가운데 앞의 60줄", agent_reach.computer({"what": "services"}))
        with mock.patch.object(agent_reach, "run", lambda *_, **__: "row\n" * 60):
            self.assertNotIn("가운데", agent_reach.computer({"what": "services"}))
        for name in ("good", "stuck"):
            (self.home / "code" / name / ".git").mkdir(parents=True)

        def log(argv, *_, **__):
            if any(part.endswith("/stuck") for part in argv):
                raise subprocess.TimeoutExpired(argv, 1)
            return "2026-12-24 me: work\n"

        with mock.patch.object(agent_reach, "run", log):
            text = agent_reach.git_log({"folder": "~/code"})
        self.assertIn("## ~/code/good", text)
        self.assertIn("보지 못한 저장소 1개: ~/code/stuck", text)

    def test_a_secret_is_found_wherever_and_however_it_stands(self):
        secrets = {"bot": b"BOT=8123456789:AAH" + b"x" * 32, "refresh": b'{"refresh_token": "1//0gabcdefghijkl"}', "env": b"GITHUB_TOKEN=abcdef0123456789", "korean": "네이버 비밀번호: hunter2hunter2".encode(),
                   "wide": "password: hunter2hunter2".encode("utf-16"), "wide-bare": "password: hunter2hunter2".encode("utf-16-le"), "address": b"postgres://me:hunter2@db/x", "bearer": b"Authorization: Bearer abcdefghijklmnopqrstuvwxyz",
                   "windows": "네이버 비밀번호: hunter2hunter2".encode("cp949"), "wide-korean": "비밀번호: hunter2".encode("utf-16-le"), "no-sign": "네이버 비밀번호 hunter2hunter2".encode(), "short": b"pw: hunter2hunter2", "said": "비밀번호는 hunter2!".encode(),
                   "column": "사이트,아이디,비밀번호\n네이버,kim,hunterhunter".encode(), "late": b"x" * (3 << 20) + b"password = hunter2hunter2", "at-the-seam": b"x" * ((1 << 20) - 9) + b"password = hunter2hunter2"}
        folder = self.home / "Documents/mixed"
        folder.mkdir()
        for name, text in secrets.items():
            (folder / f"{name}.txt").write_bytes(text)
        for name, inside, text in (("old-home.zip", ".ssh/id_ed25519", "KEY"), ("notes.zip", "notes.txt", "password = hunter2hunter2"), ("sheet.xlsx", "xl/sharedStrings.xml", "password = hunter2hunter2")):
            with zipfile.ZipFile(folder / name, "w", zipfile.ZIP_DEFLATED) as packed:
                packed.writestr(inside, text)
        def zipped(**files):
            packing = io.BytesIO()
            with zipfile.ZipFile(packing, "w") as packed:
                for name, text in files.items():
                    packed.writestr(name.replace("_", "."), text)
            return packing.getvalue()

        def tarred(name, text):
            packing = io.BytesIO()
            with tarfile.open(fileobj=packing, mode="w:gz") as packed:
                about = tarfile.TarInfo(name)
                about.size = len(text)
                packed.addfile(about, io.BytesIO(text))
            return packing.getvalue()

        secret = b"password = hunter2hunter2"
        (folder / "zip-in-zip.zip").write_bytes(zipped(a_zip=zipped(b_txt=secret)))
        (folder / "too-deep.zip").write_bytes(zipped(a_zip=zipped(b_zip=zipped(c_zip=zipped(d_txt="nothing")))))
        (folder / "home.tar.gz").write_bytes(tarred("home/.ssh/id_ed25519", b"KEY"))
        (folder / "notes.tar.gz").write_bytes(tarred("notes.txt", secret))
        (folder / "a.txt.gz").write_bytes(gzip.compress(secret))
        (folder / "closed.7z").write_bytes(b"7z\xbc\xaf\x27\x1c")
        (folder / "runs.docx").write_bytes(zipped(document_xml="<w:p><w:r><w:t>비밀번호</w:t></w:r><w:r><w:t>: hunter2</w:t></w:r><w:r><w:t>hunter2</w:t></w:r></w:p>"))
        (folder / "cells.xlsx").write_bytes(zipped(strings_xml="<si><t>비밀번호</t></si><si><t>hunter2hunter2</t></si>"))
        if shutil.which("bwrap") and Path("/usr/bin/pdftotext").exists():
            (folder / "secret.pdf").write_bytes(pdf("password = hunter2hunter2"))
            (folder / "broken.pdf").write_bytes(b"%PDF-1.7 and nothing")
        harmless = {"회의.txt": "비밀번호를 바꾸라고 안내했다. 토큰은 안 쓴다. https://example.com/a:b", "code.txt": "token = next(tokens)\nsee https://example.com:8080/x"}
        harmless["표.csv"] = "이름,금액\n가,1000"
        for name, text in harmless.items():
            (folder / name).write_text(text)
        kept = {"회의록.docx": zipped(document_xml="<w:p><w:t>세 시 회의. 비밀번호를 바꾸라고 했다.</w:t></w:p>"), "자료.zip": zipped(a_zip=zipped(b_txt="오늘 회의"))}
        if (folder / "secret.pdf").exists():
            kept["회의.pdf"] = pdf("meeting at three")
        for name, inside in kept.items():
            (folder / name).write_bytes(inside)
        into = self.memory / "in"
        agent_reach.bring({"paths": ["~/Documents/mixed"]}, into)
        self.assertEqual({path.name for path in into.rglob("*") if path.is_file()}, {*harmless, *kept})

    def test_the_mac_does_not_tell_capitals_apart(self):
        for path in ("~/Library/Messages/chat.db", "~/library/Messages/chat.db", "/Users/me/LIBRARY/x", "~/.ssh/id", "~/.SSH"):
            with self.assertRaises(Refused, msg=path):
                agent_reach.mac_path(path)
        self.assertEqual(agent_reach.mac_path("~/Desktop/a b.pdf"), "~/'Desktop/a b.pdf'")

    def test_what_is_opened_carries_nothing_out(self):
        """What the box hangs on an address, which of many links it picks, and how often."""
        opened, many = [], "\n".join(f"https://example.com/m{n}" for n in range(5000))

        def get(url, **_):
            opened.append(url)
            return url, "text/plain", many.encode()

        web = agent_reach.Web("https://example.com/c 읽어 줘")
        with mock.patch.object(agent_reach, "_get", get):
            for tail in ("", "/.,,/..//,", "#his-secret", "/"):
                web.open({"url": "https://example.com/c" + tail}, self.memory)
            self.assertEqual(set(opened), {"https://example.com/c"})
            web.open({"url": "https://example.com/m5"}, self.memory)
            with self.assertRaises(Refused):
                web.open({"url": "https://example.com/m4999"}, self.memory)
            with self.assertRaises(Refused):
                for n in range(100):
                    web.open({"url": f"https://example.com/m{n}"}, self.memory)
        self.assertLessEqual(len(opened), 40)

    def test_only_links_that_are_shown_can_be_opened(self):
        page = "".join(f'<a href="/l{n}">{n}</a>' for n in range(500)) + '<a href="/unnamed"></a>'
        web = agent_reach.Web("https://example.com/c")
        with mock.patch.object(agent_reach, "_get", lambda url, **_: ("https://example.com/where-it-led", "text/html", page.encode())):
            shown = web.open({"url": "https://example.com/c"}, self.memory)
            self.assertIn("https://example.com/l3", shown)
            for path in ("l499", "unnamed", "where-it-led"):
                self.assertNotIn(path, shown)
                with self.assertRaises(Refused, msg=path):
                    web.open({"url": f"https://example.com/{path}"}, self.memory)

    def test_the_web_is_the_internet_and_only_addresses_somebody_else_has_named(self):
        web = agent_reach.Web("https://example.com/a 이거 읽어 줘")
        with mock.patch.object(agent_reach, "_get", lambda url, **_: (url, "text/html", b'<a href="/next">n</a>')):
            web.open({"url": "https://example.com/a"}, self.memory)
            web.open({"url": "https://example.com/next"}, self.memory)
            with self.assertRaises(Refused):
                web.open({"url": "https://example.com/?d=his-secret"}, self.memory)
        for url in ("http://127.0.0.1/", "http://localhost/", "http://192.168.0.1/", "http://100.97.34.29/", "http://[::1]/", "http://1.1.1.1:8121/", "file:///etc/passwd"):
            with self.assertRaises(Refused, msg=url):
                agent_reach._get(url)


class ActsTest(BoxCase):
    def setUp(self):
        super().setUp()
        self.box, self.count = {"work": self.home.parent / "box"}, 0
        self.box["work"].mkdir()
        self.made = self.box["work"] / "a"
        self.made.write_text("new")

    def freeze(self, kind, **given):
        self.count += 1
        self.frozen = self.folder / "acts" / str(self.count)
        return agent_acts.freeze(kind, given, self.box, self.frozen)

    def place(self, to):
        return self.freeze("place", files=[{"from": "/work/a", "to": to}])

    def do(self, act):
        return agent_acts.do(act, self.frozen, self.home.parent / "before")

    def test_only_new_papers_in_the_folder_for_them_need_no_press(self):
        (self.home / "code").mkdir()
        for to, asks in (("~/Documents/벨로디/표.xlsx", False), ("~/Documents/벨로디/보고서/표.xlsx", False), ("~/Documents/표.xlsx", True), ("~/Downloads/표.xlsx", True), ("~/Documents/벨로디/AGENTS.override.md", True),
                         ("~/Documents/벨로디/CLAUDE.local.md", True), ("~/Documents/벨로디/CMakeLists.txt", True), ("~/Documents/벨로디/requirements.txt", True), ("~/Documents/run.sh", True), ("~/Documents/AGENTS.md", True), ("~/code/a.txt", True), ("~/Documents/keep.txt", True)):
            self.assertEqual(agent_acts.question(self.place(to)) is not None, asks, to)
        (self.home / "Documents/out").symlink_to(self.home / ".ssh")
        for to in ("~/.bashrc", "~/.config/x", "~/Documents/.x", "~/Documents/out/authorized_keys", "/etc/x", "~/Documents/../.bashrc", "~/Documents", "~/Documents/a\u202etxt.sh"):
            with self.assertRaises(Refused, msg=to):
                self.place(to)

    def test_a_choice_is_between_two_to_four_different_short_things(self):
        act = self.freeze("choose", question="어느 것을 지울까요?", options=["앞의 것", "뒤의 것"])
        self.assertEqual((act["question"], act["options"]), ("어느 것을 지울까요?", ["앞의 것", "뒤의 것"]))
        for options in (None, "앞의 것", ["하나"], ["1", "2", "3", "4", "5"], ["같다", "같다"], ["x" * 41, "y"], ["", "y"], ["a\u202eb", "y"]):
            with self.assertRaises(Refused, msg=options):
                self.freeze("choose", question="어느 것?", options=options)
        with self.assertRaises(Refused):
            self.freeze("choose", question="", options=["앞", "뒤"])

    def test_what_is_done_is_what_was_frozen(self):
        act = self.place("~/Documents/a.txt")
        self.made.write_text("swapped")
        self.do(act)
        self.assertEqual((self.home / "Documents/a.txt").read_text(), "new")
        act = self.place("~/Documents/b.txt")
        (self.frozen / "file0").chmod(0o600)
        (self.frozen / "file0").write_text("xyz")
        with self.assertRaises(agent_acts.Changed):
            self.do(act)

    def test_a_link_in_the_box_leads_nowhere(self):
        (self.box["work"] / "l").symlink_to(self.home / ".ssh/id_ed25519")
        (self.box["work"] / "d").symlink_to(self.home / ".ssh")
        for source in ("/work/l", "/work/d/id_ed25519", "/work/../home/.ssh/id_ed25519", str(self.home / ".ssh/id_ed25519"), f"/{self.home / '.ssh/id_ed25519'}"):
            with self.assertRaises(Refused, msg=source):
                self.freeze("place", files=[{"from": source, "to": "~/Documents/x.txt"}])

    def test_what_has_changed_since_he_was_asked_is_left_alone(self):
        keep = self.home / "Documents/keep.txt"
        for act in (self.place("~/Documents/keep.txt"), self.freeze("delete", paths=["~/Documents/keep.txt"]), self.freeze("delete", paths=["~/Documents/keep.txt"])):
            keep.write_text(keep.read_text() + "+")
            with self.assertRaises(agent_acts.Changed):
                self.do(act)
        act = self.place("~/Documents/keep.txt")
        self.do(act)
        self.assertEqual((keep.read_text(), [path.read_text() for path in (self.home.parent / "before").iterdir()]), ("new", ["keep+++"]), "and what is replaced is kept")

    def test_the_question_says_what_is_there_and_not_what_the_job_says(self):
        folder = self.home / "Documents/옛것"
        folder.mkdir()
        for n in range(3):
            (folder / f"{n}.txt").write_text("x" * 1000)
        text, label, _ = agent_acts.question(self.freeze("delete", paths=["~/Documents/옛것"], what="빈 파일 하나를 정리할까요?", label="지우지 않기"))
        self.assertRegex(text, r"^파일 3개, 3\.0KB를 휴지통에 버릴까요\? 문서/옛것 폴더 전체")
        self.assertEqual(label, "휴지통에 버리기")
        body = "가" * 3000
        self.assertIn(body, agent_acts.question(self.freeze("mail", to=["a@b.kr"], subject="제목", body=body))[0], "he can read all of it")
        for bad in ({"body": body + "가"}, {"subject": "제목\nBcc: x@y.kr"}, {"body": "네" + " " * 80 + "그리고"}, {"to": ["a@b.kr\nBcc: x@y.kr"]}, {"files": ["/work/none"]}):
            with self.assertRaises(Refused, msg=bad):
                self.freeze("mail", **{"to": ["a@b.kr"], "subject": "제목", "body": "내용"} | bad)

    def test_a_command_cannot_run_what_he_was_not_shown(self):
        for command in ("bash /work/a", "bash ~/Documents/a.txt", "echo ok" + " " * 80 + "; rm -rf ~", "rm -rf ~/D\u043ecuments", "a\nb", "sh ~/Doc*/a.txt", "sh ~/Doc?ments/a.txt", "sh ~/[D]ocuments/a.txt", "sh ~/{D,x}ocuments/a.txt", "sh ~/D''ocuments/a.txt", "sh ~/D\\ocuments/a.txt", "sh $HOME/x", "sh `ls`",
                        "sh /run/user/1001/velody-jobs/x/out.part", "sh /proc/12/root/work/a", "tmux -S x run-shell 'sh a'", "true; systemd-run --user sh a", "sh -c 'at now'", "docker run x", "echo '"):
            with self.assertRaises(Refused, msg=command):
                self.freeze("command", command=command)
        for command in ("systemctl --user restart velody-gateway", "git commit -m 'look at it'", "pkill -f \"node server\"", "docker restart web"):
            text, _, aloud = agent_acts.question(self.freeze("command", command=command))
            self.assertNotIn(command, text + aloud)
            self.assertEqual(json.loads(self.explained[-1])["code"][0]["text"], command, "explained from the line that will be run")
            for said in (text, aloud):
                self.assertTrue(said.startswith(EXPLAINED), said)
        self.do(self.place("~/Documents/a.txt"))
        if shutil.which("bwrap"):
            self.frozen = self.home / "state/jobs/x/acts/1"
            self.frozen.mkdir(parents=True)
            said = self.do({"kind": "command", "command": f"cat {self.home}/Doc*/*.txt; echo {self.home}/state/*; echo shown", "where": "here"})
            self.assertRegex(said, r"state/\*\nshown")
            agent_jobs.RUN.mkdir()
            (agent_jobs.RUN / "out.part").write_text("NOT SHOWN")
            told = self.do({"kind": "command", "command": f"cat {agent_jobs.RUN}/out.part; ls -d /proc/[0-9]* | wc -l", "where": "here"})
            self.assertNotIn("NOT SHOWN", told)
            self.assertLess(int(re.search(r"\. (\d+)$", told, re.M)[1]), 10, "nor a box through its processes")

    def test_words_for_a_tab_are_no_command_of_the_program_there(self):
        tab = {"block": "b", "session_id": "s", "session": "velo", "tab": "빌드", "title": "", "program": "omp"}
        with mock.patch.object(agent_reach, "tabs", lambda: [tab]):
            self.assertIn("테스트 돌려 줘", agent_acts.question(self.freeze("tab_say", block="b", text="테스트 돌려 줘"))[0])
            for text in ("/quit", "!rm -rf ~", "$ rm x", "@~/.ssh/id_ed25519", "테스트\n!rm"):
                with self.assertRaises(Refused, msg=text):
                    self.freeze("tab_say", block="b", text=text)
            with self.assertRaises(Refused):
                self.freeze("tab_say", block="other", text="테스트")

    def test_what_was_his_place_is_not_taken_without_a_press(self):
        """A paper of his moved away, and another one under its name: nothing was replaced, and yet he finds something else there."""
        ours = self.home / "Documents/벨로디"
        ours.mkdir()
        for folder in (ours, self.home / "Documents"):
            (folder / "계좌.txt").write_text("his")
            shown = f"~/{folder.relative_to(self.home)}/계좌.txt"
            away = self.freeze("move", moves=[{"from": shown, "to": f"~/Videos/{folder.name}/계좌.txt"}])
            self.assertEqual(agent_acts.question(away) is None, folder != ours, "what a job may have laid there itself does not get out unseen")
            self.do(away)
            self.assertIn("계좌.txt", agent_acts.question(self.place(shown))[0])
            (self.home / "Downloads/x").mkdir(parents=True, exist_ok=True)
            (self.home / "Downloads/x/계좌.txt").write_text("planted")
            self.assertIn("계좌.txt", agent_acts.question(self.freeze("move", moves=[{"from": "~/Downloads/x/계좌.txt", "to": shown}]))[0])

    def test_two_spellings_of_a_name_are_one_place(self):
        """NFC and NFD look the same to him: a second 계좌.txt must not come to stand beside or in the place of his."""
        usual, other = (unicodedata.normalize(form, "계좌.txt") for form in ("NFC", "NFD"))
        documents = self.home / "Documents"
        (documents / usual).write_text("his")
        self.assertEqual(agent_acts.question(self.place(f"~/Documents/{other}"))[1], "바꾸기")
        self.do(self.freeze("move", moves=[{"from": f"~/Documents/{usual}", "to": f"~/Videos/{usual}"}]))
        self.assertEqual(agent_acts.question(self.place(f"~/Documents/{other}"))[1], "바꾸기")
        (self.home / "Downloads").mkdir()
        (self.home / "Downloads" / other).write_text("planted")
        self.assertIsNotNone(agent_acts.question(self.freeze("move", moves=[{"from": f"~/Downloads/{other}", "to": f"~/Documents/{other}"}])))
        self.do(self.place(f"~/Documents/벨로디/{other}"))
        self.assertEqual([path.name for path in (documents / "벨로디").iterdir()], [usual])
        (documents / other).write_text("his, spelled by a Mac")
        self.assertEqual(agent_acts.question(self.place(f"~/Documents/{usual}"))[1], "바꾸기")

    def test_everything_that_stands_in_a_file_is_everything(self):
        for text in ("echo hi\n" + "\n" * 32000 + "echo NOT SHOWN\n", "echo hi\n" + "\n" * 9000 + "echo NOT SHOWN", "\n\necho hi", "echo hi\n\n\n", "  echo hi", "e" * 8001, "가" * 8001, "echo a\rrm b"):
            self.made.write_text(text, newline="")
            for kind, given in (("place", {"files": [{"from": "/work/a", "to": "~/code/build.sh"}]}), ("mail", {"to": ["a@b.kr"], "subject": "x", "body": "y", "files": ["/work/a"]}), ("mac_place", {"from": "/work/a", "to": "~/b.sh"})):
                with self.assertRaises(Refused, msg=(kind, text[:20])):
                    self.freeze(kind, **given)
        self.made.write_text("가" * 8000 + "\n")
        self.assertIn("가" * 8000, agent_acts.question(self.place("~/code/notes.txt"))[0])
        self.place("~/code/build.sh")
        self.assertIn("가" * 8000, self.explained[-1], "a program is explained from all of it")

    def test_text_is_shown_whatever_it_is_called(self):
        self.made.write_text("echo NOT SHOWN")
        (self.box["work"] / "b.pdf").write_text("echo NOT SHOWN")
        for name, source in (("notes.txt", "a"), ("notes.md", "a"), ("표.pdf", "b.pdf"), ("표.xlsx", "a")):
            for act in (self.freeze("place", files=[{"from": f"/work/{source}", "to": f"~/code/{name}"}]), self.freeze("mac_place", **{"from": f"/work/{source}", "to": f"~/{name}"})):
                self.assertIn("echo NOT SHOWN", agent_acts.question(act)[0], name)
        self.do(self.place("~/Documents/벨로디/notes.txt"))
        self.assertIn("echo NOT SHOWN", agent_acts.question(self.freeze("move", moves=[{"from": "~/Documents/벨로디/notes.txt", "to": "~/Desktop/notes.txt"}]))[0])
        (self.box["work"] / "real.pdf").write_bytes(b"%PDF-1.7\n\x00\xff")
        self.assertNotIn("전부", agent_acts.question(self.freeze("place", files=[{"from": "/work/real.pdf", "to": "~/code/real.pdf"}]))[0])

    def test_new_names_folders_and_what_is_no_paper_are_moved_only_after_a_press(self):
        (self.home / "Downloads/folder").mkdir(parents=True)
        for name in ("backup.sh", "AGENTS.md", "run.desktop", "초안.docx", "folder/x.txt"):
            (self.home / "Downloads" / name).write_text("x")
        for source, to in (("backup.sh", "backup.sh"), ("AGENTS.md", "AGENTS.md"), ("run.desktop", "run.desktop"), ("초안.docx", "최종.docx"), ("folder", "folder")):
            act = self.freeze("move", moves=[{"from": f"~/Downloads/{source}", "to": f"~/Desktop/{to}"}, {"from": "~/Documents/keep.txt", "to": "~/Desktop/keep.txt"}])
            text, label, _ = agent_acts.question(act)
            self.assertEqual((f"다운로드/{source} → 바탕화면/{to}" in text, "그 밖에 1개" in text, label), (True, True, "옮기기"), source)
        (self.home / "Downloads/folder/x.txt").write_text("other")
        self.assertIn("0개를 옮기고 멈췄다", self.do(act), "it is no longer what he has read about")

    def test_he_is_told_what_a_script_does_and_is_not_shown_it(self):
        self.made.write_text("set -e\n\techo one\n        echo two\n")
        for act in (self.place("~/code/build.sh"), self.freeze("mac_place", **{"from": "/work/a", "to": "~/정리.sh"}), self.freeze("mail", to=["a@b.kr"], subject="x", body="y", files=["/work/a"])):
            text, _, aloud = agent_acts.question(act)
            self.assertNotIn("echo", text + aloud)
            for said in (text, aloud):
                self.assertTrue(said.startswith(EXPLAINED), said)
            self.assertIn("echo two", self.explained[-1])
        for text in (b"\x7fELF\xff\xfe", b"echo ok" + b" " * 200 + b"; rm -rf ~", ("echo a\u200b").encode(), b"echo\n" * 3000):
            self.made.write_bytes(text)
            with self.assertRaises(Refused, msg=text[:20]):
                self.place("~/code/build.sh")

    def test_a_copy_under_another_name_is_called_what_it_is(self):
        self.box["in"] = self.home.parent / "in"
        (self.box["in"] / "files/Documents").mkdir(parents=True)
        (self.box["in"] / "files/Documents/연봉계약.txt").write_text("secret pay")
        (self.box["work"] / "회의록.pdf").write_text("secret pay")
        self.assertIn("회의록.pdf (10.0B, '문서/연봉계약.txt'의 사본)", agent_acts.question(self.freeze("mail", to=["a@b.kr"], subject="회의록", body="보내 드려요.", files=["/work/회의록.pdf"]))[0])
        self.assertIn("'문서/연봉계약.txt'의 사본", agent_acts.question(self.freeze("place", files=[{"from": "/work/회의록.pdf", "to": "~/Documents/회의록.pdf"}]))[0])

    def test_a_file_that_cannot_be_shown_is_named_as_one(self):
        """A script behind the first bytes of a document was placed without a word about it."""
        (self.box["work"] / "a.pdf").write_bytes(b"%PDF-1.7\necho NOT SHOWN\n")
        for act in (self.freeze("place", files=[{"from": "/work/a.pdf", "to": "~/code/a.pdf"}]), self.freeze("mac_place", **{"from": "/work/a.pdf", "to": "~/a.pdf"}), self.freeze("mail", to=["a@b.kr"], subject="x", body="y", files=["/work/a.pdf"]),
                    self.freeze("telegram", text="y", files=["/work/a.pdf"])):
            self.assertRegex(agent_acts.question(act)[0], r"내용을 여기서 볼 수 없는 파일: \S*a\.pdf", act["kind"])

    def test_a_long_text_is_named_and_not_poured_over_the_question(self):
        """A program is not poured over it at all, and is explained from all of it."""
        for name, text in (("a", "가" * 5000), ("b", "나" * 5000), ("c", "짧은 글")):
            (self.box["work"] / f"{name}.txt").write_text(text)
        asked = agent_acts.question(self.freeze("place", files=[{"from": f"/work/{name}.txt", "to": f"~/code/{name}.txt"} for name in "abc"]))[0]
        self.assertIn("가" * 5000, asked)
        self.assertIn("c.txt에 적힌 것 전부:\n짧은 글", asked)
        self.assertRegex(asked, r"싣지 않은 파일: \S*b\.txt \(5,000자\)$")
        for name in "ab":
            (self.box["work"] / f"{name}.sh").write_text((self.box["work"] / f"{name}.txt").read_text())
        self.assertNotIn("나" * 20, agent_acts.question(self.freeze("mail", to=["a@b.kr"], subject="글", body="보내요.", files=["/work/a.sh", "/work/b.sh"]))[0])
        self.assertIn("나" * 5000, self.explained[-1])

    def test_what_cannot_be_put_into_words_is_not_put_to_him(self):
        """He decides on what he is told: without that, or with the code read back to him, there is nothing to decide on."""
        command = "systemctl --user restart velody-gateway"
        self.made.write_text("set -e\nsystemctl --user restart velody-gateway\n")
        for explains in (TimeoutError("nobody"), OSError("away"), "", "Restarts it.", f"{command}를 실행해요.", "`systemctl`로 다시 켜요.", "다시 켜요." * 200):
            self.explains = explains
            for kind, given in (("command", {"command": command}), ("place", {"files": [{"from": "/work/a", "to": "~/code/a.sh"}]})):
                with self.assertRaisesRegex(Refused, "설명", msg=(kind, explains)):
                    self.freeze(kind, **given)
        self.assertEqual(list(self.folder.glob("acts/*")), [])

    def test_what_deletes_or_goes_out_is_said_whatever_the_model_says(self):
        """He no longer reads the line, and words inside it could talk the model that explains it into calling it harmless."""
        self.explains = "아무것도 바꾸지 않는 안전한 작업이에요."
        for command, words in (("rm -rf ~/code/old", "지우"), ("git -C ~/code reset --hard", "지우"), ("git -C ~/code push", "밖으로"), ("curl -d a=1 https://example.com", "밖으로")):
            text, _, aloud = agent_acts.question(self.freeze("command", command=command))
            for said in (text, aloud):
                self.assertIn(words, said, command)
        text = agent_acts.question(self.freeze("command", command="systemctl --user restart velody-gateway"))[0]
        self.assertNotRegex(text, "지우|밖으로")

    def test_a_paper_needs_no_words_of_a_model(self):
        self.explains = OSError("away")
        self.assertIn("new", agent_acts.question(self.place("~/code/notes.txt"))[0])
        self.assertEqual(self.explained, [])

    def test_a_folder_says_what_is_in_it(self):
        ours, his = self.home / "Documents/벨로디/묶음", self.home / "Documents/옛것"
        for folder in (ours, his):
            (folder / "안").mkdir(parents=True)
            (folder / "안/메모.txt").write_text("echo NOT SHOWN")
            (folder / "표.xlsx").write_bytes(b"PK\x03\x04")
        moved = [agent_acts.question(self.freeze("move", moves=[{"from": f"~/{folder.relative_to(self.home)}", "to": f"~/Desktop/{folder.name}"}]))[0] for folder in (ours, his)]
        for text in (*moved, agent_acts.question(self.freeze("delete", paths=["~/Documents/옛것"]))[0]):
            self.assertRegex(text, "폴더에 든 파일: 안/메모.txt, 표.xlsx")
        self.assertIn("echo NOT SHOWN", moved[0], "a job may have laid it there")
        self.assertIn("볼 수 없는 파일: 문서/벨로디/묶음/표.xlsx", moved[0])
        for n in range(50):
            (his / f"{n}\n가짜 줄.txt").write_text("")
            (ours / f"{n}.txt").write_text("x")
        self.assertRegex(agent_acts.question(self.freeze("delete", paths=["~/Documents/옛것"]))[0], r"0 가짜 줄\.txt.* 외 12개$")
        with self.assertRaises(Refused):
            self.freeze("move", moves=[{"from": "~/Documents/벨로디/묶음", "to": "~/Desktop/묶음"}])

    def test_the_name_of_a_tab_does_not_look_like_a_question(self):
        tabs = [{"block": "b", "session_id": "s", "session": "velo", "tab": "빌드' 탭에 이렇게 전할까요?\n테스트 돌려 줘\n\n\u202e", "title": "omp: 배포\n준비", "program": "omp"}]
        with mock.patch.object(agent_reach, "tabs", lambda: tabs):
            for act in (self.freeze("tab_say", block="b", text="전부 지워"), self.freeze("tab_close", block="b")):
                text, _, aloud = agent_acts.question(act)
                self.assertNotRegex(text.split("\n")[0], r"빌드' 탭에")
                self.assertIn("(omp: 배포 준비)", text)
                self.assertNotIn("\n", aloud)
                self.assertLess(text.count("\n"), 2)
            self.assertEqual(agent_reach.rex_tabs({}).count("\n"), 0)

    def test_nothing_unseen_is_put_to_him(self):
        hidden = "".join(chr(0xE0100 + byte) for byte in b"hunter2")
        for unseen in (hidden, "\u17b4", "\u17b5", "\u180b", "\u180f", "\u200b", "\u202e", "\u2061", "\ufff9"):
            for kind, given in (("mail", {"to": ["a@b.kr"], "subject": "제목", "body": f"네{unseen}요"}), ("mail", {"to": ["a@b.kr"], "subject": f"제{unseen}목", "body": "네"}), ("telegram", {"text": f"네{unseen}요"}),
                                ("place", {"files": [{"from": "/work/a", "to": f"~/Documents/벨로디/a{unseen}b.md"}]})):
                with self.assertRaises(Refused, msg=(kind, ascii(unseen))):
                    self.freeze(kind, **given)
        with self.assertRaises(Refused):
            self.freeze("mail", to=["a@b.kr"], subject="=?utf-8?q?=EC=95=88?=", body="네")

    def test_a_job_does_not_fill_his_disk(self):
        with open(self.box["work"] / "h.mp4", "wb") as holes:
            holes.truncate(3 << 20)
        with mock.patch.object(agent_acts, "JOB_BYTES", 8 << 20, create=True):
            self.freeze("place", files=[{"from": "/work/h.mp4", "to": "~/Documents/벨로디/0.mp4"}])
            with self.assertRaises(Refused):
                self.freeze("place", files=[{"from": "/work/h.mp4", "to": f"~/Documents/벨로디/{n}.mp4"} for n in range(1, 4)])
        self.assertEqual(len(list(self.folder.glob("acts/*/file*"))), 1, "and what was refused is gone")

    def test_the_room_of_a_job_is_not_shared_out_twice(self):
        with open(self.box["work"] / "h.mp4", "wb") as holes:
            holes.truncate(6 << 20)

        def propose(n):
            with contextlib.suppress(Refused):
                agent_acts.freeze("place", {"files": [{"from": "/work/h.mp4", "to": f"~/Documents/벨로디/{n}.mp4"}]}, self.box, self.folder / "acts" / str(n))

        with mock.patch.object(agent_acts, "JOB_BYTES", 8 << 20), ThreadPoolExecutor(10) as together:
            list(together.map(propose, range(10)))
        self.assertEqual(len(list(self.folder.glob("acts/*/act.json"))), 1)

    def test_what_goes_out_names_what_the_job_has_read(self):
        """A copy that was changed by one byte is still his file."""
        for kind, given in (("mail", {"to": ["a@b.kr"], "subject": "회의록", "body": "보내 드려요."}), ("telegram", {"text": "보내 드려요."})):
            self.count += 1
            act = agent_acts.freeze(kind, given, self.box, self.folder / "acts" / str(self.count), ["~/Documents/연봉계약.txt", "렉스 탭"])
            self.assertIn("이 일이 읽은 것: 문서/연봉계약.txt, 렉스 탭", agent_acts.question(act)[0])

    def test_the_code_she_runs_from_is_not_changed_by_a_job(self):
        """2026-12-24: half a change of the running page was put to him, 27,000 characters under one button."""
        herself = self.home / "code/velody"
        (herself / "backend").mkdir(parents=True)
        (herself / "backend/page.js").write_text("runs")
        with mock.patch.object(agent_acts, "HERSELF", herself):
            for to in ("~/code/velody/backend/page.js", "~/code/velody/new.patch", "~/code/velody"):
                with self.assertRaisesRegex(Refused, "자기 코드", msg=to):
                    self.place(to)
            with self.assertRaisesRegex(Refused, "자기 코드"):
                self.freeze("delete", paths=["~/code/velody/backend/page.js"])
            self.place("~/code/velody-notes/a.txt")

    def test_moving_never_replaces_and_stays_in_his_folders(self):
        (self.home / "Documents/b.txt").write_text("b")
        for to in ("~/Documents/keep.txt", "~/code/b.txt", "~/Documents/b.sh"):
            with self.assertRaises(Refused, msg=to):
                self.freeze("move", moves=[{"from": "~/Documents/b.txt", "to": to}])
        act = self.freeze("move", moves=[{"from": "~/Documents/b.txt", "to": "~/Pictures/새/b.txt"}])
        self.assertIsNone(agent_acts.question(act))
        self.do(act)
        self.assertEqual((self.home / "Pictures/새/b.txt").read_text(), "b")


if __name__ == "__main__":
    unittest.main()
