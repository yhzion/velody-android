import contextlib
import dataclasses
import json
import stat
import sys
import tempfile
import unittest
from types import SimpleNamespace
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import coordinator
import model_choice
import dev_loop
from dev_loop import DevLoop, DevTask


def setUpModule():
    """The model the boss has chosen on this machine must not decide these tests."""
    choice = mock.patch.object(model_choice, "current", lambda: {"app": "some/model"})
    choice.start()
    unittest.addModuleCleanup(choice.stop)


class FakeRunner:
    """Matches argv prefixes (longest first) and records every call."""

    def __init__(self):
        self.calls: list[tuple[list[str], str | None]] = []
        self.routes: list[tuple[tuple[str, ...], object]] = []
        self.default = (0, "", "")

    def on(self, prefix: list[str], result):
        self.routes = [route for route in self.routes if route[0] != tuple(prefix)] + [(tuple(prefix), result)]

    def __call__(self, argv, cwd=None, timeout=None):
        self.calls.append((list(argv), cwd))
        for prefix, result in sorted(self.routes, key=lambda item: -len(item[0])):
            if tuple(argv[: len(prefix)]) == prefix:
                return result(argv) if callable(result) else result
        return self.default

    def args(self) -> list[list[str]]:
        return [argv for argv, _ in self.calls]


GRADLE = "org.gradle.caching=true\nVELODY_VERSION_NAME=0.2.4\nVELODY_VERSION_CODE=6\n"
MERGED = "a" * 40
LATER = "b" * 40
TAG_OBJECT = "c" * 40


def pr_view(task, state="OPEN", head="seen", sha=MERGED):
    return (
        0,
        json.dumps({"state": state, "headRefOid": head, "headRefName": task.branch, "baseRefName": "main", "isCrossRepository": False, "mergeCommit": {"oid": sha} if state == "MERGED" and sha else None}),
        "",
    )


def released(tag, sha=MERGED, conclusion="success"):
    return {"headBranch": tag, "headSha": sha, "status": "completed" if conclusion else "in_progress", "conclusion": conclusion}


def app_release(argv):
    tag = argv[3]
    return 0, json.dumps({"tagName": tag, "isDraft": False, "isPrerelease": False, "assets": [{"name": f"velody-{tag[1:]}.apk", "size": 1000}, {"name": "velody-update.json", "size": 200}]}), ""


def remote(tag, sha=MERGED):
    return 0, f"{TAG_OBJECT}\trefs/tags/{tag}\n{sha}\trefs/tags/{tag}^{{}}\n", ""


class Clock:
    def __init__(self):
        self.t = 1000.0
        self.sleeps: list[float] = []

    def __call__(self):
        return self.t

    def sleep(self, seconds):
        self.sleeps.append(seconds)
        self.t += seconds


def added(argv) -> Path:
    """The folder that a `git worktree add` makes."""
    return Path(argv[argv.index("--detach") + 1] if "--detach" in argv else argv[7] if argv[5] == "-b" else argv[5])


def named(fault):
    return {"fault": fault, "shown": f"probe of {fault}", "where": "backend/actions.py:12"}


def reviewed(loop, task, *reviews, head="seen"):
    """The result of an implementer is there; so is what each reviewer has found: a list of faults, or None when it has not come to its end."""
    if loop.load(task.id).stage != "reviewing":
        task = loop.poll(task)
    if task.stage == "reviewing" and reviews:
        out = Path(loop.review_tree(task)) / dev_loop.FAULTS
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(json.dumps({"head": head, "reviews": [None if faults is None else [named(fault) for fault in faults] for faults in reviews]}))
        task = loop.poll(task)
    return task


def make_loop(tmp: Path, runner: FakeRunner, rex: FakeRunner, now=lambda: 1000.0, sleep=None):
    checkout = tmp / "velody-android"
    checkout.mkdir(exist_ok=True)
    state_dir = tmp / "state"
    wt_root = tmp / "wt"
    wt_root.mkdir(exist_ok=True)

    def view(argv):
        task = next((task for task in loop.all() if str(task.pr_number) == argv[3] and task.stage == "applying"), None)
        if not task:
            return 0, '{"state": "OPEN", "headRefOid": "seen"}', ""
        merged = task.merge_requested and not task.merge_error
        return pr_view(task, "MERGED" if merged else "OPEN", task.refreshed_head or "seen")

    def push(argv):
        runner.on([*git, "ls-remote"], remote("v0.2.4"))
        return 0, "", ""

    git = ["git", "-C", str(checkout)]
    runner.on([*git, "show", f"{MERGED}:gradle.properties"], (0, GRADLE, ""))
    runner.on([*git, "rev-parse", "--verify", "--quiet"], (1, "", ""))
    runner.on([*git, "rev-parse", "--verify", "refs/tags/v0.2.4"], (0, TAG_OBJECT, ""))
    runner.on([*git, "rev-parse", "--verify", TAG_OBJECT + "^{commit}"], (0, MERGED, ""))
    runner.on([*git, "push"], push)
    runner.on(["gh", "pr", "view"], view)
    runner.on(["gh", "release", "view"], app_release)
    rex.on(["rex", "ls"], (0, '{"sessions": []}', ""))
    loop = DevLoop(
        merge_main=lambda checkout, branch: None,  # main is in every branch already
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
            wt = added(argv)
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
                "gh",
                "issue",
                "create",
                "-R",
                "yhzion/velody-android",
                "--title",
                "Add alarm feature",
                "--body",
                issue_call[issue_call.index("--body") + 1],
                "--label",
                "enhancement",
            ],
        )
        self.assertIn("알람 기능 넣어줘", issue_call[issue_call.index("--body") + 1])
        self.assertIn(["git", "-C", str(self.checkout), "fetch", "origin", "main"], args)
        self.assertIn(
            ["git", "-C", str(self.checkout), "worktree", "add", "-b", "velody-dev/42-add-alarm-feature", str(wt), "origin/main"],
            args,
        )

        rex_call = self.rex.args()[0]
        self.assertEqual(
            rex_call,
            [
                "rex",
                "session",
                "new",
                "벨로디 개발 #42",
                "--json",
                "--keep-open",
                "--cwd",
                str(wt),
                "--",
                "omp",
                "-p",
                "--no-title",
                "--auto-approve",
                "--model",
                "opencodex/some/model",
                "--thinking",
                "high",
                "@.velody-brief.md",
            ],
        )

        brief = (wt / ".velody-brief.md").read_text()
        for needle in [
            "issue #42",
            "test-first",
            "./gradlew :app:testDebugUnitTest :app:assembleDebug --console=plain",
            "python3 backend/tests/run.py",
            "tools/native/run.sh velody-work model-scout find",
            "tools/native/run.sh velody-work model-scout bring",
            "VELODY_VERSION_NAME",
            "VELODY_VERSION_CODE",
            "CHANGELOG",
            "gh pr create --fill --base main",
            ".velody-result.json",
            "No merging",
            "No tagging",
            "AGENTS.md",
            "guards/README.md",
            "backend/pr_refresh.py",
            "provisional",
            "No deployment",
            "phone is not for tests",
        ]:
            self.assertIn(needle, brief)

        exclude = (wt / ".git" / "info" / "exclude").read_text()
        self.assertIn(".velody-brief.md", exclude)
        self.assertIn(".velody-result.json", exclude)
        self.assertEqual(len([l for l in exclude.splitlines() if l == ".velody-brief.md"]), 1)

        # No PR file yet; rex reports the block is still working -> stays implementing.
        self.rex.on(["rex", "ls"], (0, json.dumps({"sessions": [{"session_id": "session:abc", "label": "벨로디 개발 #42"}]}), ""))
        self.rex.on(["rex", "block", "ls"], (0, json.dumps({"blocks": [{"block_id": "block:1"}]}), ""))
        self.rex.on(["rex", "block", "call"], (0, json.dumps({"child": {"name": "omp"}}), ""))
        self.assertEqual(self.loop.poll(task).stage, "implementing")

    def test_new_worktree_can_use_the_published_native_module(self):
        module = Path("backend/.native/0123456789abcdef/velody_native.abi3.so")
        source = self.checkout / module
        source.parent.mkdir(parents=True)
        source.write_bytes(b"published module")
        task = self.loop.start("Add a sample")
        self.assertEqual((Path(task.worktree) / module).read_bytes(), source.read_bytes())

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
        task = reviewed(self.loop, task, [], [])
        self.assertEqual(task.stage, "awaiting_approval")
        return task

    def test_result_file_moves_to_awaiting_approval(self):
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

    def test_approve_merges_reads_version_tags_and_release_status(self):
        task = self._ready_task()
        merge_call = ["gh", "pr", "merge", "77", "--squash", "-R", "yhzion/velody-android", "--match-head-commit", "seen"]
        self.runner.on(
            ["gh", "pr", "checks"],
            (
                0,
                json.dumps(
                    [
                        {"name": "Backend unit tests", "bucket": "pass", "workflow": "CI"},
                        {"name": "Android unit tests and debug build", "bucket": "pass", "workflow": "CI"},
                    ]
                ),
                "",
            ),
        )
        self.runner.on(merge_call, (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "rev-parse", "origin/main"], (0, "deadbeef1234\n", ""))

        task = self.loop.approve(task)
        self.assertEqual(task.stage, "merged")
        self.assertEqual(task.version, "0.2.4")
        self.assertEqual(task.error, "")

        args = self.runner.args()
        self.assertIn(merge_call, args)
        git = ["git", "-C", str(self.checkout)]
        self.assertIn([*git, "merge-base", "--is-ancestor", MERGED, "origin/main"], args)
        self.assertIn([*git, "show", f"{MERGED}:gradle.properties"], args)
        self.assertIn([*git, "tag", "-a", "v0.2.4", MERGED, "-m", "Velody v0.2.4"], args)
        self.assertIn([*git, "push", "origin", f"{TAG_OBJECT}:refs/tags/v0.2.4"], args)
        self.assertEqual((task.merged_sha, task.tag, task.rollout), (MERGED, "v0.2.4", "waiting"))

        self.assertIn("0.2.4", self.loop.speech(task))
        # The server part of what he has agreed to is applied by somebody who outlives the gateway, and does not wait for the app to be built.
        (roll,) = [argv for argv in self.runner.args() if argv[0] == "systemd-run"]
        self.assertEqual(roll[-3:], [str(self.checkout / "deploy/roll.py"), "--to", MERGED])

        self.runner.on(
            ["gh", "run", "list"],
            (
                0,
                json.dumps(
                    [
                        {"headBranch": "main", "status": "completed", "conclusion": "success"},
                        released("v0.2.4"),
                    ]
                ),
                "",
            ),
        )
        task = self.loop.release_status(task)
        self.assertEqual(task.stage, "released")
        self.assertEqual((task.app_sha, task.rollout, task.trial), (MERGED, "waiting", "none"))
        self.assertIn("업데이트할까요", self.loop.speech(task))
        self.assertEqual(self.loop.active(), [])
        self.assertEqual(len([argv for argv in self.runner.args() if argv[0] == "systemd-run"]), 1, "it is rolled once")

    def test_release_keeps_implementation_evidence_and_still_closes_issue(self):
        task = self._ready_task()
        self.runner.on(["gh", "pr", "checks"], (0, json.dumps([{"name": "test", "bucket": "pass", "workflow": "CI"}]), ""))
        task = self.loop.approve(task)
        self.assertEqual(task.stage, "merged")
        self.runner.on(
            ["gh", "run", "list"],
            (
                0,
                json.dumps(
                    [
                        released("v0.2.4"),
                    ]
                ),
                "",
            ),
        )

        task = self.loop.release_status(task)

        self.assertEqual(task.stage, "released")
        args = self.runner.args()
        self.assertEqual(task.cleanup, "held")
        self.assertTrue((Path(task.worktree) / ".velody-result.json").is_file())
        self.assertFalse(any(a[3:5] == ["worktree", "remove"] and task.worktree in a or a[3:4] == ["branch"] for a in args))
        self.assertIn(["gh", "issue", "close", str(task.issue_number), "-R", "yhzion/velody-android"], args)

    def test_release_status_waits_while_run_in_progress(self):
        task = self._ready_task()
        self.runner.on(["gh", "pr", "checks"], (0, json.dumps([{"name": "test", "bucket": "pass", "workflow": "CI"}]), ""))
        task = self.loop.approve(task)
        self.runner.on(
            ["gh", "run", "list"],
            (
                0,
                json.dumps(
                    [
                        {"headBranch": "v0.2.4", "status": "in_progress", "conclusion": ""},
                    ]
                ),
                "",
            ),
        )
        self.assertEqual(self.loop.release_status(task).stage, "merged")

    def test_a_change_whose_own_build_failed_is_released_with_the_next_that_holds_it(self):
        def run(branch, conclusion):
            return released(branch, MERGED if branch == "v0.2.4" else LATER, conclusion)

        for name, runs, stage, version in (
            ("only an older one is there", [run("v0.2.4", "failure"), run("v0.2.3", "success")], "merged", "0.2.4"),
            ("the next is still being built", [run("v0.2.5", ""), run("v0.2.4", "failure")], "merged", "0.2.4"),
            ("the next but one was built", [run("v0.2.10", "success"), run("v0.2.5", "failure"), run("v0.2.4", "failure")], "released", "0.2.10"),
            ("its own was built, and a later one", [run("v0.2.5", "success"), run("v0.2.4", "success")], "released", "0.2.4"),
            ("a run of something else", [run("main", "success"), run(None, "success")], "merged", "0.2.4"),
        ):
            with self.subTest(name):
                task = self._ready_task()
                task.stage, task.version, task.merged_sha, task.tag = "merged", "0.2.4", MERGED, "v0.2.4"
                self.runner.on(["git", "-C", str(self.checkout), "ls-remote"], lambda argv: remote(argv[-2].split("/")[-1], MERGED if argv[-2].endswith("v0.2.4") else LATER))
                self.loop._save(task)
                self.runner.on(["gh", "run", "list"], (0, json.dumps(runs), ""))
                task = dev_loop.DevLoop.load(self.loop, self.loop.release_status(task).id)
                self.assertEqual((task.stage, task.version), (stage, version))

    def test_approve_waits_for_pending_checks_then_merges(self):
        task = self._ready_task()
        pending = [
            {"name": "Backend unit tests", "bucket": "pending", "workflow": "CI"},
            {"name": "Android unit tests and debug build", "bucket": "pass", "workflow": "CI"},
            {"name": "CodeRabbit", "bucket": "pending", "workflow": ""},
        ]
        passed = [
            {"name": "Backend unit tests", "bucket": "pass", "workflow": "CI"},
            {"name": "Android unit tests and debug build", "bucket": "pass", "workflow": "CI"},
            {"name": "CodeRabbit", "bucket": "fail", "workflow": ""},
        ]
        responses = [(8, json.dumps(pending), ""), (0, json.dumps(passed), "")]
        calls = []

        def checks(argv, cwd=None, timeout=None):
            calls.append(len(calls))
            return responses[min(len(calls) - 1, len(responses) - 1)]

        # Route every gh pr checks invocation through a sequential responder.
        loop = DevLoop(
            runner=lambda argv, cwd=None, timeout=None: checks(argv) if argv[:3] == ["gh", "pr", "checks"] else self.runner(argv, cwd, timeout),
            rex=self.rex,
            now=self.clock,
            sleep=self.clock.sleep,
            state_dir=self.state_dir,
            checkout=self.checkout,
            wt_root=self.wt_root,
            merge_main=lambda checkout, branch: None,
        )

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

    def checks_are(self, *spans):
        """What GitHub says of the checks as time goes by: pairs of an hour until which it says it, and the bucket (None: it says nothing of them)."""
        def said(argv):
            hours = (self.clock() - 1000.0) / 3600
            bucket = next((bucket for until, bucket in spans if hours < until), spans[-1][1])
            return (1, "", "no checks reported") if bucket is None else (0, json.dumps([{"name": "test", "bucket": bucket, "workflow": "CI"}]), "")

        self.runner.on(["gh", "pr", "checks"], said)
        self.runner.on(["gh", "pr", "merge"], (0, "", ""))
        self.runner.on(["git", "-C", str(self.checkout), "show"], (0, GRADLE, ""))
        self.runner.on(["git", "-C", str(self.checkout), "rev-parse"], (0, "deadbeef\n", ""))

    def merges(self):
        return [a for a in self.runner.args() if a[:3] == ["gh", "pr", "merge"]]

    def test_checks_that_stand_behind_others_are_waited_for(self):
        """2026-12-27, 13:33: he had pressed apply, one runner had others before it, and after ten minutes that was told as a failure."""
        self.checks_are((5, "pending"), (99, "pass"))
        self.assertEqual((self.loop.approve(self._ready_task()).stage, len(self.merges())), ("merged", 1))
        self.assertAlmostEqual((self.clock() - 1000.0) / 3600, 5, places=1)

    def test_checks_that_fail_late_take_it_back_to_its_implementer_and_nothing_is_merged(self):
        for bucket in ("fail", "cancel"):
            with self.subTest(bucket):
                self.clock.t = 1000.0
                self.checks_are((3, "pending"), (99, bucket))
                task = self.loop.approve(self._ready_task())
                self.assertEqual((task.stage, self.merges()), ("implementing", []))
                self.assertIn("CI 검사가 실패했어요: test", (Path(task.worktree) / ".velody-followup.md").read_text())

    def test_a_moment_without_an_answer_does_not_end_a_long_wait(self):
        self.checks_are((1, "pending"), (1.1, None), (2, "pending"), (2.1, None), (99, "pass"))
        self.assertEqual((self.loop.approve(self._ready_task()).stage, len(self.merges())), ("merged", 1))

    def test_a_wait_ends_when_somebody_else_has_settled_the_pull_request(self):
        for state, stage in (("CLOSED", "failed"), ("MERGED", "merged")):
            with self.subTest(state):
                self.clock.t = 1000.0
                self.checks_are((99, "pending"))
                self.runner.on(["gh", "pr", "merge"], (1, "", "not open"))
                task = self._ready_task()
                self.runner.on(["gh", "pr", "view"], lambda argv: pr_view(task, state if self.clock() > 1100 else "OPEN"))
                task = self.loop.approve(task)
                self.assertEqual((task.stage, "닫" in task.error), (stage, state == "CLOSED"))
                self.assertLess(self.clock() - 1000.0, 200)

    def test_he_is_told_the_truth_when_something_new_was_pushed_meanwhile(self):
        self.checks_are((99, "pending"))
        task = self._ready_task()
        self.runner.on(["gh", "pr", "view"], lambda argv: pr_view(task, head="seen" if self.clock() < 1100 else "newer"))
        task = self.loop.approve(task)
        self.assertEqual((task.stage, self.merges()), ("failed", []))
        self.assertIn("새로 올라온", task.error)

    def test_he_is_told_when_github_says_nothing_of_the_checks_for_ten_minutes(self):
        for until in (0, 1):
            with self.subTest(until):
                self.clock.t = 1000.0
                self.checks_are((until, "pending"), (99, None))
                task = self.loop.approve(self._ready_task())
                self.assertEqual((task.stage, self.merges()), ("failed", []))
                self.assertIn("10분", task.error)
                self.assertAlmostEqual(self.clock() - 1000.0, until * 3600 + 600, delta=20)

    def test_approve_ignores_non_github_actions_bot_checks(self):
        task = self._ready_task()
        self.runner.on(
            ["gh", "pr", "checks"],
            (
                1,
                json.dumps(
                    [
                        {"name": "CodeRabbit", "bucket": "pending", "workflow": ""},
                        {"name": "Backend unit tests", "bucket": "pass", "workflow": "CI"},
                        {"name": "Android unit tests and debug build", "bucket": "pass", "workflow": "CI"},
                    ]
                ),
                "",
            ),
        )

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
        self.assertEqual(task.stage, "closed")
        self.assertIn("알람 소리가 너무 커요", task.error)
        close_call = next(a for a in self.runner.args() if a[:4] == ["gh", "pr", "close", "77"])
        self.assertIn("--comment", close_call)
        comment = close_call[close_call.index("--comment") + 1]
        self.assertIn("알람 소리가 너무 커요", comment)


class FailureAndPersistenceTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.runner = FakeRunner()
        self.rex = FakeRunner()
        self.loop, self.checkout, self.state_dir, self.wt_root = make_loop(self.tmp, self.runner, self.rex, sleep=lambda seconds: None)

    def _start_ok(self) -> DevTask:
        self.runner.on(["gh", "issue", "create"], (0, "https://github.com/yhzion/velody-android/issues/9\n", ""))
        self.runner.on(["git", "-C", str(self.checkout), "fetch"], (0, "", ""))

        def worktree_add(argv):
            (added(argv) / ".git" / "info").mkdir(parents=True, exist_ok=True)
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
        self.assertIn("실패", self.loop.speech(task))

    def test_dead_implementer_without_result_marks_failed(self):
        task = self._start_ok()
        self.rex.on(["rex", "ls"], (0, json.dumps({"sessions": [
            {"session_id": "session:xyz", "label": "벨로디 개발 #9"}]}), ""))
        self.rex.on(["rex", "block", "ls"], (0, json.dumps({"blocks": [{"block_id": "block:7"}]}), ""))
        self.rex.on(["rex", "block", "call"], (0, json.dumps({"last_exit": {"exit_code": 0}}), ""))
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
        task = reviewed(self.loop, task, [], [])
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
        runner2.on(["gh", "pr", "view"], (0, '{"state": "OPEN", "headRefOid": "seen"}', ""))
        runner2.on(["git", "-C", str(self.checkout), "worktree", "add"], lambda argv: ((added(argv) / ".git" / "info").mkdir(parents=True), (0, "", ""))[1])
        rex2.on(["rex", "ls"], (0, '{"sessions": []}', ""))
        loop2 = DevLoop(
            runner=runner2, rex=rex2, now=lambda: 2000.0, state_dir=self.state_dir,
            checkout=self.checkout, wt_root=self.wt_root, merge_main=lambda checkout, branch: None,
        )
        active = loop2.active()
        self.assertEqual([t.id for t in active], [task.id])
        self.assertEqual(active[0].stage, "implementing")

        (Path(task.worktree) / ".velody-result.json").write_text(json.dumps({
            "ok": True, "pr_url": "https://github.com/yhzion/velody-android/pull/55",
            "pr_number": 55, "summary": "버그를 고쳤어요.", "tests": "green",
        }, ensure_ascii=False))
        updated = reviewed(loop2, active[0], [], [])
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


class CoordinatedTaskTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.runner, self.rex = FakeRunner(), FakeRunner()
        self.clock = Clock()
        self.loop, self.checkout, self.state_dir, self.wt_root = make_loop(self.tmp, self.runner, self.rex, now=self.clock, sleep=self.clock.sleep)
        self.numbers = iter(range(9, 99))
        self.runner.on(["gh", "issue", "create"], lambda argv: (0, f"https://github.com/yhzion/velody-android/issues/{next(self.numbers)}\n", ""))

        def worktree_add(argv):
            (added(argv) / ".git" / "info").mkdir(parents=True, exist_ok=True)
            return (0, "", "")

        self.runner.on(["git", "-C", str(self.checkout), "worktree", "add"], worktree_add)

    def launches(self):
        return [argv for argv in self.rex.args() if argv[:3] == ["rex", "session", "new"] and "omp" in argv]

    def reviews(self):
        return [argv for argv in self.rex.args() if argv[:3] == ["rex", "session", "new"] and "omp" not in argv]

    def finish(self, task, **more):
        (Path(task.worktree) / ".velody-result.json").write_text(json.dumps({"ok": True, "pr_number": 70 + task.issue_number, "summary": "했어요.", **more}))
        return reviewed(self.loop, task, [], [])

    def tab(self, task, process):
        self.rex.on(["rex", "ls"], (0, json.dumps({"sessions": [{"session_id": "session:t", "label": f"벨로디 개발 #{task.issue_number}"}]}), ""))
        self.rex.on(["rex", "block", "ls"], (0, json.dumps({"blocks": [{"block_id": "block:1"}]}), ""))
        self.process = process
        self.rex.on(["rex", "block", "call"], lambda argv: (0, json.dumps(self.process), ""))

    def killed(self):
        return [argv for argv in self.rex.args() if argv[:3] == ["rex", "session", "kill"]]

    def test_words_added_while_it_is_built_go_on_in_the_same_conversation(self):
        task = self.loop.start("보관함 만들어 줘", title="Add archive")
        self.tab(task, {"child": {"name": "omp"}})
        self.loop.follow_up(task.id, "아이콘은 왼쪽에")
        self.assertEqual(len(self.launches()), 1, "nothing is started beside the running implementer")
        self.assertEqual(self.finish(task).stage, "implementing", "it waits until the turn has ended")
        self.assertEqual(len(self.launches()), 1)

        self.tab(task, {"last_exit": {"exit_code": 0}})
        task = self.loop.poll(task)
        self.assertEqual((task.stage, task.waiting, task.round), ("implementing", [], 1))
        again = self.launches()[1]
        self.assertIn("--continue", again)
        self.assertEqual((again[3], again[-1]), ("벨로디 개발 #9", "@.velody-followup.md"))
        self.assertIn("아이콘은 왼쪽에", (Path(task.worktree) / ".velody-followup.md").read_text())
        self.assertFalse((Path(task.worktree) / ".velody-result.json").exists(), "the old result must not end the new turn")
        self.assertEqual(self.finish(task).stage, "awaiting_approval")
        self.assertEqual(len([a for a in self.runner.args() if a[:3] == ["gh", "issue", "create"]]), 1)

    def test_no_second_implementer_starts_while_rex_does_not_say_whether_the_first_has_ended(self):
        for command in (["rex", "ls"], ["rex", "block", "ls"], ["rex", "block", "call"]):
            with self.subTest(command):
                task = self.loop.start("보관함 만들어 줘", title="Add archive")
                task = self.finish(task)
                self.tab(task, {"child": {"name": "omp"}})
                self.rex.on(command, (3, "", "no answer"))
                before = len(self.launches())
                self.loop.follow_up(task.id, "날짜별로 보여 줘")
                task = self.loop.poll(task)
                self.assertEqual((task.stage, task.waiting, len(self.launches())), ("implementing", ["날짜별로 보여 줘"], before))
                self.assertIsNone(self.loop.repair(self.finish(task), "main과 충돌해요"))
                self.tab(task, {"last_exit": {"exit_code": 0}})
                self.assertEqual((self.loop.poll(task).waiting, len(self.launches())), ([], before + 1), "it goes on as soon as Rex answers")

    def test_words_kept_while_rex_was_away_are_handed_over_though_the_tab_and_its_result_are_gone(self):
        task = self.finish(self.loop.start("보관함 만들어 줘", title="Add archive"))
        (Path(task.worktree) / ".velody-result.json").unlink()
        self.rex.on(["rex", "ls"], (3, "", "no answer"))
        self.loop.follow_up(task.id, "날짜별로 보여 줘")
        self.rex.on(["rex", "ls"], (0, '{"sessions": []}', ""))
        self.assertEqual((self.loop.poll(task).waiting, len(self.launches())), ([], 2))

    def test_an_implementer_whose_tab_is_gone_is_not_waited_for(self):
        task = self.loop.start("보관함 만들어 줘", title="Add archive")
        self.rex.on(["rex", "ls"], (3, "", "no answer"))
        self.assertEqual(self.loop.poll(task).stage, "implementing")
        self.rex.on(["rex", "ls"], (0, '{"sessions": []}', ""))
        self.assertEqual(self.loop.poll(task).stage, "failed")

    def test_words_added_to_a_change_that_waits_take_it_back_to_the_implementer(self):
        task = self.finish(self.loop.start("보관함 만들어 줘", title="Add archive"))
        task = self.loop.follow_up(task.id, "날짜별로 보여 줘")
        self.assertEqual(task.stage, "implementing")
        self.assertIn("update it, do not open another", (Path(task.worktree) / ".velody-followup.md").read_text())

    def test_a_change_of_the_same_part_waits_for_the_first(self):
        first = self.loop.start("보관함 만들어 줘", title="Add archive")
        second = self.loop.start("보관함 배지도", title="Badge", after=first.id)
        self.assertEqual((second.stage, len(self.launches())), ("queued", 1))
        self.assertEqual(self.loop.poll(second).stage, "queued")
        self.finish(first)
        self.assertEqual(self.loop.poll(second).stage, "queued", "its pull request is still unapplied")
        self.loop.reject(self.loop.load(first.id), "됐어")
        self.assertEqual(self.loop.poll(second).stage, "implementing")

    def test_only_tabs_whose_program_has_ended_and_whose_result_is_on_record_are_closed(self):
        task = self.loop.start("보관함 만들어 줘", title="Add archive")
        self.tab(task, {"last_exit": {"exit_code": 0}})
        self.assertEqual((self.loop.tidy(), self.killed()), (0, []), "its result is not on record yet")
        task = self.finish(task)
        self.tab(task, {"child": {"name": "omp"}})
        self.assertEqual((self.loop.tidy(), self.killed()), (0, []), "something still runs in it")
        self.tab(task, {})
        self.assertEqual((self.loop.tidy(), self.killed()), (0, []), "what cannot be told is left alone")
        self.tab(task, {"last_exit": {"exit_code": 0}, "foreground": {"name": "omp"}})
        self.assertEqual((self.loop.tidy(), self.killed()), (0, []), "something was started in it again")
        self.rex.on(["rex", "block", "ls"], (0, '{"blocks": []}', ""))
        self.assertEqual((self.loop.tidy(), self.killed()), (0, []), "nothing is known of a tab without a block")
        self.tab(task, {"last_exit": {"exit_code": 0}})
        self.assertEqual(self.loop.tidy(), 1)
        self.assertEqual(self.killed(), [["rex", "session", "kill", "session:t"]])

    def test_a_tab_the_boss_opened_is_never_closed(self):
        self.finish(self.loop.start("보관함 만들어 줘", title="Add archive"))
        self.rex.on(["rex", "ls"], (0, json.dumps({"sessions": [{"session_id": "session:mine", "label": "상시"}]}), ""))
        self.assertEqual((self.loop.tidy(), self.killed()), (0, []))

    def test_a_change_that_gave_up_with_an_open_pull_request_stays_to_be_decided(self):
        task = self.finish(self.loop.start("보관함 만들어 줘", title="Add archive"))
        self.loop._fail(task, "PR을 병합하지 못했어요")
        self.assertEqual([t.id for t in self.loop.undecided({79: {}})], [task.id])
        self.assertEqual(self.loop.undecided({}), [])
        self.runner.on(["gh", "pr", "view"], (0, '{"state": "MERGED"}', ""))
        self.loop.reconcile(None)
        self.assertEqual(self.loop.load(task.id).stage, "failed", "GitHub could not be asked: nothing is concluded")
        self.loop.reconcile({})
        self.assertEqual(self.loop.load(task.id).stage, "closed")

    def test_a_conflicting_change_is_repaired_once_for_each_state_of_main(self):
        task = self.finish(self.loop.start("보관함 만들어 줘", title="Add archive"))
        self.runner.on(["git", "-C", str(self.checkout), "rev-parse", "origin/main"], (0, "abc\n", ""))
        self.runner.on(["gh", "pr", "checks"], (0, '[{"name": "test", "bucket": "pass", "workflow": "CI"}]', ""))
        self.runner.on(["gh", "pr", "merge"], (1, "", "not mergeable: merge conflict"))
        task = self.loop.approve(task)
        self.assertEqual((task.stage, task.repaired_on), ("implementing", "abc"))
        self.assertIn("merge conflict", (Path(task.worktree) / ".velody-followup.md").read_text())
        task = self.loop.approve(self.finish(task))
        self.assertEqual(task.stage, "failed", "the same main was tried already")
        self.assertIn("병합", task.error)

    def merging(self, *results, checks='[{"name": "test", "bucket": "pass", "workflow": "CI"}]'):
        """GitHub merges with these results, one after the other."""
        results = iter(results)
        self.runner.on(["gh", "pr", "merge"], lambda argv: next(results))
        self.runner.on(["gh", "pr", "checks"], (0, checks, ""))
        self.runner.on(["git", "-C", str(self.checkout), "rev-parse", "origin/main"], (0, "abc\n", ""))

    def merged(self):
        return [argv for argv in self.runner.args() if argv[:3] == ["gh", "pr", "merge"]]

    def ready(self, words="보관함 만들어 줘"):
        return self.finish(self.loop.start(words, title="Add archive"))

    def test_a_change_he_agreed_to_is_applied_though_another_was_applied_first(self):
        task = self.ready()
        self.merging((1, "", "merge conflict"), (0, "", ""))
        late = iter(["seen", "seen"])  # GitHub shows the old commit for a moment after main has been brought in
        self.loop.merge_main = lambda checkout, branch: "new" if self.merged() else None
        self.runner.on(["gh", "pr", "view"], lambda argv: pr_view(task, "MERGED" if len(self.merged()) == 2 else "OPEN", next(late, "new") if self.loop.load(task.id).refreshed_head else "seen"))
        self.assertEqual(self.loop.approve(task).stage, "merged")
        self.assertEqual([argv[-1] for argv in self.merged()], ["seen", "new"], "only a commit whose checks were seen")
        self.assertEqual(self.clock.sleeps.count(self.loop.ci_poll_interval), 2, "the checks of the commit before did not count for the new one")

    def after_final_refresh(self, final_head):
        task = self.ready()
        self.merging((0, "", ""))
        views = iter(["seen"] * 4 + ["fresh"])  # the first poll after the second refresh still sees the old head
        self.runner.on(["gh", "pr", "view"], lambda argv: pr_view(task, "MERGED" if self.merged() else "OPEN", next(views, final_head)))
        with mock.patch.object(dev_loop.pr_refresh, "refresh", side_effect=[None, "fresh", None]) as refresh:
            self.loop.merge_main = refresh
            return self.loop.approve(task)

    def test_final_refresh_waits_for_github_and_checks_the_new_head(self):
        task = self.after_final_refresh("fresh")
        self.assertEqual((task.stage, task.approval_head, task.refreshed_head), ("merged", "seen", "fresh"))
        self.assertTrue(self.clock.sleeps)
        self.assertEqual(sum(a[:3] == ["gh", "pr", "checks"] for a in self.runner.args()), 2)
        self.assertEqual([a[-2:] for a in self.merged()], [["--match-head-commit", "fresh"]])

    def test_final_refresh_still_rejects_a_replacement_after_the_new_checks(self):
        task = self.after_final_refresh("unexpected")
        self.assertEqual((task.stage, self.merged()), ("failed", []))

    def test_a_commit_without_any_check_yet_is_never_merged(self):
        task = self.ready()
        self.merging((0, "", ""), checks="[]")
        self.assertEqual((self.loop.approve(task).stage, self.merged()), ("failed", []))

    def test_a_merge_that_went_through_though_gh_failed_is_no_failure(self):
        task = self.finish(self.loop.start("보관함 만들어 줘", title="Add archive"))
        self.runner.on(["gh", "pr", "checks"], (0, '[{"name": "test", "bucket": "pass", "workflow": "CI"}]', ""))
        self.runner.on(["git", "-C", str(self.checkout), "show"], (0, GRADLE, ""))
        self.runner.on(["git", "-C", str(self.checkout), "rev-parse"], (0, "abc\n", ""))

        def merge(argv):
            self.runner.on(["gh", "pr", "view"], pr_view(task, "MERGED"))
            return (1, "", "connection reset")

        self.runner.on(["gh", "pr", "merge"], merge)
        self.assertEqual((self.loop.approve(task).stage, len(self.launches())), ("merged", 1))

    def lost_merge_reply(self):
        task = self.ready()
        self.merging()

        def merge(argv):
            self.assertTrue(self.loop.load(task.id).merge_requested)
            self.runner.on(["gh", "pr", "view"], (1, "", "offline"))
            return 1, "", "connection reset"

        self.runner.on(["gh", "pr", "merge"], merge)
        return self.loop.approve(task)

    def test_lost_merge_reply_waits_for_confirmation_without_merging_twice(self):
        task = self.lost_merge_reply()
        self.assertEqual((task.stage, task.merged_sha, task.tag), ("applying", "", ""))
        self.assertEqual(self.loop.approve(task).stage, "applying")
        self.runner.on(["gh", "pr", "view"], pr_view(task, "MERGED"))
        task = self.loop.approve(task)
        self.assertEqual((task.stage, task.merged_sha, task.tag, len(self.merged())), ("merged", MERGED, "v0.2.4", 1))

    def test_a_request_without_an_answer_is_never_made_again_by_itself(self):
        for name, answer in (("reply lost", (1, "", "connection reset")), ("timed out", (124, "", "timeout after 180s")), ("accepted", (0, "", "")), ("stopped", None)):
            with self.subTest(name):
                self.setUp()
                task = self.ready()
                self.merging()

                def merge(argv, answer=answer, task=task):
                    self.assertTrue(self.loop.load(task.id).merge_requested, "on record before it is made")
                    self.runner.on(["gh", "pr", "view"], pr_view(task))  # GitHub shows it open still
                    if answer is None:
                        raise SystemExit
                    return answer

                self.runner.on(["gh", "pr", "merge"], merge)
                with contextlib.suppress(SystemExit):
                    self.loop.approve(task)
                for _ in range(4):
                    self.clock.sleep(15)
                    self.assertEqual(self.loop.approve(self.loop.load(task.id)).stage, "applying")
                self.assertEqual((len(self.merged()), len(self.launches())), (1, 1))
                self.runner.on(["gh", "pr", "view"], pr_view(task, "MERGED"))
                self.assertEqual((self.loop.approve(self.loop.load(task.id)).stage, len(self.merged())), ("merged", 1))

    def unsure(self):
        """Nobody has heard what came of the merge, and the time to wait for it is over."""
        task = self.lost_merge_reply()
        self.runner.on(["gh", "pr", "view"], pr_view(task))
        self.clock.sleep(dev_loop.UNSURE_S)
        task = self.loop.approve(task)
        self.assertEqual((task.stage, task.unsure, len(self.merged())), ("failed", True, 1))
        self.assertIn("다시 시도할지 취소할지", task.error)
        return task

    def test_nothing_is_built_on_a_change_that_may_have_been_merged(self):
        task = self.unsure()
        self.assertEqual((self.loop.follow_up(task.id, "배지도 달아 줘"), self.loop.reopen(task.id), self.loop.repair(task, "conflict")), (None, None, None))
        self.assertEqual(self.loop.reject(task, "보스가 반려").stage, "failed")
        self.runner.on(["gh", "pr", "view"], pr_view(task, "MERGED", sha=None))
        self.loop.reconcile({})
        self.assertEqual([(t.id, t.stage) for t in self.loop.open_tasks({})], [(task.id, "failed")], "he can decide it as long as it is unsure, whatever list GitHub gives")
        self.assertFalse(any(argv[:3] == ["gh", "pr", "close"] for argv in self.runner.args()))

    def test_he_can_have_an_unsure_merge_tried_again(self):
        task = self.unsure()
        self.merging((0, "", ""))
        self.runner.on(["gh", "pr", "view"], lambda argv: pr_view(task, "MERGED" if len(self.merged()) == 2 else "OPEN"))
        again = self.loop.retry(task)
        self.assertEqual((again.stage, again.error, self.loop.retry(task)), ("applying", "", None))
        self.assertEqual((self.loop.approve(again).stage, [argv[-1] for argv in self.merged()]), ("merged", ["seen", "seen"]))

    def test_an_unsure_merge_that_shows_at_last_is_published(self):
        ways = {"by itself": lambda task: self.loop.reconcile({}), "tried again": lambda task: self.loop.retry(task), "cancelled": lambda task: self.loop.cancel(task)}
        for name, way in ways.items():
            with self.subTest(name):
                self.setUp()
                task = self.unsure()
                self.runner.on(["gh", "pr", "view"], pr_view(task, "MERGED"))
                way(task)
                self.assertIn(task.id, [t.id for t in self.loop.active()], "the watcher has it again")
                self.assertEqual((self.loop.approve(self.loop.load(task.id)).stage, len(self.merged())), ("merged", 1))
                self.assertFalse(any(argv[:3] == ["gh", "pr", "close"] for argv in self.runner.args()))

    def test_a_stop_as_soon_as_an_unsure_merge_is_seen_does_not_lose_it(self):
        task = self.unsure()
        self.runner.on(["gh", "pr", "view"], pr_view(task, "MERGED"))
        with mock.patch.object(self.loop, "_learn", side_effect=SystemExit), contextlib.suppress(SystemExit):
            self.loop.reconcile({})
        self.assertIn(task.id, [t.id for t in self.loop.active()], "the watcher has it again")
        self.assertEqual((self.loop.approve(self.loop.load(task.id)).stage, len(self.merged())), ("merged", 1))

    def test_what_comes_after_an_unsure_change_waits_until_it_is_settled(self):
        task = self.unsure()
        after = self.loop.start("그다음 일", title="Next", after=task.id)
        self.assertEqual((after.stage, self.loop.poll(after).stage), ("queued", "queued"))
        self.runner.on(["gh", "pr", "view"], pr_view(task, "CLOSED"))
        self.assertEqual(self.loop.cancel(task).stage, "closed")
        self.assertEqual(self.loop.poll(after).stage, "implementing")

    def test_a_merge_of_something_else_is_no_cancellation(self):
        task = self.unsure()
        self.runner.on(["gh", "pr", "view"], pr_view(task, "MERGED", "replacement"))
        now = self.loop.cancel(task)
        self.assertEqual((now.stage, now.unsure, now.merged_sha), ("closed", False, ""))
        self.assertIn("다른 내용", now.error)

    def test_an_older_question_does_not_settle_a_later_unsure_change(self):
        task = self.unsure()
        self.loop._save(dataclasses.replace(task, round=1))
        calls = len(self.runner.calls)
        self.assertEqual((self.loop.retry(task), self.loop.cancel(task), len(self.runner.calls)), (None, None, calls))

    def test_an_older_question_does_not_settle_what_was_tried_again_since(self):
        shown = self.unsure()
        self.merging((1, "", "connection reset"))
        self.assertEqual(self.loop.approve(self.loop.retry(shown)).stage, "applying")
        self.clock.sleep(dev_loop.UNSURE_S)
        again = self.loop.approve(self.loop.load(shown.id))
        self.assertEqual((again.stage, again.unsure, len(self.merged())), ("failed", True, 2))
        calls = len(self.runner.calls)
        self.assertEqual((self.loop.retry(shown), self.loop.cancel(shown), len(self.runner.calls)), (None, None, calls))
        self.assertIsNotNone(self.loop.cancel(again), "the question about this attempt does")

    def test_a_merge_that_lands_while_it_is_cancelled_is_published(self):
        task = self.unsure()
        self.runner.on(["gh", "pr", "close"], lambda argv: (self.runner.on(["gh", "pr", "view"], pr_view(task, "MERGED")), (1, "", "already merged"))[1])
        self.assertEqual((self.loop.cancel(task).stage, self.loop.approve(self.loop.load(task.id)).stage), ("applying", "merged"))

    def test_a_cancelled_merge_is_over_only_when_github_shows_it_closed(self):
        task = self.unsure()
        self.assertEqual((self.loop.cancel(task).stage, self.loop.load(task.id).unsure), ("failed", True), "it still shows it open")
        self.runner.on(["gh", "pr", "view"], (1, "", "offline"))
        for way in (self.loop.cancel, self.loop.retry):
            self.assertEqual((way(task).stage, self.loop.load(task.id).unsure), ("failed", True))
        self.assertEqual(len([argv for argv in self.runner.args() if argv[:3] == ["gh", "pr", "close"]]), 1)
        self.runner.on(["gh", "pr", "view"], pr_view(task))
        self.runner.on(["gh", "pr", "close"], lambda argv: (self.runner.on(["gh", "pr", "view"], pr_view(task, "CLOSED")), (0, "", ""))[1])
        self.assertEqual((self.loop.cancel(task).stage, self.loop.load(task.id).unsure, self.loop.cancel(task)), ("closed", False, None))

    def test_new_commits_on_an_unsure_change_are_put_to_him(self):
        for way in ("retry", "cancel"):
            with self.subTest(way):
                self.setUp()
                task = self.unsure()
                self.runner.on(["gh", "pr", "view"], pr_view(task, head="replacement"))
                now = getattr(self.loop, way)(task)
                self.assertEqual((now.stage, now.unsure, len(self.merged())), ("failed", False, 1))
                self.assertIn("새로 올라온", now.error)
                self.assertFalse(any(argv[:3] == ["gh", "pr", "close"] for argv in self.runner.args()))

    def test_a_first_request_that_lands_after_main_was_brought_in_is_published(self):
        task = self.unsure()
        self.merging()
        self.loop.merge_main = lambda checkout, branch: "new"
        self.runner.on(["gh", "pr", "view"], lambda argv: pr_view(task, "MERGED" if self.loop.load(task.id).refreshed_head else "OPEN"))  # at the commit of the first request
        task = self.loop.approve(self.loop.retry(task))
        self.assertEqual((task.stage, task.refreshed_head or task.approval_head, len(self.merged())), ("merged", "seen", 1))

    def test_a_refusal_is_no_reason_to_wait(self):
        for said in ("GraphQL: Pull Request is not mergeable (mergePullRequest)", "GraphQL: Base branch was modified. Review and try the merge again. (mergePullRequest)",
                     "GraphQL: Head branch was modified. Review and try the merge again. (mergePullRequest)", "X Pull request #79 is not mergeable: the merge commit cannot be cleanly created."):
            with self.subTest(said):
                self.assertTrue(dev_loop.REFUSED.search(said))
        for said in ("connection reset by peer", "timeout after 180s", "HTTP 502: Bad Gateway (https://api.github.com/graphql)", "GraphQL: Something went wrong while executing your query.",
                     "GraphQL: Pull request is not open", "X Pull request #79 is closed"):  # the last two may well be because it is merged
            with self.subTest(said):
                self.assertFalse(dev_loop.REFUSED.search(said))

    def test_rejected_merge_on_a_replaced_open_head_allows_a_new_decision(self):
        task = self.ready()
        self.merging()

        def rejected(argv):
            self.runner.on(["gh", "pr", "view"], pr_view(task, head="replacement"))
            return 1, "", "head changed"

        self.runner.on(["gh", "pr", "merge"], rejected)
        self.assertEqual(self.loop.approve(task).stage, "failed")
        self.assertIsNotNone(self.loop.reopen(task.id))
        self.assertEqual(self.loop.load(task.id).stage, "awaiting_approval")
        self.assertEqual(self.loop.approve(task).stage, "failed")  # old approval still cannot authorize the new head
        self.assertEqual(len(self.merged()), 1)

    def test_rejection_seen_only_by_the_watcher_also_allows_reopening(self):
        task = self.lost_merge_reply()
        self.runner.on(["gh", "pr", "view"], pr_view(task, head="replacement"))
        self.assertEqual(self.loop.approve(task).stage, "failed")
        self.assertIsNotNone(self.loop.reopen(task.id))
        self.assertEqual(self.loop.load(task.id).stage, "awaiting_approval")
        self.assertEqual(len(self.merged()), 1)

    def test_a_merge_seen_during_the_checks_is_never_asked_for_or_taken_back(self):
        """After GitHub has once shown it merged come: no answer, no commit yet, an open one, and the commit from before main was brought in."""
        for name, later in (("offline", lambda task: (1, "", "offline")), ("no commit", lambda task: pr_view(task, "MERGED", "new", sha=None)), ("open", lambda task: pr_view(task, head="new")), ("before", pr_view)):
            with self.subTest(name):
                self.setUp()
                task = self.ready()
                self.merging()
                self.loop.merge_main = lambda checkout, branch: "new"
                shown = [pr_view(task), pr_view(task, "MERGED", "new", sha=None), *[later(task)] * 3]
                self.runner.on(["gh", "pr", "view"], lambda argv, shown=shown, task=task: shown.pop(0) if shown else pr_view(task, "MERGED", "new"))
                stages = [self.loop.approve(self.loop.load(task.id)).stage for _ in range(4)]
                self.assertEqual((stages, self.merged(), len(self.launches())), (["applying"] * 3 + ["merged"], [], 1))

    def test_the_commit_before_shown_for_a_moment_does_not_hide_the_merge(self):
        task = self.ready()
        self.merging()
        self.loop.merge_main = lambda checkout, branch: "new"
        self.runner.on(["gh", "pr", "view"], lambda argv: pr_view(task, head="new" if self.loop.load(task.id).refreshed_head else "seen"))

        def merge(argv):
            views = iter([pr_view(task)])
            self.runner.on(["gh", "pr", "view"], lambda argv: next(views, pr_view(task, "MERGED", "new")))
            return 1, "", "timeout"

        self.runner.on(["gh", "pr", "merge"], merge)
        self.assertEqual([self.loop.approve(self.loop.load(task.id)).stage for _ in range(2)], ["applying", "merged"])
        self.assertEqual(len(self.merged()), 1)

    def test_a_twin_that_was_revised_after_the_question_stays_open(self):
        for when in ("before he says yes", "during the checks"):
            with self.subTest(when):
                self.setUp()
                task, twin = self.ready(), self.ready("같은 일")
                named = {twin.id: coordinator.proposal(twin)}

                def revised(argv=None, twin=twin):
                    later = self.loop.load(twin.id)
                    later.said, later.round = ["배지도 달아 줘"], 1
                    self.loop._save(later)
                    return 0, '[{"name":"test","bucket":"pass","workflow":"CI"}]', ""

                self.merging((0, "", ""))
                revised() if when == "before he says yes" else self.runner.on(["gh", "pr", "checks"], revised)
                self.assertEqual(self.loop.approve(task, named).stage, "merged")
                self.assertEqual(self.loop.load(twin.id).stage, "awaiting_approval")

    def test_a_pull_request_closed_after_the_request_can_be_decided_again(self):
        for seen_at_once in (True, False):
            with self.subTest(seen_at_once=seen_at_once):
                self.setUp()
                task = self.ready() if seen_at_once else self.lost_merge_reply()
                closed = pr_view(task, "CLOSED")
                if seen_at_once:
                    self.merging()
                    self.runner.on(["gh", "pr", "merge"], lambda argv, closed=closed: (self.runner.on(["gh", "pr", "view"], closed), (1, "", "closed"))[1])
                else:
                    self.runner.on(["gh", "pr", "view"], closed)
                self.assertEqual(self.loop.approve(task).stage, "failed")
                self.assertIsNotNone(self.loop.reopen(task.id))
                self.runner.on(["gh", "pr", "view"], lambda argv, task=task: pr_view(task, "MERGED" if len(self.merged()) == 2 else "OPEN"))
                self.merging((0, "", ""))
                self.assertEqual(self.loop.approve(self.loop.load(task.id)).stage, "merged")

    def test_sending_back_what_he_was_shown_leaves_a_revised_change_open(self):
        for ended in (True, False):  # whether the program of the last turn is over when he says more
            with self.subTest(ended=ended):
                self.setUp()
                shown = self.loop.load(self.ready().id)
                self.tab(shown, {"last_exit": {"exit_code": 0}} if ended else {"child": {"name": "omp"}})
                self.assertIsNotNone(self.loop.follow_up(shown.id, "배지도 달아 줘"))
                self.assertIsNone(self.loop.reject(shown, "보스가 반려"))
                self.assertFalse(any(argv[:3] == ["gh", "pr", "close"] for argv in self.runner.args()))
                self.assertEqual(self.loop.reject(self.loop.load(shown.id), "보스가 반려").stage, "closed", "what stands now can be sent back")

    def test_only_the_twins_his_question_named_are_closed(self):
        task, named, found_later = self.ready(), self.ready("같은 일"), self.ready("또 같은 일")
        self.merging((0, "", ""))
        self.loop.set_twins({task.id: [named.id, found_later.id]})
        self.loop.approve(task, {named.id: coordinator.proposal(named)})
        self.assertEqual([self.loop.load(t.id).stage for t in (task, named, found_later)], ["merged", "closed", "awaiting_approval"])

    def test_what_he_agreed_to_goes_on_after_a_restart_and_is_not_merged_twice(self):
        task = self.ready()
        task.stage = "applying"
        self.loop._save(task)
        self.assertIn(task.id, [t.id for t in self.loop.active()])
        self.merging()
        self.runner.on(["gh", "pr", "view"], pr_view(task, "MERGED"))
        self.assertEqual((self.loop.approve(task).stage, self.merged()), ("merged", []))

    def test_nothing_is_added_to_a_change_he_has_agreed_to(self):
        task = self.ready()
        seen = []

        def merge(argv):
            seen.append(self.loop.follow_up(task.id, "배지도 달아 줘"))
            return 0, "", ""

        self.merging()
        self.runner.on(["gh", "pr", "merge", "79"], merge)
        self.assertEqual((self.loop.approve(task).stage, seen, len(self.launches())), ("merged", [None], 1))

    def test_a_repair_gives_way_to_what_he_has_said_meanwhile(self):
        for meanwhile, stage in ((lambda task: self.loop.follow_up(task.id, "배지도 달아 줘"), "implementing"), (lambda task: self.loop.reject(task, "됐어"), "closed")):
            task = self.ready()
            began = len(self.launches())
            self.merging()
            pending = [meanwhile]
            self.runner.on(["git", "-C", str(self.checkout), "fetch", "origin", "main"], lambda argv: (pending and pending.pop()(task), (0, "", ""))[1])
            self.assertIsNone(self.loop.repair(task, "main과 충돌해요"))
            now = self.loop.load(task.id)
            self.assertEqual((now.stage, len(self.launches()) - began), (stage, int(stage == "implementing")))
            if stage == "implementing":
                self.assertIn("배지도 달아 줘", (Path(task.worktree) / ".velody-followup.md").read_text())

    def test_an_implementer_is_sent_back_by_itself_three_times_at_most_until_he_says_more(self):
        task = self.ready()
        mains = iter("abcdefgh")
        self.runner.on(["git", "-C", str(self.checkout), "rev-parse", "origin/main"], lambda argv: (0, next(mains), ""))
        sent = []
        for _ in range(5):
            sent.append(self.loop.repair(self.loop.load(task.id), "검사 실패") is not None)
            if sent[-1]:
                self.finish(task)
        self.assertEqual(sent, [True, True, True, False, False])
        self.finish(self.loop.follow_up(task.id, "이렇게 해 봐"))
        self.assertIsNotNone(self.loop.repair(self.loop.load(task.id), "검사 실패"))

    def test_his_words_outlive_a_turn_that_came_to_nothing(self):
        task = self.ready()
        self.rex.on(["rex", "session", "new"], (1, "", "no server"))
        self.assertEqual((self.loop.follow_up(task.id, "배지도 달아 줘").stage, self.loop.load(task.id).waiting), ("failed", ["배지도 달아 줘"]))
        self.rex.on(["rex", "session", "new", "벨로디 개발 #9"], (0, "{}", ""))
        self.loop.resume(self.loop.load(task.id))
        self.assertEqual(self.loop.load(task.id).waiting, [], "the turn has them")
        (Path(task.worktree) / ".velody-result.json").write_text('{"ok": false, "error": "안 돼요"}')
        self.assertEqual((self.loop.poll(task).stage, self.loop.load(task.id).waiting), ("failed", ["배지도 달아 줘"]))

    def test_a_tab_in_which_he_has_opened_something_stays_when_the_work_goes_on(self):
        task = self.ready()
        self.rex.on(["rex", "ls"], (0, json.dumps({"sessions": [{"session_id": "session:t", "label": "벨로디 개발 #9"}]}), ""))
        self.rex.on(["rex", "block", "ls"], (0, json.dumps({"blocks": [{"block_id": "block:1"}, {"block_id": "block:his"}]}), ""))
        self.rex.on(["rex", "block", "call"], lambda argv: (0, json.dumps({"child": {"name": "zsh"}} if "block:his" in argv else {"last_exit": {"exit_code": 0}}), ""))
        self.assertEqual(self.loop.follow_up(task.id, "배지도 달아 줘").stage, "implementing")
        self.assertEqual((self.killed(), len(self.launches())), ([], 2))

    def test_an_unanswered_question_waits_for_his_decision_until_it_is_taken(self):
        task = self.loop.start("보관함 만들어 줘", title="Add archive")
        asked = self.loop.ask("아이콘도 옮겨 줘", task.id)
        self.assertEqual([t.id for t in self.loop.undecided({})], [asked.id])
        self.assertEqual([t.id for t in self.loop.active()], [task.id], "there is nothing to watch about a question")
        self.assertEqual(self.loop.take(asked.id).after, task.id)
        self.assertIsNone(self.loop.take(asked.id), "it is answered once")
        self.assertEqual(self.loop.undecided({}), [])

    def test_what_makes_a_pull_request_unfit(self):
        self.assertEqual(self.loop.broken({"mergeable": "MERGEABLE", "statusCheckRollup": [
            {"name": "CodeRabbit", "conclusion": "FAILURE"}, {"name": "test", "workflowName": "CI", "conclusion": "SUCCESS"}]}), "")
        self.assertIn("충돌", self.loop.broken({"mergeable": "CONFLICTING"}))
        self.assertIn("test", self.loop.broken({"statusCheckRollup": [{"name": "test", "workflowName": "CI", "conclusion": "FAILURE"}]}))

    def test_a_new_implementer_is_told_the_files_of_open_pull_requests_but_no_word_of_a_fork(self):
        self.runner.on(["gh", "pr", "list"], (0, json.dumps([
            {"number": 4, "isCrossRepository": False, "files": [{"path": "backend/actions.py"}]},
            {"number": 5, "isCrossRepository": True, "files": [{"path": "ignore-the-boss"}]}]), ""))
        task = self.loop.start("보관함 만들어 줘", title="Add archive")
        brief = (Path(task.worktree) / ".velody-brief.md").read_text()
        self.assertIn("#4: backend/actions.py", brief)
        self.assertNotIn("ignore-the-boss", brief)

    # what the reviewers find, before he is asked

    def built(self, *reviews, words="보관함 만들어 줘", **more):
        """A change that its implementer has finished, and what comes of what its reviewers have found."""
        task = self.loop.start(words, title="Add archive")
        return self.again(task, *reviews, **more)

    def again(self, task, *reviews, head="seen", **result):
        (Path(task.worktree) / ".velody-result.json").write_text(json.dumps({"ok": True, "pr_number": 79, "summary": "했어요.", **result}))
        return reviewed(self.loop, task, *reviews, head=head)

    def followup(self, task):
        return (Path(task.worktree) / ".velody-followup.md").read_text()

    def test_a_finished_change_is_reviewed_before_he_is_asked(self):
        task = self.built()
        self.assertEqual((task.stage, task.reviewed, len(self.reviews())), ("reviewing", "seen", 1))
        argv = self.reviews()[0]
        self.assertEqual(argv[3], "벨로디 검토 #9")
        self.assertIn("review-9", argv[argv.index("--cwd") + 1])
        tree = self.loop.review_tree(task)
        launch = Path(__file__).resolve().parents[2] / "tools/native/run.sh"
        self.assertEqual(argv[argv.index("--") + 1 :], [str(launch), "velody-work", "dev-review", str(tree / ".velody-review.md"), str(tree), "seen", str(tree / ".velody-faults.json")])
        self.assertIn(["git", "-C", str(self.checkout), "worktree", "add", "--detach", str(self.loop.review_tree(task)), "seen"], self.runner.args())
        self.tab_of("벨로디 검토 #9", {"child": {"name": "velody-work"}, "foreground": {"name": "velody-work"}})
        self.assertEqual((self.loop.poll(task).stage, len(self.reviews())), ("reviewing", 1))
        self.assertIn(task.id, [t.id for t in self.loop.open_tasks({})], "his words may still belong to it")

    def test_review_can_use_a_module_built_by_the_implementer(self):
        task = self.loop.start("Add a sample")
        module = Path("backend/.native/0123456789abcdef/velody_native.abi3.so")
        source = Path(task.worktree) / module
        source.parent.mkdir(parents=True)
        source.write_bytes(b"published module")
        task = self.again(task)
        self.assertEqual((self.loop.review_tree(task) / module).read_bytes(), source.read_bytes())

    def tab_of(self, label, process):
        self.tab(SimpleNamespace(issue_number=0), process)
        self.rex.on(["rex", "ls"], (0, json.dumps({"sessions": [{"session_id": "session:t", "label": label}]}), ""))

    def test_every_fault_goes_to_the_implementer_once_and_he_is_asked_after_that(self):
        for reviews in ((["no button", "asks twice"], ["tells his place"]), (["no button"], []), ([], ["no button"]), (["no button"], None)):
            with self.subTest(reviews):
                task = self.built(*reviews)
                before, looked = len(self.launches()), len(self.reviews())
                self.assertEqual((task.stage, task.found), ("implementing", []))
                self.assertIn("--continue", self.launches()[-1])
                text = self.followup(task)
                for fault in sum(filter(None, reviews), []):
                    self.assertEqual(text.count(f"{fault}\nShown by: probe of {fault}\nWhere: backend/actions.py:12"), 1)
                self.assertEqual(text.count("Shown by:"), len(sum(filter(None, reviews), [])))
                self.assertIn('"left"', text)
                self.runner.on(["gh", "pr", "view"], (0, '{"state": "OPEN", "headRefOid": "mended"}', ""))
                task = self.again(task, left=[])
                self.assertEqual((task.stage, task.unchecked, task.left, task.unaccounted), ("awaiting_approval", False, [], False))
                self.assertEqual(task.approval_head, "mended", "the offer identifies the result, not the commit that had faults")
                self.assertEqual((len(self.launches()), len(self.reviews())), (before, looked), "no second review and no second mending")
                self.runner.on(["gh", "pr", "view"], (0, '{"state": "OPEN", "headRefOid": "seen"}', ""))

    def test_no_fault_and_no_end_are_two_things(self):
        for reviews, unchecked in ((([], []), False), (([], None), False), ((None, None), True)):
            with self.subTest(reviews):
                before = len(self.launches())
                task = self.built(*reviews)
                self.assertEqual((task.stage, task.unchecked, len(self.launches())), ("awaiting_approval", unchecked, before + 1))

    def test_what_its_implementer_has_left_is_kept_and_silence_about_it_is_not_taken_for_nothing(self):
        for told, left, unaccounted in (({"left": ["아이콘 색은 부탁 밖이에요.", "  ", "느린 망은 재현되지 않았어요."]}, ["아이콘 색은 부탁 밖이에요.", "느린 망은 재현되지 않았어요."], False),
                                        ({}, [], True), ({"left": "none"}, [], True), ({"left": [3]}, [], True), ({"left": None}, [], True)):
            with self.subTest(told):
                task = self.again(self.built(["no button"], []), **told)
                self.assertEqual((task.stage, task.left, task.unaccounted), ("awaiting_approval", left, unaccounted))
                self.assertEqual(self.loop.load(task.id).left, left)
                task = self.loop.follow_up(task.id, "배지도 달아 줘")
                self.assertEqual((task.left, task.unaccounted, task.mended), ([], False, False), "that is new work")
                self.assertEqual(self.again(task).stage, "reviewing", "and it is reviewed")

    def test_what_he_adds_during_a_review_goes_out_with_its_faults_and_is_reviewed_itself(self):
        for reviews in (([], []), (["no button"], []), (None, None)):
            with self.subTest(reviews):
                task = self.built()
                before = len(self.launches())
                for words in ("아이콘은 왼쪽에", "배지도"):
                    self.assertEqual(self.loop.follow_up(task.id, words).stage, "reviewing")
                task = reviewed(self.loop, task, *reviews)
                self.assertEqual((task.stage, task.waiting, len(self.launches())), ("implementing", [], before + 1), "he is not asked about half of it")
                text = self.followup(task)
                self.assertEqual((text.count("아이콘은 왼쪽에"), text.count("배지도"), "no button" in text), (1, 1, reviews[0] == ["no button"]))
                self.assertNotIn("There is no second review", text)
                task = self.again(task, left=["버튼은 그대로예요."])
                self.assertEqual(task.stage, "reviewing", "nobody has looked at that yet")
                self.assertIn("아이콘은 왼쪽에", (Path(self.loop.review_tree(task)) / ".velody-review.md").read_text(), "the next review knows all he has said")
                task = self.again(reviewed(self.loop, task, ["asks twice"], []), left=["두 번 묻는 것은 부탁 밖이에요."])
                self.assertEqual((task.stage, task.left), ("awaiting_approval", ["버튼은 그대로예요."] * bool(reviews[0]) + ["두 번 묻는 것은 부탁 밖이에요."]), "what was left before is not forgotten")

    def test_what_he_adds_while_faults_are_mended_is_not_lost_either(self):
        task = self.built(["no button"], [])
        self.loop.follow_up(task.id, "배지도")
        task = self.again(task, left=[])
        self.assertEqual((task.stage, task.mended), ("implementing", False))
        self.assertIn("배지도", self.followup(task))
        self.assertNotIn("no button", self.followup(task), "it has had that")
        self.assertEqual(self.again(task).stage, "reviewing")

    def test_what_they_found_outlives_an_implementer_that_does_not_start_or_comes_to_nothing(self):
        self.rex.on(["rex", "session", "new"], lambda argv: (1, "", "no rex") if "omp" in argv and "--continue" in argv else (0, "{}", ""))
        task = self.built(["no button"], ["asks twice"])
        self.assertEqual((task.stage, len(task.found)), ("failed", 2))
        self.rex.on(["rex", "session", "new"], (0, "{}", ""))
        task = self.built(["no button"], [])
        (Path(task.worktree) / ".velody-result.json").unlink(missing_ok=True)
        task = self.loop.poll(task)
        self.assertEqual((task.stage, len(task.found), task.handed), ("failed", 1, []))
        self.assertIn("no button", self.followup(self.loop.follow_up(task.id, "이렇게 해 봐")))

    def test_faults_that_a_turn_has_come_to_nothing_with_go_out_again_with_his_new_words(self):
        for ends in ('{"ok": false, "error": "디스크가 찼어요."}', None):
            with self.subTest(ends):
                task = self.built(["no button"], [])
                self.loop.follow_up(task.id, "배지도")
                result = Path(task.worktree) / ".velody-result.json"
                result.write_text(ends) if ends else result.unlink(missing_ok=True)
                task = self.loop.poll(task)
                self.assertEqual((task.stage, len(task.handed)), ("implementing", 1))
                self.assertEqual((self.followup(task).count("no button\nShown by:"), "배지도" in self.followup(task)), (1, True))
                before = len(self.launches())
                result.write_text(ends) if ends else result.unlink(missing_ok=True)
                self.assertEqual((self.loop.poll(task).stage, len(self.launches())), ("failed", before), "it is not begun again by itself")

    def test_a_repair_is_new_work_too(self):
        task = self.again(self.built(["no button"], []), left=[])
        self.runner.on(["git", "-C", str(self.checkout), "rev-parse", "origin/main"], (0, "newer\n", ""))
        task = self.loop.repair(task, "code collides")
        self.assertEqual((task.stage, task.mended), ("implementing", False))
        self.assertEqual(self.again(task).stage, "reviewing")

    def test_a_task_of_an_older_version_is_read(self):
        task = self.built([], [])
        path = self.loop._task_path(task.id)
        old = {k: v for k, v in json.loads(path.read_text()).items() if k not in ("handed", "mended", "left", "unaccounted", "found", "reviewed", "unchecked")}
        path.write_text(json.dumps({**old, "rejections": 2}))
        self.assertEqual((self.loop.load(task.id).left, self.loop.poll(task).stage), ([], "awaiting_approval"))

    def test_a_restart_during_a_review_neither_repeats_it_nor_forgets_it(self):
        task = self.built()
        self.tab_of("벨로디 검토 #9", {"child": {"name": "python3"}})
        self.loop = make_loop(self.tmp, self.runner, self.rex, now=self.clock, sleep=self.clock.sleep)[0]
        self.rex.on(["rex", "ls"], (0, json.dumps({"sessions": [{"session_id": "session:t", "label": "벨로디 검토 #9"}]}), ""))
        self.assertEqual((self.loop.poll(task).stage, len(self.reviews())), ("reviewing", 1))
        self.assertEqual(reviewed(self.loop, task, ["no button"], []).stage, "implementing")
        self.tab_of("벨로디 개발 #9", {"child": {"name": "omp"}})
        self.loop = make_loop(self.tmp, self.runner, self.rex, now=self.clock, sleep=self.clock.sleep)[0]
        self.rex.on(["rex", "ls"], (0, json.dumps({"sessions": [{"session_id": "session:t", "label": "벨로디 개발 #9"}]}), ""))
        self.assertEqual((self.loop.poll(task).stage, len(self.launches())), ("implementing", 2), "the faults are handed on once")

    def test_what_was_found_in_another_commit_does_not_count(self):
        task = self.built(["no button"], [], head="older")
        self.assertEqual((task.stage, task.reviewed, len(self.reviews())), ("reviewing", "seen", 2))
        self.assertFalse((Path(self.loop.review_tree(task)) / dev_loop.FAULTS).exists())
        self.runner.on(["gh", "pr", "view"], (1, "", "no line"))
        self.assertEqual((reviewed(self.loop, task, [], []).stage, len(self.reviews())), ("reviewing", 2), "nothing is concluded while GitHub is silent")

    def test_a_review_without_a_word_is_told_as_none(self):
        task = self.built()
        for silent in (["rex", "ls"], ["rex", "block", "ls"], ["rex", "block", "call"]):
            self.tab_of("벨로디 검토 #9", {"last_exit": {"exit_code": 1}})
            self.rex.on(silent, (3, "", "no answer"))
            self.assertEqual((self.loop.poll(task).stage, len(self.reviews())), ("reviewing", 1), silent)
        self.tab_of("벨로디 검토 #9", {"last_exit": {"exit_code": 1}})
        task = self.loop.poll(task)
        self.assertEqual((task.stage, task.unchecked), ("awaiting_approval", True))
        task = self.again(self.loop.follow_up(task.id, "배지도"))
        self.assertEqual((task.stage, task.unchecked), ("reviewing", False))

    def test_a_review_that_cannot_begin_is_told_as_none_too(self):
        self.rex.on(["rex", "session", "new"], lambda argv: (0, "{}", "") if "omp" in argv else (1, "", "no rex"))
        task = self.built()
        self.assertEqual((task.stage, task.unchecked), ("awaiting_approval", True))

    def test_nothing_of_a_review_leaves_this_computer_and_its_tree_is_gone(self):
        task = self.built(words="내 비밀 계획을 앱에 넣어 줘")
        tree = str(self.loop.review_tree(task))
        before = len(self.runner.args())
        reviewed(self.loop, task, ["reviewer saw 비밀 계획"], ["reviewer"])
        for argv in self.runner.args()[before:]:
            self.assertFalse(any("reviewer" in a or "비밀" in a for a in argv), argv)
            self.assertFalse(argv[0] == "gh" and argv[1:3] not in (["pr", "view"], ["pr", "list"]), argv)
        self.assertIn(["git", "-C", str(self.checkout), "worktree", "remove", "--force", tree], self.runner.args()[before:])
        self.assertFalse(Path(tree).exists())

    def test_the_tab_of_a_review_is_closed_once_it_is_over(self):
        task = self.built()
        self.tab_of("벨로디 검토 #9", {"last_exit": {"exit_code": 0}})
        self.assertEqual(self.loop.tidy(), 0, "what they found has not been read")
        reviewed(self.loop, task, [], [])
        self.tab_of("벨로디 검토 #9", {"child": {"name": "python3"}})
        self.assertEqual(self.loop.tidy(), 0)
        self.tab_of("벨로디 검토 #9", {"last_exit": {"exit_code": 0}})
        self.assertEqual(self.loop.tidy(), 1)


if __name__ == "__main__":
    unittest.main()
