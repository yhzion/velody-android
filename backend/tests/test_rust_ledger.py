"""Historical fault IDs each buy a distinct Rust replant, with a guard that can see it."""

import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "guards"))
import ledger


class RustLedgerTest(unittest.TestCase):
    ONE = "faults-queue-01"
    TWO = "faults-queue-02"
    FILE = "backend/demo/src/lib.rs"
    OTHER = "backend/demo/src/product.rs"
    CARGO = "cargo:demo::sees_the_fault"
    SECOND_CARGO = "cargo:demo::also_sees_it"
    CHECK = "check:rust"
    COMPILER = "rustc:E0308"
    LINT = "rustc:unused_must_use"
    CLIPPY = "clippy:expect_used"
    EDIT = {"file": FILE, "old": "save(value, kind)?;", "new": "save(value, kind);"}
    EXTRA = {"file": OTHER, "old": "close()?;", "new": "close();"}

    def setUp(self):
        self.history = ledger.rust_history()
        self.kinds = {fault["id"]: fault["kind"] for fault in self.history}
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.enterContext(patch.object(ledger, "ROOT", self.root))
        self.write_file(
            "backend/demo/Cargo.toml",
            '[package]\nname = "demo"\n[lints.rust]\nunused_must_use = "deny"\n[lints.clippy]\nexpect_used = "deny"\n',
        )
        self.write_file(self.FILE, "#[test]\nfn sees_the_fault() {}\n#[test]\nfn also_sees_it() {}\n")
        self.write_file(self.OTHER)
        self.write_file("guards/rust.py")

    def write_file(self, file: str, text: str = "") -> Path:
        path = self.root / file
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        return path

    def entry(self, key: str, guards: list[str], edits: list[dict], **fields: str) -> dict:
        return {"at": f"rust:{key}", "id": key, "kind": self.kinds[key], "cause": "the write failed", "rust": {"guards": guards, "replant": edits, **fields}}

    def test_identical_replant_is_refused_even_with_a_different_guard(self):
        one = self.entry(self.ONE, [self.LINT], [self.EDIT, self.EXTRA])
        spaced = {**self.EDIT, "old": "\tsave(value,\n kind)?;\n", "new": " save(value,  kind); "}
        two = self.entry(self.TWO, [self.COMPILER], [self.EXTRA, spaced])
        self.assertEqual(ledger.history_errors(self.history, [one, two]), [f"{self.TWO} and {self.ONE} have the same normalized replant"])
        distinct = {**spaced, "new": "save(other, kind);"}
        two = self.entry(self.TWO, [self.COMPILER], [self.EXTRA, distinct])
        self.assertEqual(ledger.history_errors(self.history, [one, two]), [])

    def test_a_replant_whose_place_has_changed_is_told_at_once(self):
        one = {"at": "demo", **self.entry(self.ONE, [self.CARGO], [self.EDIT])}
        for text, times in (("save(value, kind)?;", None), ("save(value)?;", 0), ("save(value, kind)?; save(value, kind)?;", 2)):
            with self.subTest(text=text):
                self.write_file(self.FILE, text)
                said = ledger.stale([one])
                self.assertEqual([times is not None], [f"stands {times} times" in line for line in said] or [False])

    def test_quoting_more_of_the_neighbourhood_is_no_second_fault(self):
        self.write_file(self.FILE, "open()?;\nsave(value, kind)?;\nclose()?;\n")
        wider = {"file": self.FILE, "old": "save(value, kind)?;\nclose()?;", "new": "save(value, kind);\nclose()?;"}
        entries = [self.entry(self.ONE, [self.CARGO], [self.EDIT]), self.entry(self.TWO, [self.SECOND_CARGO], [wider])]
        self.assertEqual(ledger.history_errors(self.history, entries), [f"{self.TWO} and {self.ONE} have the same normalized replant"])
        self.assertEqual(ledger.history_errors(self.history, [entries[0], self.entry(self.TWO, [self.SECOND_CARGO], [{**wider, "new": "save(value, kind)?;\nclose();"}])]), [])

    def test_one_fault_in_two_pieces_and_in_one_is_the_same(self):
        self.write_file(self.FILE, "open()?;\nsave(value, kind)?;\nclose()?;\n")
        pieces = [self.EDIT, {"file": self.FILE, "old": "close()?;", "new": "close();"}]
        whole = {"file": self.FILE, "old": "save(value, kind)?;\nclose()?;", "new": "save(value, kind);\nclose();"}
        entries = [self.entry(self.ONE, [self.CARGO], pieces), self.entry(self.TWO, [self.SECOND_CARGO], [whole])]
        self.assertEqual(ledger.history_errors(self.history, entries), [f"{self.TWO} and {self.ONE} have the same normalized replant"])

    def test_the_half_in_python_keeps_the_same_rules(self):
        self.write_file("backend/rules.py", "def lint(schema):\n    return walk(schema)\n")
        self.write_file("backend/tests/test_rules.py", "WANTED = 1\n")
        edit = {"file": "backend/rules.py", "old": "return walk(schema)", "new": "return []"}

        def moved(key: str, item: dict) -> dict:
            return {"at": key, "id": key, "kind": self.kinds[key], "guards": ["test:test_rules.T.test_one"], "replant": item, "rust": {"unguarded": "the rule moved"}}

        self.assertEqual(ledger.history_errors(self.history, [moved(self.ONE, edit)]), [])
        self.assertEqual(ledger.history_errors(self.history, [moved(self.ONE, edit), moved(self.TWO, edit)]), [f"{self.TWO} and {self.ONE} have the same normalized replant"])
        (said,) = ledger.history_errors(self.history, [moved(self.ONE, {"file": "backend/tests/test_rules.py", "old": "WANTED = 1", "new": "WANTED = 2"})])
        self.assertIn("outside tests/", said)

    def test_a_remark_or_another_word_at_the_same_place_is_no_second_fault(self):
        self.write_file(self.FILE, "open()?;\nsave(value, kind)?;\nclose()?;\n")
        one = self.entry(self.ONE, [self.CARGO], [self.EDIT])
        remark = {**self.EDIT, "new": "save(value, kind); // unchecked"}
        self.assertEqual(ledger.history_errors(self.history, [one, self.entry(self.TWO, [self.SECOND_CARGO], [remark])]), [f"{self.TWO} and {self.ONE} have the same normalized replant"])
        other = {**self.EDIT, "new": "drop(save(value, kind));"}
        self.assertEqual(ledger.history_errors(self.history, [one, self.entry(self.TWO, [self.CARGO], [other])]), [f"{self.TWO} and {self.ONE} change the same place under the same guard"])
        self.assertEqual(ledger.history_errors(self.history, [one, self.entry(self.TWO, [self.SECOND_CARGO], [other])]), [])

    def test_complete_subset_cannot_reuse_a_guard_but_can_name_another(self):
        one = self.entry(self.ONE, [self.CARGO], [self.EDIT])
        two = self.entry(self.TWO, [self.SECOND_CARGO, self.CARGO], [self.EXTRA, self.EDIT])
        for entries in ([one, two], [two, one]):
            with self.subTest(first=entries[0]["id"]):
                self.assertEqual(ledger.history_errors(self.history, entries), [f"{self.TWO} contains the complete replant of {self.ONE} with the same guard"])
        two = self.entry(self.TWO, [self.SECOND_CARGO], [self.EXTRA, self.EDIT])
        self.assertEqual(ledger.history_errors(self.history, [one, two]), [])

    def test_historical_kind_must_match_the_inventory(self):
        one = self.entry(self.ONE, [self.COMPILER], [self.EDIT])
        self.assertEqual(ledger.history_errors(self.history, [one]), [])
        other_kind = next(kind for kind in ledger.KINDS if kind != one["kind"])
        self.assertEqual(
            ledger.history_errors(self.history, [{**one, "kind": other_kind}]),
            [f"{one['at']}: {self.ONE} kind must be {one['kind']!r} as in rust-faults.toml"],
        )

    def test_replant_only_names_existing_backend_product_files(self):
        for path in (
            "backend/demo/src/missing.rs",
            "backend/demo/src",
            str(self.root / self.FILE),
            "backend/../guards/rust.py",
            "guards/rust.py",
            "backend/demo/tests/src/lib.rs",
            "backend/demo/src/alias.rs",
        ):
            with self.subTest(path):
                if path == "backend/demo/tests/src/lib.rs":
                    self.write_file(path)
                if path == "backend/demo/src/alias.rs":
                    (self.root / path).symlink_to(self.root / "guards/rust.py")
                one = self.entry(self.ONE, [self.COMPILER], [self.EDIT, {**self.EXTRA, "file": path}])
                self.assertEqual(ledger.history_errors(self.history, [one]), [f"{one['at']}: {self.ONE} replant must name an existing file under backend/ outside tests/: {path}"])
        one = self.entry(self.ONE, [self.COMPILER], [self.EDIT, self.EXTRA])
        self.assertEqual(ledger.history_errors(self.history, [one]), [])

    def test_compiler_errors_and_lints_each_stand_alone(self):
        for build_guard in (self.COMPILER, self.LINT, self.CLIPPY):
            with self.subTest(build_guard):
                one = self.entry(self.ONE, [build_guard], [self.EDIT])
                self.assertEqual(ledger.wrong([one], ""), [])
                two = self.entry(self.ONE, [self.CARGO, build_guard], [self.EDIT], marker="save failed")
                self.assertEqual(ledger.wrong([two], ""), [f"{two['at']}: a compiler error or lint must be the only Rust guard; the build stops there"])

    def test_cargo_and_shared_checks_need_a_nonempty_marker(self):
        for guards in ([self.CARGO], [self.CHECK], [self.CARGO, self.SECOND_CARGO]):
            with self.subTest(guards):
                one = self.entry(self.ONE, guards, [self.EDIT], marker="save failed")
                self.assertEqual(ledger.wrong([one], ""), [])
                for fields in ({}, {"marker": "\t "}):
                    two = self.entry(self.ONE, guards, [self.EDIT], **fields)
                    self.assertEqual(ledger.wrong([two], ""), [f"{two['at']}: cargo: and check:rust guards need a non-empty marker"])

    def test_declared_gaps_are_exempt_from_the_guard_shape_rules(self):
        for field in ("unproven", "unguarded"):
            with self.subTest(field):
                one = self.entry(self.ONE, [self.LINT, self.CARGO], [self.EDIT])
                self.assertEqual(len(ledger.wrong([one], "")), 2)
                self.assertEqual(ledger.wrong([{**one, field: "not replayable"}], ""), [])
                nested = {**one, "rust": {**one["rust"], field: "not replayable"}}
                self.assertEqual(ledger.wrong([nested], ""), [])


class RustIncidentFilesTest(unittest.TestCase):
    def test_the_registered_incidents_satisfy_the_historical_ledger(self):
        self.assertEqual(ledger.history_errors(ledger.rust_history(), ledger.incidents()), [])
