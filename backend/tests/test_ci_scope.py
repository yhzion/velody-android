"""What was selected, what was actually proved, and which older contract was tried."""

from __future__ import annotations

import io
import json
import os
import shutil
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "guards"))
import ci_scope


class ScopeTest(unittest.TestCase):
    entries = [
        {"at": "a#1", "fixed": "1.0.0", "guards": ["rule:x", "lint:Y"], "replant": [{"file": "one"}, {"file": "two"}]},
        {"at": "a#2", "fixed": "1.0.1", "guards": ["app:Test.x", "lint:Y"], "replant": {"file": "app/src/x.kt"}},
        {"at": "a#3", "fixed": "1.0.2", "guards": ["test:x"], "unproven": "needs hardware"},
    ]

    def test_omissions_and_mixed_guards_are_visible(self):
        plan = ci_scope.plan(self.entries, "pull_request", ["two"])
        self.assertTrue(plan["prove"]["selected"])
        self.assertFalse(plan["app"]["selected"])
        self.assertEqual(plan["prove"]["targets"], {"a#1": "1.0.0"})
        self.assertEqual(plan["app"]["targets"], {"a#2": "1.0.1"})
        self.assertEqual(plan["not_replayed"]["a#1"]["mixed_entry_omits"], ["lint:Y"])
        self.assertEqual(plan["not_replayed"]["a#3"]["unproven"], "needs hardware")

    def test_an_empty_diff_is_not_a_missing_base_or_a_manual_run(self):
        for event, paths, selected in [
            ("push", [], (False, False)),
            ("push", None, (True, True)),
            ("workflow_dispatch", [], (True, True)),
            ("pull_request", ["guards/incidents/x.toml"], (True, True)),
            ("pull_request", ["CHANGELOG.md"], (True, True)),
            ("pull_request", ["backend/tests/test_x.py"], (True, False)),
            ("push", ["app/build.gradle.kts"], (False, True)),
            ("push", ["gradlew-notes.md"], (False, False)),
        ]:
            with self.subTest(event=event, paths=paths):
                plan = ci_scope.plan(self.entries, event, paths)
                self.assertEqual((plan["prove"]["selected"], plan["app"]["selected"]), selected)

    def test_rust_contracts_and_the_queue_ask_for_the_rust_proof(self):
        for path in ("backend/queue/src/db.rs", "backend/native/velody-bridge/src/http.rs", "backend/contracts/queue/x.schema.json", "backend/velody_native.py", "backend/tests/test_x.py"):
            with self.subTest(path):
                self.assertTrue(ci_scope.plan(self.entries, "pull_request", [path])["rust"]["selected"])
        for event, paths, selected in (("push", [], False), ("push", None, True), ("workflow_dispatch", [], True), ("pull_request", ["CHANGELOG.md", "backend/actions.py"], False)):
            with self.subTest(event=event, paths=paths):
                self.assertEqual(ci_scope.plan(self.entries, event, paths)["rust"]["selected"], selected)

    def test_a_rust_half_is_listed_for_the_rust_proof_and_not_as_left_out(self):
        rust = {"at": "r#1", "fixed": "1.0.3", "rust": {"guards": ["cargo:velody-queue::a"], "replant": {"file": "backend/queue/src/a.rs", "old": "a", "new": "b"}}}
        # The same list as prove.py's: what is checked by a Rust guard alone is not asked of the Python proof.
        alone = {"at": "r#2", "fixed": "1.0.4", "guards": ["cargo:velody-queue::b"], "replant": {"file": "backend/queue/src/b.rs", "old": "a", "new": "b"}}
        plan = ci_scope.plan([rust, alone], "pull_request", ["backend/queue/src/a.rs"])
        self.assertEqual(plan["rust"]["targets"], {"r#1": "1.0.3", "r#2": "1.0.4"})
        self.assertEqual((plan["prove"]["targets"], plan["app"]["targets"], plan["not_replayed"]), ({}, {}, {}))

    def test_a_count_cannot_stand_in_for_the_expected_incidents(self):
        cases = [{"at": "a#1"}, {"at": "a#2"}]
        first = "red    a#1            0.1 s  a cause\n"
        second = "red    a#2            0.2 s  another\n"
        end = "\n2 of 2 failures were put back and stopped, in 1 s\n"
        ci_scope.require_red(cases, first + second + end)
        for transcript in (first + first + end, first + end, first + second, first + second.replace("red", "GREEN") + end):
            with self.subTest(transcript=transcript), self.assertRaises(ValueError):
                ci_scope.require_red(cases, transcript)
        with self.assertRaises(ValueError):
            ci_scope.require_red([], "0 of 0 failures were put back and stopped, in 0 s")


class ContractTest(unittest.TestCase):
    fixtures = ROOT / "backend/contracts/rules/compat"

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.contracts = self.root / "backend/contracts"
        self.contracts.mkdir(parents=True)
        self.output = self.root / "outputs"
        env = patch.dict(os.environ, {"PATH": os.environ["PATH"], "HOME": str(self.root), "GIT_CONFIG_NOSYSTEM": "1", "GITHUB_OUTPUT": str(self.output)}, clear=True)
        env.start()
        self.addCleanup(env.stop)
        ci_scope.git(self.root, "init", "-q")

    def release(self, name: str) -> str:
        ci_scope.git(self.root, "add", "--all")
        ci_scope.git(self.root, "-c", "user.name=CI", "-c", "user.email=test.invalid", "commit", "--allow-empty", "-qm", name)
        ci_scope.git(self.root, "tag", name)
        return ci_scope.git(self.root, "rev-parse", "HEAD").strip()

    def install(self, version: str) -> None:
        shutil.copytree(self.fixtures / version, self.contracts, dirs_exist_ok=True)
        shutil.copyfile(ROOT / "backend/contracts/lines.json", self.contracts / "lines.json")

    def test_a_damaged_published_schema_does_not_fall_back_to_a_passing_fixture(self):
        self.install("released")
        (self.contracts / "phone/gateway-to-phone.schema.json").write_text("{}")
        self.release("v1.0.0")
        self.install("additive")
        shutil.copytree(self.fixtures / "released", self.contracts / "rules/compat/released")
        self.release("v1.0.1")
        with redirect_stdout(io.StringIO()) as report:
            self.assertEqual(ci_scope.compat(self.root), 1)
        self.assertIn("FAIL released:phone/gateway-to-phone.schema.json", report.getvalue())

    def test_a_pre_schema_tag_can_only_give_fixture_evidence(self):
        self.release("v1.0.0")
        self.install("additive")
        shutil.copytree(self.fixtures / "released", self.contracts / "rules/compat/released")
        self.release("v1.0.1")
        with redirect_stdout(io.StringIO()):
            self.assertEqual(ci_scope.compat(self.root), 0)
        self.assertIn("baseline=fixture", self.output.read_text().splitlines())

    def test_released_directions_missing_from_the_current_index_are_not_fixture_success(self):
        self.install("released")
        (self.contracts / "phone").rename(self.contracts / "retired")
        self.release("v1.0.0")
        self.install("additive")
        self.release("v1.0.1")
        with redirect_stdout(io.StringIO()) as report:
            self.assertEqual(ci_scope.compat(self.root), 1)
        self.assertIn("no direction of lines.json in the released root", report.getvalue())

    def test_tag_on_head_must_not_mask_a_break_with_the_previous_release(self):
        self.release("v1.0.9")
        self.install("released")
        previous = self.release("v1.0.10")
        shutil.rmtree(self.contracts / "phone")
        self.install("breaking")
        self.release("v1.0.11")
        with redirect_stdout(io.StringIO()) as report:
            self.assertEqual(ci_scope.compat(self.root), 1)
        self.assertIn(f"revision={previous}", self.output.read_text().splitlines())
        self.assertIn("FAIL released:phone/examples/phone-to-gateway/hello-valid.json", report.getvalue())
        self.assertIn("FAIL new:phone/examples/gateway-to-phone/state-valid-new-value.json", report.getvalue())

    def test_an_accepted_break_counts_for_one_release_and_one_place_only(self):
        self.install("released")
        self.release("v1.0.0")
        shutil.rmtree(self.contracts / "phone")
        self.install("breaking")
        self.release("v1.0.1")
        with redirect_stdout(io.StringIO()) as before:
            self.assertEqual(ci_scope.compat(self.root), 1)
        lines = before.getvalue().splitlines()
        broken = {line.removeprefix("FAIL "): lines[i + 1].strip() for i, line in enumerate(lines) if line.startswith("FAIL ")}
        example = "new:phone/examples/gateway-to-phone/state-valid-new-value.json"
        listed = self.root / "guards/contract_accepted.json"
        listed.parent.mkdir()

        def failures(baseline: str, examples: dict[str, str]) -> set[str]:
            listed.write_text(json.dumps({"baseline": baseline, "examples": examples}))
            with redirect_stdout(io.StringIO()) as report:
                self.assertEqual(ci_scope.compat(self.root), 1)
            return {line.removeprefix("FAIL ") for line in report.getvalue().splitlines() if line.startswith("FAIL ")}

        self.assertEqual(failures("v1.0.0", {example: broken[example]}), broken.keys() - {example})
        self.assertEqual(failures("v0.9.0", {example: broken[example]}), set(broken), "another release is the older side")
        self.assertEqual(failures("v1.0.0", {example: "/elsewhere"}), set(broken), "it breaks at another place than was accepted")
        self.assertEqual(failures("v1.0.0", {"new:gone.json": "/do"}), {*broken, "new:gone.json"}, "an entry that breaks nothing")

    def test_renaming_a_test_out_of_the_directory_still_selects_proof(self):
        before = self.root / "backend/tests/test_x.py"
        before.parent.mkdir()
        before.write_text("pass\n")
        base = self.release("v1.0.0")
        before.rename(self.root / "backend/moved.py")
        self.release("v1.0.1")
        plan = ci_scope.plan([], "push", ci_scope.changed(self.root, base))
        self.assertEqual(plan["prove"]["matched"], ["backend/tests/test_x.py"])

    def test_lists_come_from_the_schema_including_nested_branches_but_not_conditions(self):
        line = self.contracts / "sample"
        line.mkdir()
        spec = {"older": "a", "directions": {"out": {"from": "a", "to": "b", "kind": "messages"}}}
        (self.contracts / "lines.json").write_text(json.dumps({"sample": spec}))
        payload = {"anyOf": [{"properties": {"value": {}, "extra": {}}, "required": ["value"]}, {"type": "null"}]}
        msg = {"properties": {"payload": payload}, "if": {"properties": {"only_a_test": {}}}}
        schema = {"$schema": "https://json-schema.org/draft/2020-12/schema", "$defs": {"sample": msg}}
        (line / "out.schema.json").write_text(json.dumps(schema))
        fields = ci_scope.fields(self.contracts)
        self.assertIn("`/$defs/sample/properties/payload/anyOf/0` | `value` | `extra`", fields)
        self.assertNotIn("only_a_test", fields)


if __name__ == "__main__":
    unittest.main()
