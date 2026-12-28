"""The guards themselves: each rule sees what it is there for, and lets pass what is right."""

import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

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

    def test_rust_replants_are_unique_real_changes_inside_the_copy(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            file = root / "backend/demo/src/lib.rs"
            file.parent.mkdir(parents=True)
            original = b"fn a() {\r\n    save()?;\r\n}\r\nfn b() {}\r\n"
            file.write_bytes(original)
            alias = file.with_name("alias.rs")
            alias.symlink_to(file)
            item = dict(file=str(file.relative_to(root)), old="save()?;", new="save();")
            for bad in (
                [],
                [dict(item, old="")],
                [dict(item, old="missing")],
                [dict(item, old="fn")],
                [dict(item, new=item["old"])],
                [dict(item, file=str(file))],
                [dict(item, file="../file.rs")],
                [dict(item, file="backend/demo/src/alias.rs")],
                [item, dict(item, old=item["new"], new=item["old"])],
                [item, item],
            ):
                with self.subTest(bad=bad), self.assertRaises(ValueError):
                    prove._rust_plant(root, bad)
            change = prove._rust_plant(root, [item, dict(item, old="b()", new="c()")])
            self.assertEqual(change.sites, {file: {2, 4}})
            with self.assertRaisesRegex(RuntimeError, "failure"):
                with change:
                    self.assertEqual(file.read_bytes(), original.replace(b"save()?", b"save()").replace(b"b()", b"c()"))
                    raise RuntimeError("failure")
            self.assertEqual(file.read_bytes(), original)

    def test_only_a_primary_error_at_the_changed_site_is_proof(self):
        crate = ledger.crates(ledger.ROOT)["velody-queue"]
        file = crate.directory / "src/db.rs"
        span = dict(file_name="src/db.rs", is_primary=True, line_start=10, line_end=12)

        def errors(**fields):
            msg = dict(level="error", code={"code": "unused_must_use"}, spans=[{**span, **fields}])
            line = json.dumps(dict(reason="compiler-message", message=msg, manifest_path=str(crate.directory / "Cargo.toml")))
            return prove._errors(line, crate, ledger.ROOT, {file: {12}, file.with_name("other.rs"): {3}})

        self.assertIn("unused_must_use", errors())
        for altered in (dict(is_primary=False), dict(line_end=11), dict(line_start=14, line_end=14), dict(file_name="src/keep.rs")):
            with self.subTest(altered=altered):
                self.assertNotIn("unused_must_use", errors(**altered))

    def test_a_named_failure_needs_the_completed_assertion_and_its_own_exit(self):
        exact = "guard_store::copy"
        marker = "must be rollback mode"
        ok = f"running 1 test\ntest {exact} ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 23 filtered out; finished in 0.01s\n"
        fail = (
            f"running 1 test\ntest {exact} ... FAILED\n\nfailures:\n\n---- {exact} stdout ----\n\n"
            f"thread '{exact}' (9) panicked at src/lib.rs:7:5:\nassertion `left == right` failed: {marker}\n  left: 2\n right: 1\n\n"
            f"failures:\n    {exact}\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 0.01s\n"
        )
        self.assertEqual(prove._test_result(0, ok, exact, marker)[0], "green")
        self.assertEqual(prove._test_result(101, fail, exact, marker)[0], "red")
        for code, out in (
            (0, ""),
            (0, ok.replace("... ok", "... ignored")),
            (0, ok.replace("1 test", "0 tests")),
            (0, fail),
            (None, f"test {exact} ... "),
            (None, fail),
            (-9, fail),
            (1, fail),
            (127, fail),
            (137, fail),
            (101, fail + ok),
            (101, fail.replace(marker, "disk full")),
            (101, fail.replace(marker, "unrelated: " + marker)),
            (101, fail.replace("assertion `left == right` failed", "unwrap failed")),
            (101, fail.replace(exact, "other")),
            (101, fail.partition("test result:")[0]),
            (101, fail + "fatal runtime error\n"),
        ):
            with self.subTest(code=code, output=out[:64]):
                self.assertEqual(prove._test_result(code, out, exact, marker)[0], "error")

    def test_a_dirty_baseline_never_runs_the_replant(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            file = root / "backend/queue/src/db.rs"
            file.parent.mkdir(parents=True)
            file.write_bytes(b"save()?;\n")
            item = dict(file=str(file.relative_to(root)), old="save()?;", new="save();")
            entry = dict(id="faults-queue-03", at="demo", rust=dict(guards=["rustc:unused_must_use"], replant=item))
            with patch.object(prove, "_run_rust", return_value=(101, "already broken")) as run:
                result = prove.RustCopy(root).replay(entry, False)
            self.assertFalse(result.caught)
            self.assertIn("baseline", result.detail)
            self.assertEqual(run.call_count, 1)
            self.assertEqual(file.read_bytes(), b"save()?;\n")

    def test_cargo_must_produce_the_matching_fresh_executable(self):
        test = ledger.RustTest("lib", "demo", "tests::check", False)
        with tempfile.TemporaryDirectory() as tmp:
            cwd = Path(tmp).resolve()
            target = cwd / "target"
            target.mkdir()
            binary = target / "demo"
            binary.touch(mode=0o700)
            row = dict(reason="compiler-artifact", target=dict(kind=["lib"], name="demo"), profile=dict(test=True), manifest_path=str(cwd / "Cargo.toml"), executable=str(binary), fresh=False)
            line = json.dumps(row)
            self.assertEqual(prove._test_artifact(line, cwd, target, test, True), binary)
            for out in ("", line + "\n" + line, json.dumps(dict(row, fresh=True)), json.dumps(dict(row, manifest_path="other/Cargo.toml")), json.dumps(dict(row, executable=str(cwd / "outside")))):
                with self.subTest(out=out), self.assertRaises(ValueError):
                    prove._test_artifact(out, cwd, target, test, True)
            binary.unlink()
            with self.assertRaises(ValueError):
                prove._test_artifact(line, cwd, target, test, True)

    def test_compiler_crash_or_truncated_stream_is_not_a_completed_build(self):
        failed = json.dumps(dict(reason="build-finished", success=False))
        self.assertTrue(prove._finished(failed, False))
        for text in ("", failed[:-1], failed + "\n" + failed, failed + "\nerror: process (signal: 9, SIGKILL)", failed + "\nerror: internal compiler error"):
            with self.subTest(text=text):
                self.assertFalse(prove._finished(text, False))

    def test_an_empty_selection_does_not_pass(self):
        self.assertNotEqual(prove.rust_main(["--rust", "no-such-historical-id"]), 0)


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
