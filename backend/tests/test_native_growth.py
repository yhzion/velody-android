"""Drive the installed nightly worker with a private journal and its actual state file."""

import hashlib
import json
import shutil
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SERVICES = ("gateway", "stage", "stt", "senses", "images", "vectors", "bridge")
JOURNAL = r"""import json, pathlib, sys
home = pathlib.Path.home()
with (home / "calls").open("a") as log:
    print(json.dumps(sys.argv[1:]), file=log)
service = sys.argv[3]
if (home / "input").is_file():
    if service == "velody-gateway.service":
        sys.stdout.write((home / "input").read_text())
    sys.exit(0)
if service == "velody-gateway.service":
    for kind in ["SignInRequired", "InvalidUpgrade"]:
        for _ in range(3):
            print('Traceback (most recent call last):')
            print('  File "/fixture/backend/music.py", line 3, in ask')
            print(f'music.{kind}: private message')
elif service == "velody-stage.service":
    print('private detail', file=sys.stderr)
    sys.exit(1)
elif service == "velody-stt.service":
    print('task recognize: private detail\n' * 2)
elif service == "velody-bridge.service":
    print('  at velody-bridge/src/main.rs\n' * 4)
"""


def nightly(home, *args):
    for program in ("bash", "dirname", "realpath"):
        if not (home / program).exists():
            (home / program).symlink_to(shutil.which(program))
    (home / "calls").unlink(missing_ok=True)
    return subprocess.run(
        [ROOT / "tools/native/run.sh", "velody-work", "growth", *args],
        env={"HOME": str(home), "PATH": str(home), "LANG": "C.UTF-8"},
        cwd=home,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        text=True,
        timeout=15,
    )


def feed(home, log):
    journal = home / "journalctl"
    journal.write_text(f"#!{sys.executable} -IB\n{JOURNAL}")
    journal.chmod(0o700)
    if log is not None:
        (home / "input").write_text(log)


def repairs_for(log):
    with tempfile.TemporaryDirectory() as room:
        home = Path(room)
        feed(home, (log + "\n") * 3)
        result = nightly(home)
        result.check_returncode()
        if len((home / "calls").read_text().splitlines()) != len(SERVICES) or "no log of" in result.stderr:
            raise AssertionError(f"incomplete journal read: {result.stderr}")
        state = home / ".local/state/velody/growth.json"
        return json.loads(state.read_text())["waiting"] if state.exists() else []


class GrowthTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        feed(self.home, None)
        self.state = self.home / ".local/state/velody/growth.json"
        self.calls = self.home / "calls"

    def nightly(self, *, available=True):
        done = nightly(self.home)
        self.assertEqual((done.returncode, done.stdout), (0, ""), done.stderr)
        self.assertNotIn("private", done.stderr)
        if available:
            self.assertEqual(
                [json.loads(row) for row in self.calls.read_text().splitlines()],
                [["--user", "-u", f"velody-{service}.service", "--since", "yesterday", "-o", "cat", "--no-pager"] for service in SERVICES],
            )
        return done.stderr

    def test_frequent_faults_are_offered_in_order_without_the_message(self):
        self.nightly()
        made = ["velody-gateway: SignInRequired in backend/music.py, ask", "velody-bridge: error in backend/native/velody-bridge/src/main.rs"]
        state = json.loads(self.state.read_text())
        self.assertEqual([one["key"] for one in state["waiting"]], [hashlib.sha1(what.encode()).hexdigest()[:12] for what in made])
        self.assertIn("3번", state["waiting"][0]["text"])
        self.assertIn("4번", state["waiting"][1]["text"])
        self.nightly()
        updated = self.state.read_text()
        self.assertNotIn("private", updated)
        self.assertIn("InvalidUpgrade", json.loads(updated)["waiting"][2]["order"])
        self.assertIn("laid ready: nothing", self.nightly())
        self.assertEqual(self.state.read_text(), updated)

    def test_unavailable_reader_is_reported_without_creating_a_proposal(self):
        (self.home / "journalctl").unlink()
        log = self.nightly(available=False)
        self.assertEqual(log.count("no log of velody-"), len(SERVICES))
        self.assertIn("laid ready: nothing", log)
        self.assertFalse(self.state.exists())

    def test_the_most_frequent_new_fault_is_readable_by_the_gateway(self):
        import growth

        def trace(name):
            return f'Traceback (most recent call last):\n  File "/fixture/backend/music.py", line 3, in ask\nmusic.{name}: private\n'

        feed(self.home, trace("Earlier") * 3 + trace("Frequent") * 5 + trace("Rare") * 2)
        self.nightly()
        store = growth.Repairs(self.state)
        first = store.next()
        self.assertIn("5번: velody-gateway: Frequent in backend/music.py, ask", first["order"])
        self.assertEqual(store.decided(first["key"]), first)
        self.assertIsNone(store.decided(first["key"]))
        self.nightly()
        self.assertIsNone(store.next())
        waiting = json.loads(self.state.read_text())["waiting"]
        self.assertEqual(len(waiting), 1)
        self.assertIn("3번: velody-gateway: Earlier in backend/music.py, ask", waiting[0]["order"])
        self.assertIn("laid ready: nothing", self.nightly())

    def test_the_song_log_probe_would_report_a_recurring_failure(self):
        fault = 'Traceback (most recent call last):\n  File "/fixture/backend/music.py", line 3, in prepare\nmusic.SignInRequired: private'
        found = repairs_for(fault)
        self.assertEqual(len(found), 1)
        self.assertIn("SignInRequired in backend/music.py, prepare", found[0]["order"])

    def test_invalid_state_or_blocked_lock_fails_without_replacing_anything(self):
        self.state.parent.mkdir(parents=True)
        self.state.write_text('{"known":[]}')
        for blocked in (False, True):
            if blocked:
                self.state.with_suffix(".lock").unlink()
                self.state.with_suffix(".lock").mkdir()
                self.state.write_text("{}")
            before = self.state.read_bytes()
            result = nightly(self.home)
            self.assertEqual(result.returncode, 1, result)
            self.assertIn("velody-growth:", result.stderr)
            self.assertNotIn("laid ready", result.stderr)
            self.assertNotIn("private", result.stderr)
            self.assertEqual(self.state.read_bytes(), before)

    def test_broken_json_starts_anew_but_unknown_arguments_run_nothing(self):
        self.state.parent.mkdir(parents=True)
        self.state.write_text("{")
        self.assertEqual(nightly(self.home, "unknown").returncode, 2)
        self.assertFalse(self.calls.exists())
        self.assertEqual(self.state.read_text(), "{")
        self.nightly()
        self.assertEqual(len(json.loads(self.state.read_text())["waiting"]), 2)
