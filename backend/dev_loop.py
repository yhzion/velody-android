"""Voice-driven development loop: boss words -> issue -> PR -> release.

Velody turns a spoken request into a GitHub issue, launches an OMP implementer
in an isolated git worktree inside a visible Rex tab, waits for its result,
asks the boss for approval, merges, tags, and watches the CI release.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import time
import uuid
from dataclasses import asdict, dataclass, fields
from pathlib import Path

DEFAULT_REPO = "yhzion/velody-android"
DEFAULT_CHECKOUT = "/home/feel_so_good/yhzion/velody-android"
DEFAULT_WT_ROOT = "/home/feel_so_good/yhzion/velody-wt"
DEFAULT_STATE_DIR = "~/.local/state/velody/dev"
IMPLEMENTER_MODEL = "opencodex/datamaker/bunker-flash"

TERMINAL_STAGES = ("released", "failed")
ACTIVE_BLOCK_STATES = ("working", "blocked", "waiting_user", "waiting_external", "running", "starting")
STAGE_PROGRESS = {
    "planned": 0.1,
    "issue_opened": 0.2,
    "implementing": 0.4,
    "pr_opened": 0.6,
    "awaiting_approval": 0.7,
    "merged": 0.9,
    "released": 1.0,
    "failed": 0.0,
}
STAGE_LABELS = {
    "planned": "요청 접수",
    "issue_opened": "이슈 생성",
    "implementing": "구현 중",
    "pr_opened": "PR 생성",
    "awaiting_approval": "승인 대기",
    "merged": "병합 완료",
    "released": "릴리즈 완료",
    "failed": "실패",
}


@dataclass
class DevTask:
    id: str
    request: str
    repo: str = DEFAULT_REPO
    issue_number: int | None = None
    branch: str = ""
    worktree: str = ""
    stage: str = "planned"
    pr_number: int | None = None
    pr_url: str = ""
    summary: str = ""
    test_result: str = ""
    version: str = ""
    error: str = ""
    updated_ts: float = 0.0


def _subprocess_runner(argv, cwd=None, timeout=120):
    try:
        proc = subprocess.run(argv, cwd=cwd, capture_output=True, text=True, timeout=timeout)
        return proc.returncode, proc.stdout or "", proc.stderr or ""
    except subprocess.TimeoutExpired:
        return 124, "", f"timeout after {timeout}s"
    except OSError as exc:
        return 127, "", str(exc)


def _slug(text: str) -> str:
    slug = re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")
    return slug[:32].strip("-") or "task"


def _detail(code: int, out: str, err: str) -> str:
    text = (err or out or "").strip().splitlines()
    message = text[-1] if text else f"exit {code}"
    return message[:240]


def _clamp_summary(text: str) -> str:
    text = " ".join(text.split())
    return text[:200]


def _exclude_path(worktree: str) -> Path | None:
    dotgit = Path(worktree) / ".git"
    if dotgit.is_dir():
        return dotgit / "info" / "exclude"
    if dotgit.is_file():
        raw = dotgit.read_text(encoding="utf-8", errors="replace").strip()
        if raw.startswith("gitdir:"):
            gitdir = Path(raw[len("gitdir:"):].strip())
            if not gitdir.is_absolute():
                gitdir = (Path(worktree) / gitdir).resolve()
            common = gitdir
            commondir = gitdir / "commondir"
            if commondir.is_file():
                rel = Path(commondir.read_text(encoding="utf-8").strip())
                common = rel if rel.is_absolute() else (gitdir / rel).resolve()
            return common / "info" / "exclude"
    return None


def build_brief(task: DevTask, title: str) -> str:
    return f"""# Velody development brief

You are implementing GitHub issue #{task.issue_number} in `{task.repo}` for the boss.
The boss asked by voice: "{task.request}"
Issue title: {title}
Worktree: {task.worktree}
Branch: {task.branch}

## Rules

1. Implement issue #{task.issue_number} test-first: write the failing test, then the code.
2. Keep changes minimal and focused on the issue.
3. Run `./gradlew :app:testDebugUnitTest :app:assembleDebug --console=plain`.
   When backend files change, also run `python3 -m unittest discover -s backend/tests`.
4. Bump the patch version in `gradle.properties`:
   `VELODY_VERSION_NAME` x.y.z -> x.y.(z+1) and `VELODY_VERSION_CODE` +1.
5. Add a Korean entry at the top of `CHANGELOG.md`.
6. Commit your changes, push the branch `{task.branch}`, and open a PR with
   `gh pr create --fill --base main -R {task.repo}`.
7. Write `{task.worktree}/.velody-result.json` with exactly this shape:
   {{"ok": true, "pr_url": "<url>", "pr_number": <int>, "summary": "<Korean one-liner>", "tests": "<command: result>"}}
   On failure write {{"ok": false, "summary": "<Korean one-liner>", "error": "<Korean reason>"}}.
8. Stop after writing the result file. No merging. No tagging.

Do not touch files outside this worktree and do not merge or tag anything.
"""


def copy_sdk_path(checkout: str, worktree: str) -> None:
    """Gradle reads the SDK location from ``local.properties``, which is ignored by git: without
    it in the fresh worktree the implementer cannot build at all."""
    source = Path(checkout) / "local.properties"
    if not source.is_file():
        return
    target = Path(worktree) / "local.properties"
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, target)


def _default_rex(argv):
    return _subprocess_runner(argv, timeout=30)


class DevLoop:
    def __init__(self, runner=None, rex=None, now=time.time, state_dir=DEFAULT_STATE_DIR,
                 checkout=DEFAULT_CHECKOUT, wt_root=DEFAULT_WT_ROOT, repo=DEFAULT_REPO,
                 sleep=time.sleep, ci_timeout: float = 600.0, ci_poll_interval: float = 10.0):
        self.runner = runner or _subprocess_runner
        self.rex = rex or _default_rex
        self.now = now
        self.state_dir = Path(os.path.expanduser(str(state_dir)))
        self.sleep = sleep
        self.ci_timeout = ci_timeout
        self.ci_poll_interval = ci_poll_interval
        self.checkout = Path(os.path.expanduser(str(checkout)))
        self.wt_root = Path(os.path.expanduser(str(wt_root)))
        self.repo = repo
        self.state_dir.mkdir(parents=True, exist_ok=True)
        os.chmod(self.state_dir, 0o700)

    # -- persistence -------------------------------------------------------

    def _task_path(self, task_id: str) -> Path:
        return self.state_dir / f"{task_id}.json"

    def _save(self, task: DevTask) -> None:
        task.updated_ts = float(self.now())
        path = self._task_path(task.id)
        tmp = path.with_suffix(".json.tmp")
        tmp.write_text(json.dumps(asdict(task), ensure_ascii=False, indent=2), encoding="utf-8")
        os.chmod(tmp, 0o600)
        os.replace(tmp, path)

    def _load_file(self, path: Path) -> DevTask | None:
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return None
        names = {f.name for f in fields(DevTask)}
        return DevTask(**{k: v for k, v in data.items() if k in names})

    def active(self) -> list[DevTask]:
        tasks = []
        for path in sorted(self.state_dir.glob("*.json")):
            task = self._load_file(path)
            if task is not None and task.stage not in TERMINAL_STAGES:
                tasks.append(task)
        tasks.sort(key=lambda t: t.updated_ts, reverse=True)
        return tasks

    def _fail(self, task: DevTask, message: str) -> DevTask:
        task.stage = "failed"
        task.error = message[:400]
        self._save(task)
        return task

    # -- brief + exclude ---------------------------------------------------

    def _write_brief_and_exclude(self, task: DevTask, title: str) -> None:
        worktree = Path(task.worktree)
        (worktree / ".velody-brief.md").write_text(build_brief(task, title), encoding="utf-8")
        exclude = _exclude_path(task.worktree)
        if exclude is None:
            raise OSError(f"cannot find git exclude for worktree {task.worktree}")
        exclude.parent.mkdir(parents=True, exist_ok=True)
        existing = exclude.read_text(encoding="utf-8") if exclude.is_file() else ""
        lines = existing.splitlines()
        changed = False
        for entry in (".velody-brief.md", ".velody-result.json"):
            if entry not in lines:
                lines.append(entry)
                changed = True
        if changed:
            exclude.write_text("\n".join(lines) + "\n", encoding="utf-8")

    # -- start -------------------------------------------------------------

    def start(self, request: str, title: str | None = None) -> DevTask:
        title = (title or request).strip()
        task = DevTask(id=uuid.uuid4().hex[:12], request=request, repo=self.repo)
        self._save(task)

        body = (
            "보스가 벨로디에게 음성으로 요청했어요.\n\n"
            f"> {request}\n\n"
            "벨로디 개발 루프가 자동으로 연 이슈입니다."
        )
        code, out, err = self.runner(
            ["gh", "issue", "create", "-R", self.repo, "--title", title,
             "--body", body, "--label", "enhancement"],
            cwd=str(self.checkout), timeout=60,
        )
        if code != 0:
            return self._fail(task, f"이슈를 만들지 못했어요: {_detail(code, out, err)}")
        match = re.search(r"/issues/(\d+)", out or "")
        if not match:
            return self._fail(task, f"이슈 번호를 읽지 못했어요: {(out or err).strip()[:160]}")
        task.issue_number = int(match.group(1))
        task.stage = "issue_opened"
        self._save(task)

        code, out, err = self.runner(
            ["git", "-C", str(self.checkout), "fetch", "origin", "main"],
            cwd=str(self.checkout), timeout=120,
        )
        if code != 0:
            return self._fail(task, f"저장소를 최신 상태로 가져오지 못했어요: {_detail(code, out, err)}")

        task.branch = f"velody-dev/{task.issue_number}-{_slug(title)}"
        worktree = self.wt_root / f"dev-{task.issue_number}"
        task.worktree = str(worktree)
        self.wt_root.mkdir(parents=True, exist_ok=True)
        code, out, err = self.runner(
            ["git", "-C", str(self.checkout), "worktree", "add", "-b", task.branch,
             str(worktree), "origin/main"],
            cwd=str(self.checkout), timeout=180,
        )
        if code != 0:
            return self._fail(task, f"작업 트리를 만들지 못했어요: {_detail(code, out, err)}")

        copy_sdk_path(self.checkout, task.worktree)  # local.properties is ignored by git
        try:
            self._write_brief_and_exclude(task, title)
        except OSError as exc:
            return self._fail(task, f"작업 브리프를 쓰지 못했어요: {exc}")

        code, out, err = self.rex([
            "rex", "session", "new", f"벨로디 개발 #{task.issue_number}",
            "--json", "--keep-open", "--cwd", str(worktree), "--",
            "omp", "-p", "--no-title", "--auto-approve",
            "--model", IMPLEMENTER_MODEL, "--thinking", "high", "@.velody-brief.md",
        ])
        if code != 0:
            return self._fail(task, f"구현 에이전트를 시작하지 못했어요: {_detail(code, out, err)}")

        task.stage = "implementing"
        self._save(task)
        return task

    # -- poll --------------------------------------------------------------

    def _implementer_state(self, task: DevTask) -> bool | None:
        """True if the implementer block is still running, False if exited, None unknown."""
        code, out, err = self.rex(["rex", "ls", "--json"])
        if code != 0:
            return None
        try:
            sessions = json.loads(out).get("sessions") or []
        except ValueError:
            return None
        label = f"벨로디 개발 #{task.issue_number}"
        session_id = next((s.get("session_id") for s in sessions if s.get("label") == label), None)
        if not session_id:
            return None
        code, out, err = self.rex(["rex", "block", "ls", "-s", session_id, "--json"])
        if code != 0:
            return None
        try:
            blocks = json.loads(out).get("blocks") or []
        except ValueError:
            return None
        if not blocks:
            return False
        states: list[str] = []
        for block in blocks:
            block_id = block.get("block_id")
            if not block_id:
                continue
            code, out, err = self.rex(["rex", "block", "call", "-b", block_id, "program_status"])
            if code != 0:
                continue
            try:
                records = json.loads(out).get("records") or []
            except ValueError:
                continue
            for record in records:
                state = str(record.get("state") or "").lower()
                if state:
                    states.append(state)
        if not states:
            return None
        if any(state in ACTIVE_BLOCK_STATES for state in states):
            return True
        return False

    def poll(self, task: DevTask) -> DevTask:
        if task.stage != "implementing" or not task.worktree:
            return task
        result_path = Path(task.worktree) / ".velody-result.json"
        if result_path.is_file():
            try:
                data = json.loads(result_path.read_text(encoding="utf-8"))
            except (OSError, ValueError) as exc:
                return self._fail(task, f"결과 파일을 읽지 못했어요: {exc}")
            if not isinstance(data, dict):
                return self._fail(task, "결과 파일 형식이 올바르지 않아요.")
            if data.get("ok"):
                task.pr_url = str(data.get("pr_url") or "")
                try:
                    task.pr_number = int(data.get("pr_number")) if data.get("pr_number") is not None else None
                except (TypeError, ValueError):
                    task.pr_number = None
                task.summary = _clamp_summary(str(data.get("summary") or ""))
                task.test_result = str(data.get("tests") or "")[:400]
                task.error = ""
                # The PR was opened before the result file appeared.
                task.stage = "awaiting_approval"
                self._save(task)
                return task
            reason = str(data.get("error") or data.get("summary") or "구현에 실패했어요.")
            return self._fail(task, f"구현에 실패했어요: {reason}")

        alive = self._implementer_state(task)
        if alive is False:
            return self._fail(task, "구현 에이전트가 결과 파일 없이 종료했어요.")
        return task

    def _ci_checks(self, task: DevTask) -> tuple[list[dict] | None, str]:
        code, out, err = self.runner(
            ["gh", "pr", "checks", str(task.pr_number), "-R", self.repo,
             "--json", "name,bucket,workflow"],
            cwd=str(self.checkout), timeout=60,
        )
        try:
            checks = json.loads(out or "[]")
        except ValueError:
            return None, _detail(code, out, err)
        if not isinstance(checks, list):
            return None, _detail(code, out, err)
        # Only GitHub Actions check runs carry a workflow name; review bots and
        # other status contexts have an empty one and must not gate the merge.
        actions = [c for c in checks if isinstance(c, dict) and str(c.get("workflow") or "").strip()]
        return actions, ""

    def _wait_for_ci(self, task: DevTask) -> str | None:
        """Wait for every GitHub Actions PR check to pass; return a Korean failure reason or None."""
        deadline = self.now() + self.ci_timeout
        while True:
            checks, detail = self._ci_checks(task)
            pending_names: list[str] = []
            if checks is not None:
                failed = [c for c in checks if str(c.get("bucket") or "").lower() in ("fail", "cancel")]
                if failed:
                    names = ", ".join(str(c.get("name") or "?") for c in failed)
                    return f"CI 검사가 실패했어요: {names}"
                pending = [c for c in checks if str(c.get("bucket") or "").lower() not in ("pass", "skipping")]
                if not pending:
                    return None
                pending_names = [str(c.get("name") or "?") for c in pending]
            if self.now() >= deadline:
                minutes = int(self.ci_timeout // 60)
                reason = f"CI 검사가 {minutes}분 안에 통과하지 못했어요"
                if pending_names:
                    reason += ": " + ", ".join(pending_names)
                elif detail:
                    reason += f": {detail}"
                return reason
            self.sleep(min(self.ci_poll_interval, max(0.0, deadline - self.now())))

    # -- approve / release -------------------------------------------------

    def approve(self, task: DevTask) -> DevTask:
        if task.stage != "awaiting_approval":
            return task
        if not task.pr_number:
            return self._fail(task, "병합할 PR 번호가 없어요.")
        ci_error = self._wait_for_ci(task)
        if ci_error:
            return self._fail(task, ci_error)
        code, out, err = self.runner(
            ["gh", "pr", "merge", str(task.pr_number), "--squash", "--delete-branch", "-R", self.repo],
            cwd=str(self.checkout), timeout=180,
        )
        if code != 0:
            return self._fail(task, f"PR을 병합하지 못했어요: {_detail(code, out, err)}")

        code, out, err = self.runner(
            ["git", "-C", str(self.checkout), "fetch", "origin", "main", "--tags"],
            cwd=str(self.checkout), timeout=120,
        )
        if code != 0:
            return self._fail(task, f"병합 결과를 가져오지 못했어요: {_detail(code, out, err)}")

        code, out, err = self.runner(
            ["git", "-C", str(self.checkout), "show", "origin/main:gradle.properties"],
            cwd=str(self.checkout), timeout=60,
        )
        if code != 0:
            return self._fail(task, f"버전 정보를 읽지 못했어요: {_detail(code, out, err)}")
        version_match = re.search(r"^VELODY_VERSION_NAME\s*=\s*(\S+)\s*$", out or "", re.MULTILINE)
        if not version_match:
            return self._fail(task, "gradle.properties에서 VELODY_VERSION_NAME을 찾지 못했어요.")
        version = version_match.group(1)

        code, out, err = self.runner(
            ["git", "-C", str(self.checkout), "rev-parse", "origin/main"],
            cwd=str(self.checkout), timeout=60,
        )
        if code != 0 or not (out or "").strip():
            return self._fail(task, f"병합 커밋을 확인하지 못했어요: {_detail(code, out, err)}")
        sha = out.strip().splitlines()[0].strip()

        tag = f"v{version}"
        code, out, err = self.runner(
            ["git", "-C", str(self.checkout), "tag", "-a", tag, sha, "-m", f"Velody {tag}"],
            cwd=str(self.checkout), timeout=60,
        )
        if code != 0:
            return self._fail(task, f"태그 {tag}를 만들지 못했어요: {_detail(code, out, err)}")
        code, out, err = self.runner(
            ["git", "-C", str(self.checkout), "push", "origin", tag],
            cwd=str(self.checkout), timeout=120,
        )
        if code != 0:
            return self._fail(task, f"태그 {tag}를 푸시하지 못했어요: {_detail(code, out, err)}")

        task.version = version
        task.stage = "merged"
        task.error = ""
        self._save(task)
        return task

    def release_status(self, task: DevTask) -> DevTask:
        if task.stage != "merged" or not task.version:
            return task
        code, out, err = self.runner(
            ["gh", "run", "list", "--workflow", "Release", "--limit", "5",
             "--json", "headBranch,status,conclusion"],
            cwd=str(self.checkout), timeout=60,
        )
        if code != 0:
            return task
        try:
            runs = json.loads(out or "[]")
        except ValueError:
            return task
        tag = f"v{task.version}"
        for run in runs if isinstance(runs, list) else []:
            if run.get("headBranch") == tag and run.get("conclusion") == "success":
                task.stage = "released"
                task.error = ""
                self._save(task)
                self._cleanup_released(task)
                return task
        return task

    def _cleanup_released(self, task: DevTask) -> None:
        if task.worktree:
            self.runner(
                ["git", "-C", str(self.checkout), "worktree", "remove", "--force", task.worktree],
                cwd=str(self.checkout), timeout=120,
            )
        if task.branch:
            self.runner(
                ["git", "-C", str(self.checkout), "branch", "-D", task.branch],
                cwd=str(self.checkout), timeout=60,
            )
        if task.issue_number:
            self.runner(
                ["gh", "issue", "close", str(task.issue_number), "-R", self.repo],
                cwd=str(self.checkout), timeout=60,
            )

    def reject(self, task: DevTask, reason: str) -> DevTask:
        if task.pr_number:
            comment = f"보스가 반려했어요: {reason}"
            self.runner(
                ["gh", "pr", "close", str(task.pr_number), "-R", self.repo, "--comment", comment],
                cwd=str(self.checkout), timeout=60,
            )
        task.stage = "failed"
        task.error = f"보스가 반려했어요: {reason}"[:400]
        self._save(task)
        return task

    # -- speech / card -----------------------------------------------------

    def speech(self, task: DevTask) -> str:
        issue = task.issue_number
        if task.stage == "planned":
            return "요청을 접수했어요."
        if task.stage == "issue_opened":
            return f"이슈 #{issue}를 열었어요."
        if task.stage == "implementing":
            return f"이슈 #{issue} 구현을 시작했어요. 렉스 탭에서 진행 상황을 볼 수 있어요."
        if task.stage == "pr_opened":
            return f"PR #{task.pr_number}을 만들었어요."
        if task.stage == "awaiting_approval":
            summary = task.summary or task.request
            return f"PR이 준비됐어요: {summary} 병합하고 릴리즈할까요?"
        if task.stage == "merged":
            return f"v{task.version} 병합하고 태그를 푸시했어요. 릴리즈를 기다리고 있어요."
        if task.stage == "released":
            return f"v{task.version} 릴리즈가 끝났어요. 지금 폰에 업데이트할까요?"
        if task.stage == "failed":
            return f"작업이 실패했어요: {task.error or '알 수 없는 오류'}"
        return "작업 상태를 확인하고 있어요."

    def card(self, task: DevTask) -> dict:
        card_id = f"dev-{task.id}"
        if task.stage == "awaiting_approval":
            blocks = [{"type": "text", "text": task.summary or task.request, "size": "m"}]
            if task.test_result:
                blocks.append({"type": "text", "text": f"테스트: {task.test_result}"[:200], "size": "s"})
            if task.pr_url:
                blocks.append({"type": "text", "text": task.pr_url, "size": "s"})
            blocks.append({
                "type": "actions",
                "actions": [
                    {"id": "approve", "label": "병합하고 릴리즈", "style": "primary"},
                    {"id": "reject", "label": "반려", "style": "secondary"},
                ],
            })
            title = f"PR #{task.pr_number} 승인" if task.pr_number else "PR 승인"
            return {
                "id": card_id,
                "kind": "approval",
                "title": title,
                "subtitle": f"#{task.issue_number} {task.request}"[:80],
                "blocks": blocks,
            }

        blocks = [{
            "type": "progress",
            "value": float(STAGE_PROGRESS.get(task.stage, 0.0)),
            "label": STAGE_LABELS.get(task.stage, task.stage),
        }]
        if task.summary:
            blocks.append({"type": "text", "text": task.summary[:200], "size": "m"})
        elif task.stage == "failed" and task.error:
            blocks.append({"type": "text", "text": task.error[:200], "size": "m"})
        else:
            blocks.append({"type": "text", "text": task.request[:200], "size": "m"})
        if task.stage == "released" and task.version:
            blocks.append({"type": "metric", "label": "버전", "value": task.version})
            blocks.append({
                "type": "actions",
                "actions": [
                    {"id": "install_update", "label": "지금 업데이트", "style": "primary"},
                    {"id": "later", "label": "나중에", "style": "secondary"},
                ],
            })
            return {
                "id": card_id,
                "kind": "approval",
                "title": f"v{task.version} 릴리즈 완료",
                "subtitle": f"#{task.issue_number} {task.request}"[:80],
                "blocks": blocks,
            }
        return {
            "id": card_id,
            "kind": "briefing",
            "title": f"벨로디 개발 #{task.issue_number}" if task.issue_number else "벨로디 개발",
            "subtitle": STAGE_LABELS.get(task.stage, task.stage),
            "blocks": blocks,
        }
