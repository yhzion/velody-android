"""The reuse gate must accept only identical, fresh, successful evidence."""

from __future__ import annotations

import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "guards"))
import ci_reuse

PR = "a" * 40
MERGE = "b" * 40
BASE = "c" * 40
TREE = "d" * 40
SYNTHETIC = "e" * 40
FINGERPRINT = "1" * 64


def outputs(name: str, fingerprint: str = FINGERPRINT) -> dict:
    if name == "test":
        result = {key: "success" for key in ci_reuse.SUCCESS_OUTPUTS}
        result.update(tag="v1.2.80", revision="7a678cdd", release="success", fixture="skipped")
    elif name == "guards":
        result = {"general": "success", "prove": "true", "rust": "true", "app": "true"}
    else:
        result = {"replay": "success"}
    result.update(environment=json.dumps({"fingerprint": fingerprint, "tools": {}}), reused_from="")
    return result


class ReuseTest(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.object(ci_reuse.ci_scope, "previous", return_value=("v1.2.80", "7a678cdd", ROOT)))
        self.current = {
            "repo": "yhzion/velody-android",
            "run": {"head_sha": MERGE},
            "head": MERGE,
            "tree": TREE,
            "base": BASE,
            "scope": {"prove": {"selected": True}, "rust": {"selected": True}, "app": {"selected": True}},
            "environment": {"fingerprint": FINGERPRINT},
            "labels": {"velody"},
            "job": "test",
            "candidate_run": {"id": 123, "run_attempt": 1, "head_sha": PR},
            "artifact": 456,
        }
        self.record = {
            "event": "pull_request",
            "pr_head": PR,
            "run": "123",
            "attempt": "1",
            "base": BASE,
            "head": SYNTHETIC,
            "jobs": {name: {"result": "success", "outputs": outputs(name)} for name in ("guards", "test", "prove", "prove-rust", "prove_app")},
        }
        self.api_jobs = [
            {"name": name, "conclusion": "success", "head_sha": PR, "labels": ["self-hosted", "linux", "x64", ci_reuse.JOB_LABELS[name]]}
            for name in ("guards", "test", "prove", "prove-rust", "prove_app", "evidence")
        ]

    def validate(self, job="test"):
        self.current["job"] = job
        return ci_reuse.valid_candidate(self.record, self.api_jobs, self.current, job, TREE)

    def test_newest_run_wins_over_a_later_retry_of_an_older_run(self):
        repo = self.current["repo"]
        pr = {"head": {"sha": PR}}
        older = {
            "path": ci_reuse.CI_PATH,
            "workflow_id": 1,
            "head_repository": {"full_name": repo},
            "head_sha": PR,
            "id": 120,
            "run_number": 20,
            "run_attempt": 3,
            "status": "completed",
            "conclusion": "success",
            "updated_at": "2026-12-21T17:00:00Z",
        }
        latest = dict(older, id=123, run_number=21, run_attempt=1, updated_at="2026-12-21T16:00:00Z")
        for status, conclusion in [("queued", None), ("in_progress", None), ("completed", "failure"), ("completed", "success")]:
            current = dict(latest, status=status, conclusion=conclusion)
            for runs in ([older, current], [current, older]):
                with self.subTest(status=status, conclusion=conclusion, first=runs[0]["id"]), patch.object(ci_reuse, "api", return_value={"workflow_runs": runs}):
                    self.assertEqual(ci_reuse.candidate_runs(repo, pr, 1), [current] if conclusion == "success" else [])

    def test_a_missing_standalone_tool_disallows_reuse(self):
        with patch.object(ci_reuse, "python_packages", return_value=[]), patch.object(ci_reuse, "version", return_value="1") as probe:
            recorded = ci_reuse.environment()
            for tool, job in [("uv", "test"), ("uvx", "guards"), ("npx", "guards")]:
                with self.subTest(tool=tool):
                    probe.side_effect = lambda command, missing=tool: None if command[0] == missing else "1"
                    self.current["environment"] = ci_reuse.environment()
                    self.record["jobs"][job]["outputs"]["environment"] = json.dumps(recorded)
                    with self.assertRaisesRegex(ValueError, "tool environment changed"):
                        self.validate(job)

    def test_same_tree_and_environment_are_reusable(self):
        decision = self.validate()
        self.assertEqual(decision["outputs"]["native"], "success")
        self.assertEqual(decision["reused_from"], {"run": 123, "attempt": 1, "job": "test", "artifact": 456})

    def test_different_tree_or_base_is_rejected(self):
        with self.assertRaises(ValueError):
            ci_reuse.valid_candidate(self.record, self.api_jobs, self.current, "test", "0" * 40)
        self.record["base"] = "0" * 40
        with self.assertRaises(ValueError):
            self.validate()

    def test_different_tool_environment_is_rejected(self):
        self.record["jobs"]["test"]["outputs"]["environment"] = json.dumps({"fingerprint": "2" * 64, "tools": {}})
        with self.assertRaises(ValueError):
            self.validate()

    def test_missing_or_reused_evidence_is_rejected(self):
        del self.record["jobs"]["test"]["outputs"]["environment"]
        with self.assertRaises(ValueError):
            self.validate()
        self.record["jobs"]["test"]["outputs"]["environment"] = json.dumps({"fingerprint": FINGERPRINT, "tools": {}})
        self.record["jobs"]["test"]["outputs"]["reused_from"] = json.dumps({"run": 1})
        with self.assertRaises(ValueError):
            self.validate()

    def test_failed_job_and_wrong_runner_are_rejected(self):
        self.api_jobs[1]["conclusion"] = "failure"
        with self.assertRaises(ValueError):
            self.validate()
        self.api_jobs[1]["conclusion"] = "success"
        self.api_jobs[1]["labels"] = ["self-hosted", "linux", "x64", "velody-isolated"]
        with self.assertRaises(ValueError):
            self.validate()

    def test_scope_change_is_rejected(self):
        self.current["job"] = "guards"
        self.record["jobs"]["guards"]["outputs"]["prove"] = "false"
        with self.assertRaises(ValueError):
            self.validate("guards")

    def test_unselected_proof_is_not_reused(self):
        self.current["scope"]["prove"]["selected"] = False
        with self.assertRaises(ValueError):
            self.validate("prove")

    def test_release_can_reuse_only_matching_test_environment(self):
        self.current["job"] = "release"
        decision = self.validate("release")
        self.assertEqual(decision["reused_from"]["job"], "test")
        self.record["jobs"]["test"]["outputs"]["environment"] = json.dumps({"fingerprint": "2" * 64, "tools": {}})
        with self.assertRaises(ValueError):
            self.validate("release")

    def test_same_tree_and_base_do_not_authorize_an_old_compatibility_check(self):
        for job in ("test", "release"):
            for current in [("v1.2.81", "7a678cdd", ROOT), ("v1.2.80", "fedcba98", ROOT), ("v1.2.80", "7a678cdd", None)]:
                with self.subTest(job=job, current=current), patch.object(ci_reuse.ci_scope, "previous", return_value=current):
                    with self.assertRaisesRegex(ValueError, "compatibility baseline changed"):
                        self.validate(job)
            self.assertEqual(self.validate(job)["reused_from"]["job"], "test")

    def test_result_validation_checks_provenance(self):
        record = {"jobs": {name: {"result": "success", "outputs": outputs(name)} for name in ("guards", "test", "prove", "prove-rust", "prove_app")}}
        record["jobs"]["test"]["outputs"]["reused_from"] = json.dumps({"run": 123, "attempt": 1, "job": "test", "artifact": 456})
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "results.json"
            path.write_text(json.dumps(record))
            self.assertEqual(ci_reuse.validate(path), 0)
            record["jobs"]["test"]["outputs"]["reused_from"] = json.dumps({"run": 123, "attempt": 1, "job": "prove", "artifact": 456})
            path.write_text(json.dumps(record))
            with self.assertRaises(ValueError):
                ci_reuse.validate(path)

    def test_github_output_contains_skip_and_provenance(self):
        decision = {"job": "test", "skip": True, "environment": {"fingerprint": FINGERPRINT}, "outputs": {"native": "success"}, "reused_from": {"run": 123}}
        with tempfile.TemporaryDirectory() as folder:
            destination = Path(folder) / "output"
            destination.touch()
            with patch.dict(os.environ, {"GITHUB_OUTPUT": str(destination)}):
                ci_reuse.write_decision(decision, None)
            text = destination.read_text()
            self.assertIn("skip=true\n", text)
            self.assertIn("native=success\n", text)
            self.assertIn('reused_from={"run": 123}\n', text)

    def test_jobs_api_object_and_array_are_normalized(self):
        expected = [{"name": "test"}]
        self.assertEqual(ci_reuse.job_list({"jobs": expected}), expected)
        self.assertEqual(ci_reuse.job_list(expected), expected)
        with self.assertRaises(ValueError):
            ci_reuse.job_list("not-a-list")

    def test_unselected_proof_may_be_skipped_in_evidence(self):
        self.current["scope"]["prove"]["selected"] = False
        self.api_jobs[2]["conclusion"] = "skipped"
        self.assertEqual(self.validate("test")["outputs"]["native"], "success")


class RecordingTest(unittest.TestCase):
    def test_pull_request_run_records_evidence_a_main_push_can_parse(self):
        run = {"head_sha": MERGE, "head_repository": {"full_name": "yhzion/velody-android"}, "event": "pull_request", "path": ci_reuse.CI_PATH, "run_attempt": 1}
        with tempfile.TemporaryDirectory() as folder:
            destination = Path(folder) / "output"
            destination.touch()
            env = {"GITHUB_OUTPUT": str(destination), "GITHUB_REPOSITORY": "yhzion/velody-android", "GITHUB_RUN_ID": "1", "GITHUB_REF": "refs/pull/1/merge"}
            with patch.dict(os.environ, env), patch.object(ci_reuse, "api", return_value=run), patch.object(ci_reuse, "git", return_value=MERGE):
                expected = ci_reuse.environment()["fingerprint"]
                ci_reuse.decide("test", BASE, None)
            written = dict(line.split("=", 1) for line in destination.read_text().splitlines())
        self.assertEqual(written["skip"], "false")
        self.assertEqual(ci_reuse.parse_environment(written["environment"])["fingerprint"], expected)

    def test_failed_run_is_still_recordable(self):
        jobs = {name: {"result": "failure", "outputs": {}} for name in ("guards", "test", "prove", "prove-rust", "prove_app")}
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "results.json"
            path.write_text(json.dumps({"jobs": jobs}))
            self.assertEqual(ci_reuse.validate(path), 0)

    def test_runner_home_in_a_java_notice_is_not_part_of_the_version(self):
        notice = "import sys; print('Picked up JAVA_TOOL_OPTIONS: -Duser.home=/runner-2', file=sys.stderr); print('openjdk 17', file=sys.stderr)"
        self.assertEqual(ci_reuse.version([sys.executable, "-c", notice]), "openjdk 17")


if __name__ == "__main__":
    unittest.main()
