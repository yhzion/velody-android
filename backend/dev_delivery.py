"""Evidence for one publication. Manual publishers and the voice loop take the same repository flock.

The CLI updates the record, never git, services or a phone. Keep the lock on fd 9 across
check, final refresh, merge, reserve, tag push and published. Take it again to record results.
`published` records a verified remote tag; only `released` records public app assets.
"""

from __future__ import annotations

import argparse
import fcntl
import json
import os
import re
import time
from contextlib import contextmanager
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from dev_loop import DevLoop, DevTask

SHA = re.compile(r"[0-9a-f]{40}")
TAG = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+")
MAX_TAG_PUSHES = 3


class Held(Exception):
    """No action can safely be taken with the evidence available."""


class PublicationPending(Held):
    """Remote evidence is still missing, not contradictory."""


class Publications:
    """One turn at a time until the app is public (or its build failed), not until the server has rolled."""

    def __init__(self, state: Path, repo: str, now=time.time):
        name = repo.lower().replace("/", "--")
        self.lock = state / f"{name}.publish.lock"
        self.path = state / "publications" / f"{name}.json"
        self.now = now

    @contextmanager
    def turn(self):
        with self.lock.open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            yield

    def records(self) -> dict:
        try:
            saved = json.loads(self.path.read_text(encoding="utf-8"))
        except FileNotFoundError:
            return {}
        if not isinstance(saved, dict) or not all(
            TAG.fullmatch(tag)
            and isinstance(item, dict)
            and isinstance(item.get("task"), str)
            and isinstance(item.get("reserved_at"), (float, int))
            and SHA.fullmatch(str(item.get("sha")))
            and isinstance(item.get("pin"), bool)
            and item.get("trial") in ("none", "pending", "passed", "failed")
            and item.get("stage") in ("reserved", "published", "released", "build-failed")
            for tag, item in saved.items()
        ):
            raise Held("invalid publication record")
        return saved

    def _save(self, records: dict) -> None:
        self.path.parent.mkdir(mode=0o700, exist_ok=True)
        tmp = self.path.with_suffix(".tmp")
        tmp.write_text(json.dumps(records, ensure_ascii=False, indent=2), encoding="utf-8")
        tmp.replace(self.path)

    def blocked(self, task_id: str = "") -> str:
        for tag, item in self.records().items():
            if task_id and item["task"] == task_id:
                continue  # this gateway may have restarted between reserve and published
            if item["stage"] in ("reserved", "published") or item["pin"] and item["trial"] == "pending":
                return tag
        return ""

    def reserve(self, tag: str, sha: str, task_id: str = "", *, pin: bool = False, trial: bool = False) -> dict:
        if not TAG.fullmatch(tag) or not SHA.fullmatch(sha):
            raise Held("expected a version tag and the full merge SHA")
        records = self.records()
        if old := records.get(tag):
            if old["sha"] != sha:
                raise Held(f"{tag} belongs to a different merge")
            if pin and not old["pin"] or trial and old["trial"] == "none":
                raise Held(f"{tag} was reserved without that trial")
            return old
        if pending := self.blocked():
            raise Held(f"waiting for {pending}")
        records[tag] = {"task": task_id, "sha": sha, "stage": "reserved", "reserved_at": self.now(), "pin": pin, "trial": "pending" if pin or trial else "none"}
        self._save(records)
        return records[tag]

    def mark(self, tag: str, sha: str, stage: str, evidence: str = "") -> dict:
        records = self.records()
        item = records.get(tag)
        if not item or item["sha"] != sha:
            raise Held("no matching reservation")
        if stage in ("passed", "failed"):
            if item["stage"] not in ("released", "build-failed") or item["trial"] != "pending" or not evidence.strip() or stage == "passed" and item["stage"] != "released":
                raise Held("expected a pending trial of this app and its result evidence")
            item.update(trial=stage, trial_evidence=evidence.strip(), trial_at=self.now())
        else:
            if stage == item["stage"]:
                return item
            previous = {"published": ("reserved",), "released": ("published", "build-failed"), "build-failed": ("published",)}
            if item["stage"] not in previous[stage]:
                raise Held(f"{tag} already {item['stage']}")
            item.update(stage=stage, **{stage + "_at": self.now()})
        self._save(records)
        return item


class Delivery:
    def __init__(self, loop: DevLoop):
        self.loop = loop
        self.publications = Publications(loop.state_dir, loop.repo, loop.now)

    def _run(self, *argv: str):
        return self.loop.runner(list(argv), cwd=str(self.loop.checkout), timeout=120)

    def _git(self, *argv: str, at: Path | None = None) -> str:
        code, out, err = self._run("git", "-C", str(at or self.loop.checkout), *argv)
        if code:
            failure = PublicationPending if argv[0] in ("fetch", "ls-remote") else Held
            raise failure((err or out or f"git {argv[0]}: exit {code}").strip()[:240])
        return out.rstrip("\n")

    def _remote(self, tag: str, expected: str = "") -> str:
        """A missing ref is not a failed lookup. Peel annotated tags, too."""
        ref = f"refs/tags/{tag}"
        rows = self._git("ls-remote", "--tags", "origin", ref, ref + "^{}")
        if not rows:
            return ""
        found = {}
        for line in rows.splitlines():
            sha, _, name = line.partition("\t")
            if not SHA.fullmatch(sha) or name not in (ref, ref + "^{}") or name in found:
                raise Held(f"invalid remote tag {tag}")
            found[name] = sha
        if ref not in found:
            raise Held(f"missing remote ref {tag}")
        commit = found.get(ref + "^{}", found[ref])
        if expected and commit != expected:
            raise Held(f"원격 태그 {tag}가 다른 커밋을 가리켜요.")
        return commit

    def _publish(self, task: DevTask, tag: str) -> None:
        if task.tag_pushes >= MAX_TAG_PUSHES:
            raise PublicationPending(f"{tag} 자동 푸시를 멈췄어요. 직접 확인해 주세요.")
        sha = task.merged_sha
        ref = f"refs/tags/{tag}"
        code, out, err = self._run("git", "-C", str(self.loop.checkout), "rev-parse", "--verify", "--quiet", ref)
        if code == 1:
            self._git("tag", "-a", tag, sha, "-m", f"Velody {tag}")
            out = self._git("rev-parse", "--verify", ref)
        elif code:
            raise Held(err or "태그를 확인하지 못했어요.")
        obj = out.strip()
        if not SHA.fullmatch(obj) or self._git("rev-parse", "--verify", obj + "^{commit}") != sha:
            raise Held(f"로컬 태그 {tag}가 다른 커밋을 가리켜요.")
        # Push this exact object, not a local ref somebody can change between checking and pushing.
        task.tag_pushes += 1
        self.loop._save(task, news=False)  # a restart during push must not reset the budget
        code, out, err = self._run("git", "-C", str(self.loop.checkout), "push", "origin", f"{obj}:{ref}")
        if not self._remote(tag, sha):  # a lost reply to an accepted push is no failure
            raise PublicationPending(f"태그 {tag}를 푸시하지 못했어요: {(err or out or str(code))[:200]}")

    def publish(self, task: DevTask) -> None:
        sha = task.merged_sha
        self._git("fetch", "--no-tags", "origin", "main")
        self._git("merge-base", "--is-ancestor", sha, "origin/main")
        # Even on recovery from a lost merge reply, the squash must be the exact checked tree.
        self._git("diff", "--quiet", "--no-ext-diff", "--ignore-submodules=none", task.refreshed_head or task.approval_head, sha, "--")
        properties = self._git("show", f"{sha}:gradle.properties")
        names = re.findall(r"^VELODY_VERSION_NAME=(\S+)$", properties, re.M)
        if len(names) != 1 or not TAG.fullmatch("v" + names[0]):
            raise Held("gradle.properties에서 VELODY_VERSION_NAME을 확인하지 못했어요.")
        tag = "v" + names[0]
        remote = self._remote(tag, sha)
        previous = self.publications.records().get(tag)
        item = self.publications.reserve(tag, sha, task.id, pin=task.pin_latest, trial=task.trial == "pending")
        if not remote:
            if item["stage"] != "reserved":
                raise Held(f"이미 발행한 태그 {tag}가 사라졌어요.")
            self._publish(task, tag)
        if item["stage"] == "reserved":
            self.publications.mark(tag, sha, "published")
        if remote and (not previous or item["task"] != task.id or item["stage"] in ("released", "build-failed")):
            # A pre-existing publication has its own deployer. Observe it, never submit a second deployment.
            task.roll_started = True
            if previous:
                task.approved_at = item["reserved_at"]
        task.version, task.tag = names[0], tag

    def _public(self, tag: str) -> bool:
        code, out, _ = self._run("gh", "release", "view", tag, "-R", self.loop.repo, "--json", "tagName,isDraft,isPrerelease,assets")
        if code:
            return False
        release = json.loads(out)
        if not isinstance(release, dict) or release.get("tagName") != tag or release.get("isDraft") is not False or release.get("isPrerelease") is not False:
            return False
        assets = {asset.get("name") for asset in release.get("assets") or [] if isinstance(asset, dict) and isinstance(asset.get("size"), int) and asset["size"] > 0}
        return {f"velody-{tag[1:]}.apk", "velody-update.json"} <= assets

    def app(self, task: DevTask) -> None:
        """A release run alone is not publication; a higher number alone is not inclusion."""
        code, out, _ = self._run("gh", "run", "list", "--workflow", "Release", "--limit", "20", "-R", task.repo, "--json", "headBranch,headSha,status,conclusion")
        if code:
            return
        runs = json.loads(out)
        if not isinstance(runs, list):
            return
        latest = {}
        for run in runs:  # newest first; do not free the turn on an earlier failure while a retry runs
            tag = run.get("headBranch") if isinstance(run, dict) else None
            if isinstance(tag, str) and TAG.fullmatch(tag):
                latest.setdefault(tag, run)
        own = task.tag
        record = self.publications.records().get(own)
        if record and record["sha"] != task.merged_sha:
            raise Held("publication target changed")
        first = latest.get(own, {})
        if (
            record
            and record["stage"] == "published"
            and first.get("headSha") == task.merged_sha
            and first.get("status") == "completed"
            and first.get("conclusion") in ("failure", "cancelled", "timed_out")
            and self._remote(own) == task.merged_sha
        ):
            record = self.publications.mark(own, task.merged_sha, "build-failed")

        def number(tag: str) -> tuple[int, ...]:
            return tuple(map(int, tag[1:].split(".")))

        newer = sorted((tag for tag in latest if number(tag) > number(own)), key=number, reverse=True)
        # Do not orphan the outstanding turn if a later workflow happens to finish first.
        for tag in (own,) if record and record["stage"] == "published" else (own, *newer):
            run = latest.get(tag, {})
            if run.get("status") != "completed" or run.get("conclusion") != "success":
                continue
            sha = self._remote(tag)
            if not sha or sha != run.get("headSha"):
                continue
            if tag == own:
                if sha != task.merged_sha:
                    continue
            else:
                self._git("fetch", "--no-tags", "origin", f"refs/tags/{tag}")
                if self._run("git", "-C", str(self.loop.checkout), "merge-base", "--is-ancestor", task.merged_sha, sha)[0]:
                    continue
            if not self._public(tag):
                continue
            if record and tag == own:
                self.publications.mark(own, task.merged_sha, "released")
            task.version, task.app_sha = tag[1:], sha
            task.stage, task.released_at, task.error = "released", self.loop.now(), ""
            return

    def _finished(self, task: DevTask, result: dict) -> bool:
        """roll.py verifies equivalent inputs for untouched units; every restarted unit must have loaded `to`."""
        actual, at = result.get("to"), result.get("at")
        services, running = result.get("services"), result.get("running")
        if (
            result.get("ok") is not True
            or type(result.get("exit")) is not int
            or result["exit"] != 0
            or result.get("problem") != ""
            or not SHA.fullmatch(str(result.get("from")))
            or not isinstance(at, (int, float))
            or not task.approved_at <= at <= self.loop.now()
            or not isinstance(actual, str)
            or not SHA.fullmatch(actual)
            or not isinstance(services, list)
            or not isinstance(running, dict)
            or "velody-gateway" not in running
            or not all(isinstance(commit, str) and SHA.fullmatch(commit) for commit in running.values())
            or not all(isinstance(service, str) and running.get(service) == actual for service in services)
        ):
            return False
        if task.merged_sha != actual:
            self._git("merge-base", "--is-ancestor", task.merged_sha, actual)
            self._git("merge-base", "--is-ancestor", actual, "origin/main")
        return True

    @staticmethod
    def _receipt(path: Path) -> dict:
        try:
            result = json.loads(path.read_text(encoding="utf-8"))
        except FileNotFoundError:
            return {}
        if not isinstance(result, dict):
            raise Held("unreadable roll receipt")
        return result

    def rollout(self, task: DevTask) -> None:
        """Only roll.py writes results, under roll.lock, after checking what the services actually loaded."""
        if task.rollout != "waiting":
            return
        state, target = self.loop.state_dir.parent, task.merged_sha
        with (state / "roll.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_SH | fcntl.LOCK_NB)
            latest = self._receipt(state / "roll.json")
            own = latest if latest.get("requested") == target else self._receipt(state / "rolls" / f"{target}.json")
            at = own.get("at")
            if own.get("requested") == target and isinstance(at, (int, float)) and task.approved_at <= at <= self.loop.now():
                if own.get("ok") is False and own.get("exit") == 1:
                    task.rollout, task.roll_evidence = "failed", own
                elif self._finished(task, own):
                    if own is latest:
                        task.rollout, task.roll_evidence = "complete", own
                    elif self._finished(task, latest) and latest["at"] >= at:
                        task.rollout, task.roll_evidence = "complete", {**own, "superseded_by": latest}
                return
        if task.roll_started:
            return
        # The gateway can itself be restarted by this unit. Record the intent before submitting it.
        task.roll_started = True
        self.loop._save(task, news=False)
        code, out, err = self._run(
            "systemd-run",
            "--user",
            "--collect",
            f"--unit=velody-roll-{target}",
            "--property=RestartForceExitStatus=2",
            "--property=RestartSec=30s",
            "/usr/bin/python3",
            str(self.loop.checkout / "deploy/roll.py"),
            "--to",
            target,
        )
        if code:
            task.roll_evidence = {"launch_error": (err or out or str(code))[:240]}

    def _safe_tree(self, task: DevTask, tree: Path, ref: str) -> None:
        if tree.is_symlink() or not (tree / ".git").is_file() or self._git("symbolic-ref", "HEAD", at=tree) != ref:
            raise Held("not the linked implementation branch")
        entry = f"worktree {tree.resolve()}\0HEAD {task.approval_head}\0branch {ref}"
        if entry not in self._git("worktree", "list", "--porcelain", "-z").split("\0\0"):
            raise Held("worktree moved, locked or at a different tip")
        remote = self._git("ls-remote", "--heads", "origin", ref)
        if remote and remote != f"{task.refreshed_head or task.approval_head}\t{ref}":
            raise Held("the remote branch has moved")
        if self._git("status", "--porcelain", "-z", "--untracked-files=all", "--ignored", "--ignore-submodules=none", at=tree):
            raise Held("local changes, ignored files or evidence")
        if any(path and not path.startswith("H ") for path in self._git("ls-files", "-v", "-z", at=tree).split("\0")):
            raise Held("index hides worktree changes")
        tabs = self.loop._tabs()
        if tabs is None or any(tab.get("label") == self.loop._label(task) or tab.get("cwd") == str(tree) for tab in tabs):
            raise Held("implementation tab not known to be gone")
        if self._run("lsof", "-nP", "+D", str(tree)) != (1, "", ""):
            raise Held("worktree occupied or occupancy unknown")

    def cleanup(self, task: DevTask) -> None:
        """An implementation worktree is not a disposable review tree. Leave uncertain items for inspection."""
        tree = self.loop.wt_root / f"dev-{task.issue_number}"
        ref = "refs/heads/" + task.branch
        head = task.approval_head
        if not task.issue_number or task.worktree != str(tree) or not task.branch.startswith(f"velody-dev/{task.issue_number}-") or not SHA.fullmatch(head) or not SHA.fullmatch(task.merged_sha):
            raise Held("worktree ownership or approved tip unknown")
        if task.stage != "released" or not SHA.fullmatch(task.app_sha):
            raise Held("no app commit on record")
        self._git("merge-base", "--is-ancestor", task.merged_sha, task.app_sha)
        self._safe_tree(task, tree, ref)
        # Squash merges need not contain the branch commit. Its *tree*, after the allowed refresh, must match.
        final = task.refreshed_head or head
        self._git("merge-base", "--is-ancestor", head, final)
        self._git("diff", "--quiet", "--no-ext-diff", "--ignore-submodules=none", final, task.merged_sha, "--")
        folder = self.loop.state_dir / "bundles"
        folder.mkdir(mode=0o700, exist_ok=True)
        bundle = folder / f"{task.id}-{head}.bundle"
        if bundle.is_symlink():
            raise Held("unexpected bundle path")
        if not bundle.exists():
            self._git("bundle", "create", str(bundle), ref)
        self._git("bundle", "verify", str(bundle))
        if self._git("bundle", "list-heads", str(bundle)) != f"{head} {ref}":
            raise Held("bundle does not cover the approved tip")
        task.bundle = str(bundle)
        self._safe_tree(task, tree, ref)
        self._git("worktree", "remove", str(tree))
        task.worktree_removed = True
        if self._git("rev-parse", "--verify", ref) != head:
            raise Held("worktree removed; branch has moved")
        self._git("branch", "-d", "--", task.branch)
        task.cleanup = "complete"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", default="yhzion/velody-android")
    parser.add_argument("--state-dir", type=Path, default=Path.home() / ".local/state/velody/dev")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("check")
    for name in ("reserve", "published", "released", "build-failed", "trial"):
        command = commands.add_parser(name)
        command.add_argument("tag")
        command.add_argument("sha")
        if name == "reserve":
            command.add_argument("--pin", action="store_true", help="keep this app latest through its trial")
            command.add_argument("--trial", action="store_true", help="record a trial without pinning latest")
        elif name == "trial":
            command.add_argument("result", choices=("passed", "failed"))
            command.add_argument("evidence")
    args = parser.parse_args()
    book = Publications(args.state_dir, args.repo)
    try:
        if not os.path.samestat(os.fstat(9), book.lock.stat()):
            raise Held(f"expected {book.lock} on fd 9")
        fcntl.flock(9, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if args.command == "check":
            if pending := book.blocked():
                raise Held(f"waiting for {pending}")
            return 0
        if args.command == "reserve":
            item = book.reserve(args.tag, args.sha, pin=args.pin, trial=args.trial)
        elif args.command == "trial":
            item = book.mark(args.tag, args.sha, args.result, args.evidence)
        else:
            item = book.mark(args.tag, args.sha, args.command)
        print(json.dumps(item, ensure_ascii=False))
    except (OSError, Held, ValueError) as exc:
        parser.exit(2, f"publication held: {exc}\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
