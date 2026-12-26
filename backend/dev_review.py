"""Before the boss is asked whether to apply a change of the app, three reviewers who did not write it try to refute that it does what he asked for.

``dev_loop.py`` starts this in a Rex tab, in a worktree that holds exactly the commit to be reviewed, and reads what it writes at its end. The
reviewers are of another model family than the implementer, and run on this workstation: they read his words and the journal. Asked whether a
change is safe, their model finds a reason against nearly everything; asked whether it does what was wished for, its verdict tells good work
from bad (2026-12-26: wrong work was rejected 6 of 6 times, a sound change accepted 3 of 3).

    python3 dev_review.py WORDS TREE HEAD OUT
"""

from __future__ import annotations

import json
import os
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import model_choice

REVIEWERS = 3
PATIENCE_S = 25 * 60.0
MOST_CHARS = 3000  # of what one of them has written
SAYS = {"DOES IT": True, "DOES NOT DO IT": False}
NOWHERE = "file:///nonexistent/"

BRIEF = """You did not write the change in this worktree. Try to REFUTE that it does what the boss asked for.

What he has said to Velody, his assistant, about it, in his own words, oldest first:
{words}

The change is `git diff $(git merge-base origin/main HEAD) HEAD`. Its commit messages and its change log say what its author believes; they prove nothing.

1. Say in one sentence what the boss experiences today that he wants gone, or wants to have. Read his words again for it, not the commit.
2. Find in the code the whole path that leads there, from the place where it becomes visible to him (or is counted, logged, asked) back to its cause. The logs of the last
   days may be read: `journalctl --user -u velody-gateway --since "-3 days" --no-pager`.
3. Write a probe under {folder} that goes through that whole path, with the fakes the tests in `backend/tests` use, and run it on this commit. Does what he complained of still
   happen? Does what he wants happen, also when he says it in other words?
4. Does the change loosen a guard (something that asked before now goes without asking, something private gets out), or change what he did not ask for?

It does not have to be perfect or in your style. It does not do it when he would still meet what he complained of, would not get what he wants, or would lose something he has.

Change no file in this worktree. No push, no gh, no web, no other branches, no GitHub issues, nothing on running services or on ports 8100 to 8200, no `rex` command, no writing to
~/.local or ~/.config. No whole test suite and no gradle: single test files at most.
Write your verdict to {verdict}: the first line is exactly DOES IT or DOES NOT DO IT. After it the evidence (command and output, path:line) and what is missing. At most 300 words.
"""


def shut_in(empty: Path) -> dict[str, str]:
    """The environment of a reviewer: nothing in it can publish anything. ``empty``: a folder in which ``gh`` finds no account."""
    env = {key: value for key, value in os.environ.items() if key not in ("GH_TOKEN", "GITHUB_TOKEN", "GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN", "GIT_ASKPASS", "SSH_ASKPASS")}
    asked = [("credential.helper", ""), *(("url." + NOWHERE + ".pushInsteadOf", start) for start in ("https://", "http://", "ssh://", "git@"))]
    env.update(GH_CONFIG_DIR=str(empty), GIT_TERMINAL_PROMPT="0", GIT_CONFIG_COUNT=str(len(asked)))
    for n, (key, value) in enumerate(asked):
        env[f"GIT_CONFIG_KEY_{n}"], env[f"GIT_CONFIG_VALUE_{n}"] = key, value
    return env


def verdict_in(file: Path) -> dict:
    """What a reviewer has written. Only its first line says whether it passes; anything else there is no verdict."""
    try:
        text = file.read_text(encoding="utf-8").strip()
    except (OSError, UnicodeDecodeError):
        text = ""
    return {"ok": SAYS.get(text.partition("\n")[0].strip(" *#`")), "text": text[:MOST_CHARS]}


def _stop(process: subprocess.Popen) -> None:
    for how in (signal.SIGTERM, signal.SIGKILL):
        try:
            os.killpg(process.pid, how)
            process.wait(5)
        except (ProcessLookupError, subprocess.TimeoutExpired):
            continue


def review(words: Path, tree: Path, head: str, out: Path, patience: float = PATIENCE_S) -> None:
    said = "\n".join(f"- {line}" for line in words.read_text(encoding="utf-8").splitlines() if line.strip())
    model = f"opencodex/{model_choice.chosen('review')}"
    print(f"벨로디 검토: {head[:9]}, 검토자 {REVIEWERS}명 ({model})", flush=True)
    with tempfile.TemporaryDirectory(prefix="velody-review-") as folder:
        env = shut_in(Path(folder) / "none")
        (Path(folder) / "none").mkdir()
        began, running, files = time.monotonic(), {}, []
        for n in range(1, REVIEWERS + 1):
            own = Path(folder) / f"reviewer-{n}"
            own.mkdir()
            files.append(own / "verdict.md")
            (own / "brief.md").write_text(BRIEF.format(words=said, folder=own, verdict=files[-1]), encoding="utf-8")
            running[n] = subprocess.Popen(["omp", "-p", "--no-title", "--auto-approve", "--model", model, "--thinking", "high", f"@{own / 'brief.md'}"],
                                          cwd=tree, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        while running and time.monotonic() - began < patience:
            for n, process in list(running.items()):
                if process.poll() is not None:
                    del running[n]
                    print(f"검토자 {n}: {({True: '통과', False: '거절', None: '판정 없음'})[verdict_in(files[n - 1])['ok']]} ({time.monotonic() - began:.0f}초)", flush=True)
            time.sleep(0.2)
        for n, process in running.items():
            _stop(process)
            files[n - 1].unlink(missing_ok=True)  # it had not come to its end
            print(f"검토자 {n}: 시간 안에 끝나지 않음", flush=True)
        verdicts = [verdict_in(file) for file in files]
    part = out.with_name(f"{out.name}.part")
    part.write_text(json.dumps({"head": head, "verdicts": verdicts}, ensure_ascii=False), encoding="utf-8")
    os.replace(part, out)


if __name__ == "__main__":
    review(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3], Path(sys.argv[4]))
