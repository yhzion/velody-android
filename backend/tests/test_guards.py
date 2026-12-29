"""The guards themselves: each rule sees what it is there for, and lets pass what is right."""

import json
import subprocess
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
import rust
import updates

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


class UnportedTest(unittest.TestCase):
    def test_nothing_may_start_or_release_a_program_with_a_part_that_is_not_ported(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)

            def put(path: str, text: str) -> None:
                (root / path).parent.mkdir(parents=True, exist_ok=True)
                (root / path).write_text(text)

            # the gateway is built of a library that has a part to come; its own unit still runs the Python file of the same name
            put("backend/native/velody-half/Cargo.toml", "[package]\n")
            put("backend/native/velody-half/src/lib.rs", 'fn ask() {\n    not_yet("G7", "ask")\n}\n')
            put("backend/native/velody-gateway/Cargo.toml", '[package]\n[dependencies]\nvelody-half = { path = "../velody-half" }\n')
            put("backend/native/velody-gateway/src/main.rs", "fn main() {}\n")
            put("tools/systemd/velody-gateway.service", "Wants=velody-gateway.service\nExecStart=/usr/bin/python3 %h/backend/voice_gateway.py\n")
            put("deploy/roll.py", 'ORDER = ("velody-gateway",)\n')
            put("tools/native/build.sh", "# target/release/velody-gateway comes later\n")
            self.assertEqual(rust.unported(root), [])
            for path, text in (
                ("tools/systemd/velody-gateway.service", "ExecStart=%h/tools/native/run.sh velody-gateway 8121\n"),
                ("deploy/systemd/other.service", "ExecStartPre=%h/backend/native/target/release/velody-gateway\n"),
                ("tools/native/run.sh", "exec target/release/velody-gateway\n"),
                ("tools/native/build.sh", 'install -m 0755 -- target/release/velody-gateway "$bin"\n'),
                ("deploy/roll.py", 'crates = path_crates(root, f"{RUST}velody-gateway")\n'),
            ):
                with self.subTest(path=path):
                    before = (root / path).read_text() if (root / path).is_file() else None
                    put(path, text)
                    found = rust.unported(root)
                    self.assertEqual(len(found), 1, found)
                    self.assertIn("backend/native/velody-half: 1 parts are not ported", found[0])
                    self.assertIn(path, found[0])
                    (root / path).unlink() if before is None else put(path, before)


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

    def test_a_rust_failure_is_guarded_where_its_rule_lives(self):
        def said(**half) -> bool:
            entries = [{"at": f"x#{n}", "fixed": "abc", "cause": "c", "kind": "stuck", **half} for n in range(10)]
            return any("where their rule lives" in s for s in ledger.wrong(entries, ""))

        guards = ["test:test_guards.LedgerTest.test_too_many_without_a_guard_are_told"]
        self.assertFalse(said(guards=guards, unproven="why", rust={"unguarded": "the rule moved to Python"}))
        self.assertTrue(said(guards=guards, unproven="why", rust={}), "the Rust half is silent about it")
        self.assertTrue(said(unguarded="why", rust={"unguarded": "nothing sees it"}))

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
        self.assertIn("0 of 126 have a registered Rust guard", ledger.table([later]))
        self.assertIn("1 of 126 have a registered Rust guard", ledger.table([entry, later]))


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
                    prove._rust_plant(root, bad, {})
            change = prove._rust_plant(root, [item, dict(item, old="b()", new="c()")], {})
            self.assertEqual(change.sites, {file: {2, 4}})
            with self.assertRaisesRegex(RuntimeError, "failure"):
                with change:
                    self.assertEqual(file.read_bytes(), original.replace(b"save()?", b"save()").replace(b"b()", b"c()"))
                    raise RuntimeError("failure")
            self.assertEqual(file.read_bytes(), original)

    def test_lines_of_test_code_follow_modules_attributes_and_literals(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            crate = root / "backend/demo"
            files = {
                "Cargo.toml": '[package]\nname = "demo"\n',
                "src/lib.rs": 'pub mod helpers;\nmod inner;\nmod keep;\nmod settle;\n\n#[cfg(test)]\n#[path = "../tests/support/mod.rs"]\nmod support;\n\n#[cfg(test)]\nmod tests;\n',
                "src/keep.rs": 'pub fn save() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn saves() {\n        let text = "not a } brace"; // }\n        let raw = r#"{"}"#;\n        let ch = \'}\';\n        assert!(text.is_empty(), "brace");\n    }\n}\n',
                "src/inner/mod.rs": "pub fn inner() {}\n\n#[test]\nfn it() {\n    assert_eq!(inner(), ());\n}\n",
                "src/settle.rs": "pub fn settle() {}\n\n#[cfg(test)]\nmod guard_records;\n",
                "src/settle/guard_records.rs": "#[test]\nfn every_claim() {}\n",
                "src/tests.rs": 'mod inner;\n#[path = "helpers/sub.rs"]\nmod sub;\n',
                "src/tests/inner.rs": "pub fn helper() {}\n",
                "src/helpers.rs": "pub mod sub;\npub fn help() {}\n",
                "src/helpers/sub.rs": "pub fn part() {}\n",
                "tests/t.rs": "#[test]\nfn spawns() {}\n",
                "tests/support/mod.rs": "pub fn folder() {}\n",
            }
            for name, text in files.items():
                (crate / name).parent.mkdir(parents=True, exist_ok=True)
                (crate / name).write_text(text)
            tests = prove._test_lines(root)

            def test_lines_at(name: str, *lines: int) -> set[int]:
                return {line for line in lines if line in tests.get(crate / name, ())}

            # A brace inside a string, a raw string, a comment or a char literal does not end the item; its attribute lines are test code too.
            self.assertEqual(test_lines_at("src/keep.rs", *range(1, 13)), set(range(3, 13)))
            self.assertEqual(test_lines_at("src/lib.rs", *range(1, 12)), {6, 7, 8, 10, 11})
            self.assertEqual(test_lines_at("src/inner/mod.rs", *range(1, 7)), {3, 4, 5, 6})
            self.assertEqual(test_lines_at("src/settle.rs", *range(1, 5)), {3, 4})
            # Reached from the product as well: product code, whatever the test module says of it.
            self.assertEqual(test_lines_at("src/helpers.rs", 1, 2) | test_lines_at("src/helpers/sub.rs", 1), set())
            for name in ("src/settle/guard_records.rs", "src/tests.rs", "src/tests/inner.rs", "tests/t.rs", "tests/support/mod.rs"):
                self.assertEqual(test_lines_at(name, *range(1, 9)), set(range(1, len(files[name].splitlines()) + 1)), name)

    def test_a_replant_of_the_test_itself_is_refused_before_any_command_runs(self):
        guard = "cargo:velody-queue::backup::tests::a_copy_is_vacuum_into_rollback_mode_without_sidecars"
        marker = "the copy must be rollback mode"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            crate = root / "backend/queue"
            (crate / "src").mkdir(parents=True)
            (crate / "Cargo.toml").write_text('[package]\nname = "velody-queue"\n')
            (crate / "src/lib.rs").write_text("pub mod backup;\n")
            file = crate / "src/backup.rs"
            original = 'pub fn check() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn copy() {\n        assert_eq!(\n            (1, 1),\n            (1, 1),\n            "the copy must be rollback mode"\n        );\n    }\n}\n'
            file.write_text(original)
            test_lines = prove._test_lines(root)
            expected = dict(file="backend/queue/src/backup.rs", old='(1, 1),\n            "the copy must be rollback mode"', new='(2, 2),\n            "the copy must be rollback mode"')
            # The review's input: the test's own expected value, the product untouched.
            with self.assertRaisesRegex(ValueError, "test code: backend/queue/src/backup.rs:9"):
                prove._rust_plant(root, [expected], test_lines)
            for item in (dict(expected, old="fn copy()", new="fn copied()"), dict(expected, old="must be rollback mode", new="may be rollback mode")):
                with self.subTest(old=item["old"]), self.assertRaisesRegex(ValueError, "test code"):
                    prove._rust_plant(root, [item], test_lines)
            # Honest: the product code the test looks at. The test moves down with the lines put above it.
            product = dict(expected, old="pub fn check() {}", new='pub fn check() {\n    panic!("copied raw");\n}')
            change = prove._rust_plant(root, [product], test_lines)
            self.assertEqual((change.sites, change.tests), ({file: {1, 2, 3}}, {file: frozenset(range(5, 16))}))
            with self.assertRaisesRegex(ValueError, "test code: backend/queue/src/backup.rs:9"):
                prove._rust_plant(root, [product, expected], test_lines)
            with self.assertRaisesRegex(ValueError, "test code: backend/queue/src/backup.rs:6"):
                prove._rust_plant(root, [dict(expected, old="    fn copy() {\n", new="    fn copy() {\n        return;\n")], test_lines)
            above = prove._rust_plant(root, [dict(expected, old="#[cfg(test)]", new="fn more() {}\n#[cfg(test)]")], test_lines)
            self.assertEqual((above.sites, above.tests), ({file: {3}}, {file: frozenset(range(4, 15))}))
            entry = dict(id="faults-queue-80", at="demo", rust=dict(guards=[guard], marker=marker, replant=expected))
            with patch.object(prove.RustCopy, "run") as run:
                result = prove.RustCopy(root).replay(entry, False)
            self.assertFalse(result.caught)
            self.assertIn("test code", result.detail)
            self.assertEqual(run.call_count, 0)
            self.assertEqual(file.read_text(), original)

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

        def in_test_code(place: str, line: int) -> bool:
            return (place, line) == ("src/lib.rs", 7)

        self.assertEqual(prove._test_result(0, ok, exact, marker, in_test_code)[0], "green")
        self.assertEqual(prove._test_result(101, fail, exact, marker, in_test_code)[0], "red")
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
            (101, fail.replace("src/lib.rs:7:5", "src/lib.rs:8:5")),
            (101, fail.replace("src/lib.rs:7:5", "/home/user/.rustup/toolchains/stable/lib/rustlib/src/rust/library/core/src/option.rs:1900:10")),
        ):
            with self.subTest(code=code, output=out[:64]):
                self.assertEqual(prove._test_result(code, out, exact, marker, in_test_code)[0], "error")

    def test_a_panic_is_credited_only_in_test_code_of_the_copy_and_off_the_planted_lines(self):
        exact = "spawns"
        marker = "a degraded database was copied"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            workspace, package = root / "backend/ws", root / "backend/ws/demo"
            files = {
                "Cargo.toml": '[package]\nname = "demo"\n',
                "src/main.rs": "fn main() {\n    run();\n}\n",
                "src/lib.rs": "pub fn run() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn degraded() {}\n}\n",
                "tests/running_jobs.rs": "#[test]\nfn spawns() {}\n",
            }
            for name, text in files.items():
                (package / name).parent.mkdir(parents=True, exist_ok=True)
                (package / name).write_text(text)
            test_lines = prove._test_lines(root)
            planted = {package / "src/main.rs": {2}}

            def result(place: str, said: str, sites: dict[Path, set[int]] = planted) -> str:
                failed = (
                    f"running 1 test\ntest {exact} ... FAILED\n\nfailures:\n\n---- {exact} stdout ----\n\nthread '{exact}' panicked at {place}:\n{said}\n"
                    "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\n"
                    f"failures:\n    {exact}\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 0.01s\n"
                )
                return prove._test_result(101, failed, exact, marker, prove._test_code(test_lines, workspace, package, sites))[0]

            # Honest: the test's own assert!(cond, "MARKER"), panic!("MARKER"), bare assert!(cond) and assert_eq! with a message, in tests/ or a #[cfg(test)] module,
            # the file named from the package, from the workspace or in full.
            self.assertEqual(
                {
                    result("tests/running_jobs.rs:2:9", marker),
                    result("src/lib.rs:6:13", f"assertion failed: {marker}"),
                    result("demo/src/lib.rs:6:13", f"assertion `left == right` failed: {marker}\n  left: 2\n right: 1"),
                    result(str(package / "tests/running_jobs.rs") + ":2:9", marker),
                },
                {"red"},
            )
            # The false credits of the review: a planted product line that says the marker, product code the test reaches, a planted test line,
            # another file's test, the standard library, an unwrap, or a message that only holds the marker.
            self.assertEqual(
                {
                    result("src/main.rs:2:5", f"assertion failed: {marker}"),
                    result("src/main.rs:3:5", f"assertion `left == right` failed: {marker}"),
                    result("tests/running_jobs.rs:2:9", marker, {package / "tests/running_jobs.rs": {2}}),
                    result("tests/other.rs:2:9", marker),
                    result("/rustc/8f0a2f6/library/core/src/option.rs:1900:10", f"called `Option::unwrap()` on a `None` value: {marker}"),
                    result("tests/running_jobs.rs:2:9", f"called `Result::unwrap()` on an `Err` value: {marker}"),
                    result("tests/running_jobs.rs:2:9", f"{marker}: more"),
                    result("tests/running_jobs.rs:2:9", f"unrelated: {marker}"),
                    result("src/lib.rs:2:5", marker),
                },
                {"error"},
            )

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

    def test_cargo_must_report_the_harness_and_the_executables_of_its_package(self):
        with tempfile.TemporaryDirectory() as tmp:
            cwd = Path(tmp).resolve()
            target = cwd / "target"
            target.mkdir()

            def artifact(path: Path, kind: list[str], name: str, test: bool, fresh: bool) -> dict:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch(mode=0o700)
                return dict(reason="compiler-artifact", target=dict(kind=kind, name=name), profile=dict(test=test), manifest_path=str(cwd / "Cargo.toml"), executable=str(path), fresh=fresh)

            def built(*rows: dict) -> str:
                return "".join(json.dumps(row) + "\n" for row in rows)

            test = ledger.RustTest("test", "running_jobs", "spawns", False)
            library = ledger.RustTest("lib", "demo", "tests::check", False)
            harness = artifact(target / "running_jobs", ["test"], "running_jobs", True, True)
            program = artifact(target / "velody-queue", ["bin"], "velody-queue", False, False)
            script = artifact(target / "build/demo-build", ["custom-build"], "demo-build", False, False)
            outside = artifact(cwd / "outside", ["bin"], "velody-queue", False, False)
            # The harness is there once; the program the test starts was rebuilt, so the test runs and its assertion decides.
            self.assertEqual(prove._test_artifact(built(harness, program, script), cwd, target, test, True), (target / "running_jobs", (target / "running_jobs", target / "velody-queue")))
            # A cdylib crate's library test is reported under its crate types.
            cdylib = artifact(target / "demo", ["cdylib", "rlib"], "demo", True, False)
            self.assertEqual(prove._test_artifact(built(cdylib), cwd, target, library, True), (target / "demo", (target / "demo",)))
            for out in (
                "",
                built(program),
                built(harness, harness),
                built(harness, dict(program, manifest_path="other/Cargo.toml")),
                built(harness, script),
                built(dict(harness, fresh=False), program, dict(program, fresh=True)),
                built(dict(harness, fresh=False), outside),
            ):
                with self.subTest(out=out[:80]), self.assertRaises(ValueError):
                    prove._test_artifact(out, cwd, target, test, True)
            with self.assertRaises(ValueError):
                prove._test_artifact(built(artifact(target / "demo", ["cdylib"], "demo", True, True)), cwd, target, library, True)
            (target / "running_jobs").unlink()
            with self.assertRaises(ValueError):
                prove._test_artifact(built(harness), cwd, target, test, True)

    def test_a_red_needs_a_rebuilt_executable_of_the_package_and_must_repeat_in_a_fresh_home(self):
        test = ledger.RustTest("test", "running_jobs", "spawns", False)
        marker = "the stray still holds its GPU"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            package = root / "backend/queue"
            (package / "tests").mkdir(parents=True)
            (package / "Cargo.toml").write_text('[package]\nname = "velody-queue"\n')
            (package / "tests/running_jobs.rs").write_text("#[test]\nfn spawns() {}\n")
            target = root / "target"
            harness, program = target / "running_jobs", target / "velody-queue"
            for path in (harness, program):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch(mode=0o700)

            def artifact(path: Path, kind: list[str], name: str, test: bool, fresh: bool) -> dict:
                return dict(reason="compiler-artifact", target=dict(kind=kind, name=name), profile=dict(test=test), manifest_path=str(package / "Cargo.toml"), executable=str(path), fresh=fresh)

            def built(*rows: dict) -> str:
                return "".join(json.dumps(row) + "\n" for row in (*rows, dict(reason="build-finished", success=True)))

            def output(code: int, place: str = "tests/running_jobs.rs:2:9") -> tuple[int, str]:
                if code == 0:
                    return 0, f"running 1 test\ntest {test.exact} ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 23 filtered out; finished in 0.01s\n"
                return 101, (
                    f"running 1 test\ntest {test.exact} ... FAILED\n\nfailures:\n\n---- {test.exact} stdout ----\nthread '{test.exact}' panicked at {place}:\n{marker}\n"
                    "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\n"
                    f"failures:\n    {test.exact}\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 0.01s\n"
                )

            clean = prove.Check("green", f"test {test.exact} passed", json.dumps({str(harness): "0" * 64, str(program): "0" * 64}))
            argv = ["cargo", "test", "-p", "velody-queue", "--test", "running_jobs", "--no-run", "--message-format=json"]
            sites = {package / "src/main.rs": {3}}
            kept = artifact(harness, ["test"], "running_jobs", True, True)
            rebuilt = artifact(program, ["bin"], "velody-queue", False, False)
            cases = {
                "the program the test starts was rebuilt and differs": (built(kept, rebuilt), [output(101), output(101)], "red", "tests/running_jobs.rs:2:9", 3),
                "nothing the test runs was rebuilt": (built(kept, artifact(program, ["bin"], "velody-queue", False, True)), [output(101), output(101)], "error", "stale", 1),
                "the program the test starts left the set": (built(dict(kept, fresh=False)), [output(101), output(101)], "error", "unchanged", 1),
                "green the second time: a flake earns nothing": (built(kept, rebuilt), [output(101), output(0)], "error", "repeat", 3),
                "another place the second time": (built(kept, rebuilt), [output(101), output(101, "tests/running_jobs.rs:1:9")], "error", "repeat", 3),
                "green": (built(kept, rebuilt), [output(0)], "green", "passed", 2),
            }
            for name, (cargo, runs, state, word, calls) in cases.items():
                with self.subTest(case=name), patch.object(prove, "_run_rust", side_effect=[(0, cargo), *runs]) as run:
                    result = prove.RustCopy(root).run(argv, package, sites, test, marker, clean)
                self.assertEqual(result.state, state, result.detail)
                self.assertIn(word, result.detail)
                self.assertEqual(run.call_count, calls)
                if state == "red":
                    self.assertNotEqual(run.call_args_list[1].args[2]["HOME"], run.call_args_list[2].args[2]["HOME"])
            # Rebuilt, but byte for byte what the clean build had.
            with patch.object(prove, "_run_rust", return_value=(0, built(kept, rebuilt))) as run, patch.object(prove, "_digest", return_value="0" * 64):
                result = prove.RustCopy(root).run(argv, package, sites, test, marker, clean)
            self.assertEqual((result.state, result.detail), ("error", "unchanged test executable"))
            self.assertEqual(run.call_count, 1)

    def test_a_slow_moment_neither_refuses_an_honest_catch_nor_earns_one(self):
        guard = "cargo:velody-queue::backup::tests::a_copy_is_vacuum_into_rollback_mode_without_sidecars"
        green, slow, red = (prove.Check(state, state, "{}", "harness") for state in ("green", "error", "red"))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            file = root / "backend/queue/src/db.rs"
            file.parent.mkdir(parents=True)
            file.write_text("save()?;\n")
            entry = dict(id="faults-queue-80", at="demo", rust=dict(guards=[guard], marker="m", replant=dict(file="backend/queue/src/db.rs", old="save()?;", new="save();")))
            cases = {
                "green at once": ([green], green, True),
                "slow once, then green twice": ([slow, green, green], green, True),
                "slow twice": ([slow, green, slow], green, False),
                "the clean test fails after the red too": ([green], red, False),
            }
            for name, (baseline, after, caught) in cases.items():
                tries = iter(baseline)

                def run(argv, cwd, sites, test, marker, clean, moved=None, tries=tries):
                    return green if test is None else red if clean else next(tries)

                with self.subTest(case=name), patch("sys.stdout"), patch.object(prove.RustCopy, "run", side_effect=run), patch.object(prove.RustCopy, "clean_again", return_value=after):
                    proof = prove.RustCopy(root).replay(entry, False)
                    self.assertEqual(proof.caught, caught, proof.detail)
                    self.assertEqual(file.read_text(), "save()?;\n")

    def test_the_clean_executables_come_back_byte_for_byte(self):
        test = ledger.RustTest("lib", "velody_queue", "t", False)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            harness = root / "target/debug/harness"
            harness.parent.mkdir(parents=True)
            harness.write_bytes(b"clean")
            worker = prove.RustCopy(root)
            digests = {str(harness): prove._digest(harness)}
            worker._keep(digests)
            harness.unlink()
            harness.write_bytes(b"planted")
            base = prove.Check("green", "", json.dumps(digests), str(harness))
            with patch.object(prove.RustCopy, "_test_run", side_effect=lambda binary, *_: prove.Check("green", binary.read_text())):
                self.assertEqual(worker.clean_again(base, root, test, "m").detail, "clean")
            next((root / "target/clean").iterdir()).unlink()
            self.assertEqual(worker.clean_again(base, root, test, "m").state, "error")

    def test_a_fault_with_a_rust_guard_is_never_proven_by_its_python_half(self):
        half = dict(guards=["test:x.Y.z"], replant=dict(file="backend/velody_native.py", old="a", new="b"))
        entries = [dict(id="faults-rest-01", at="demo", **half, rust=rust) for rust in (dict(unguarded="the rule moved"), dict(guards=["rustc:E0308"], replant=[]))]
        with patch.object(ledger, "incidents", return_value=entries[:1]):
            self.assertEqual(list(prove._moved_history()), ["faults-rest-01"])
        with patch.object(ledger, "incidents", return_value=entries[1:]):
            self.assertEqual(prove._moved_history(), {})

    def test_what_the_time_did_not_allow_is_reported_as_missing(self):
        entry = next(e for e in ledger.incidents() if e.get("id") == "faults-queue-80")
        with tempfile.TemporaryDirectory() as folder, patch.object(prove, "RUST_LAST_START", -1), patch.object(prove, "copy"), patch.object(prove, "RustCopy"), patch("sys.stdout"):
            with patch.object(prove, "_source_id", return_value="d" * 64), patch.object(prove, "_write_rust_report") as written:
                self.assertEqual(prove.of_rust([entry], False, report=Path(folder) / "r.json"), 1)
        ((proof, _),) = written.call_args.args[-1]
        self.assertEqual((proof.caught, proof.detail), (False, "not put back within the time limit"))

    def test_no_command_of_the_proof_runs_beyond_its_end(self):
        with patch.object(prove, "RUST_END", -1):
            self.assertEqual(prove._run_rust([sys.executable, "-c", "import time; time.sleep(60)"], Path("/"), {}, 60), (None, "timeout"))

    def test_only_an_assertion_of_the_named_test_proves_a_moved_rule(self):
        ran = "Ran 1 test in 0.001s\n\n"
        for code, out, state in (
            (0, ran + "OK\n", "green"),
            (1, ran + "FAILED (failures=2)\n", "red"),
            (1, ran + "FAILED (errors=1)\n", "error"),
            (1, ran + "FAILED (failures=1, errors=1)\n", "error"),
            (0, ran + "OK (skipped=1)\n", "error"),
            (0, "Ran 0 tests in 0.000s\n\nOK\n", "error"),
        ):
            with self.subTest(out=out), patch.object(prove.subprocess, "run", return_value=subprocess.CompletedProcess([], code, out)):
                self.assertEqual(prove._asserts(Path("/nowhere"), "test:x.Y.z", {})[0], state)
        self.assertEqual(prove._asserts(Path("/nowhere"), "rule:", {})[0], "error")

    def test_compiler_crash_or_truncated_stream_is_not_a_completed_build(self):
        failed = json.dumps(dict(reason="build-finished", success=False))
        self.assertTrue(prove._finished(failed, False))
        for text in ("", failed[:-1], failed + "\n" + failed, failed + "\nerror: process (signal: 9, SIGKILL)", failed + "\nerror: internal compiler error"):
            with self.subTest(text=text):
                self.assertFalse(prove._finished(text, False))

    def test_an_empty_selection_does_not_pass(self):
        self.assertNotEqual(prove.rust_main(["--rust", "no-such-historical-id"]), 0)


class RustReportTest(unittest.TestCase):
    """Synthetic reader fixtures only: none of these rows is a real catch."""

    REVISION = "a" * 40
    INPUTS = "b" * 64

    def fixture(self, caught: int = 114) -> dict:
        ids = sorted(ledger.RUST_HISTORY)
        job = "check:velody-queue"
        return dict(
            version=1,
            mode="historical",
            revision=self.REVISION,
            inputs=self.INPUTS,
            toolchain={"cargo": "cargo fixture", "rustc": "rustc fixture"},
            inventory=ids,
            rows={
                key: dict(
                    caught=True,
                    category="lint",
                    guard="rustc:unused_must_use",
                    location="backend/queue/src/db.rs:7-7",
                    detail="synthetic red",
                    seconds=0.5,
                    commands={job: ["backend/queue", "cargo", "check"]},
                    baseline={job: "green"},
                )
                if index < caught
                else dict(caught=False, category="unproven", reason="no entry", detail="synthetic gap", seconds=0, commands={}, baseline={})
                for index, key in enumerate(ids)
            },
        )

    def incidents(self, report: dict, halves: dict[str, list[str]] | None = None) -> list[dict]:
        """An incident for every row, naming the guard that the honest report credits; `halves`: Python guards by ID."""
        item = dict(file="backend/queue/src/db.rs", old="save()?;", new="save();")
        moved = dict(file="backend/contracts/check.py", old="def ", new="def  ")
        return [
            dict(
                id=key,
                at="demo",
                **(dict(guards=guards, replant=moved) if (guards := (halves or {}).get(key)) else {}),
                rust=dict(guards=[row["guard"]], replant=item) if row["caught"] else dict(unguarded="synthetic gap"),
            )
            for key, row in report["rows"].items()
        ]

    def verdict(self, text: str | None, *, incidents: list[dict] | None = None, moved: dict | None = None) -> tuple[int, str]:
        with tempfile.TemporaryDirectory() as folder:
            path, second = Path(folder) / "report.json", Path(folder) / "python.json"
            if text is not None:
                path.write_text(text, encoding="utf-8")
            if moved is not None:
                second.write_text(json.dumps(moved), encoding="utf-8")
            with (
                patch.object(ledger, "incidents", return_value=self.incidents(self.fixture()) if incidents is None else incidents),
                patch.object(prove, "_rust_revision", return_value=self.REVISION),
                patch.object(prove, "_rust_inputs", return_value=self.INPUTS),
                patch("sys.stdout") as out,
                patch("sys.stderr") as err,
            ):
                code = prove.main(["--judge", str(path), *([str(second)] if moved is not None else [])])
            return code, "".join(call.args[0] for stream in (out, err) for call in stream.write.call_args_list)

    def test_113_distinct_catches_fail_and_114_pass(self) -> None:
        for caught, expected in ((113, 1), (114, 0)):
            with self.subTest(caught=caught):
                code, text = self.verdict(json.dumps(self.fixture(caught)))
                self.assertEqual(code, expected)
                self.assertIn(f"{caught} of 126 historical failures caught", text)
                self.assertIn("faults-rest-35: no entry", text)

    def test_general_checks_exclude_compiler_errors_and_targeted_tests(self) -> None:
        report = self.fixture()
        first, second = report["inventory"][:2]
        report["rows"][first].update(guard="rustc:E0308", category="compiler")
        test = "cargo:velody-queue::backup::tests::a_copy_is_vacuum_into_rollback_mode_without_sidecars"
        report["rows"][second].update(guard=test, category="targeted-test", location=test.partition("::")[2], commands={test: ["backend/queue", "cargo", "test"]}, baseline={test: "green"})
        code, text = self.verdict(json.dumps(report), incidents=self.incidents(report))
        self.assertEqual(code, 0)
        self.assertIn("General Rust checks alone: 112 of 126", text)

    def test_a_row_is_credited_only_to_the_guard_its_own_incident_names(self) -> None:
        report = self.fixture()
        first = report["inventory"][0]
        for change in (dict(guards=["rustc:E0308"]), dict(unguarded="cannot be put back"), dict(unproven="stale"), dict(replant=[])):
            with self.subTest(change=change):
                entries = self.incidents(report)
                entry = next(e for e in entries if e["id"] == first)
                entry["rust"].update(change)
                code, text = self.verdict(json.dumps(report), incidents=entries)
                self.assertEqual(code, 1)
                self.assertIn(f"{first}: the incident with this ID names no such guard", text)

    def test_a_red_baseline_is_a_gap_and_not_a_broken_report(self) -> None:
        report = self.fixture()
        last = report["inventory"][-1]
        report["rows"][last].update(reason="failed baseline", commands={"check:velody-queue": ["backend/queue", "cargo"]}, baseline={"check:velody-queue": "red"})
        code, text = self.verdict(json.dumps(report))
        self.assertEqual(code, 0, text)
        self.assertIn(f"{last}: failed baseline", text)

    def test_a_rule_that_moved_to_python_counts_there_and_is_shown_apart(self) -> None:
        report, guard = self.fixture(108), "test:test_contract_rules.LintTest.test_a_pattern_has_no_lookaround_or_group"
        ids = report["inventory"][108:115]
        entries = self.incidents(report, dict.fromkeys(ids, [guard]))
        rows = {key: dict(caught=index < 6, guards=[guard], detail="synthetic") for index, key in enumerate(ids)}
        moved = dict(version=1, mode="python history", revision=self.REVISION, inputs=self.INPUTS, rows=rows)
        code, text = self.verdict(json.dumps(report), incidents=entries, moved=moved)
        self.assertEqual(code, 0, text)
        self.assertIn("114 of 126 historical failures caught (114 required): 108 in Rust, 6 where the rule lives in Python now", text)
        self.assertEqual(self.verdict(json.dumps(report), incidents=entries)[0], 1, "without the Python report only Rust counts")
        for change, why in (
            (dict(rows={**rows, ids[0]: {**rows[ids[0]], "caught": False}}), "113 of 126"),
            (dict(rows={**rows, ids[0]: {**rows[ids[0]], "guards": ["test:other"]}}), "malformed Python row"),
            (dict(rows={key: row for key, row in rows.items() if key != ids[6]}), "unknown or missing result"),
            (dict(revision="c" * 40), "revision does not match"),
            (dict(mode="historical"), "python history expected"),
        ):
            with self.subTest(why=why):
                code, text = self.verdict(json.dumps(report), incidents=entries, moved={**moved, **change})
                self.assertEqual(code, 1)
                self.assertIn(why, text)

    def test_refuses_bad_inventory_freshness_and_mode(self) -> None:
        report = self.fixture()
        ids, rows = report["inventory"], report["rows"]
        for changes, why in (
            (dict(inventory=[*ids, ids[0]]), "duplicate"),
            (dict(rows={k: v for k, v in rows.items() if k != ids[-1]}), "missing historical result row"),
            (dict(rows={**rows, "rust-later-example": rows[ids[0]]}), "unknown or missing"),
            (dict(revision="c" * 40), "revision does not match"),
            (dict(inputs="c" * 64), "digest does not match"),
            (dict(mode="filtered"), "only an unfiltered run"),
            (dict(mode="general only"), "without --wide"),
        ):
            with self.subTest(why=why):
                code, text = self.verdict(json.dumps({**report, **changes}))
                self.assertEqual(code, 1)
                self.assertIn(why, text)

    def test_a_counted_row_needs_its_guard_location_and_green_baseline(self) -> None:
        for changes in (dict(guard=""), dict(location=""), dict(baseline={"check:velody-queue": "error"}), dict(baseline={})):
            with self.subTest(changes=changes):
                report = self.fixture()
                report["rows"][report["inventory"][0]].update(changes)
                code, text = self.verdict(json.dumps(report))
                self.assertEqual(code, 1)
                self.assertIn("report refused", text)

    def test_refuses_missing_truncated_and_duplicate_key_documents(self) -> None:
        report = self.fixture()
        key = report["inventory"][0]
        doc = json.dumps(report)
        duplicate = doc.replace('"rows": {', f'"rows": {{"{key}": null, ', 1)
        for text, why in ((None, "report refused"), (doc[:-1], "report refused"), (duplicate, "duplicate JSON key")):
            with self.subTest(why=why):
                code, said = self.verdict(text)
                self.assertEqual(code, 1)
                self.assertIn(why, said)


class ReleaseTest(unittest.TestCase):
    LOG = "## [1.0.2] - 2026-01-01\n\n### Fixed\n\n- x\n"

    def wrong(self, name="1.0.2", code=8, server="1.0.2", log=LOG, out=None):
        return release.wrong(f"VELODY_VERSION_NAME={name}\nVELODY_VERSION_CODE={code}\n", f'SERVER_VERSION = "{server}"\n', log, {"1.0.1": 7} if out is None else out)

    def test_the_phone_gets_the_same_fix_after_renumbering_and_never_an_untranslated_entry(self):
        log = self.LOG.replace("1.0.2", "1.0.3")
        translated = updates.korean(log, '{"x":"문제를 고쳤습니다."}')
        self.assertEqual(updates.section(translated, "1.0.3"), "### Fixed\n\n- 문제를 고쳤습니다.")
        for bad in (
            "{}",
            '{"x":"English"}',
            '{"x":"오류", "x":"수정"}',
            '{"x":"수정", "y":"이전"}',
            '{"x":null}',
            '{"x":" 앞 공백"}',
            r'{"x":"첫째\n둘째"}',
            r'{"x":"오류\u0000"}',
            r'{"x":"오류\ud800"}',
        ):
            with self.subTest(bad), self.assertRaises(ValueError):
                updates.korean(log, bad)

    def test_two_entries_cannot_share_a_translation_key(self):
        with self.assertRaises(ValueError):
            updates.korean(self.LOG + "## [1.0.1]\n\n  - x\n", '{"x":"문제를 고쳤습니다."}')

    def test_the_current_release_needs_its_own_bullet_and_a_unique_heading(self):
        for log in ("## [1.0.2]\n### Fixed\n## [1.0.1]\n- x\n", self.LOG + "## [1.0.2]"):
            with self.subTest(log), self.assertRaises(ValueError):
                updates.section(log, "1.0.2")

    def test_a_version_that_fits_is_let_through(self):
        self.assertEqual(self.wrong(), [])

    def test_what_a_phone_would_not_take_is_told(self):
        for bad in ({"code": 7}, {"server": "1.0.1"}, {"log": "## [1.0.1]\n"}, {"out": {"1.0.3": 5}}):
            with self.subTest(bad):
                self.assertTrue(self.wrong(**bad))


if __name__ == "__main__":
    unittest.main()
