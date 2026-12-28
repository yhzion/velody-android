"""A tag is not a public app, a restarted gateway is not rollout evidence, and neither is a phone trial."""

import fcntl
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import dev_delivery
from dev_loop import DevLoop, DevTask, _subprocess_runner
from test_dev_loop import Clock, FakeRunner, LATER, MERGED, TAG_OBJECT, make_loop, pr_view, released, remote

TAG = "v0.2.4"


class DeliveryTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.clock, self.runner, self.rex = Clock(), FakeRunner(), FakeRunner()
        self.loop, self.checkout, self.state, _ = make_loop(self.root, self.runner, self.rex, self.clock, self.clock.sleep)
        self.git = ["git", "-C", str(self.checkout)]
        self.book = self.loop.delivery.publications
        self.runner.on(["gh", "pr", "checks"], (0, '[{"name":"test","bucket":"pass","workflow":"CI"}]', ""))
        self.runner.on(["gh", "run", "list"], (0, json.dumps([released(TAG)]), ""))
        self.task = self.proposal("1")

    def proposal(self, key):
        task = DevTask(id=key, request="change", stage="awaiting_approval", branch=f"work-{key}", pr_number=int(key), approval_head="seen", reviewed="seen")
        self.loop._save(task)
        return task

    def receipt(self, **changes):
        return {
            "requested": MERGED,
            "to": MERGED,
            "from": "d" * 40,
            "services": ["velody-gateway"],
            "running": {"velody-gateway": MERGED},
            "ok": True,
            "problem": "",
            "at": self.clock(),
            "exit": 0,
            **changes,
        }

    def write_roll(self, **changes):
        (self.state.parent / "roll.json").write_text(json.dumps(self.receipt(**changes)))

    def launches(self):
        return [a for a in self.runner.args() if a[0] == "systemd-run"]

    def test_stale_question_and_replaced_head_cannot_authorize_the_next_turn(self):
        replacement = self.proposal("1")
        replacement.round, replacement.approval_head = 2, "changed"
        self.loop._save(replacement)
        self.assertEqual(self.loop.approve(self.task).stage, "awaiting_approval")
        self.assertEqual(self.runner.calls, [])
        self.runner.on(["gh", "pr", "view"], pr_view(replacement, head="not-the-offer"))
        self.assertEqual(self.loop.approve(replacement).stage, "failed")
        self.assertFalse(any(a[:3] == ["gh", "pr", "merge"] for a in self.runner.args()))

    def test_already_merged_requires_the_approved_branch_head_and_exact_commit(self):
        for changed, stage in (({"headRefOid": "later"}, "failed"), ({"headRefName": "somebody-else"}, "failed"), ({"baseRefName": "develop"}, "failed"), ({"isCrossRepository": True}, "failed"),
                               ({"mergeCommit": None}, "applying")):  # GitHub names the commit a moment later: until then it waits
            with self.subTest(changed):
                task = self.proposal("1")
                view = json.loads(pr_view(task, "MERGED")[1])
                self.runner.on(["gh", "pr", "view"], (0, json.dumps({**view, **changed}), ""))
                self.assertEqual(self.loop.approve(task).stage, stage)
                self.assertFalse(any(a[3:4] == ["tag"] or a[0] == "systemd-run" for a in self.runner.args()))

    def test_merged_but_not_on_main_is_not_tagged(self):
        self.runner.on([*self.git, "merge-base", "--is-ancestor", MERGED, "origin/main"], (1, "", ""))
        self.assertEqual(self.loop.approve(self.task).stage, "failed")
        self.assertFalse(any(a[3:4] in (["tag"], ["push"]) for a in self.runner.args()))
        self.assertEqual(self.launches(), [])

    def test_a_preexisting_tag_is_peeled_and_never_replaced(self):
        for sha, stage in ((LATER, "failed"), (MERGED, "merged")):
            task = self.proposal("1")
            self.runner.on([*self.git, "ls-remote"], remote(TAG, sha))
            self.assertEqual(self.loop.approve(task).stage, stage)
        self.assertFalse(any(a[3:4] in (["tag"], ["push"]) for a in self.runner.args()))
        self.assertEqual(self.launches(), [], "do not launch a second deploy for a pre-existing publication")

    def test_lost_push_reply_and_restarted_watchers_do_not_repeat_publication(self):
        def pushed(argv):
            self.runner.on([*self.git, "ls-remote"], remote(TAG))
            return 1, "", "connection reset"

        self.runner.on([*self.git, "push"], pushed)
        self.runner.on([*self.git, "rev-parse", "--verify", "--quiet"], (0, TAG_OBJECT, ""))
        merged = self.loop.approve(self.task)
        self.assertEqual(merged.stage, "merged")
        self.assertEqual(self.loop.release_status(merged).stage, "released")
        restarted = DevLoop(runner=self.runner, rex=self.rex, state_dir=self.state, checkout=self.checkout, now=self.clock)
        before = list(self.runner.calls)
        self.assertEqual(restarted.approve(self.task).stage, "released")
        self.assertEqual(restarted.release_status(merged).stage, "released")
        self.assertEqual(self.runner.calls, before)
        self.assertEqual(len(self.launches()), 1)

    def test_interrupted_tag_verification_resumes_without_another_merge_push_or_roll(self):
        def pushed(argv):
            self.runner.on([*self.git, "ls-remote"], (128, "", "connection reset"))
            return 0, "", ""

        self.runner.on([*self.git, "push"], pushed)
        waiting = self.loop.approve(self.task)
        self.assertEqual((waiting.stage, waiting.merged_sha, waiting.tag, self.launches()), ("applying", MERGED, "", []))
        self.assertEqual((self.book.records()[TAG]["stage"], self.book.blocked()), ("reserved", TAG))
        self.assertIn("다시 확인", self.loop.speech(waiting))

        restarted = DevLoop(
            runner=self.runner, rex=self.rex, state_dir=self.state, checkout=self.checkout, wt_root=self.loop.wt_root, now=self.clock, sleep=self.clock.sleep, merge_main=self.loop.merge_main
        )
        self.runner.on([*self.git, "ls-remote"], remote(TAG))
        (pending,) = restarted.active()
        merged = restarted.approve(pending)
        self.assertEqual((merged.stage, merged.tag, merged.error), ("merged", TAG, ""))
        self.assertEqual(restarted.release_status(merged).stage, "released")
        self.assertFalse(self.book.blocked())
        self.assertEqual([a[3] for a in self.runner.args() if a[3:4] in (["tag"], ["push"])], ["tag", "push"])
        self.assertEqual(sum(a[:3] == ["gh", "pr", "merge"] for a in self.runner.args()), 1)
        self.assertEqual(len(self.launches()), 1)

    def test_missing_tag_allows_bounded_pushes_then_only_observation(self):
        self.runner.on([*self.git, "rev-parse", "--verify", "--quiet"], (0, TAG_OBJECT, ""))
        self.runner.on([*self.git, "push"], (128, "", "connection reset"))
        for _ in range(dev_delivery.MAX_TAG_PUSHES + 1):
            waiting = self.loop.approve(self.task)
            self.assertEqual((waiting.stage, waiting.tag, self.launches()), ("applying", "", []))
            self.clock.sleep(60)
        self.assertIn("직접 확인", self.loop.speech(waiting))
        self.runner.on([*self.git, "ls-remote"], remote(TAG))
        self.assertEqual(self.loop.approve(waiting).stage, "merged")
        pushes = [a[-1] for a in self.runner.args() if a[3:4] == ["push"]]
        self.assertEqual(pushes, [f"{TAG_OBJECT}:refs/tags/{TAG}"] * dev_delivery.MAX_TAG_PUSHES)

    def test_failed_lookup_is_not_absence_and_conflicting_push_is_not_retried(self):
        lookup = [*self.git, "ls-remote"]
        self.runner.on(lookup, (124, "", "timeout"))
        waiting = self.loop.approve(self.task)
        self.assertEqual((waiting.stage, self.book.records()), ("applying", {}))
        self.assertFalse(any(a[3:4] in (["tag"], ["push"]) for a in self.runner.args()))

        def conflict(argv):
            self.runner.on(lookup, remote(TAG, LATER))
            return 1, "", "rejected"

        self.runner.on(lookup, (0, "", ""))
        self.runner.on([*self.git, "push"], conflict)
        failed = self.loop.approve(waiting)
        self.assertEqual((failed.stage, self.loop.active(), self.launches()), ("failed", [], []))
        self.assertIn("다른 커밋", failed.error)

    def test_release_run_has_to_match_remote_commit_and_a_public_app_with_assets(self):
        task = self.loop.approve(self.task)
        self.runner.on(["gh", "run", "list"], (0, json.dumps([released(TAG, LATER)]), ""))
        self.assertEqual(self.loop.release_status(task).stage, "merged")
        self.runner.on(["gh", "run", "list"], (0, json.dumps([released(TAG)]), ""))
        for bad in ({"isDraft": True}, {"isPrerelease": True}, {"assets": []}):
            self.runner.on(["gh", "release", "view"], (0, json.dumps({"tagName": TAG, "isDraft": False, "isPrerelease": False, **bad}), ""))
            self.assertEqual(self.loop.release_status(task).stage, "merged")
        self.assertEqual(self.book.blocked(), TAG)

    def test_newer_app_must_include_the_change_and_does_not_retarget_rollout(self):
        task = self.loop.approve(self.task)
        self.runner.on(["gh", "run", "list"], (0, json.dumps([released("v0.2.5", LATER), released(TAG, conclusion="failure")]), ""))
        self.runner.on([*self.git, "ls-remote", "--tags", "origin", "refs/tags/v0.2.5"], remote("v0.2.5", LATER))
        ancestor = [*self.git, "merge-base", "--is-ancestor", MERGED, LATER]
        self.runner.on(ancestor, (1, "", ""))
        self.assertEqual(self.loop.release_status(task).stage, "merged")
        self.assertFalse(self.book.blocked(), "a failed build cannot prevent a recovery release")
        self.runner.on(ancestor, (0, "", ""))
        task = self.loop.release_status(task)
        self.assertEqual((task.stage, task.version, task.app_sha), ("released", "0.2.5", LATER))
        self.assertEqual((task.merged_sha, task.tag, task.rollout, len(self.launches())), (MERGED, TAG, "waiting", 1))

    def test_repository_contention_is_waiting_and_does_not_claim_a_version(self):
        with self.book.turn():
            waiting = self.loop.approve(self.task)
            self.assertEqual((waiting.stage, waiting.version, self.runner.calls), ("applying", "", []))
        self.assertEqual(self.loop.approve(waiting).stage, "merged")
        other = self.loop.approve(self.proposal("2"))
        self.assertEqual((other.stage, other.version), ("applying", ""))
        self.assertFalse(dev_delivery.Publications(self.state, "other/repository").blocked())
        self.assertEqual(self.loop.release_status(self.task).stage, "released")
        self.assertFalse(self.book.blocked(), "neither delayed rollout nor an absent phone should seize publication")

    def test_manual_and_voice_publications_share_the_lock_and_trial_gate(self):
        def manual(*args):
            result = subprocess.run(
                ["bash", "-c", 'exec 9>"$1"; shift; exec "$@"', "bash", str(self.book.lock), sys.executable, dev_delivery.__file__, "--state-dir", str(self.state), *args],
                stdin=subprocess.DEVNULL,
                timeout=15,
                capture_output=True,
                text=True,
            )
            return result.returncode

        with self.book.turn():
            self.assertEqual(manual("check"), 2)
        self.assertEqual(manual("reserve", TAG, MERGED, "--pin"), 0)
        self.assertEqual(manual("published", TAG, MERGED), 0)
        self.assertEqual(manual("released", TAG, MERGED), 0)
        self.assertEqual(self.loop.approve(self.task).stage, "applying")
        self.assertEqual(self.runner.calls, [])
        self.assertEqual(manual("trial", TAG, MERGED, "passed", "version confirmed"), 0)
        self.assertFalse(self.book.blocked())

    def test_only_a_latest_dependent_trial_holds_back_the_next_publication(self):
        self.task.pin_latest, self.task.trial = True, "pending"
        self.loop._save(self.task)
        task = self.loop.release_status(self.loop.approve(self.task))
        self.assertEqual((task.stage, task.trial, self.book.blocked()), ("released", "pending", TAG))
        with self.book.turn():
            for tag, sha, evidence in ((TAG, LATER, "tried"), ("v0.2.5", MERGED, "tried"), (TAG, MERGED, "")):
                with self.assertRaises(dev_delivery.Held):
                    self.book.mark(tag, sha, "passed", evidence)
            self.book.mark(TAG, MERGED, "failed", "trial ended; update not installed")
            self.assertFalse(self.book.blocked())
            self.book.reserve("v0.2.5", LATER, trial=True)
            self.book.mark("v0.2.5", LATER, "published")
            self.book.mark("v0.2.5", LATER, "released")
            self.assertFalse(self.book.blocked())
        self.loop.reconcile(None)
        task = self.loop.load(task.id)
        self.assertEqual((task.trial, task.trial_evidence), ("failed", "trial ended; update not installed"))

    def test_roll_lock_and_incomplete_or_unrelated_receipts_do_not_prove_rollout(self):
        task = self.loop.approve(self.task)
        self.write_roll()
        with (self.state.parent / "roll.lock").open("a") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            task = self.loop.release_status(task)
            self.assertEqual((task.stage, task.rollout), ("released", "waiting"))
        for bad in ({"at": 1}, {"requested": LATER}, {"ok": False}, {"exit": 2}, {"problem": "busy"}, {"running": {}}, {"running": {"velody-gateway": LATER}}):
            with self.subTest(bad):
                self.write_roll(**bad)
                self.loop.reconcile(None)
                self.assertEqual(self.loop.load(task.id).rollout, "waiting")
        self.write_roll(ok=False, exit=1, problem="restart failed")
        self.loop.reconcile(None)
        task = self.loop.load(task.id)
        self.assertEqual((task.stage, task.rollout, task.roll_evidence["problem"], task.trial), ("released", "failed", "restart failed", "none"))
        self.assertEqual(len(self.launches()), 1)

    def test_newer_running_version_needs_actual_inclusion_before_recording_completion(self):
        task = self.loop.approve(self.task)
        self.write_roll(to=LATER, running={"velody-gateway": LATER})
        ancestor = [*self.git, "merge-base", "--is-ancestor", MERGED, LATER]
        self.runner.on(ancestor, (1, "", ""))
        self.assertEqual(self.loop.release_status(task).rollout, "waiting")
        self.runner.on(ancestor, (0, "", ""))
        self.loop.reconcile(None)
        task = self.loop.load(task.id)
        self.assertEqual((task.rollout, task.roll_evidence["to"], task.trial), ("complete", LATER, "none"))
        self.assertEqual(len(self.launches()), 1)

    def test_existing_result_is_consulted_before_requesting_a_roll(self):
        self.write_roll()
        task = self.loop.approve(self.task)
        self.assertEqual((task.stage, task.rollout, self.launches()), ("merged", "complete", []))

    def test_an_old_receipt_for_another_publication_does_not_block_this_roll(self):
        self.write_roll(requested=LATER, to=LATER, at=1)
        task = self.loop.approve(self.task)
        self.assertEqual((task.rollout, len(self.launches())), ("waiting", 1))

    def test_later_receipt_cannot_hide_an_intervening_failure_or_prove_an_unrelated_roll(self):
        task = self.loop.approve(self.task)
        folder = self.state.parent / "rolls"
        folder.mkdir()
        (folder / f"{MERGED}.json").write_text(json.dumps(self.receipt()))
        self.clock.sleep(1)
        self.write_roll(requested=LATER, to=LATER, ok=False, exit=1)
        self.assertEqual(self.loop.release_status(task).rollout, "waiting")
        self.write_roll(requested=LATER, to=LATER, running={"velody-gateway": LATER})
        self.runner.on([*self.git, "merge-base", "--is-ancestor", MERGED, LATER], (1, "", ""))
        self.assertEqual(self.loop.release_status(task).rollout, "waiting")
        self.runner.on([*self.git, "merge-base", "--is-ancestor", MERGED, LATER], (0, "", ""))
        self.assertEqual(self.loop.release_status(task).rollout, "complete")


class CleanupTest(unittest.TestCase):
    """Real Git worktrees and bundles. Only occupancy checks and GitHub are simulated."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        isolated = mock.patch.dict(os.environ, GIT_CONFIG_SYSTEM=os.devnull, GIT_CONFIG_GLOBAL=os.devnull)
        isolated.start()
        self.addCleanup(isolated.stop)
        self.root = Path(temp.name)
        self.tree = self.root / "dev-7"
        self.live = self.root / "main"
        self.live.mkdir()
        self.branch = "velody-dev/7-change"
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "test")
        self.git("config", "user.email", "tests@example.invalid")
        (self.live / "file").write_text("first")
        (self.live / ".gitignore").write_text("*.log\n.velody-*\n")
        self.git("add", ".")
        self.git("commit", "-qm", "base")
        head = self.git("rev-parse", "HEAD")
        self.git("remote", "add", "origin", str(self.live))
        self.git("worktree", "add", "-q", "-b", self.branch, str(self.tree))
        self.task = DevTask(
            id="task",
            request="change",
            stage="released",
            issue_number=7,
            branch=self.branch,
            worktree=str(self.tree),
            approval_head=head,
            merged_sha=head,
            tag=TAG,
            version="0.2.4",
            app_sha=head,
            rollout="complete",
        )
        self.rex = FakeRunner()
        self.rex.on(["rex", "ls"], (0, '{"sessions": []}', ""))
        self.occupancy = (1, "", "")
        self.break_bundle = False
        self.change_after_bundle = False
        self.loop = DevLoop(runner=self.run_command, rex=self.rex, state_dir=self.root / "state", checkout=self.live, wt_root=self.root)
        self.loop._save(self.task)

    def git(self, *argv, at=None):
        return subprocess.run(["git", *argv], cwd=at or self.live, stdin=subprocess.DEVNULL, timeout=15, capture_output=True, text=True, check=True).stdout.strip()

    def run_command(self, argv, **kwargs):
        if argv[0] == "lsof":
            return self.occupancy
        if argv[:3] == ["gh", "issue", "close"]:
            return 0, "", ""
        self.assertEqual(argv[0], "git")
        self.assertNotIn("-D", argv)
        self.assertNotIn("--force", argv)
        if argv[3:5] == ["bundle", "verify"]:
            if self.break_bundle:
                return 1, "", "cannot verify bundle"
            if self.change_after_bundle:
                (self.tree / "late.log").write_text("evidence")
        return _subprocess_runner(argv, **kwargs)

    def held(self):
        task = self.loop.release_status(self.task)
        self.assertEqual((task.stage, task.issue_closed, task.cleanup), ("released", True, "held"))
        self.assertTrue(self.tree.is_dir())
        self.assertEqual(self.git("rev-parse", self.branch), self.git("rev-parse", "HEAD", at=self.tree))
        self.loop._save(self.task)

    def test_clean_unoccupied_tree_can_be_restored_from_verified_bundle(self):
        task = self.loop.release_status(self.task)
        self.assertEqual((task.stage, task.cleanup), ("released", "complete"), task.cleanup_reason)
        self.assertFalse(self.tree.exists())
        self.assertNotIn(self.branch, self.git("branch", "--list"))
        self.git("clone", "--bare", task.bundle, str(self.root / "restored"))
        self.assertEqual(self.git("rev-parse", self.branch, at=self.root / "restored"), task.approval_head)

    def test_dirty_ignored_and_untracked_work_and_later_tip_are_held(self):
        for name in (".velody-result.json", "trial.log", "untracked"):
            path = self.tree / name
            path.write_text("must stay")
            self.held()
            self.assertEqual(path.read_text(), "must stay")
            path.unlink()
        (self.tree / "file").write_text("later")
        self.held()
        self.git("add", "file", at=self.tree)
        self.held()
        self.git("commit", "-qm", "not approved", at=self.tree)
        self.held()

    def test_an_index_that_hides_changes_is_not_a_clean_worktree(self):
        self.git("update-index", "--assume-unchanged", "file", at=self.tree)
        (self.tree / "file").write_text("not on record")
        self.held()

    def test_tag_is_pushed_to_a_real_remote_at_the_squash_not_the_later_main(self):
        origin = self.root / "remote.git"
        self.git("clone", "--bare", ".", str(origin))
        self.git("remote", "set-url", "origin", str(origin))
        properties = self.live / "gradle.properties"
        properties.write_text("VELODY_VERSION_NAME=0.2.4\nVELODY_VERSION_CODE=6\n")
        self.git("add", "gradle.properties")
        self.git("commit", "-qm", "squash")
        self.task.approval_head = self.task.merged_sha = self.git("rev-parse", "HEAD")
        properties.write_text("VELODY_VERSION_NAME=0.2.5\nVELODY_VERSION_CODE=7\n")
        self.git("commit", "-qam", "next")
        self.git("push", "-q", "origin", "main")
        with self.loop.delivery.publications.turn():
            self.loop.delivery.publish(self.task)
        self.assertEqual(self.git("rev-parse", f"refs/tags/{TAG}^{{commit}}", at=origin), self.task.merged_sha)
        self.assertEqual(self.git("tag", "--list", at=origin), TAG)

    def test_occupancy_unknown_or_bundle_verification_failure_or_last_minute_change_holds_removal(self):
        for result in ((0, "active", ""), (1, "", "cannot stat"), (127, "", "no lsof")):
            self.occupancy = result
            self.held()
        self.occupancy = (1, "", "")
        self.rex.on(["rex", "ls"], (1, "", "not answering"))
        self.held()
        self.rex.on(["rex", "ls"], (0, '{"sessions": []}', ""))
        self.break_bundle = True
        self.held()
        self.break_bundle, self.change_after_bundle = False, True
        self.held()
        self.assertEqual((self.tree / "late.log").read_text(), "evidence")

    def test_a_different_tree_at_the_merge_is_not_proof_of_the_branch_contents(self):
        (self.live / "file").write_text("different")
        self.git("commit", "-qam", "unrelated")
        self.task.merged_sha = self.git("rev-parse", "HEAD")
        self.loop._save(self.task)
        self.held()
