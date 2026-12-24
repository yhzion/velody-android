import importlib.util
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
                return "old" if argv[2] == "HEAD" else "new"
            return {"git branch": branch, "git diff": "backend/actions.py"}.get(" ".join(argv[:2]), "")

        def restart(service):
            done.append(f"restart {service}")
            if service == falls:
                raise RuntimeError(f"{service} does not come back")

        with mock.patch.multiple(roll, run=run, restart=restart, active=active, look_at=lambda target: None, wait_for_quiet=lambda hours: True, units=lambda root: {}, put_units=lambda *a: None):
            return roll.roll("origin/main", 1, False), done

    def test_the_new_version_runs(self):
        told, done = self.go()
        self.assertEqual((told["ok"], told["services"]), (True, ["velody-stage", "velody-gateway"]))
        self.assertEqual(done[-3:], ["git merge --ff-only new", "restart velody-stage", "restart velody-gateway"])

    def test_all_of_it_goes_back_when_one_does_not_come_back(self):
        told, done = self.go(falls="velody-gateway")
        self.assertEqual((told["ok"], told["problem"]), (False, "velody-gateway does not come back"))
        self.assertEqual(done[-3:], ["git reset --keep old", "systemctl --user restart velody-stage", "systemctl --user restart velody-gateway"])

    def test_a_checkout_somebody_works_in_is_left_alone(self):
        with self.assertRaisesRegex(RuntimeError, "is on fix/other"):
            self.go(branch="fix/other")

    def test_what_is_switched_off_stays_off(self):
        self.assertEqual(self.go(active=lambda service: service == "velody-stage")[0]["services"], ["velody-stage"])


if __name__ == "__main__":
    unittest.main()
