"""The guards themselves: each rule sees what it is there for, and lets pass what is right."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "guards"))
import ledger
import prove
import release
import rules

BAD_AND_GOOD = {
    "child-stdin": ("import subprocess\nsubprocess.run(['x'], timeout=5)\n", "import subprocess\nsubprocess.run(['x'], stdin=subprocess.DEVNULL, timeout=5)\n"),
    "child-timeout": ("import subprocess\nsubprocess.run(['x'], stdin=subprocess.DEVNULL)\n", "import subprocess\nsubprocess.run(['x'], stdin=subprocess.DEVNULL, timeout=5)\n"),
    "url-timeout": ("import urllib.request\nurllib.request.urlopen('x')\n", "import urllib.request\nurllib.request.urlopen('x', timeout=5)\n"),
    "no-bound": (
        "from collections import deque\nclass A:\n    def __init__(self):\n        self.x = deque()\n",
        "from collections import deque\nclass A:\n    def __init__(self):\n        self.x = deque(maxlen=9)\n",
    ),
    "silent-except": ("try:\n    f()\nexcept Exception:\n    pass\n", "try:\n    f()\nexcept Exception:\n    log.exception('f')\n"),
}


class RulesTest(unittest.TestCase):
    def test_each_rule_sees_what_is_wrong_and_nothing_else(self):
        for name, (bad, good) in BAD_AND_GOOD.items():
            rule = [r for r in rules.RULES if r.name == name]
            with self.subTest(name):
                self.assertEqual(len(rule), 1)
                self.assertTrue(list(rules.broken(bad, rule, "backend/x.py")))
                self.assertEqual(list(rules.broken(good, rule, "backend/x.py")), [])


class LedgerTest(unittest.TestCase):
    LOG = "## [1.0.1] - 2026-01-01\n### Fixed\n- it hung\n- it was late\n### Added\n- a song\n"
    ONE = {"at": "x#1", "fixed": "1.0.1", "says": "it hung", "cause": "c", "kind": "stuck", "guards": ["ruff:F821"], "replant": {"file": "a", "old": "b", "new": "c"}}

    def test_a_repair_without_an_entry_is_told(self):
        said = ledger.wrong([self.ONE], self.LOG)
        self.assertEqual(len(said), 1)
        self.assertIn("it was late", said[0])

    def test_a_guard_that_is_not_there_is_told(self):
        said = ledger.wrong([{**self.ONE, "guards": ["test:test_guards.LedgerTest.test_nobody_wrote"]}], "")
        self.assertTrue(any("there is no guard" in s for s in said))

    def test_too_many_without_a_guard_are_told(self):
        bare = {"at": "x#2", "fixed": "abc", "cause": "c", "kind": "stuck", "unguarded": "why"}
        self.assertTrue(any("must be 90%" in s for s in ledger.wrong([bare], "")))

    def test_a_retired_or_missing_check_does_not_shrink_the_historical_cohort(self):
        history = ledger.rust_history()
        entries = ledger.incidents()
        self.assertEqual(ledger.history_errors(history, entries), [])
        self.assertEqual(len(history), 126)
        self.assertEqual(ledger.RUST_REQUIRED, 114)
        for altered in (history[:-1], history[:-1] + [history[0]], history + [history[-1]], history[1:] + [{**history[0], "invariant": ""}]):
            with self.subTest(last=altered[-1]["id"]):
                self.assertTrue(ledger.history_errors(altered, entries))
        entry = next(item for item in entries if item.get("id") == "faults-queue-80")
        self.assertTrue(ledger.history_errors(history, [entry, entry]))
        self.assertTrue(ledger.history_errors(history, [{**entry, "no_failure": "retired"}]))
        later = {**entry, "id": "rust-later-example"}
        self.assertEqual(ledger.history_errors(history, [later]), [])
        self.assertIn("0 of 126 have a registered guard", ledger.table([later]))
        self.assertIn("1 of 126 have a registered guard", ledger.table([entry, later]))


class ProveTest(unittest.TestCase):
    def test_a_stale_replant_is_no_proof(self):
        self.assertIn("stale", prove.plant(ledger.ROOT, {"replant": {"file": "gradle.properties", "old": "no such words", "new": ""}}))


class ReleaseTest(unittest.TestCase):
    LOG = "## [1.0.2] - 2026-01-01\n\n### Fixed\n\n- x\n"

    def wrong(self, name="1.0.2", code=8, server="1.0.2", log=LOG, out=None):
        return release.wrong(f"VELODY_VERSION_NAME={name}\nVELODY_VERSION_CODE={code}\n", f'SERVER_VERSION = "{server}"\n', log, {"1.0.1": 7} if out is None else out)

    def test_a_version_that_fits_is_let_through(self):
        self.assertEqual(self.wrong(), [])

    def test_what_a_phone_would_not_take_is_told(self):
        for bad in ({"code": 7}, {"server": "1.0.1"}, {"log": "## [1.0.1]\n"}, {"out": {"1.0.3": 5}}):
            with self.subTest(bad):
                self.assertTrue(self.wrong(**bad))


if __name__ == "__main__":
    unittest.main()
