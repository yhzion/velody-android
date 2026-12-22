import json
import stat
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import protocol
from dev_loop import DevLoop, DevTask


class FakeRunner:
    """Matches argv prefixes (longest first) and records every call."""

    def __init__(self):
        self.calls: list[tuple[list[str], str | None]] = []
        self.routes: list[tuple[tuple[str, ...], object]] = []
        self.default = (0, "", "")

    def on(self, prefix: list[str], result):
        self.routes.append((tuple(prefix), result))

    def __call__(self, argv, cwd=None, timeout=None):
        self.calls.append((list(argv), cwd))
        for prefix, result in sorted(self.routes, key=lambda item: -len(item[0])):
            if tuple(argv[: len(prefix)]) == prefix:
                return result(argv) if callable(result) else result
        return self.default

    def args(self) -> list[list[str]]:
        return [argv for argv, _ in self.calls]


GRADLE = "org.gradle.caching=true\nVELODY_VERSION_NAME=0.2.4\nVELODY_VERSION_CODE=6\n"


class Clock:
    def __init__(self):
        self.t = 1000.0
        self.sleeps: list[float] = []

    def __call__(self):
        return self.t

    def sleep(self, seconds):
        self.sleeps.append(seconds)
        self.t += seconds


def make_loop(tmp: Path, runner: FakeRunner, rex: FakeRunner, now=lambda: 1000.0, sleep=None):
    checkout = tmp / "velody-android"
    checkout.mkdir(exist_ok=True)
    state_dir = tmp / "state"
    wt_root = tmp / "wt"
    wt_root.mkdir(exist_ok=True)
    loop = DevLoop(
        runner=runner,
        rex=rex,
        now=now,
        state_dir=state_dir,
        checkout=checkout,
        wt_root=wt_root,
        **({"sleep": sleep} if sleep is not None else {}),
    )
    return loop, checkout, state_dir, wt_root


class HappyPathTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.runner = FakeRunner()
        self.rex = FakeRunner()
        self.clock = Clock()
        self.loop, self.checkout, self.state_dir, self.wt_root = make_loop(
            self.tmp, self.runner, self.rex, now=self.clock, sleep=self.clock.sleep)
        # Route checkout-specific git commands before the generic worktree route.
        self.runner.on(["gh", "issue", "create"], (0, "https://github.com/yhzion/velody-android/issues/42\n", ""))
        self.runner.on(["git", "-C", str(self.checkout), "fetch"], (0, "", ""))

        def worktree_add(argv):
            wt = Path(argv[7])
            (wt / ".git" / "info").mkdir(parents=True, exist_ok=True)
            return (0, "", "")

        self.runner.on(["git", "-C", str(self.checkout), "worktree", "add"], worktree_add)
        self.rex.on(["rex", "session", "new"], (0, '{"session_id":"session:abc"}\n', ""))

    def test_start_creates_issue_worktree_brief_and_rex_tab(self):
        task = self.loop.start("알람 기능 넣어줘", title="Add alarm feature")

        self.assertEqual(task.stage, "implementing")
        self.assertEqual(task.repo, "yhzion/velody-android")
        self.assertEqual(task.issue_number, 42)
        self.assertEqual(task.branch, "velody-dev/42-add-alarm-feature")
        wt = self.wt_root / "dev-42"
        self.assertEqual(task.worktree, str(wt))
        self.assertEqual(task.request, "알람 기능 넣어줘")

        args = self.runner.args()
        issue_call = next(a for a in args if a[:3] == ["gh", "issue", "create"])
        self.assertEqual(
            issue_call,
            [
                "gh", "issue", "create", "-R", "yhzion/velody-android",
                "--title", "Add alarm feature",
                "--body", issue_call[issue_call.index("--body") + 1],
                "--label", "enhancement",
            ],
        )
        self.assertIn("알람 기능 넣어줘", issue_call[issue_call.index("--body") + 1])
        self.assertIn(["git", "-C", str(self.checkout), "fetch", "origin", "main"], args)
        self.assertIn(
            ["git", "-C", str(self.checkout), "worktree", "add", "-b", "velody-dev/42-add-alarm-feature",
             str(wt), "origin/main"],
            args,
        )

        rex_call = self.rex.args()[0]
        self.assertEqual(
            rex_call,
            [
                "rex", "session", "new", "벨로디 개발 #42", "--json", "--keep-open",
                "--cwd", str(wt), "--",
                "omp", "-p", "--no-title", "--auto-approve",
                "--model", "opencodex/anthropic/claude-opus-5-6", "--thinking", "high",
                "@.velody-brief.md",
            ],
        )

        brief = (wt / ".velody-brief.md").read_text()
        for needle in [
            "issue #42", "test-first", "./gradlew :app:testDebugUnitTest :app:assembleDebug --console=plain",
            "python3 -m unittest discover -s backend/tests", "VELODY_VERSION_NAME",
            "VELODY_VERSION_CODE", "CHANGELOG", "gh pr create --fill --base main",
            ".velody-result.json", "No merging", "No tagging",
        ]:
            self.assertIn(needle, brief)

        exclude = (wt / ".git" / "info" / "exclude").read_text()
        self.assertIn(".velody-brief.md", exclude)
        self.assertIn(".velody-result.json", exclude)
        self.assertEqual(len([l for l in exclude.splitlines() if l == ".velody-brief.md"]), 1)

        # No PR file yet; rex reports the block is still working -> stays implementing.
        self.rex.on(["rex", "ls"], (0, json.dumps({"sessions": [
            {"session_id": "session:abc", "label": "벨로디 개발 #42"}]}), ""))
        self.rex.on(["rex", "block", "ls"], (0, json.dumps({"blocks": [{"block_id": "block:1"}]}), ""))
        self.rex.on(["rex", "block", "call"], (0, json.dumps({"records": [{"state": "working", "app": "omp"}]}), ""))
        self.assertEqual(self.loop.poll(task).stage, "implementing")

    def test_new_worktree_gets_the_ignored_sdk_path_file(self):
        (self.checkout / "local.properties").write_text("sdk.dir=/opt/android-sdk\n")
        task = self.loop.start("알람 기능 넣어줘", title="Add alarm feature")
        self.assertEqual((Path(task.worktree) / "local.properties").read_text(), "sdk.dir=/opt/android-sdk\n",
                         "the implementer's Gradle build needs it and git never carries it")

    def _ready_task(self) -> DevTask:
        task = self.loop.start("알람 기능 넣어줘", title="Add alarm feature")
        wt = Path(task.worktree)
        (wt / ".velody-result.json").write_text(json.dumps({
            "ok": True,
            "pr_url": "https://github.com/yhzion/velody-android/pull/77",
            "pr_number": 77,
            "summary": "설정 화면에 알람 시각과 요일을 고르는 항목을 추가했어요.",
            "tests": "./gradlew :app:testDebugUnitTest :app:assembleDebug: BUILD SUCCESSFUL",
        }, ensure_ascii=False))
        task = self.loop.poll(task)
        self.assertEqual(task.stage, "awaiting_approval")
        return task

    def test_result_file_moves_to_awaiting_approval_and_cards_validate(self):
        task = self._ready_task()
        self.assertEqual(task.pr_number, 77)
        self.assertEqual(task.pr_url, "https://github.com/yhzion/velody-android/pull/77")
        self.assertIn("알람", task.summary)
        self.assertIn("BUILD SUCCESSFUL", task.test_result)
        self.assertLessEqual(len(task.summary), 200)

        speech = self.loop.speech(task)
        self.assertIn("PR이 준비됐어요:", speech)
        self.assertIn(task.summary, speech)
        self.assertIn("병합하고 릴리즈할까요?", speech)

        card = self.loop.card(task)
        self.assertEqual(protocol.validate_card(card), [])
        self.assertEqual(card["kind"], "approval")
        action_ids = [
            a["id"] for b in card["blocks"] if b["type"] == "actions" for a in b["actions"]
        ]
        self.assertEqual(action_ids, ["approve", "reject"])

    def test_approve_merges_reads_version_tags_and_release_status(self):
        task = self._ready_task()
        merge_call = ["gh", "pr", "merge", "77", "--squash", "--delete-branch", "-R", "yhzion/velody-android"]
        self.runner.on(["gh", "pr", "checks"], (0, json.dumps([
            {"name": "Backend unit tests", "bucket": "pass", "workflow": "CI"},
            {"name": "Android unit tests and debug build", "bucket": "pass", "workflow": "CI"},
        ]), ""))
        self.runner.on(merge_call, (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "fetch", "origin", "main", "--tags"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "show", "origin/main:gradle.properties"], (0, GRADLE, ""))
        self.runner.on(["git", "-C", str(self.checkout), "rev-parse", "origin/main"], (0, "deadbeef1234\n", ""))
        self.runner.on(["git", "-C", str(self.checkout), "tag"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "push", "origin", "v0.2.4"], (0, "", ""))

        task = self.loop.approve(task)
        self.assertEqual(task.stage, "merged")
        self.assertEqual(task.version, "0.2.4")
        self.assertEqual(task.error, "")

        args = self.runner.args()
        self.assertIn(merge_call, args)
        self.assertIn(["git", "-C", str(self.checkout), "fetch", "origin", "main", "--tags"], args)
        self.assertIn(["git", "-C", str(self.checkout), "show", "origin/main:gradle.properties"], args)
        self.assertIn(
            ["git", "-C", str(self.checkout), "tag", "-a", "v0.2.4", "deadbeef1234", "-m", "Velody v0.2.4"],
            args,
        )
        self.assertIn(["git", "-C", str(self.checkout), "push", "origin", "v0.2.4"], args)

        merged_card = self.loop.card(task)
        self.assertEqual(protocol.validate_card(merged_card), [])
        self.assertEqual(merged_card["kind"], "briefing")
        self.assertTrue(any(b["type"] == "progress" for b in merged_card["blocks"]))
        self.assertIn("0.2.4", self.loop.speech(task))

        self.runner.on(["gh", "run", "list"], (0, json.dumps([
            {"headBranch": "main", "status": "completed", "conclusion": "success"},
            {"headBranch": "v0.2.4", "status": "completed", "conclusion": "success"},
        ]), ""))
        task = self.loop.release_status(task)
        self.assertEqual(task.stage, "released")
        self.assertIn(
            ["gh", "run", "list", "--workflow", "Release", "--limit", "5",
             "--json", "headBranch,status,conclusion"],
            self.runner.args(),
        )
        released_card = self.loop.card(task)
        self.assertEqual(protocol.validate_card(released_card), [])
        self.assertEqual(released_card["kind"], "approval")
        actions = [a for b in released_card["blocks"] if b["type"] == "actions" for a in b["actions"]]
        self.assertEqual([a["id"] for a in actions], ["install_update", "later"])
        self.assertIn("업데이트할까요", self.loop.speech(task))
        self.assertEqual(self.loop.active(), [])

    def test_release_cleans_up_merged_worktree_branch_and_closes_issue(self):
        task = self._ready_task()
        self.runner.on(["gh", "pr", "checks"], (0, json.dumps([
            {"name": "test", "bucket": "pass", "workflow": "CI"}]), ""))
        self.runner.on(["gh", "pr", "merge"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "fetch", "origin", "main", "--tags"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "show", "origin/main:gradle.properties"], (0, GRADLE, ""))
        self.runner.on(["git", "-C", str(self.checkout), "rev-parse", "origin/main"], (0, "abc\n", ""))
        self.runner.on(["git", "-C", str(self.checkout), "tag"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "push", "origin", "v0.2.4"], (0, "", ""))
        task = self.loop.approve(task)
        self.assertEqual(task.stage, "merged")
        self.runner.on(["gh", "run", "list"], (0, json.dumps([
            {"headBranch": "v0.2.4", "status": "completed", "conclusion": "success"},
        ]), ""))

        task = self.loop.release_status(task)

        self.assertEqual(task.stage, "released")
        args = self.runner.args()
        self.assertIn(
            ["git", "-C", str(self.checkout), "worktree", "remove", "--force", task.worktree], args)
        self.assertIn(["git", "-C", str(self.checkout), "branch", "-D", task.branch], args)
        self.assertIn(
            ["gh", "issue", "close", str(task.issue_number), "-R", "yhzion/velody-android"], args)

    def test_release_status_waits_while_run_in_progress(self):
        task = self._ready_task()
        self.runner.on(["gh", "pr", "checks"], (0, json.dumps([
            {"name": "test", "bucket": "pass", "workflow": "CI"}]), ""))
        self.runner.on(["gh", "pr", "merge"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "fetch", "origin", "main", "--tags"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "show", "origin/main:gradle.properties"], (0, GRADLE, ""))
        self.runner.on(["git", "-C", str(self.checkout), "rev-parse"], (0, "abc\n", ""))
        task = self.loop.approve(task)
        self.runner.on(["gh", "run", "list"], (0, json.dumps([
            {"headBranch": "v0.2.4", "status": "in_progress", "conclusion": ""},
        ]), ""))
        self.assertEqual(self.loop.release_status(task).stage, "merged")

    def test_approve_waits_for_pending_checks_then_merges(self):
        task = self._ready_task()
        pending = [{"name": "Backend unit tests", "bucket": "pending", "workflow": "CI"},
                   {"name": "Android unit tests and debug build", "bucket": "pass", "workflow": "CI"},
                   {"name": "CodeRabbit", "bucket": "pending", "workflow": ""}]
        passed = [{"name": "Backend unit tests", "bucket": "pass", "workflow": "CI"},
                  {"name": "Android unit tests and debug build", "bucket": "pass", "workflow": "CI"},
                  {"name": "CodeRabbit", "bucket": "fail", "workflow": ""}]
        responses = [(8, json.dumps(pending), ""), (0, json.dumps(passed), "")]
        calls = []

        def checks(argv, cwd=None, timeout=None):
            calls.append(len(calls))
            return responses[min(len(calls) - 1, len(responses) - 1)]

        # Route every gh pr checks invocation through a sequential responder.
        loop = DevLoop(
            runner=lambda argv, cwd=None, timeout=None: (
                checks(argv) if argv[:3] == ["gh", "pr", "checks"] else self.runner(argv, cwd, timeout)
            ),
            rex=self.rex,
            now=self.clock,
            sleep=self.clock.sleep,
            state_dir=self.state_dir,
            checkout=self.checkout,
            wt_root=self.wt_root,
        )
        self.runner.on(["gh", "pr", "merge"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "fetch", "origin", "main", "--tags"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "show", "origin/main:gradle.properties"], (0, GRADLE, ""))
        self.runner.on(["git", "-C", str(self.checkout), "rev-parse", "origin/main"], (0, "deadbeef\n", ""))
        self.runner.on(["git", "-C", str(self.checkout), "tag"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "push", "origin", "v0.2.4"], (0, "", ""))

        task = loop.approve(task)
        self.assertEqual(task.stage, "merged")
        self.assertEqual(len(calls), 2)
        self.assertTrue(self.clock.sleeps, "waited between pending check polls")
        self.assertGreater(self.clock.sleeps[0], 0)
        self.assertLessEqual(sum(self.clock.sleeps), 600)
        merge = next(a for a in self.runner.args() if a[:3] == ["gh", "pr", "merge"])
        self.assertEqual(merge[3], "77")

    def test_approve_refuses_to_merge_when_checks_fail_and_names_them(self):
        task = self._ready_task()
        self.runner.on(["gh", "pr", "checks"], (1, json.dumps([
            {"name": "Backend unit tests", "bucket": "fail", "workflow": "CI"},
            {"name": "Android unit tests and debug build", "bucket": "pass", "workflow": "CI"},
        ]), ""))
        self.runner.on(["gh", "pr", "merge"], (0, "", ""))

        task = self.loop.approve(task)
        self.assertEqual(task.stage, "failed")
        self.assertIn("Backend unit tests", task.error)
        self.assertNotIn("Android unit tests", task.error)
        self.assertFalse(any(a[:3] == ["gh", "pr", "merge"] for a in self.runner.args()))
        self.assertIn("Backend unit tests", self.loop.speech(task))
        self.assertEqual(protocol.validate_card(self.loop.card(task)), [])

    def test_approve_gives_up_after_ten_minutes_of_pending_checks(self):
        task = self._ready_task()
        self.runner.on(["gh", "pr", "checks"], (8, json.dumps([
            {"name": "Android unit tests and debug build", "bucket": "pending", "workflow": "CI"},
        ]), ""))
        self.runner.on(["gh", "pr", "merge"], (0, "", ""))

        task = self.loop.approve(task)
        self.assertEqual(task.stage, "failed")
        self.assertIn("10분", task.error)
        self.assertIn("Android unit tests and debug build", task.error)
        self.assertFalse(any(a[:3] == ["gh", "pr", "merge"] for a in self.runner.args()))
        self.assertEqual(self.clock() - 1000.0, 600.0)

    def test_approve_ignores_non_github_actions_bot_checks(self):
        task = self._ready_task()
        self.runner.on(["gh", "pr", "checks"], (1, json.dumps([
            {"name": "CodeRabbit", "bucket": "pending", "workflow": ""},
            {"name": "Backend unit tests", "bucket": "pass", "workflow": "CI"},
            {"name": "Android unit tests and debug build", "bucket": "pass", "workflow": "CI"},
        ]), ""))
        self.runner.on(["gh", "pr", "merge"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "fetch", "origin", "main", "--tags"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "show", "origin/main:gradle.properties"], (0, GRADLE, ""))
        self.runner.on(["git", "-C", str(self.checkout), "rev-parse", "origin/main"], (0, "abc\n", ""))
        self.runner.on(["git", "-C", str(self.checkout), "tag"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "push", "origin", "v0.2.4"], (0, "", ""))

        task = self.loop.approve(task)
        self.assertEqual(task.stage, "merged")
        self.assertFalse(self.clock.sleeps, "did not wait for the bot review check")
        checks_call = next(a for a in self.runner.args() if a[:3] == ["gh", "pr", "checks"])
        self.assertIn("name,bucket,workflow", checks_call)

    def test_reject_closes_pr_with_comment_and_fails(self):
        task = self._ready_task()
        close_prefix = ["gh", "pr", "close", "77", "-R", "yhzion/velody-android"]
        self.runner.on(close_prefix, (0, "", ""))
        task = self.loop.reject(task, "알람 소리가 너무 커요")
        self.assertEqual(task.stage, "failed")
        self.assertIn("알람 소리가 너무 커요", task.error)
        close_call = next(a for a in self.runner.args() if a[:4] == ["gh", "pr", "close", "77"])
        self.assertIn("--comment", close_call)
        comment = close_call[close_call.index("--comment") + 1]
        self.assertIn("알람 소리가 너무 커요", comment)
        self.assertEqual(protocol.validate_card(self.loop.card(task)), [])


class FailureAndPersistenceTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.runner = FakeRunner()
        self.rex = FakeRunner()
        self.loop, self.checkout, self.state_dir, self.wt_root = make_loop(self.tmp, self.runner, self.rex)

    def _start_ok(self) -> DevTask:
        self.runner.on(["gh", "issue", "create"], (0, "https://github.com/yhzion/velody-android/issues/9\n", ""))
        self.runner.on(["git", "-C", str(self.checkout), "fetch"], (0, "", ""))

        def worktree_add(argv):
            Path(argv[7]).mkdir(parents=True, exist_ok=True)
            (Path(argv[7]) / ".git" / "info").mkdir(parents=True, exist_ok=True)
            return (0, "", "")

        self.runner.on(["git", "-C", str(self.checkout), "worktree", "add"], worktree_add)
        self.rex.on(["rex", "session", "new"], (0, "{}", ""))
        task = self.loop.start("버그 고쳐줘", title="Fix bug")
        self.assertEqual(task.stage, "implementing")
        return task

    def test_issue_create_failure_marks_failed_with_korean_error(self):
        self.runner.on(["gh", "issue", "create"], (1, "", "HTTP 403: Resource not accessible"))
        task = self.loop.start("알람 넣어줘", title="Add alarm")
        self.assertEqual(task.stage, "failed")
        self.assertIn("이슈", task.error)
        self.assertIn("403", task.error)
        self.assertEqual([a for a in self.runner.args() if a[:2] == ["git", "-C"]], [])
        self.assertEqual(self.loop.active(), [])
        card = self.loop.card(task)
        self.assertEqual(protocol.validate_card(card), [])
        self.assertEqual(card["kind"], "briefing")
        self.assertIn("실패", self.loop.speech(task))

    def test_dead_implementer_without_result_marks_failed(self):
        task = self._start_ok()
        self.rex.on(["rex", "ls"], (0, json.dumps({"sessions": [
            {"session_id": "session:xyz", "label": "벨로디 개발 #9"}]}), ""))
        self.rex.on(["rex", "block", "ls"], (0, json.dumps({"blocks": [{"block_id": "block:7"}]}), ""))
        self.rex.on(["rex", "block", "call"], (0, json.dumps({
            "records": [{"state": "done", "app": "omp"}]}), ""))
        task = self.loop.poll(task)
        self.assertEqual(task.stage, "failed")
        self.assertIn("종료", task.error)
        self.assertIn("에이전트", task.error)

    def test_result_ok_false_marks_failed_with_korean_error(self):
        task = self._start_ok()
        (Path(task.worktree) / ".velody-result.json").write_text(json.dumps({
            "ok": False, "summary": "Gradle 테스트가 깨져 있어요.", "error": "app:testDebugUnitTest 실패",
        }, ensure_ascii=False))
        task = self.loop.poll(task)
        self.assertEqual(task.stage, "failed")
        self.assertIn("실패", task.error)

    def test_merge_conflict_marks_failed_with_korean_error(self):
        task = self._start_ok()
        (Path(task.worktree) / ".velody-result.json").write_text(json.dumps({
            "ok": True, "pr_url": "https://github.com/yhzion/velody-android/pull/12",
            "pr_number": 12, "summary": "버그를 고쳤어요.", "tests": "ok",
        }, ensure_ascii=False))
        task = self.loop.poll(task)
        self.runner.on(["gh", "pr", "checks"], (0, json.dumps([
            {"name": "test", "bucket": "pass", "workflow": "CI"}]), ""))
        self.runner.on(["gh", "pr", "merge"], (1, "", "GraphQL: Pull Request is not mergeable (merge conflict)"))
        task = self.loop.approve(task)
        self.assertEqual(task.stage, "failed")
        self.assertIn("병합", task.error)
        self.assertIn("merge conflict", task.error)

    def test_state_persists_across_new_devloop_instance(self):
        task = self._start_ok()
        task_file = self.state_dir / f"{task.id}.json"
        self.assertTrue(task_file.is_file())
        self.assertEqual(stat.S_IMODE(self.state_dir.stat().st_mode), 0o700)
        saved = json.loads(task_file.read_text())
        self.assertEqual(saved["stage"], "implementing")
        self.assertEqual(saved["request"], "버그 고쳐줘")

        runner2, rex2 = FakeRunner(), FakeRunner()
        loop2 = DevLoop(
            runner=runner2, rex=rex2, now=lambda: 2000.0, state_dir=self.state_dir,
            checkout=self.checkout, wt_root=self.wt_root,
        )
        active = loop2.active()
        self.assertEqual([t.id for t in active], [task.id])
        self.assertEqual(active[0].stage, "implementing")

        (Path(task.worktree) / ".velody-result.json").write_text(json.dumps({
            "ok": True, "pr_url": "https://github.com/yhzion/velody-android/pull/55",
            "pr_number": 55, "summary": "버그를 고쳤어요.", "tests": "green",
        }, ensure_ascii=False))
        updated = loop2.poll(active[0])
        self.assertEqual(updated.stage, "awaiting_approval")
        self.assertEqual(updated.updated_ts, 2000.0)
        self.assertEqual(json.loads(task_file.read_text())["stage"], "awaiting_approval")
        loop3 = DevLoop(runner=FakeRunner(), rex=FakeRunner(), state_dir=self.state_dir,
                        checkout=self.checkout, wt_root=self.wt_root)
        self.assertEqual([t.stage for t in loop3.active()], ["awaiting_approval"])

    def test_linked_worktree_gitdir_exclude_is_updated_in_common_dir(self):
        task = self._start_ok()
        wt = Path(task.worktree)
        # Replace the fake .git directory with a linked-worktree .git file layout.
        import shutil
        shutil.rmtree(wt / ".git")
        common = self.tmp / "repo.git"
        gitdir = common / "worktrees" / "dev-9"
        (common / "info").mkdir(parents=True, exist_ok=True)
        gitdir.mkdir(parents=True, exist_ok=True)
        (gitdir / "commondir").write_text("../..\n")
        (wt / ".git").write_text(f"gitdir: {gitdir}\n")
        # A fresh start on a second repo path writes the exclude through the gitdir.
        task2 = DevTask(id="t2", request="x", worktree=str(self.tmp / "wt2"), stage="planned")
        wt2 = Path(task2.worktree)
        wt2.mkdir(parents=True)
        gitdir2 = common / "worktrees" / "dev-10"
        gitdir2.mkdir(parents=True)
        (gitdir2 / "commondir").write_text("../..\n")
        (wt2 / ".git").write_text(f"gitdir: {gitdir2}\n")
        self.loop._write_brief_and_exclude(task2, "T")
        exclude = (common / "info" / "exclude").read_text()
        self.assertIn(".velody-brief.md", exclude)
        self.assertIn(".velody-result.json", exclude)
        self.assertTrue((wt2 / ".velody-brief.md").is_file())


if __name__ == "__main__":
    unittest.main()
