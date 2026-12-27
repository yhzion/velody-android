import importlib.util
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("roll", ROOT / "deploy/roll.py")
roll = importlib.util.module_from_spec(spec)
spec.loader.exec_module(roll)
STARTS = {name: roll.runs(file.read_text()) for name, file in roll.units(ROOT).items()}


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
        self.assertEqual(self.concerns("backend/server.py"), ["velody-bridge"])
        self.assertEqual(self.concerns("tools/senses/server.py"), ["velody-senses"])
        self.assertEqual(self.concerns("tools/systemd/velody-gateway.service"), ["velody-gateway"])

    def test_nobody_is_disturbed_for_the_app_the_tests_or_the_words(self):
        self.assertEqual(self.concerns("app/src/main/AndroidManifest.xml", "CHANGELOG.md", "backend/tests/test_actions.py", "gradle.properties"), [])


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
    def go(self, falls="", branch="main", active=lambda service: True):
        """What is done, in order, when ``falls`` does not come back."""
        done = []

        def run(*argv, **more):
            done.append(" ".join(argv))
            if argv[:2] == ("git", "rev-parse"):
                return "old" if argv[2] == "main" else "new"
            return {"git branch": branch, "git diff": "backend/actions.py"}.get(" ".join(argv[:2]), "")

        def restart(service):
            done.append(f"restart {service}")
            if service == falls:
                raise RuntimeError(f"{service} does not come back")

        with mock.patch.multiple(roll, run=run, restart=restart, active=active, look_at=lambda target: None, wait_for_quiet=lambda hours, busy, then: not busy() and then(), busy=lambda: False, in_the_way=lambda new: ([], []), units=lambda root: {}, put_units=lambda *a: None):
            return roll.roll("origin/main", 1, False), done

    def test_the_new_version_runs(self):
        told, done = self.go()
        self.assertEqual((told["ok"], told["services"]), (True, ["velody-stage", "velody-gateway"]))
        self.assertEqual(done[-3:], ["git merge --ff-only --no-overwrite-ignore new", "restart velody-stage", "restart velody-gateway"])

    def test_all_of_it_goes_back_when_one_does_not_come_back(self):
        told, done = self.go(falls="velody-gateway")
        self.assertEqual((told["ok"], told["problem"]), (False, "velody-gateway does not come back"))
        self.assertEqual(done[-3:], ["git reset --keep old", "systemctl --user restart velody-stage", "systemctl --user restart velody-gateway"])

    def test_a_checkout_somebody_works_in_is_left_alone(self):
        with self.assertRaisesRegex(RuntimeError, "is on fix/other"):
            self.go(branch="fix/other")

    def test_what_is_switched_off_stays_off(self):
        self.assertEqual(self.go(active=lambda service: service == "velody-stage")[0]["services"], ["velody-stage"])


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
        with mock.patch.multiple(roll, LIVE=self.live, look_at=lambda target: None, put_units=lambda *a: None, wait_for_quiet=lambda hours, busy, then: wait(hours, busy, self.clock, sleep, then)):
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


if __name__ == "__main__":
    unittest.main()
