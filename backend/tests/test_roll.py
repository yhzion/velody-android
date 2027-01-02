import contextlib
import fcntl
import http.client
import importlib.util
import io
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("roll", ROOT / "deploy/roll.py")
roll = importlib.util.module_from_spec(spec)
spec.loader.exec_module(roll)
roll.UNITS = roll.STATE = Path("/nonexistent")  # no test reads or writes what is installed or noted on this machine
sys.path.insert(0, str(ROOT / "backend"))
import growth  # noqa: E402

UNITS = roll.units(ROOT)
STARTS = {name: roll.runs(file.read_text()) for name, file in UNITS.items()}


class Killed(BaseException):
    """The roll ends on the spot, as by SIGKILL: nothing in it catches this."""


class Clock:
    def __init__(self):
        self.t = 0.0

    def __call__(self):
        return self.t

    def sleep(self, seconds):
        self.t += seconds


class WhomItConcernsTest(unittest.TestCase):
    def concerns(self, *changed):
        return roll.touched(list(changed), STARTS)

    def test_only_those_whose_files_have_changed(self):
        self.assertEqual(self.concerns("backend/actions.py"), ["velody-stage", "velody-gateway"])
        self.assertEqual(self.concerns("backend/stage/web/stage.js"), ["velody-stage"])
        self.assertEqual(self.concerns("backend/voice_service.py"), ["velody-stt"])
        self.assertEqual(self.concerns("backend/native/velody-bridge/src/main.rs"), ["velody-bridge"])
        self.assertEqual(self.concerns("tools/senses/server.py"), ["velody-senses"])
        self.assertEqual(self.concerns("tools/systemd/velody-gateway.service"), ["velody-gateway"])

    def test_nobody_is_disturbed_for_the_app_the_tests_or_the_words(self):
        self.assertEqual(self.concerns("app/src/main/AndroidManifest.xml", "CHANGELOG.md", "backend/tests/test_actions.py", "gradle.properties"), [])

    def test_a_native_program_cares_for_its_member_and_the_workspace(self):
        starts = {**STARTS, "velody-bridge": roll.runs("[Service]\nExecStart=%h/yhzion/velody-android/tools/native/run.sh  velody-bridge 0.0.0.0 8120\n")}
        b, q, s, g = "velody-bridge", "velody-queue", "velody-stage", "velody-gateway"
        both = [s, g]
        for file, services in (
            ("backend/native/velody-bridge/src/main.rs", [b]),
            ("tools/native/run.sh", [b, q, *both]),
            ("deploy/systemd/velody-bridge.service", [b]),
            ("backend/native/velody-bridge-extra/src/lib.rs", []),
            ("backend/native/velody-native/Cargo.toml", both),
            ("backend/velody_native.py", both),
            *((f"backend/native/{file}", [b, *both]) for file in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml")),
            *((f"backend/queue/{file}", [q]) for file in ("src/settle.rs", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml")),
            ("backend/queue/tests/judge/running.py", []),
            ("backend/queue/clippy.toml", []),
            *(
                (f"backend/native/{crate}/src/lib.rs", want)
                for crate, want in (
                    ("velody-out", [b, *both]),
                    ("velody-logic", [b, *both]),
                    ("velody-bridge", [b]),
                    ("velody-native", both),
                    ("velody-door", []),
                    ("velody-pil", both),
                    ("velody-stage", [s]),
                    ("velody-gateway", [g]),
                    ("velody-work", both),  # the gateway starts it from its own build folder
                    ("velody-eyes", both),
                    ("velody-eyes-extra", []),
                )
            ),
            ("backend/workers/podcast.py", []),
            ("backend/actions.py", both),
            ("backend/stage/web/stage.js", [s]),
            ("deploy/systemd/velody-queue.service", [q]),
            ("CHANGELOG.md", []),
        ):
            with self.subTest(file):
                self.assertEqual(roll.touched([file], starts), services)


class QuietTest(unittest.TestCase):
    def wait(self, busy, hours=1.0):
        clock = Clock()
        return roll.wait_for_quiet(hours, lambda: busy(clock.t), clock, clock.sleep), clock.t

    def test_a_moment_of_silence_is_not_enough(self):
        done, at = self.wait(lambda t: t < 100 or 110 <= t < 200)
        self.assertTrue(done)
        self.assertGreaterEqual(at, 200 + roll.QUIET_S)

    def test_it_gives_up_when_it_is_never_quiet(self):
        self.assertFalse(self.wait(lambda t: True)[0])


class RollTest(unittest.TestCase):
    def go(self, falls="", branch="main", active=lambda service: True, changed="backend/actions.py"):
        """What is done, in order, when ``falls`` does not come back."""
        done = []

        def run(*argv, **more):
            done.append(" ".join(argv))
            if argv[:2] == ("git", "rev-parse"):
                return "old" if argv[2] == "main" else "new"
            return {"git branch": branch, "git diff": "" if argv[-1] == "--" else changed, "git rev-list": "new" if argv[-1] == "old..new" else ""}.get(" ".join(argv[:2]), "")

        def restart(service):
            done.append(f"restart {service}")
            if service == falls:
                raise RuntimeError(f"{service} does not come back")

        with mock.patch.multiple(
            roll,
            run=run,
            restart=restart,
            switched_on=active,
            look_at=lambda target, dry, **_: None,
            wait_for_quiet=lambda hours, busy, then=lambda: True: not busy() and then(),
            busy=lambda: False,
            in_the_way=lambda new: ([], []),
            units=lambda root: UNITS,
            put_units=lambda *a: None,
            casting=lambda: False,
            TICK_S=0,
            started=lambda service: 100,
            remember_back=lambda *_: None,
            healthy=lambda service, *_: active(service),
            moves=lambda: [(50, "new" if "restart velody-stage" in done else "old")],
        ):
            return roll.roll("origin/main", 1, False), done

    def test_the_new_version_runs(self):
        told, done = self.go()
        self.assertEqual((told["ok"], told["services"]), (True, ["velody-stage", "velody-gateway"]))
        self.assertEqual([step for step in done if step.startswith(("git merge", "restart "))], ["git merge --ff-only --no-overwrite-ignore new", "restart velody-stage", "restart velody-gateway"])

    def test_all_of_it_goes_back_when_one_does_not_come_back(self):
        told, done = self.go(falls="velody-gateway")
        self.assertEqual((told["ok"], told["problem"]), (False, "velody-gateway does not come back"))
        self.assertEqual([step for step in done if not step.startswith("git ls-tree")][-3:], ["git reset --keep old", "restart velody-stage", "restart velody-gateway"])

    def test_a_checkout_somebody_works_in_is_left_alone(self):
        with self.assertRaisesRegex(RuntimeError, "is on fix/other"):
            self.go(branch="fix/other")

    def test_what_is_switched_off_stays_off(self):
        told, done = self.go(active=lambda service: service != "velody-stt", changed="backend/voice_service.py")
        self.assertEqual((told["ok"], told["services"]), (True, []))
        self.assertNotIn("restart velody-stt", done)

    def test_builds_are_required_before_the_hold_check(self):
        state, done = {"work": False}, []

        class Build:
            members = set()

            def require(self):
                done.append("require")
                state["work"] = True

        def run(*argv, **more):
            done.append(" ".join(argv))
            if argv[:2] == ("git", "rev-parse"):
                return "old" if argv[2] == "main" else "new"
            return {"git branch": "main", "git diff": "backend/actions.py", "git rev-list": "new" if argv[-1] == "old..new" else ""}.get(" ".join(argv[:2]), "")

        def what_holds(new, members=None):
            return "in the way: backend/native/velody-bridge/src/main.rs" if state["work"] else ""

        with (
            mock.patch.multiple(
                roll,
                run=run,
                restart=lambda service: done.append(f"restart {service}"),
                switched_on=lambda service: True,
                look_at=lambda target, dry, **_: Build(),
                wait_for_quiet=lambda hours, busy, then=lambda: True: not busy() and then(),
                busy=lambda: False,
                in_the_way=lambda new: ([], []),
                units=lambda root: UNITS,
                put_units=lambda *a: None,
                casting=lambda: False,
                healthy=lambda service, *_: True,
                TICK_S=0,
                started=lambda service: 100,
                moves=lambda: [(50, "old")],
                what_holds=what_holds,
            ),
            self.assertRaisesRegex(RuntimeError, "in the way"),
        ):
            roll.roll("origin/main", 1, False)
        self.assertIn("require", done)
        self.assertFalse(any(argv.startswith("git merge") for argv in done))


class MainTest(unittest.TestCase):
    def run_main(self, rev_parse=""):
        calls, out = [], io.StringIO()

        def fake_run(*argv, **more):
            calls.append((argv, more))
            return rev_parse if argv[:2] == ("git", "rev-parse") else ""

        with (
            tempfile.TemporaryDirectory() as folder,
            mock.patch.object(roll, "roll", side_effect=RuntimeError("it did not move")),
            mock.patch.object(roll, "run", fake_run),
            mock.patch.object(roll, "STATE", Path(folder)),
            mock.patch("sys.argv", ["roll.py", "--to", "origin/main", "--dry"]),
            contextlib.redirect_stdout(out),
        ):
            code = roll.main()
        return code, json.loads(out.getvalue()), calls

    def told_with(self, growth, rolls, *flags, state=None):
        """Runs a roll that ends as ``rolls`` says, and returns its receipt; a dry one writes none."""
        with (
            tempfile.TemporaryDirectory() as folder,
            mock.patch.object(roll, "roll", side_effect=rolls),
            mock.patch.object(roll, "run", lambda *argv, **more: ""),
            mock.patch.object(roll, "STATE", state or Path(folder)),
            mock.patch.dict(sys.modules, {"growth": growth}),
            mock.patch.object(sys, "path", list(sys.path)),
            mock.patch("sys.argv", ["roll.py", *(flags if "--back" in flags else ("--to", "origin/main", *flags))]),
            contextlib.redirect_stdout(io.StringIO()),
        ):
            roll.main()
            receipt = (state or Path(folder)) / "roll.json"
            return json.loads(receipt.read_text()) if receipt.exists() else None

    def told_and_proposed(self, rolls):
        growth = mock.Mock()
        receipt = self.told_with(growth, rolls)
        return receipt, growth.Repairs.return_value.propose.call_count

    ASKED = "서버에 새 버전이 제대로 적용됐는지 확인하지 못했어요. 원인을 찾아서 고쳐 볼까요?"

    @staticmethod
    def ends(to, ok=True, requested=None):
        """A roll to ``to`` that ends so."""
        result = {"ok": ok, "requested": to if requested is None else requested, "from": "f" * 40, "to": to, "services": []}
        return lambda *_, **__: result | {"problem": "" if ok else "velody-stage does not come back"}

    def test_a_roll_that_lands_withdraws_only_what_it_has_made_untrue(self):
        history = new, later = "b" * 40, "c" * 40

        def contains(commit, earlier):
            if earlier not in history:
                raise RuntimeError("git rev-list: unknown revision")
            return history.index(earlier) <= history.index(commit)

        with tempfile.TemporaryDirectory() as folder, mock.patch.object(roll, "contains", contains):
            repairs = growth.Repairs(Path(folder) / "growth.json")
            kept = SimpleNamespace(Repairs=lambda **_: repairs)

            def waiting():
                return [one.get("about", one["order"]) for one in json.loads(repairs.path.read_text())["waiting"]]

            repairs.propose("something else", "?", "another mistake")
            # From before proposals named their commit: nothing tells whether theirs has landed, unless the same failure names it later.
            repairs.propose("roll of before", self.ASKED, "older, of an unknown commit", now=growth.AGAIN_S)  # long enough ago to be proposed again
            repairs.propose(f"roll {later}", self.ASKED, "older, of the same commit", now=growth.AGAIN_S)  # long enough ago to be proposed again
            before = ["another mistake", "older, of an unknown commit", "older, of the same commit"]
            self.told_with(kept, self.ends("v9.9.9", ok=False))
            self.told_with(kept, self.ends(later, ok=False))
            self.told_with(kept, self.ends(new))
            self.assertEqual(waiting(), [*before, "v9.9.9", later], "what has not landed is still asked about")
            self.told_with(kept, self.ends(later), "--dry")
            self.told_with(kept, self.ends(later), "--back")
            self.assertEqual(waiting(), [*before, "v9.9.9", later], "nothing was applied")
            self.told_with(kept, self.ends(later))
            self.assertEqual(waiting(), [*before[:2], "v9.9.9"], "only what is shown to have landed is taken back")
            self.told_with(kept, self.ends(later, ok=False))
            self.assertEqual(waiting(), [*before[:2], "v9.9.9", later], "a new failure of what was withdrawn is lost")

    def test_a_repair_order_names_the_receipt_of_its_own_roll(self):
        failed, unrelated = "a" * 40, "c" * 40
        for requested, name in ((failed, f"rolls/{failed}.json"), ("", "roll.json")):
            with self.subTest(name), tempfile.TemporaryDirectory() as folder, mock.patch.object(roll, "contains", str.__eq__):
                repairs = growth.Repairs(Path(folder) / "growth.json")
                kept = SimpleNamespace(Repairs=lambda **_: repairs)
                self.told_with(kept, self.ends(failed, ok=False, requested=requested), state=Path(folder))
                if requested:
                    self.told_with(kept, self.ends(unrelated), state=Path(folder))
                order = json.loads(repairs.path.read_text())["waiting"][0]["order"]
                self.assertIn(f"{Path(folder) / name}에 있어", order)
                self.assertEqual(json.loads((Path(folder) / name).read_text())["to"], failed, "the order sends him to another roll's receipt")

    def test_the_proposals_are_kept_by_the_growth_py_of_the_running_roll(self):
        older = "class Repairs:\n    def __init__(self, **_):\n        pass\n\n    def propose(self, what, text, order):\n        pass\n"
        commit = "a" * 40
        for case in ("run from another checkout", "the checkout goes back under it"):
            with self.subTest(case), tempfile.TemporaryDirectory() as folder:
                live, source = Path(folder) / "live", ROOT
                (live / "backend").mkdir(parents=True)
                (live / "backend/growth.py").write_text(older)
                if case == "the checkout goes back under it":
                    source = live
                    shutil.copy(ROOT / "backend/growth.py", live / "backend/growth.py")

                def ends(ok, live=live):
                    def rolled(*args, **more):
                        (live / "backend/growth.py").write_text(older)
                        return self.ends(commit, ok)()

                    return rolled

                with (
                    mock.patch.dict(os.environ, {"HOME": folder}),  # the proposals are kept under it
                    mock.patch.dict(sys.modules),
                    mock.patch.object(roll, "LIVE", live),
                    mock.patch.object(roll, "SOURCE", source),
                    mock.patch.object(roll, "STATE", Path(folder)),
                    mock.patch.object(roll, "contains", str.__eq__),
                    mock.patch.object(roll, "run", lambda *argv, **more: ""),
                    mock.patch.object(sys, "path", [at for at in sys.path if at != str(ROOT / "backend")]),
                    mock.patch("sys.argv", ["roll.py", "--to", "origin/main"]),
                    contextlib.redirect_stdout(io.StringIO()),
                ):
                    for ok, waiting in ((False, [commit]), (True, [])):
                        sys.modules.pop("growth", None)  # each roll is a process of its own
                        if source == live:
                            shutil.copy(ROOT / "backend/growth.py", live / "backend/growth.py")
                        with mock.patch.object(roll, "roll", side_effect=ends(ok)):
                            self.assertEqual(roll.main(), 0 if ok else 1)
                        kept = json.loads((Path(folder) / ".local/state/velody/growth.json").read_text())
                        self.assertEqual([one["about"] for one in kept["waiting"]], waiting)

    def test_a_roll_does_not_wait_for_ever_for_the_proposals(self):
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(roll, "REPAIRS_S", 0.2, create=True):
            path = Path(folder) / "growth.json"
            kept = SimpleNamespace(Repairs=lambda **how: growth.Repairs(path, **how))
            with path.with_suffix(".lock").open("w") as held:
                for ok in (True, False):
                    with self.subTest(ok=ok), contextlib.redirect_stderr(io.StringIO()) as said:
                        fcntl.flock(held, fcntl.LOCK_EX)
                        release = threading.Timer(5.0, fcntl.flock, (held, fcntl.LOCK_UN))
                        release.start()
                        self.assertEqual(self.told_with(kept, self.ends("a" * 40, ok))["ok"], ok)
                        self.assertTrue(release.is_alive(), "the roll waited for as long as another one held the lock")
                        release.cancel()
                        self.assertIn("could not bring the proposed repairs up to date", said.getvalue())
            self.assertFalse(path.exists())

    def test_a_roll_that_somebody_stopped_proposes_no_repair(self):
        child_probe(type(self).__name__, "probe_stopped_roll")

    def probe_stopped_roll(self):
        for sig in (signal.SIGHUP, signal.SIGINT, signal.SIGTERM):
            signal.signal(sig, signal.SIG_DFL)
            receipt, proposed = self.told_and_proposed(lambda *_, **__: signal.raise_signal(sig))
            self.assertEqual((receipt["ok"], receipt["exit"], receipt["problem"], proposed), (False, 1, f"interrupted by {sig.name}", 0), "a stopped roll is proposed for repair")

    def test_what_went_wrong_besides_a_stop_is_still_proposed_for_repair(self):
        for problem in ("velody-gateway does not come back", "interrupted by SIGTERM; velody-stage does not come back"):
            with self.subTest(problem=problem):
                result = {"ok": False, "requested": "", "from": "", "to": "new", "services": [], "problem": problem}
                self.assertEqual(self.told_and_proposed(lambda *_, **__: result)[1], 1)

    def test_a_failure_names_the_commit_it_was_asked_for(self):
        for rev_parse, wanted in (("c" * 40, "c" * 40), ("", "origin/main")):
            with self.subTest(rev_parse=rev_parse):
                code, told, calls = self.run_main(rev_parse)
                self.assertEqual((code, told["ok"], told["problem"], told["to"]), (1, False, "it did not move", wanted))
                self.assertEqual(len(calls), 1)
                argv, more = calls[0]
                self.assertEqual(argv[:2], ("git", "rev-parse"))
                self.assertIn("--verify", argv)
                self.assertIn("--quiet", argv)
                self.assertEqual(more, {"cwd": roll.LIVE, "check": False})

    def test_a_late_roll_keeps_its_own_receipt_and_a_busy_or_dry_call_cannot_replace_it(self):
        asked, newer = "a" * 40, "b" * 40
        result = {"ok": True, "requested": asked, "from": newer, "to": newer, "problem": "", "services": [], "running": dict.fromkeys(roll.CORE, newer)}
        with (
            tempfile.TemporaryDirectory() as folder,
            mock.patch.object(roll, "STATE", Path(folder)),
            mock.patch.object(roll, "roll", return_value=result),
            mock.patch.dict(sys.modules, {"growth": mock.Mock()}),
            mock.patch("sys.argv", ["roll.py", "--to", asked]),
            contextlib.redirect_stdout(io.StringIO()),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            self.assertEqual(roll.main(), 0)
            receipt = json.loads((Path(folder) / "roll.json").read_text())
            self.assertEqual((receipt["to"], receipt["requested"], receipt["exit"]), (newer, asked, 0))
            self.assertGreater(receipt["at"], 0)
            with mock.patch.object(roll.fcntl, "flock", side_effect=BlockingIOError):
                self.assertEqual(roll.main(), 2)
            sys.argv.append("--dry")
            self.assertEqual(roll.main(), 0)
            self.assertEqual(json.loads((Path(folder) / "roll.json").read_text()), receipt)
            self.assertEqual(json.loads((Path(folder) / "rolls" / f"{asked}.json").read_text()), receipt)

    def test_main_restores_handlers(self):
        before = {sig: signal.getsignal(sig) for sig in (signal.SIGHUP, signal.SIGINT, signal.SIGTERM)}
        try:
            self.run_main()
            self.assertEqual({sig: signal.getsignal(sig) for sig in before}, before)
        finally:
            for sig, handler in before.items():
                if handler is not None:
                    signal.signal(sig, handler)

    def test_main_respects_nohup(self):
        child_probe(type(self).__name__, "probe_nohup")

    def probe_nohup(self):
        signal.signal(signal.SIGHUP, signal.SIG_IGN)

        def waiting(*args, **kwargs):
            signal.raise_signal(signal.SIGHUP)
            return {"ok": True}

        with tempfile.TemporaryDirectory() as folder, mock.patch.multiple(roll, STATE=Path(folder), roll=waiting), mock.patch("sys.argv", ["roll.py", "--to", "new", "--dry"]):
            self.assertEqual(roll.main(), 0)


def child_probe(case: str, method: str) -> None:
    subprocess.run([sys.executable, "-B", "-c", f"import test_roll; test_roll.{case}({method!r}).debug()"], cwd=Path(__file__).parent, stdin=subprocess.DEVNULL, check=True, timeout=10)


class QueueEnablementTest(unittest.TestCase):
    def test_a_queue_is_wanted_that_runs_or_is_enabled(self):
        for state, code, wanted in (("inactive", 0, True), ("failed", 0, True), ("active", 1, True), ("activating", 1, True), ("inactive", 1, False), ("failed", 1, False)):
            with self.subTest(state=state, code=code), mock.patch.object(roll, "run", return_value=state), mock.patch.object(roll.subprocess, "run") as ctl:
                ctl.return_value.returncode = code
                self.assertIs(roll.switched_on("velody-queue"), wanted)


class BackRefusalsTest(unittest.TestCase):
    def test_missing_consumed_or_stale_back_record_does_not_move(self):
        old, new = "a" * 40, "b" * 40
        with tempfile.TemporaryDirectory() as folder, mock.patch.object(roll, "STATE", Path(folder)):
            record = Path(folder) / "back.json"
            for value, why in ((None, "no recorded roll"), ({"from": old, "to": new}, "main is not"), ({"from": old, "to": old}, "no valid version")):
                if value is not None:
                    record.write_text(json.dumps(value))
                with self.subTest(value=value), mock.patch.object(roll, "run", return_value=old) as run, self.assertRaisesRegex(RuntimeError, why):
                    roll.roll("origin/main", 1, False, undo=True)
                run.assert_called_once_with("git", "rev-parse", "main", cwd=roll.LIVE)

    def test_a_later_state_of_the_same_job_counts_as_work_that_would_be_forgotten(self):
        import sqlite3

        with tempfile.TemporaryDirectory() as folder:
            copy, live = (Path(folder) / name for name in ("before.db", "live.db"))
            for path, state in ((copy, "succeeded"), (live, "cancelled")):
                with contextlib.closing(sqlite3.connect(path)) as db, db:
                    db.execute("CREATE TABLE jobs(id TEXT, state TEXT)")
                    db.execute("INSERT INTO jobs VALUES ('q-test', ?)", (state,))
            with self.assertRaisesRegex(RuntimeError, r"1 job\(s\).*--drop-newer"):
                roll.refuse_loss(roll.forgotten(live, copy), False)
            roll.refuse_loss(roll.forgotten(live, copy), True)


class RunTest(unittest.TestCase):
    def test_a_name_that_is_not_utf8_is_kept_and_can_be_shown(self):
        said = roll.run(sys.executable, "-c", r"import os; os.write(1, b'bad-\xff-name\n')")
        self.assertEqual(said, "bad-\udcff-name")
        self.assertIn(r"\udcff", json.dumps(said))
        with contextlib.redirect_stderr(io.StringIO()) as err:
            print(said, file=sys.stderr)
        self.assertEqual(err.getvalue(), said + "\n")


class RustWorkTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        alone = mock.patch.dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_SYSTEM=os.devnull)
        alone.start()
        self.addCleanup(alone.stop)
        self.live = Path(folder.name) / "live"
        self.live.mkdir()
        self.git("init", "-q", "-b", "main", str(self.live))
        self.commit(
            {
                "backend/native/Cargo.toml": '[workspace]\nmembers = ["velody-bridge"]\n',
                "backend/native/velody-bridge/Cargo.toml": '[package]\nname = "velody-bridge"\n',
                "backend/native/velody-bridge/src/main.rs": "x\n",
                roll.LOADER: "x\n",
            }
        )

    def git(self, *argv, at=None):
        return subprocess.run(("git", *argv), cwd=at or self.live, check=True, capture_output=True, text=True).stdout.strip()

    def commit(self, files):
        for name, text in files.items():
            at = self.live / name
            at.parent.mkdir(parents=True, exist_ok=True)
            at.write_text(text)
        self.git("add", *files)
        self.git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "x")

    def test_a_repository_inside_src_counts_as_work_but_a_link_does_not(self):
        embedded = self.live / "backend/native/velody-bridge/src/embedded"
        embedded.mkdir()
        (embedded / "inner.rs").write_text("x\n")
        self.git("init", "-q", "-b", "main", str(embedded))
        elsewhere = self.live.parent / "elsewhere"
        elsewhere.mkdir()
        (elsewhere / "inner.rs").write_text("x\n")
        (self.live / "backend/native/velody-bridge/src/linked").symlink_to(elsewhere)
        with mock.patch.object(roll, "LIVE", self.live):
            work = roll.rust_work({"backend/native/velody-bridge"})
        self.assertIn("backend/native/velody-bridge/src/embedded/", work)
        self.assertNotIn("backend/native/velody-bridge/src/linked", work)
        self.assertNotIn("backend/native/velody-bridge/src/linked/", work)


class SomebodyWorksThereTest(unittest.TestCase):
    """The live checkout is a real repository here, with somebody's uncommitted work in a file the new version changes."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        alone = mock.patch.dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_SYSTEM=os.devnull)
        alone.start()
        self.addCleanup(alone.stop)
        origin, self.live = Path(folder.name) / "origin", Path(folder.name) / "live"
        self.git("init", "-q", "-b", "main", str(origin), at=folder.name)
        self.commit(origin, {"page.js": "old", "other.txt": "old"})
        self.git("clone", "-q", str(origin), str(self.live), at=folder.name)
        self.old = self.git("rev-parse", "HEAD")
        self.new = self.commit(origin, {"page.js": "new", "added.js": "new"})
        self.clock = Clock()

    def git(self, *argv, at=None):
        return subprocess.run(("git", *argv), cwd=at or self.live, check=True, capture_output=True, text=True).stdout.strip()

    def commit(self, at, files):
        for name, text in files.items():
            (at / name).parent.mkdir(parents=True, exist_ok=True)
            (at / name).write_text(text)
        self.git("add", *files, at=at)
        self.git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "x", at=at)
        return self.git("rev-parse", "HEAD", at=at)

    def go(self, meanwhile=lambda t: None):
        def sleep(seconds):
            self.clock.sleep(seconds)
            meanwhile(self.clock.t)

        wait = roll.wait_for_quiet
        with mock.patch.multiple(
            roll,
            LIVE=self.live,
            STATE=self.live.parent / "state",
            look_at=lambda target, dry, **_: None,
            put_units=lambda *a: None,
            units=lambda root: UNITS,
            switched_on=lambda service: service in roll.CORE,
            started=lambda service: int(time.time()) + 60,
            healthy=lambda service, *_: True,
            busy=lambda: False,
            casting=lambda: False,
            restart=lambda service: self.fail(f"unexpected restart: {service}"),
            wait_for_quiet=lambda hours, busy, then: wait(hours, busy, self.clock, sleep, then),
        ):
            return roll.roll("origin/main", 0.1, False)

    def test_it_moves_the_folder_when_the_work_is_gone(self):
        (self.live / "page.js").write_text("mine")
        told = self.go(lambda t: t == 60 and self.git("checkout", "-q", "HEAD", "--", "page.js"))
        self.assertEqual((told["ok"], self.git("rev-parse", "HEAD")), (True, self.new))
        self.assertGreaterEqual(self.clock.t, 60 + roll.QUIET_S)

    def test_work_that_stays_is_left_as_it_is_and_named(self):
        (self.live / "page.js").write_text("mine")
        (self.live / "added.js").write_text("mine too")
        with self.assertRaisesRegex(RuntimeError, "added.js, page.js"):
            self.go()
        self.assertEqual((self.git("rev-parse", "HEAD"), (self.live / "page.js").read_text(), (self.live / "added.js").read_text()), (self.old, "mine", "mine too"))

    def test_work_that_the_new_version_has_already_holds_nothing_up(self):
        for name in ("page.js", "added.js"):
            (self.live / name).write_text("new")
        (self.live / "other.txt").write_text("mine")  # the new version does not touch it
        told = self.go()
        self.assertEqual((told["ok"], self.git("rev-parse", "HEAD"), self.clock.t), (True, self.new, 0.0))
        self.assertEqual(self.git("status", "--porcelain"), "M other.txt")

    def test_a_branch_somebody_takes_the_work_to_is_not_moved(self):
        (self.live / "page.js").write_text("mine")
        theirs = []

        def meanwhile(t):
            if t == 10:
                self.git("checkout", "-q", "-b", "fix/mine")
                theirs.append(self.commit(self.live, {"page.js": "mine"}))
            if t == 60:
                self.git("checkout", "-q", "main")

        self.assertTrue(self.go(meanwhile)["ok"])
        self.assertEqual((self.git("rev-parse", "fix/mine"), self.git("rev-parse", "main")), (theirs[0], self.new))

    def test_it_waits_for_the_folder_to_come_back_to_main(self):
        self.git("checkout", "-q", "-b", "fix/mine")
        theirs = self.commit(self.live, {"other.txt": "mine"})
        told = self.go(lambda t: t == 60 and self.git("checkout", "-q", "main"))
        self.assertEqual((told["ok"], told["from"], self.git("rev-parse", "main"), self.git("rev-parse", "fix/mine")), (True, self.old, self.new, theirs))
        self.assertGreaterEqual(self.clock.t, 60 + roll.QUIET_S)

    def test_a_folder_on_another_branch_is_waited_for_though_main_is_new_already(self):
        self.git("pull", "-q")
        self.git("checkout", "-q", "-b", "fix/mine", self.old)
        with self.assertRaisesRegex(RuntimeError, "is on fix/mine"):
            self.go()

    def test_work_that_arrives_just_before_the_move_is_waited_for(self):
        real, struck = roll.run, []

        def run(*argv, **more):
            if argv[:2] == ("git", "merge") and not struck:
                struck.append(True)
                (self.live / "page.js").write_text("mine")
            return real(*argv, **more)

        with mock.patch.object(roll, "run", run):
            told = self.go(lambda t: t == 60 and self.git("checkout", "-q", "HEAD", "--", "page.js"))
        self.assertEqual((told["ok"], self.git("rev-parse", "HEAD")), (True, self.new))
        self.assertGreaterEqual(self.clock.t, 60 + roll.QUIET_S)

    def test_a_commit_made_in_the_folder_meanwhile_is_waited_for(self):
        (self.live / "page.js").write_text("mine")
        theirs = []

        def meanwhile(t):
            if t == 10:
                theirs.append(self.commit(self.live, {"page.js": "mine"}))
            if t == 60:  # they take it elsewhere
                self.git("branch", "fix/mine")
                self.git("reset", "-q", "--keep", self.old)

        self.assertTrue(self.go(meanwhile)["ok"])
        self.assertEqual((self.git("rev-parse", "fix/mine"), self.git("rev-parse", "main")), (theirs[0], self.new))

    def test_a_commit_that_stays_is_named(self):
        theirs = self.commit(self.live, {"other.txt": "mine"})
        with self.assertRaisesRegex(RuntimeError, "commits that are not in origin/main"):
            self.go()
        self.assertEqual(self.git("rev-parse", "HEAD"), theirs)

    def test_another_mode_is_work_too(self):
        (self.live / "page.js").write_text("new")
        (self.live / "page.js").chmod(0o755)
        with self.assertRaisesRegex(RuntimeError, "in the way: page.js"):
            self.go()
        self.assertEqual((self.git("rev-parse", "HEAD"), self.git("diff", "--cached", "--name-only")), (self.old, ""))

    def test_staged_work_is_not_lost_to_a_folder_that_looks_new(self):
        (self.live / "page.js").write_text("mine")
        self.git("add", "page.js")
        (self.live / "page.js").write_text("new")
        with self.assertRaisesRegex(RuntimeError, "in the way: page.js"):
            self.go()
        self.assertEqual((self.git("rev-parse", "HEAD"), self.git("show", ":page.js")), (self.old, "mine"))

    def test_staged_work_is_waited_for_though_the_folder_looks_old(self):
        (self.live / "page.js").write_text("mine")
        self.git("add", "page.js")
        (self.live / "page.js").write_text("old")
        told = self.go(lambda t: t == 60 and self.git("reset", "-q", "--", "page.js"))
        self.assertEqual((told["ok"], self.git("rev-parse", "HEAD")), (True, self.new))
        self.assertGreaterEqual(self.clock.t, 60 + roll.QUIET_S)

    def test_the_new_version_staged_already_holds_nothing_up(self):
        for name in ("page.js", "added.js"):
            (self.live / name).write_text("new")
        self.git("add", "page.js", "added.js")
        self.assertTrue(self.go()["ok"])
        self.assertEqual((self.git("rev-parse", "HEAD"), self.git("status", "--porcelain"), self.clock.t), (self.new, "", 0.0))

    def just_before_every_move(self, file: str, times: int = 1000):
        """Somebody writes into ``file`` right before the folder is moved."""
        real, struck = roll.run, []

        def run(*argv, **more):
            if argv[:2] == ("git", "merge") and len(struck) < times:
                struck.append(True)
                (self.live / file).write_text("mine")
            return real(*argv, **more)

        return mock.patch.object(roll, "run", run)

    def ignore(self, name: str) -> None:
        (self.live / ".git/info/exclude").write_text(name + "\n")

    def test_an_ignored_file_is_work_too(self):
        self.ignore("added.js")
        (self.live / "added.js").write_text("mine")
        with self.assertRaisesRegex(RuntimeError, "in the way: added.js"):
            self.go()
        self.assertEqual((self.git("rev-parse", "HEAD"), (self.live / "added.js").read_text()), (self.old, "mine"))

    def test_an_ignored_file_that_arrives_just_before_the_move_is_not_written_over(self):
        self.ignore("added.js")
        with self.just_before_every_move("added.js", times=1), self.assertRaisesRegex(RuntimeError, "in the way: added.js"):
            self.go()
        self.assertEqual((self.git("rev-parse", "HEAD"), (self.live / "added.js").read_text()), (self.old, "mine"))

    def test_an_ignored_file_that_is_the_new_one_already_holds_nothing_up(self):
        self.ignore("added.js")
        (self.live / "added.js").write_text("new")
        self.assertTrue(self.go()["ok"])
        self.assertEqual((self.git("rev-parse", "HEAD"), self.git("status", "--porcelain"), self.clock.t), (self.new, "", 0.0))

    def test_the_time_given_is_all_there_is_however_often_somebody_comes_in_between(self):
        def meanwhile(t):
            self.assertLess(t, 1000, "it waits past the time it was given")
            if t % 60 == 0:
                self.git("checkout", "-q", "HEAD", "--", "page.js")

        with self.just_before_every_move("page.js"), self.assertRaises(RuntimeError):
            self.go(meanwhile)
        self.assertLessEqual(self.clock.t, 0.1 * 3600 + 2)
        self.assertEqual(self.git("rev-parse", "HEAD"), self.old)

    def test_a_folder_where_the_new_version_has_a_file_is_waited_for(self):
        (self.live / "added.js").mkdir()
        (self.live / "added.js/inner.txt").write_text("mine")
        told = self.go(lambda t: t == 60 and shutil.rmtree(self.live / "added.js"))
        self.assertEqual((told["ok"], self.git("rev-parse", "HEAD")), (True, self.new))
        self.assertGreaterEqual(self.clock.t, 60 + roll.QUIET_S)

    def test_a_file_or_link_where_the_new_version_needs_a_folder_is_waited_for(self):
        self.new = self.commit(self.live.parent / "origin", {"sub/deeper/x.js": "new"})
        for name, put in (("file", lambda at: at.write_text("mine")), ("link", lambda at: at.symlink_to(self.live.parent))):
            with self.subTest(name):
                self.git("reset", "-q", "--hard", self.old)
                self.clock.t = 0.0
                put(self.live / "sub")
                told = self.go(lambda t: t == 60 and (self.live / "sub").unlink())
                self.assertEqual((told["ok"], self.git("rev-parse", "HEAD")), (True, self.new))
                self.assertGreaterEqual(self.clock.t, 60 + roll.QUIET_S)

    def test_a_link_that_the_new_version_has_already_holds_nothing_up(self):
        origin = self.live.parent / "origin"
        (origin / "link.js").symlink_to("page.js")
        self.git("add", "link.js", at=origin)
        self.git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "x", at=origin)
        self.new = self.git("rev-parse", "HEAD", at=origin)
        (self.live / "link.js").symlink_to("other.txt")
        with self.assertRaisesRegex(RuntimeError, "in the way: link.js"):
            self.go()
        (self.live / "link.js").unlink()
        (self.live / "link.js").symlink_to("page.js")
        self.clock.t = 0.0
        self.assertTrue(self.go()["ok"])
        self.assertEqual((self.git("rev-parse", "HEAD"), self.git("status", "--porcelain"), self.clock.t), (self.new, "", 0.0))


class WhatReallyRunsTest(unittest.TestCase):
    """The folder is a real repository, with git's own record of when it moved; the services are made up. No real one is asked or restarted."""

    T0 = 1_700_000_000
    BOTH = ["velody-stage", "velody-gateway"]

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        alone = mock.patch.dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_SYSTEM=os.devnull)
        alone.start()
        self.addCleanup(alone.stop)
        self.origin, self.live = Path(folder.name) / "origin", Path(folder.name) / "live"
        self.git(0, "init", "-q", "-b", "main", str(self.origin), at=folder.name)
        unit = "[Service]\nExecStart=/usr/bin/python3 %h/yhzion/velody-android/{}\n"
        self.one = self.commit(
            {
                "backend/actions.py": "1",
                "backend/stage/web/stage.js": "1",
                "tools/systemd/velody-gateway.service": unit.format("backend/voice_gateway.py"),
                "tools/systemd/velody-stage.service": unit.format("backend/stage/director.py"),
            }
        )
        self.git(0, "clone", "-q", str(self.origin), str(self.live), at=folder.name)
        self.since = dict.fromkeys(self.BOTH, self.T0 + 100)
        self.activating = set()
        self.done, self.busy, self.cast, self.heads = [], [], [], []  # heads: where the folder was while the screen was on the slides
        self.meanwhile = lambda service: None  # what happens while it is restarted

    def git(self, second, *argv, at=None):
        when = {"GIT_COMMITTER_DATE": f"@{self.T0 + second} +0000", "GIT_AUTHOR_DATE": f"@{self.T0 + second} +0000"}
        return subprocess.run(("git", *argv), cwd=at or self.live, check=True, capture_output=True, text=True, env={**os.environ, **when}).stdout.strip()

    def commit(self, files):
        for name, text in files.items():
            (self.origin / name).parent.mkdir(parents=True, exist_ok=True)
            (self.origin / name).write_text(text)
        self.git(0, "add", ".", at=self.origin)
        self.git(0, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "x", at=self.origin)
        return self.git(0, "rev-parse", "HEAD", at=self.origin)

    def head(self):
        return self.git(0, "rev-parse", "HEAD")

    def go(self, to="origin/main", falls="", dry=False, look=False, installed=None, **options):
        """``installed``: the folder of installed units; without it no unit file is written."""
        clock, wait, real = Clock(), roll.wait_for_quiet, roll.run
        units = {"UNITS": installed} if installed else {"put_units": lambda *a: None}

        def run(*argv, **more):
            if argv[:3] == ("systemctl", "--user", "is-active"):
                service = argv[-1]
                return "activating" if service in self.activating else "active" if service in self.since else "inactive"
            if argv[:3] == ("systemctl", "--user", "restart"):
                self.done.append(argv[-1])
                return ""
            if argv == ("systemctl", "--user", "daemon-reload"):
                self.done.append("daemon-reload")
                return ""
            if argv[:3] in (("systemctl", "--user", "stop"), ("systemctl", "--user", "start")):
                self.done.append(f"{argv[2]} {argv[-1]}")
                return ""
            self.assertNotEqual(argv[0], "systemctl")
            return real(*argv, **more)

        def restart(service, *_):
            self.done.append(service)
            self.since[service] = int(time.time()) + 60  # after the real merge's reflog entry
            self.meanwhile(service)
            if service == falls:
                raise RuntimeError(f"{service} does not come back")

        def asked(answers):
            return bool(answers) and answers.pop(0)

        with (
            mock.patch.dict(self.since),
            mock.patch.multiple(
                roll,
                LIVE=self.live,
                STATE=self.live.parent / "state",
                run=run,
                restart=restart,
                started=lambda s: self.since[s],
                fetch=lambda url: b'{"ok":true}',
                look_at=roll.look_at if look else lambda target, dry, **_: None,
                TICK_S=0,
                **units,
                busy=lambda: asked(self.busy),
                casting=lambda: asked(self.cast) and not self.heads.append(self.head()),
                wait_for_quiet=lambda hours, busy, then=lambda: True: wait(hours, busy, clock, clock.sleep, then),
            ),
        ):
            told = roll.roll(to, 0.1, dry, **options)
        self.waited = clock.t
        return told

    def test_after_a_pull_by_hand_those_are_restarted_whose_files_differ(self):
        for files, whom in (({"backend/stage/web/stage.js": "2"}, ["velody-stage"]), ({"backend/actions.py": "2"}, self.BOTH)):
            with self.subTest(whom):
                self.commit(files)
                self.git(200, "pull", "-q")
                told = self.go()
                self.assertEqual((told["ok"], told["services"], told["from"], self.done), (True, whom, self.one, whom))
                self.done.clear()

    def queue_release(self):
        return self.commit({roll.QUEUE_UNIT: UNITS[roll.QUEUE].read_text(), "backend/actions.py": "2"})

    def test_first_install_does_not_wait_for_or_stop_an_absent_queue(self):
        new = self.queue_release()
        with mock.patch.multiple(
            roll,
            UNITS=self.live.parent / "units",
            schema=lambda commit: 3 if commit == new else 2,
            db_schema=lambda _: 2,
            runnable=lambda _: True,
            queue_unit=self.done.append,
            queue_health=lambda: "ok",
        ):
            told = self.go()
        self.assertEqual((told["ok"], self.head(), self.done), (True, new, [True, "velody-stage", "velody-queue", "velody-gateway"]))
        self.assertEqual(told["running"]["velody-queue"], new, "the queue just put in is proven like the others")

    def test_the_way_back_is_not_refused_for_a_service_it_does_not_restart_but_tells_of_it(self):
        self.commit({"backend/stage/web/stage.js": "2"})
        self.go()
        self.done.clear()
        self.since = dict.fromkeys(self.BOTH, int(time.time()) + 60)  # they run what the roll brought
        self.activating.add("velody-gateway")
        told = self.go(undo=True)
        self.assertEqual((self.head(), self.done), (self.one, ["velody-stage"]))
        self.assertEqual((told["ok"], told["requested"], told["problem"]), (False, "", "velody-gateway is not healthy"))

    def test_a_manual_pull_still_installs_the_queue_and_records_the_way_back(self):
        new = self.queue_release()
        self.git(200, "pull", "-q")
        with mock.patch.multiple(roll, UNITS=self.live.parent / "units", queue_unit=self.done.append, queue_health=lambda: "ok"):
            told = self.go()
        record = json.loads((self.live.parent / "state/back.json").read_text())
        self.assertEqual((told["ok"], self.done, record), (True, [True, "velody-stage", "velody-queue", "velody-gateway"], {"from": self.one, "to": new}))

    def test_the_queue_is_installed_though_everything_runs_the_pulled_version_already(self):
        self.queue_release()
        self.git(200, "pull", "-q")
        self.since = dict.fromkeys(self.BOTH, self.T0 + 300)
        with mock.patch.multiple(roll, UNITS=self.live.parent / "units", queue_unit=self.done.append, queue_health=lambda: "ok"):
            told = self.go()
        self.assertEqual((told["ok"], self.done), (True, [True, "velody-queue"]))

    def test_a_queue_that_was_down_before_does_not_hold_up_another_release(self):
        self.queue_release()
        self.git(200, "pull", "-q")
        self.since = dict.fromkeys((*self.BOTH, "velody-queue"), self.T0 + 300)
        units = self.live.parent / "units"
        units.mkdir()
        (units / "velody-queue.service").write_text("")
        new = self.commit({"backend/actions.py": "3"})
        with mock.patch.multiple(roll, UNITS=units, switched_on=lambda service: service in self.since, active=lambda service: service != "velody-queue", queue_health=lambda: ""):
            told = self.go(falls="velody-queue")
        self.assertEqual((told["ok"], told.get("queue"), self.head()), (True, "down", new))
        self.assertEqual(self.done, ["velody-stage", "velody-queue", "velody-gateway"])
        # dev_delivery takes the receipt only when every service named in it runs the new version
        self.assertEqual([(name, told["running"].get(name)) for name in told["services"]], [(name, new) for name in self.BOTH])

    def test_a_failed_roll_to_a_version_without_the_queue_puts_the_queue_back(self):
        self.queue_release()
        self.git(50, "pull", "-q")
        before = self.head()
        (self.origin / roll.QUEUE_UNIT).unlink()
        self.commit({"backend/actions.py": "3"})
        self.since["velody-queue"] = self.T0 + 100
        units = self.live.parent / "units"
        units.mkdir()
        (units / "velody-queue.service").write_text("")

        def queue_unit(install):
            self.done.append(install)
            self.since["velody-queue"] = 0  # nothing is known of a unit that is gone, or that has not been started

        with mock.patch.multiple(roll, UNITS=units, queue_unit=queue_unit, queue_health=lambda: "ok"):
            told = self.go(falls="velody-gateway")
        self.assertEqual((told["ok"], self.head()), (False, before))
        self.assertEqual(self.done, [False, "velody-stage", "velody-gateway", "velody-stage", "velody-gateway", True, "velody-queue"])

    def crossing(self, job_at="velody-gateway", gateway_dies=False, interrupted=False):
        """A roll that changes the queue's database, with the queue installed and running."""
        self.queue_release()
        self.git(50, "pull", "-q")
        before = self.head()
        new = self.commit({"backend/actions.py": "3"})
        self.since["velody-queue"] = self.T0 + 100
        units = self.live.parent / "units"
        units.mkdir()
        (units / "velody-queue.service").write_text("")
        database = {"version": 2, "jobs": False}

        def meanwhile(service):
            if service == "velody-queue":
                if interrupted and self.done.count(service) == 1:
                    raise roll.RollInterrupted("interrupted by SIGTERM")  # before it has changed the database
                if not interrupted:
                    database["version"] = 3
                elif "stop velody-queue" not in self.done[self.done.index(service) :]:
                    database["version"] = 3  # left running, the new queue has changed it by now
                    raise RuntimeError("the old queue cannot read the database")
            if service == job_at:
                database["jobs"] = True
            if gateway_dies and service == "velody-gateway":
                self.activating.add(service)

        self.meanwhile = meanwhile
        with mock.patch.multiple(
            roll,
            UNITS=units,
            schema=lambda commit: 3 if commit == new else 2,
            db_schema=lambda _: database["version"],
            runnable=lambda _: database["jobs"],
            queue_health=lambda: "ok",
        ):
            told = self.go(falls="" if interrupted else "velody-gateway")
        return told, before, new

    def test_a_failed_roll_stays_when_a_job_can_run_on_the_new_database(self):
        told, before, new = self.crossing()
        self.assertEqual((told["ok"], self.head()), (False, new))
        self.assertIn("so the new version stays", told["problem"])
        self.assertEqual(self.done, ["stop velody-queue", "velody-stage", "velody-queue", "velody-gateway", "stop velody-queue", "velody-queue"], "the queue runs again")
        self.assertEqual(json.loads((self.live.parent / "state/back.json").read_text()), {"from": before, "to": new})

    def test_a_job_does_not_keep_a_version_whose_gateway_does_not_run(self):
        told, before, _ = self.crossing(gateway_dies=True)
        self.assertEqual((told["ok"], self.head()), (False, before))
        self.assertIn("velody-queue: left stopped, its jobs kept", told["problem"])
        self.assertEqual(self.done[-1], "stop velody-queue")
        self.assertFalse((self.live.parent / "state/back.json").exists())

    def test_an_interruption_before_the_queue_changed_its_database_leaves_no_new_queue_running(self):
        told, before, _ = self.crossing(job_at="", interrupted=True)
        self.assertEqual((told["ok"], told["problem"], self.head()), (False, "interrupted by SIGTERM", before))

    def test_the_way_back_is_not_refused_for_work_that_neither_version_touches(self):
        self.commit({"backend/memory.py": "1"})
        self.git(50, "pull", "-q")
        before = self.head()
        self.commit({"backend/actions.py": "2"})
        self.go()
        self.done.clear()
        self.since = dict.fromkeys(self.BOTH, int(time.time()) + 60)  # they run what the roll brought
        (self.live / "backend/memory.py").write_text("mine")
        told = self.go(undo=True)
        self.assertEqual((self.head(), self.done, (self.live / "backend/memory.py").read_text()), (before, self.BOTH, "mine"))
        self.assertFalse(told["ok"], "what lies there is told of")

    def test_the_way_back_starts_a_stopped_core_service(self):
        self.commit({"backend/actions.py": "2"})
        self.go()
        self.done.clear()
        self.since = {"velody-stage": int(time.time()) + 60}
        told = self.go(undo=True)
        self.assertEqual((told["ok"], self.head(), self.done, sorted(told["running"])), (True, self.one, self.BOTH, sorted(self.BOTH)))

    def test_the_way_back_asks_nothing_of_the_build_it_leaves(self):
        before = self.native()
        self.assertTrue(self.native_go()["ok"])
        self.since = dict.fromkeys(self.BOTH, int(time.time()) + 60)
        self.native("b")
        self.assertTrue(self.native_go()["ok"])
        self.since = dict.fromkeys(self.BOTH, int(time.time()) + 60)
        (self.installed / "velody-bridge").unlink()
        self.assertEqual((self.native_go(undo=True)["ok"], self.head()), (True, before))

    def test_git_failing_once_does_not_end_the_way_back(self):
        self.commit({"backend/actions.py": "2"})
        real, broken = roll.run, []

        def run(*argv, **more):
            if argv == ("git", "rev-parse", "HEAD") and broken:
                broken.clear()
                raise RuntimeError("fatal: io")
            return real(*argv, **more)

        self.meanwhile = lambda service: broken.append(True) if service == "velody-gateway" else None
        with mock.patch.object(roll, "run", run):
            told = self.go(falls="velody-gateway")
        self.assertEqual((told["ok"], told["problem"], self.head(), self.done), (False, "velody-gateway does not come back", self.one, self.BOTH + self.BOTH))

    def test_one_that_came_back_on_the_new_files_before_its_turn_is_restarted_on_the_way_back(self):
        self.commit({"backend/actions.py": "2"})
        self.meanwhile = lambda service: self.since.update({"velody-gateway": int(time.time()) + 60})  # it fell meanwhile
        told = self.go(falls="velody-stage")
        self.assertEqual((told["ok"], self.head(), self.done), (False, self.one, ["velody-stage", *self.BOTH]))

    def test_move_and_recovery_children_inherit_the_mask(self):
        child_probe(type(self).__name__, "probe_move_and_recovery")

    def probe_move_and_recovery(self):
        self.commit({"backend/actions.py": "2"})
        mask = signal.pthread_sigmask(signal.SIG_BLOCK, [])
        move, back, seen = roll.bring, roll.go_back, []

        def signal_from_child(sig):
            roll.run(sys.executable, "-c", "import os, signal, sys; sig = int(sys.argv[1]); os.kill(os.getppid(), sig); os.kill(os.getpid(), sig)", str(sig), timeout=2)

        def bring(new):
            signal_from_child(signal.SIGTERM)
            move(new)
            seen.append(("moved", self.head() == new))

        def recover(old, new):
            signal_from_child(signal.SIGINT)
            seen.append(("back", old))
            back(old, new)

        with roll.roll_signals() as finish, mock.patch.multiple(roll, bring=bring, go_back=recover):
            told = self.go(finish=finish)
        self.assertEqual((seen, self.head(), told["problem"]), ([("moved", True), ("back", self.one)], self.one, "interrupted by SIGTERM"))
        self.assertEqual(signal.pthread_sigmask(signal.SIG_BLOCK, []), mask)

    def test_interrupted_back_still_restarts_every_service(self):
        child_probe(type(self).__name__, "probe_interrupted_back")

    def probe_interrupted_back(self):
        self.commit({"backend/actions.py": "2"})
        self.go()
        self.done.clear()
        self.since = dict.fromkeys(self.BOTH, int(time.time()) + 60)  # they run what the roll brought

        def meanwhile(service):
            if service == "velody-gateway" and self.done.count(service) == 1:
                signal.raise_signal(signal.SIGTERM)

        self.meanwhile = meanwhile
        with roll.roll_signals() as finish:
            told = self.go(undo=True, finish=finish)
        self.assertEqual((self.head(), self.done[-2:], told["problem"]), (self.one, self.BOTH, "interrupted by SIGTERM"))
        self.assertEqual(self.done.count("velody-gateway"), 2)

    def test_a_signal_after_committing_the_roll_cannot_change_its_result(self):
        child_probe(type(self).__name__, "probe_completed_roll")

    def probe_completed_roll(self):
        new = self.queue_release()
        signalled = []

        def health():
            if (self.live.parent / "state/back.json").exists():  # the look for a degraded queue, after the roll is committed
                signalled.append(True)
                signal.raise_signal(signal.SIGTERM)
            return "ok"

        with roll.roll_signals() as finish, mock.patch.multiple(roll, UNITS=self.live.parent / "units", queue_unit=lambda _: None, queue_health=health):
            told = self.go(finish=finish)
        self.assertEqual((signalled, self.head(), told["ok"], told["problem"]), ([True], new, True, ""))

    def test_nothing_is_restarted_that_runs_the_new_version(self):
        self.commit({"backend/actions.py": "2"})
        self.git(200, "pull", "-q")
        self.since = dict.fromkeys(self.BOTH, self.T0 + 300)
        self.assertEqual((self.go()["services"], self.done), ([], []))

    def test_one_that_was_started_at_another_version_meanwhile_is_seen(self):
        two = self.commit({"backend/actions.py": "2"})
        self.git(200, "pull", "-q")
        self.since["velody-gateway"] = self.T0 + 300
        told = self.go()
        self.assertEqual((told["services"], told["from"]), (["velody-stage"], two))

    def test_where_nobody_can_tell_it_is_restarted(self):
        two = self.commit({"backend/actions.py": "2"})
        self.git(200, "pull", "-q")
        for why, start in (("older than the record", self.T0 - 5), ("not told", 0), ("in the second of the move", self.T0 + 200), ("the folder moved while it was loading", self.T0 + 195)):
            with self.subTest(why):
                self.since = {"velody-gateway": self.T0 + 300, "velody-stage": start}
                self.assertEqual((self.go()["services"], self.head()), (["velody-stage"], two))

    def test_the_way_back_leads_to_what_ran_and_not_to_what_was_pulled(self):
        two = self.commit({"backend/actions.py": "2"})
        self.git(200, "pull", "-q")
        three = self.commit({"backend/actions.py": "3"})
        told = self.go(falls="velody-gateway")
        self.assertEqual((told["ok"], told["from"], told["to"], self.head()), (False, self.one, three, self.one), two)
        self.assertEqual(self.done, self.BOTH + self.BOTH)

    def test_a_folder_that_was_pulled_further_comes_to_the_release(self):
        two = self.commit({"backend/actions.py": "2"})
        self.commit({"backend/actions.py": "3"})
        self.git(200, "pull", "-q")
        self.assertEqual((self.go(to=two)["services"], self.head()), (self.BOTH, two))

    def test_a_late_roll_does_not_bring_an_older_version_back(self):
        two = self.commit({"backend/actions.py": "2"})
        three = self.commit({"backend/actions.py": "3"})
        self.git(200, "pull", "-q")
        self.since = dict.fromkeys(self.BOTH, self.T0 + 300)
        self.assertEqual((self.go(to=two)["services"], self.head(), self.done), ([], three, []))

    def test_a_late_roll_still_brings_the_others_to_what_runs(self):
        two = self.commit({"backend/actions.py": "2"})
        three = self.commit({"backend/actions.py": "3"})
        self.git(200, "pull", "-q")
        self.since["velody-gateway"] = self.T0 + 300
        told = self.go(to=two)
        self.assertEqual((told["services"], told["to"], self.head(), self.done), (["velody-stage"], three, three, ["velody-stage"]))

    def test_a_later_start_on_an_older_checkout_cannot_downgrade_the_running_release(self):
        two = self.commit({"backend/actions.py": "2"})
        three = self.commit({"backend/actions.py": "3"})
        self.git(200, "pull", "-q")
        self.since["velody-stage"] = self.T0 + 300
        self.git(400, "reset", "--keep", two)
        self.since["velody-gateway"] = self.T0 + 500
        told = self.go(to=two)
        self.assertEqual((told["ok"], told["requested"], told["to"], self.head(), self.done), (True, two, three, three, ["velody-gateway"]))
        self.assertEqual(told["running"], dict.fromkeys(self.BOTH, three))

    def test_a_newer_tag_in_the_folder_alone_is_neither_downgraded_nor_certified(self):
        two = self.commit({"backend/actions.py": "2"})
        three = self.commit({"backend/actions.py": "3"})
        self.git(150, "tag", "v1.2.3", three, at=self.origin)
        self.git(200, "pull", "-q")
        with self.assertRaisesRegex(RuntimeError, "newer release"):
            self.go(to=two)
        self.assertEqual((self.head(), self.done), (three, []))

    def test_a_duplicate_is_not_success_when_the_gateway_is_down(self):
        del self.since["velody-gateway"]
        with self.assertRaisesRegex(RuntimeError, "velody-gateway is not running"):
            self.go()
        self.assertEqual((self.head(), self.done), (self.one, []))

    def test_dirty_gateway_inputs_stop_a_stage_roll_before_even_staging_matching_work(self):
        page = "backend/stage/web/stage.js"
        self.commit({page: "2"})
        (self.live / page).write_text("2")
        unit = self.live / "tools/systemd/velody-gateway.service"
        mine = unit.read_text() + "# mine\n"
        unit.write_text(mine)
        with self.assertRaisesRegex(RuntimeError, "velody-gateway.*tools/systemd/velody-gateway.service"):
            self.go()
        self.assertEqual((self.head(), self.done, self.git(0, "diff", "--cached", "--name-only")), (self.one, [], ""))
        self.assertEqual(unit.read_text(), mine)

    def test_dirty_stage_inputs_stop_a_roll_that_would_restart_both_services(self):
        self.commit({"backend/actions.py": "2"})
        page = self.live / "backend/stage/web/stage.js"
        page.write_text("mine")
        with self.assertRaisesRegex(RuntimeError, "velody-stage.*backend/stage/web/stage.js"):
            self.go()
        self.assertEqual((self.head(), self.done, page.read_text()), (self.one, [], "mine"))

    def test_an_unhealthy_gateway_at_the_end_of_the_wait_stops_a_stage_roll(self):
        self.commit({"backend/stage/web/stage.js": "2"})

        def just_before_move(hours, busy, now, sleep, then):
            self.assertFalse(busy())
            self.activating.add("velody-gateway")
            return then()

        with mock.patch.object(roll, "wait_for_quiet", just_before_move), self.assertRaisesRegex(RuntimeError, "velody-gateway is not healthy"):
            self.go()
        self.assertEqual((self.head(), self.done), (self.one, []))

    def test_matching_gateway_inputs_do_not_prevent_repairing_the_stage(self):
        new = self.commit({"backend/actions.py": "2"})
        self.git(200, "pull", "-q")
        self.since["velody-gateway"] = self.T0 + 300
        self.git(400, "reset", "--keep", self.one)
        (self.live / "backend/actions.py").write_text("2")
        self.activating.add("velody-stage")
        self.meanwhile = self.activating.discard
        told = self.go()
        self.assertEqual((told["ok"], self.head(), self.done), (True, new, ["velody-stage"]))
        self.assertEqual(told["running"], dict.fromkeys(self.BOTH, new))

    def test_a_gateway_that_fails_during_the_stage_restart_still_causes_rollback(self):
        self.commit({"backend/stage/web/stage.js": "2"})
        self.meanwhile = lambda service: self.activating.add("velody-gateway")
        told = self.go()
        self.assertEqual((told["ok"], told["problem"], self.head(), self.done), (False, "velody-gateway is not healthy", self.one, ["velody-stage"] * 2))

    def test_a_successful_restart_command_without_the_new_code_rolls_back(self):
        self.commit({"backend/actions.py": "2"})
        self.meanwhile = lambda service: self.since.update({"velody-stage": self.T0 + 100})
        told = self.go()
        self.assertEqual((told["ok"], self.head(), self.done), (False, self.one, self.BOTH + self.BOTH))
        self.assertIn("velody-stage", told["problem"])

    def test_the_first_unit_has_to_still_be_healthy_when_the_last_one_returns(self):
        self.commit({"backend/actions.py": "2"})
        self.meanwhile = lambda service: self.activating.add("velody-stage") if service == "velody-gateway" else None
        told = self.go()
        self.assertEqual((told["ok"], self.head()), (False, self.one))
        self.assertIn("velody-stage is not healthy", told["problem"])

    def test_an_http_failure_or_an_unready_model_is_not_a_health_check(self):
        for reply in (roll.urllib.error.HTTPError(roll.GATEWAY, 503, "down", {}, None), b'{"ok": false}', b"not json"):
            with self.subTest(reply=reply), mock.patch.object(roll, "fetch", side_effect=[reply]):
                self.assertFalse(roll.answers(roll.GATEWAY))

    def test_the_way_back_holds_though_somebody_works_in_the_folder(self):
        self.commit({"backend/actions.py": "2", "backend/stage/web/stage.js": "2", "backend/added.py": "2"})
        self.meanwhile = lambda service: (self.live / "backend/actions.py").write_text("mine")
        told = self.go(falls="velody-gateway")
        self.assertEqual((told["ok"], told["problem"], self.head(), self.done), (False, "velody-gateway does not come back", self.one, self.BOTH + self.BOTH))
        self.assertEqual([(self.live / name).read_text() for name in ("backend/actions.py", "backend/stage/web/stage.js")], ["mine", "1"])
        self.assertEqual(self.git(0, "status", "--porcelain"), "M backend/actions.py")

    def test_staged_work_can_be_had_again_after_the_way_back(self):
        self.commit({"backend/actions.py": "2"})

        def meanwhile(service):
            (self.live / "backend/actions.py").write_text("staged")
            self.git(0, "add", "backend/actions.py")
            (self.live / "backend/actions.py").write_text("later")

        self.meanwhile = meanwhile
        self.go(falls="velody-stage")
        self.assertEqual((self.head(), (self.live / "backend/actions.py").read_text(), self.git(0, "show", "stash@{0}^2:backend/actions.py")), (self.one, "later", "staged"))

    def test_what_somebody_tried_on_a_branch_is_never_gone_back_to(self):
        self.git(110, "checkout", "-q", "-b", "fix/x")
        (self.live / "backend/actions.py").write_text("mine")
        self.git(110, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qam", "x")
        self.since["velody-gateway"] = self.T0 + 150
        self.git(200, "checkout", "-q", "main")
        self.commit({"backend/actions.py": "2"})
        told = self.go(falls="velody-gateway")
        self.assertEqual((told["ok"], told["from"], self.head(), self.git(0, "branch", "--show-current")), (False, self.one, self.one, "main"))

    def test_work_in_a_folder_that_was_pulled_further_is_waited_for(self):
        two = self.commit({"backend/actions.py": "2"})
        self.commit({"backend/actions.py": "3"})
        self.git(200, "pull", "-q")
        (self.live / "backend/actions.py").write_text("mine")
        with self.assertRaisesRegex(RuntimeError, "in the way: backend/actions.py"):
            self.go(to=two)
        self.assertEqual(((self.live / "backend/actions.py").read_text(), self.done), ("mine", []))

    def test_the_stage_is_restarted_first_so_that_no_cast_begins_before_it(self):
        """What is asked before the move is soon out of date: other services take a minute to come back."""
        self.commit({"tools/systemd/velody-senses.service": "[Service]\nExecStart=/usr/bin/python3 %h/yhzion/velody-android/backend/senses.py\n", "backend/senses.py": "1"})
        self.git(50, "pull", "-q")
        self.since["velody-senses"] = self.T0 + 100
        self.commit({"backend/senses.py": "2", "backend/actions.py": "2"})
        self.assertEqual(self.go()["services"], ["velody-senses", *self.BOTH])
        self.assertEqual(self.done, ["velody-stage", "velody-senses", "velody-gateway"])

    def test_the_way_back_spares_what_git_does_not_know(self):
        """The new version has no such file any more; somebody makes one there while the services restart."""
        page = "backend/stage/web/stage.js"
        for name, make, kept in (
            ("a file", lambda at: at.write_text("mine"), lambda at: at.read_text()),
            ("a folder", lambda at: (at.mkdir(), (at / "x").write_text("mine")), lambda at: (at / "x").read_text()),
        ):
            for ignored in (False, True):
                with self.subTest(name, ignored=ignored):
                    self.setUp()
                    if ignored:
                        (self.live / ".git/info/exclude").write_text("stage.js\n")
                    self.git(0, "rm", "-q", page, at=self.origin)
                    self.commit({"backend/actions.py": "2"})

                    def meanwhile(service, make=make):
                        if service == "velody-gateway" and not (self.live / page).exists():
                            (self.live / page).parent.mkdir(parents=True, exist_ok=True)
                            make(self.live / page)

                    self.meanwhile = meanwhile
                    told = self.go(falls="velody-gateway")
                    self.assertEqual((told["ok"], self.head(), (self.live / "backend/actions.py").read_text(), kept(self.live / page)), (False, self.one, "1", "mine"))

    def test_a_stage_that_dies_while_it_answers_is_no_reason_to_give_up(self):
        answer = mock.MagicMock()
        answer.__enter__.return_value.read.side_effect = http.client.IncompleteRead(b"{")
        with mock.patch("urllib.request.urlopen", return_value=answer):
            self.assertEqual((roll.casting(), roll.busy(), roll.answers("http://127.0.0.1:9/")), (False, False, False))

    def test_it_waits_while_the_phones_screen_is_on_the_slides(self):
        self.commit({"backend/stage/web/stage.js": "2"})
        self.cast = [True] * 30
        self.assertEqual(self.go()["services"], ["velody-stage"])
        self.assertGreaterEqual(self.waited, 60 + roll.QUIET_S)
        self.assertEqual(set(self.heads), {self.one}, "the page's files are read from the folder: it does not move either")

    def test_a_stage_that_does_not_know_the_question_holds_nothing_up(self):
        for answer, there in ((b'{"casting": true}', True), (b'{"casting": false}', False), (b"not found", False), (OSError(), False)):
            with self.subTest(answer), mock.patch.object(roll, "fetch", side_effect=[answer]):
                self.assertEqual(roll.casting(), there)

    def native(self, digit="a", build=None, source_id=None, before=""):
        self.id = digit * 64 if source_id is None else source_id
        self.installed = self.live / roll.NATIVE / self.id[:16]
        loader = f"""import os, sys
from pathlib import Path
ID = {self.id!r}
file = Path(__file__).parent / ".native" / ID[:16] / "velody_native.abi3.so"
if __name__ == "__main__":
    print(Path(sys.argv[1]).read_text() if len(sys.argv) > 1 else ID)
else:
    assert file.read_text() == ID
    assert str(Path.home() / ".cargo/bin") not in os.environ["PATH"].split(os.pathsep)
"""
        build = (
            build
            or """id=$(python3 backend/velody_native.py)
case ":$PATH:" in *":$HOME/.cargo/bin:"*) ;; *) exit 9;; esac
at=backend/.native/$(printf %s "$id" | cut -c1-16)
mkdir -p "$at"
printf %s "$id" > "$at/velody_native.abi3.so"
printf '#!/bin/sh\\n' > "$at/velody-bridge"
chmod +x "$at/velody-bridge"
"""
        )
        script = self.origin / "tools/native/build.sh"
        script.parent.mkdir(parents=True, exist_ok=True)
        script.touch()
        script.chmod(0o755)
        return self.commit(
            {
                "tools/native/build.sh": "#!/bin/sh\nset -eu\n" + before + build,
                roll.LOADER: loader,
                "backend/native/Cargo.toml": '[workspace]\nmembers = ["velody-bridge"]\n',
                "backend/native/velody-bridge/src/main.rs": digit,
                "backend/native/velody-bridge/README.md": "some words\n",
                "deploy/systemd/velody-bridge.service": "[Service]\nExecStart=%h/yhzion/velody-android/tools/native/run.sh velody-bridge\n",
                ".gitignore": "/backend/.native/\n*.scratch.rs\n",
            }
        )

    def native_go(self, **asked):
        with mock.patch.dict(os.environ, HOME=str(self.live.parent), PATH=os.defpath), mock.patch.object(roll, "LOOK", "import sys; sys.path.insert(0, 'backend'); import velody_native"):
            return self.go(look=True, **asked)

    def test_dry_proves_the_build_without_putting_anything_in_the_live_folder(self):
        self.native()
        exclude = self.live / ".git/info/exclude"
        before = exclude.read_bytes()
        told = self.native_go(dry=True)
        self.assertEqual((told["ok"], self.head(), self.done, exclude.read_bytes()), (True, self.one, [], before))
        self.assertFalse(self.installed.parent.exists())
        self.assertTrue(self.native_go()["ok"])
        with mock.patch.object(roll, "build_native", side_effect=RuntimeError("the build was tried")), self.assertRaisesRegex(RuntimeError, "the build was tried"):
            self.since = dict.fromkeys(self.BOTH, int(time.time()) + 60)
            self.native_go(dry=True)

    def test_the_build_is_in_place_before_waiting_and_after_moving(self):
        new = self.native()
        wait = roll.wait_for_quiet

        def before_wait(*args):
            self.assertEqual(self.head(), self.one)
            self.assertEqual((self.installed / roll.MODULE).read_text(), self.id)
            self.assertEqual(self.git(0, "status", "--porcelain"), "")
            self.assertFalse((self.live / ".git/info/exclude").read_bytes().endswith(b"\n\n/backend/.native/\n"))
            self.assertEqual(roll.what_holds(new), "")
            self.assertEqual(roll.in_the_way(new), ([], []))
            return wait(*args)

        def after_move(service):
            self.assertEqual(self.head(), new)
            self.assertEqual((self.installed / roll.MODULE).read_text(), self.id)
            self.assertTrue(os.access(self.installed / "velody-bridge", os.X_OK))
            self.assertEqual(self.git(0, "status", "--porcelain"), "")

        self.meanwhile = after_move
        with mock.patch.object(roll, "wait_for_quiet", before_wait):
            self.assertEqual(self.native_go()["services"], self.BOTH)
        self.assertEqual(self.done, self.BOTH)

    def cutover(self, programs=("velody-gateway", "velody-stage")):
        """The release whose units for the two servers, as this tree has them, replace the Python ones; its build leaves ``programs``.
        Returns the commit and the folder of installed units, which has a drop-in of the stage's."""
        folder = f"backend/.native/{'a' * 16}"
        self.native(before="".join(f"mkdir -p {folder}\ncp /bin/true {folder}/{name}\n" for name in programs))
        new = self.commit({f"tools/systemd/{name}.service": UNITS[name].read_text() for name in self.BOTH})
        installed = self.live.parent / "units"
        (installed / "velody-stage.service.d").mkdir(parents=True)
        (installed / "velody-stage.service.d/90-nas-textures.conf").write_text("[Service]\nEnvironment=CUE_TEXTURES=/nas\n")
        for name in self.BOTH:
            shutil.copyfile(self.live / f"tools/systemd/{name}.service", installed / f"{name}.service")
        return new, installed

    def contents(self, folder):
        return {str(at.relative_to(folder)): at.read_text() for at in folder.rglob("*") if at.is_file()}

    def test_the_cutover_installs_the_run_sh_units_and_restarts_both_servers(self):
        new, installed = self.cutover()
        python = self.contents(installed)
        told = self.native_go(installed=installed)
        self.assertEqual((told["ok"], told["services"], self.head(), self.done), (True, self.BOTH, new, ["daemon-reload", *self.BOTH]))
        rust = {f"{name}.service": UNITS[name].read_text() for name in self.BOTH}
        self.assertEqual(self.contents(installed), {**python, **rust})  # the drop-in, too, is as it was
        self.assertEqual([roll.runs(rust[f"{name}.service"]) for name in self.BOTH], [f"tools/native/run.sh {name}" for name in self.BOTH])

    def test_the_cutover_changes_no_unit_when_a_server_program_was_not_built(self):
        _, installed = self.cutover(programs=("velody-gateway",))
        python = self.contents(installed)
        with self.assertRaisesRegex(RuntimeError, "a build file is missing"):
            self.native_go(installed=installed)
        self.assertEqual((self.head(), self.done, self.contents(installed)), (self.one, [], python))

    def test_a_rust_server_that_does_not_come_back_brings_back_the_python_units(self):
        _, installed = self.cutover()
        python = self.contents(installed)
        started = []  # what each restart found its installed unit to start

        def meanwhile(service):
            started.append(roll.runs((installed / f"{service}.service").read_text()))
            if started[-1] == "tools/native/run.sh velody-gateway":
                raise RuntimeError("velody-gateway does not come back")

        self.meanwhile = meanwhile
        told = self.native_go(installed=installed)
        self.assertEqual((told["ok"], told["problem"], self.head()), (False, "velody-gateway does not come back", self.one))
        self.assertEqual(started, ["tools/native/run.sh velody-stage", "tools/native/run.sh velody-gateway", "backend/stage/director.py", "backend/voice_gateway.py"])
        self.assertEqual(self.done, ["daemon-reload", *self.BOTH, "daemon-reload", *self.BOTH])
        self.assertEqual(self.contents(installed), python)

    def test_the_way_back_by_hand_brings_back_the_python_units(self):
        _, installed = self.cutover()
        python = self.contents(installed)
        self.assertTrue(self.native_go(installed=installed)["ok"])
        self.done.clear()
        self.since = dict.fromkeys(self.BOTH, int(time.time()) + 60)  # they run what the roll brought
        told = self.go(undo=True, installed=installed)
        self.assertEqual((told["ok"], self.head(), self.done, self.contents(installed)), (True, self.one, ["daemon-reload", *self.BOTH], python))

    def stayed_behind(self):
        """The checkout was pulled to the cutover and the servers have started on it, with the Python units still installed."""
        new, installed = self.cutover()
        self.git(200, "pull", "-q")
        self.since = dict.fromkeys(self.BOTH, self.T0 + 300)
        return new, installed

    def test_a_roll_repairs_units_that_stayed_behind_the_checkout(self):
        new, installed = self.stayed_behind()
        python = self.contents(installed)
        with contextlib.redirect_stderr(io.StringIO()) as said:
            told = self.native_go(installed=installed, dry=True)
        self.assertEqual((told["services"], self.done, self.contents(installed)), (self.BOTH, [], python))
        self.assertIn(", ".join(self.BOTH), said.getvalue())
        told = self.native_go(installed=installed)
        self.assertEqual((told["ok"], told["services"], self.head(), self.done), (True, self.BOTH, new, ["daemon-reload", *self.BOTH]))
        self.assertEqual(self.contents(installed), {**python, **{f"{name}.service": UNITS[name].read_text() for name in self.BOTH}})

    def test_units_that_stayed_behind_get_what_was_installed_back_when_a_rust_server_fails(self):
        new, installed = self.stayed_behind()
        python = self.contents(installed)

        def meanwhile(service):
            if roll.runs((installed / f"{service}.service").read_text()) == "tools/native/run.sh velody-gateway":
                raise RuntimeError("velody-gateway does not come back")

        self.meanwhile = meanwhile
        told = self.native_go(installed=installed)
        self.assertEqual((told["ok"], told["problem"], self.head()), (False, "velody-gateway does not come back", new))
        self.assertEqual(self.done, ["daemon-reload", *self.BOTH, "daemon-reload", *self.BOTH])
        self.assertEqual(self.contents(installed), python)

    def test_a_roll_repairs_rust_units_left_over_a_python_checkout(self):
        installed = self.live.parent / "units"
        installed.mkdir()
        for name in self.BOTH:  # as a recovery leaves them that is cut off between the checkout and the units
            (installed / f"{name}.service").write_text(UNITS[name].read_text())
        self.activating.update(self.BOTH)  # this commit never built the programs: the servers fall over again and again
        self.meanwhile = self.activating.discard
        told = self.go(installed=installed)
        python = {f"{name}.service": (self.live / f"tools/systemd/{name}.service").read_text() for name in self.BOTH}
        self.assertEqual((told["ok"], told["services"], self.done, self.contents(installed)), (True, self.BOTH, ["daemon-reload", *self.BOTH], python))

    def test_a_roll_is_not_done_while_an_installed_unit_is_not_the_releases(self):
        _, installed = self.cutover()
        python = self.contents(installed)

        def meanwhile(service):
            if service == "velody-gateway" and self.done.count(service) == 1:
                (installed / f"{service}.service").write_text("[Service]\nExecStart=/bin/false\n")

        self.meanwhile = meanwhile
        told = self.native_go(installed=installed)
        self.assertEqual((told["ok"], self.head(), self.contents(installed)), (False, self.one, python))
        self.assertIn("installed unit of velody-gateway", told["problem"])

    def test_one_started_again_before_the_old_units_were_in_place_is_restarted_too(self):
        self.commit({"backend/actions.py": "2"})
        real = roll.go_back

        def go_back(back, new):
            real(back, new)
            self.since["velody-gateway"] = int(time.time()) + 90  # it fell and systemd started it, with the new unit still in place

        with mock.patch.object(roll, "go_back", go_back):
            told = self.go(falls="velody-stage")
        self.assertEqual((told["ok"], self.head(), self.done), (False, self.one, ["velody-stage", *self.BOTH]))

    def test_a_failed_roll_puts_back_the_units_that_ran_not_those_of_the_checkout(self):
        pulled, installed = self.stayed_behind()
        python = self.contents(installed)
        self.commit({"backend/actions.py": "2"})

        def meanwhile(service):
            if roll.runs((installed / f"{service}.service").read_text()) == "tools/native/run.sh velody-gateway":
                raise RuntimeError("velody-gateway does not come back")

        self.meanwhile = meanwhile
        told = self.native_go(installed=installed)
        self.assertEqual((told["ok"], self.head(), self.contents(installed)), (False, pulled, python))
        self.assertEqual(self.done, ["daemon-reload", *self.BOTH, "daemon-reload", *self.BOTH])

    def test_units_written_by_a_roll_that_was_cut_off_before_its_restarts_are_not_what_recovery_puts_back(self):
        _, installed = self.cutover()
        python = self.contents(installed)
        self.git(200, "pull", "-q")  # the servers, started before this, still run the Python release
        for name in self.BOTH:
            shutil.copyfile(self.live / f"tools/systemd/{name}.service", installed / f"{name}.service")

        def meanwhile(service):
            if roll.runs((installed / f"{service}.service").read_text()) == "tools/native/run.sh velody-gateway":
                raise RuntimeError("velody-gateway does not come back")

        self.meanwhile = meanwhile
        told = self.native_go(installed=installed)
        self.assertEqual((told["ok"], self.head(), self.contents(installed)), (False, self.one, python))

    def cut_off_way_back(self, rust):
        """The checkout is at ``one`` again and the units named in ``rust`` are still those of the release it left, which the stage still runs.
        Returns the folder of installed units."""
        self.commit({f"tools/systemd/{name}.service": UNITS[name].read_text() for name in rust})
        self.git(200, "pull", "-q")
        self.git(400, "reset", "-q", "--keep", self.one)
        installed = self.live.parent / "units"
        installed.mkdir()
        for name in self.BOTH:
            source = UNITS[name] if name in rust else self.live / f"tools/systemd/{name}.service"
            shutil.copyfile(source, installed / f"{name}.service")
        self.since = {"velody-stage": self.T0 + 300, "velody-gateway": self.T0 + 500}
        return installed

    def test_a_server_on_another_releases_unit_is_restarted_though_the_diff_does_not_name_it(self):
        installed = self.cut_off_way_back(rust=("velody-stage",))
        new = self.commit({"backend/native/velody-stage/src/main.rs": "2"})
        told = self.go(installed=installed)
        self.assertEqual((told["ok"], told["services"], self.head(), self.done), (True, ["velody-stage"], new, ["daemon-reload", "velody-stage"]))

    def test_the_checkouts_own_commit_finishes_a_way_back_that_was_cut_off(self):
        installed = self.cut_off_way_back(rust=tuple(self.BOTH))
        self.activating.add("velody-gateway")
        self.meanwhile = self.activating.discard
        told = self.go(to=self.one, installed=installed)
        python = {f"{name}.service": (self.live / f"tools/systemd/{name}.service").read_text() for name in self.BOTH}
        self.assertEqual((told["ok"], told["to"], self.head(), self.done, self.contents(installed)), (True, self.one, self.one, ["daemon-reload", *self.BOTH], python))

    def test_a_server_the_roll_leaves_alone_goes_back_too_when_it_was_started_during_it(self):
        self.commit({"backend/stage/web/stage.js": "2"})
        self.meanwhile = lambda service: self.since.update({"velody-gateway": int(time.time()) + 60})  # systemd started it on the new checkout
        told = self.go(falls="velody-stage")
        self.assertEqual((told["services"], self.head(), self.done), (["velody-stage"], self.one, ["velody-stage", *self.BOTH]))

    @contextlib.contextmanager
    def moves_at(self, *seconds):
        """git records the roll's moves of the checkout at these seconds, one after another: a later run can tell what was started between them."""
        left = iter(seconds)

        def at(move):
            def moved(*args):
                with mock.patch.dict(os.environ, GIT_COMMITTER_DATE=f"@{self.T0 + next(left)} +0000"):
                    move(*args)

            return moved

        with mock.patch.multiple(roll, bring=at(roll.bring), go_back=at(roll.go_back)):
            yield

    def finish_the_way_back(self, installed):
        """``--to`` the commit the cut off way back left the checkout at: the stage has been restarted on it, the gateway still runs the release left."""
        self.since = {"velody-stage": self.T0 + 500, "velody-gateway": self.T0 + 300}
        self.done.clear()
        self.meanwhile = lambda service: None
        told = self.go(to=self.one, installed=installed)
        self.assertEqual((told["ok"], told["to"], self.head(), self.done), (True, self.one, self.one, ["daemon-reload", *self.BOTH]))

    def test_a_way_back_cut_off_after_the_units_is_finished_by_the_checkouts_own_commit(self):
        _, installed = self.cutover()
        python = self.contents(installed)

        def meanwhile(service):
            raise Killed

        with self.moves_at(200, 400):
            self.assertTrue(self.native_go(installed=installed)["ok"])
            self.since = dict.fromkeys(self.BOTH, self.T0 + 300)
            self.meanwhile = meanwhile
            with self.assertRaises(Killed):
                self.go(undo=True, installed=installed)
        self.assertEqual(self.contents(installed), python)
        self.finish_the_way_back(installed)

    def test_a_recovery_cut_off_after_the_units_is_finished_by_the_checkouts_own_commit(self):
        _, installed = self.cutover()
        python = self.contents(installed)

        def meanwhile(service):
            if service == "velody-gateway":
                raise RuntimeError("velody-gateway does not come back")
            if self.done.count(service) == 2:  # the first restart of the way back, with its units in place
                raise Killed

        self.meanwhile = meanwhile
        with self.moves_at(200, 400), self.assertRaises(Killed):
            self.native_go(installed=installed)
        self.assertEqual(self.contents(installed), python)
        self.finish_the_way_back(installed)

    def goes_back_to_what_ran(self, new, installed, python):
        """``--to new`` with a gateway that does not run it: checkout and units come back to what the servers ran."""

        def meanwhile(service):
            if roll.runs((installed / f"{service}.service").read_text()) == "tools/native/run.sh velody-gateway":
                raise RuntimeError("velody-gateway does not come back")

        self.meanwhile = meanwhile
        self.done.clear()
        told = self.native_go(installed=installed)
        self.assertEqual((told["ok"], told["from"], told["to"], self.head(), self.contents(installed)), (False, self.one, new, self.one, python))

    def test_a_roll_cut_off_between_the_move_and_the_units_still_goes_back_from_there(self):
        new, installed = self.cutover()
        python = self.contents(installed)
        with mock.patch.object(roll, "put_units", side_effect=Killed), self.assertRaises(Killed):
            self.native_go(installed=installed)
        self.assertEqual((self.head(), self.contents(installed)), (new, python))
        self.goes_back_to_what_ran(new, installed, python)

    def test_a_pull_by_hand_ahead_of_what_runs_still_goes_back_to_what_runs(self):
        new, installed = self.cutover()
        self.git(200, "pull", "-q")
        self.goes_back_to_what_ran(new, installed, self.contents(installed))

    def test_the_way_back_survives_a_roll_that_is_cut_off_after_its_restarts(self):
        new, installed = self.cutover()

        def meanwhile(service):
            if service == "velody-gateway":
                raise Killed

        self.meanwhile = meanwhile
        with self.moves_at(200), self.assertRaises(Killed):
            self.native_go(installed=installed)
        self.meanwhile = lambda service: None
        self.since = dict.fromkeys(self.BOTH, self.T0 + 300)  # both run the new release
        self.done.clear()
        told = self.native_go(installed=installed)
        state = self.live.parent / "state"
        record = json.loads((state / "back.json").read_text())
        self.assertEqual((told["ok"], self.done, record, (state / roll.PENDING).exists()), (True, [], {"from": self.one, "to": new}, False))

    def test_finishing_a_way_back_that_was_cut_off_removes_the_queue_unit_too(self):
        self.queue_release()
        units = self.live.parent / "units"
        units.mkdir()

        def install(_):
            (units / "velody-queue.service").write_text("")

        with mock.patch.multiple(roll, UNITS=units, queue_health=lambda: "ok"):
            with self.moves_at(200, 400):
                with mock.patch.object(roll, "queue_unit", install):
                    self.assertTrue(self.go()["ok"])
                self.since = dict.fromkeys([*self.BOTH, "velody-queue"], self.T0 + 300)  # all of them run the release with the queue
                with mock.patch.object(roll, "queue_unit", side_effect=Killed), self.assertRaises(Killed):
                    self.go(undo=True)  # cut off after the checkout and the units, before the queue's unit went
            self.done.clear()
            with mock.patch.object(roll, "queue_unit", self.done.append):
                told = self.go(to=self.one)
        self.assertEqual((told["ok"], self.head(), self.done), (True, self.one, [False, *self.BOTH]))

    def test_a_queue_unit_left_by_a_cut_off_roll_goes_when_the_version_before_has_none(self):
        self.queue_release()
        units = self.live.parent / "units"
        units.mkdir()

        def install_and_die(_):
            (units / "velody-queue.service").write_text("")
            raise Killed

        with mock.patch.multiple(roll, UNITS=units, queue_health=lambda: "ok"):
            with mock.patch.object(roll, "queue_unit", install_and_die), self.assertRaises(Killed):
                self.go()
            self.activating.add("velody-queue")  # enabled, not yet started
            self.since["velody-queue"] = 0
            with mock.patch.object(roll, "queue_unit", self.done.append):
                told = self.go(falls="velody-gateway")
        self.assertEqual((told["ok"], self.head()), (False, self.one))
        self.assertEqual(self.done, ["velody-stage", "velody-queue", "velody-gateway", "stop velody-queue", "velody-stage", "velody-gateway", False])

    def test_units_no_server_has_run_on_the_checkout_are_not_what_recovery_puts_back(self):
        _, installed = self.cutover()
        python = self.contents(installed)

        def meanwhile(service):
            raise Killed  # at the first restart: the retry sees every server as it was before

        self.meanwhile = meanwhile
        with self.assertRaises(Killed):
            self.native_go(installed=installed)
        newer = self.commit({f"tools/systemd/{name}.service": UNITS[name].read_text() + "# next\n" for name in self.BOTH})
        self.goes_back_to_what_ran(newer, installed, python)

    def test_the_worker_without_a_unit_must_survive_the_wait(self):
        self.native(before='mkdir -p backend/.native/aaaaaaaaaaaaaaaa\nworker=backend/.native/aaaaaaaaaaaaaaaa/velody-work\nprintf worker > "$worker"\nchmod +x "$worker"\n')
        self.commit({"backend/native/Cargo.toml": '[workspace]\nmembers = ["velody-bridge", "velody-work"]\n[workspace.metadata.velody]\nworkers = ["velody-work"]\n'})
        wait = roll.wait_for_quiet

        def lose_worker(*args):
            worker = self.installed / "velody-work"
            self.assertTrue(os.access(worker, os.X_OK))
            worker.unlink()
            return wait(*args)

        with mock.patch.object(roll, "wait_for_quiet", lose_worker), self.assertRaisesRegex(RuntimeError, "a build file is missing"):
            self.native_go()
        self.assertEqual((self.head(), self.done), (self.one, []))

    def test_source_id_tool_must_survive_the_wait_before_the_checkout_moves(self):
        tool = "backend/.native/cccccccccccccccc/velody-source-id"
        self.native(before=f'mkdir -p "$(dirname {tool})"\nprintf "#!/bin/sh\\n" > {tool}\nchmod 755 {tool}\n')
        script = self.origin / roll.ID_SCRIPT
        script.touch()
        script.chmod(0o755)
        new = self.commit({roll.ID_SCRIPT: '#!/bin/sh\ntest "$1" = --tool-id || exit 1\necho ' + "c" * 64 + "\n"})
        wait = roll.wait_for_quiet

        def lose_tool(*args):
            self.assertEqual(self.head(), self.one)
            self.assertTrue(os.access(self.live / tool, os.X_OK))
            (self.live / tool).unlink()
            return wait(*args)

        with mock.patch.object(roll, "wait_for_quiet", lose_tool), self.assertRaisesRegex(RuntimeError, "a build file is missing"):
            self.native_go()
        self.assertEqual((self.head(), self.done), (self.one, []))
        (self.live / tool).parent.rmdir()
        self.assertTrue(self.native_go()["ok"])
        self.assertEqual(self.head(), new)
        self.assertTrue(os.access(self.live / tool, os.X_OK))
        self.assertEqual(self.done, self.BOTH)

    def test_each_native_service_is_compared_with_the_version_it_loaded(self):
        new = self.native()
        self.git(200, "pull", "-q")
        self.since["velody-gateway"] = self.T0 + 300
        told = self.native_go()
        self.assertEqual((told["from"], self.head(), self.done), (new, new, ["velody-stage"]))

    def test_a_failed_build_says_why_and_nothing_moves(self):
        self.native(build="printf 'cargo is missing\\ninstall Rust\\n' >&2; exit 1\n")
        with self.assertRaisesRegex(RuntimeError, r"the Rust build failed: cargo is missing install Rust$"):
            self.native_go()
        self.assertEqual((self.head(), self.done, self.git(0, "status", "--porcelain")), (self.one, [], ""))
        self.assertFalse(self.installed.parent.exists())

    def test_the_build_runs_at_lower_priority(self):
        priority = min(os.getpriority(os.PRIO_PROCESS, 0) + 10, 19)
        self.native(before=f"python3 -c 'import os; assert os.getpriority(os.PRIO_PROCESS, 0) == {priority}'\n")
        self.assertTrue(self.native_go()["ok"])

    def test_the_source_id_is_64_lowercase_hex_digits(self):
        for source_id in ("a" * 63, "a" * 65, "A" * 64, "g" * 64):
            with self.subTest(source_id):
                self.native(source_id=source_id)
                with self.assertRaisesRegex(RuntimeError, "the Rust loader did not give a source ID"):
                    self.native_go()
                self.assertEqual((self.head(), self.done, self.installed.parent.exists()), (self.one, [], False))

    def test_a_timed_out_build_ends_its_children(self):
        child = self.live.parent / "child"
        self.native(build=f'sleep 30 & echo $! > "{child}"; wait\n')
        with mock.patch.object(roll, "BUILD_S", 1), self.assertRaisesRegex(RuntimeError, "the Rust build took more than 1 seconds"):
            self.native_go()
        state = Path(f"/proc/{child.read_text().strip()}/stat")
        end = time.monotonic() + 2
        while state.exists() and time.monotonic() < end:
            try:
                if state.read_text().split()[2] in ("Z", "X"):
                    break
            except FileNotFoundError:
                break
            time.sleep(0.02)
        else:
            self.assertFalse(state.exists(), "the build's child is still running")
        self.assertEqual((self.head(), self.done, self.installed.parent.exists()), (self.one, [], False))

    def test_a_broken_build_is_not_replaced(self):
        self.native()
        self.installed.mkdir(parents=True)
        module = self.installed / roll.MODULE
        module.write_text("a different source ID")
        binary = self.installed / "velody-bridge"
        binary.write_text("#!/bin/sh\n")
        binary.chmod(0o755)
        with self.assertRaisesRegex(RuntimeError, "is broken: the module has a different source ID"):
            self.native_go()
        self.assertEqual((self.head(), self.done, module.read_text()), (self.one, [], "a different source ID"))

    def test_a_bad_copy_is_not_published(self):
        self.native()
        copy = shutil.copy2
        exclude = self.live / ".git/info/exclude"
        before = exclude.read_bytes()

        for fault, name, damage in (
            ("missing", roll.MODULE, lambda at, src: at.unlink()),
            ("empty", roll.MODULE, lambda at, src: at.write_bytes(b"")),
            ("linked", roll.MODULE, lambda at, src: (at.unlink(), at.symlink_to(src))),
            ("not executable", "velody-bridge", lambda at, src: at.chmod(0o644)),
            ("different ID", roll.MODULE, lambda at, src: at.write_text("a different source ID")),
        ):

            def copied(src, at):
                there = Path(copy(src, at))
                if src.name == name:
                    damage(there, src)
                return there

            why = "the module has a different source ID" if fault == "different ID" else "a build file is missing, empty, linked or not executable"
            with self.subTest(fault=fault), mock.patch.object(roll.shutil, "copy2", copied), self.assertRaisesRegex(RuntimeError, f"is broken: {why}$"):
                self.native_go()
            self.assertEqual((self.head(), self.done, list(self.installed.parent.iterdir()), exclude.read_bytes()), (self.one, [], [], before))

    def test_a_build_published_by_somebody_else_is_not_replaced(self):
        self.native()
        real = roll.run
        won = []

        def run(*argv, **more):
            if argv[0] == "mv":
                self.installed.mkdir()
                won.append(self.installed.stat().st_ino)
            return real(*argv, **more)

        with mock.patch.object(roll, "run", run), self.assertRaisesRegex(RuntimeError, "is broken: a build file is missing"):
            self.native_go()
        self.assertEqual((self.head(), self.done, list(self.installed.iterdir()), [self.installed.stat().st_ino]), (self.one, [], [], won))

    def test_the_way_back_and_the_next_try_keep_both_builds(self):
        old = self.native()
        self.assertTrue(self.native_go()["ok"])
        was = self.installed
        self.since = dict.fromkeys(self.BOTH, int(time.time()) + 60)
        new = self.native("b")
        self.assertFalse(self.native_go(falls="velody-gateway")["ok"])
        self.assertEqual(self.head(), old)
        self.assertEqual({at.name for at in was.parent.iterdir()}, {was.name, self.installed.name})
        module = self.installed / roll.MODULE
        inode = module.stat().st_ino
        self.assertTrue(self.native_go()["ok"])
        self.assertEqual((self.head(), module.stat().st_ino, self.git(0, "status", "--porcelain")), (new, inode, ""))

    def test_only_work_in_the_loaders_rust_inputs_holds_up_a_roll(self):
        old = self.native()
        self.git(200, "pull", "-q")
        new = self.commit({"README.md": "some words"})
        self.since = dict.fromkeys(self.BOTH, self.T0 + 300)
        member = "backend/native/velody-bridge"
        files = {f"{member}/README.md": "mine", f"{member}/src/target/scratch.rs": "mine", "backend/native/other/src/scratch.rs": "mine"}
        for file, text in files.items():
            at = self.live / file
            at.parent.mkdir(parents=True, exist_ok=True)
            at.write_text(text)

        for file, kind in ((f"{member}/src/main.rs", "changed"), (roll.LOADER, "staged"), (f"{member}/src/extra.scratch.rs", "untracked and ignored")):
            with self.subTest(file=file, kind=kind):
                at = self.live / file
                at.write_text("unfinished work")
                if kind == "staged":
                    self.git(0, "add", file)
                    self.git(0, "restore", "--worktree", "--source=HEAD", file)
                with self.assertRaisesRegex(RuntimeError, f"in the way: {file}$"):
                    self.native_go()
                self.assertEqual((self.head(), self.done), (old, []))
                if kind == "untracked and ignored":
                    at.unlink()
                else:
                    self.git(0, "restore", "--staged", "--worktree", file)
        self.assertEqual((self.native_go()["ok"], self.head(), self.done), (True, new, []))

    def test_the_way_back_has_its_own_build_before_waiting_even_when_guessed(self):
        old = self.native()
        was = self.installed
        self.git(200, "pull", "-q")
        self.native("b")
        wait = roll.wait_for_quiet

        def before_wait(*args):
            self.assertEqual((self.head(), (was / roll.MODULE).read_text()), (old, "a" * 64))
            return wait(*args)

        for start in (self.T0 + 300, 0):
            with self.subTest(start), mock.patch.object(roll, "wait_for_quiet", before_wait):
                self.since = dict.fromkeys(self.BOTH, start)
                self.assertFalse(self.native_go(falls="velody-gateway")["ok"])
                self.assertEqual(self.head(), old)
                shutil.rmtree(was)

    def test_a_broken_build_for_the_way_back_stops_the_roll(self):
        old = self.native()
        self.git(200, "pull", "-q")
        self.since = dict.fromkeys(self.BOTH, self.T0 + 300)
        was = self.installed
        was.mkdir(parents=True)
        self.native("b")
        with self.assertRaisesRegex(RuntimeError, f"{was} is broken:"):
            self.native_go()
        self.assertEqual((self.head(), self.done, self.installed.exists(), list(was.iterdir())), (old, [], False, []))

    def test_both_builds_must_still_be_whole_after_waiting(self):
        for source in ("old", "new"):
            with self.subTest(source):
                self.setUp()
                old = self.native()
                self.git(200, "pull", "-q")
                self.since = dict.fromkeys(self.BOTH, self.T0 + 300)
                was = self.installed
                self.native("b")
                wait = roll.wait_for_quiet

                def while_waiting(*args):
                    if source == "old":
                        (was / roll.MODULE).write_text("b" * 64)
                    else:
                        shutil.rmtree(self.installed)
                    return wait(*args)

                with (
                    mock.patch.object(roll, "wait_for_quiet", while_waiting),
                    self.assertRaisesRegex(RuntimeError, "is broken: the module has a different source ID|is missing; the checkout was not moved"),
                ):
                    self.native_go()
                self.assertEqual((self.head(), self.done), (old, []))

    def test_a_pull_by_hand_gets_its_missing_build_without_restarting_anybody(self):
        new = self.native()
        self.git(200, "pull", "-q")
        self.since = dict.fromkeys(self.BOTH, self.T0 + 300)
        self.activating = {"velody-stage"}
        with self.assertRaisesRegex(RuntimeError, "velody-stage is not healthy"):
            self.native_go()
        self.activating.clear()
        self.assertEqual((self.head(), self.done), (new, []))
        self.assertEqual((self.installed / roll.MODULE).read_text(), self.id)
        with mock.patch.object(roll, "build_native", side_effect=AssertionError("the working build should be reused")):
            self.assertEqual((self.native_go()["ok"], self.done), (True, []))
            (self.installed / roll.MODULE).unlink()
            with self.assertRaisesRegex(RuntimeError, "is broken: a build file is missing"):
                self.native_go()


if __name__ == "__main__":
    unittest.main()
