"""Before the boss is asked whether to apply a change of the app, reviewers who did not write it look for faults in it.

``dev_loop.py`` starts this in a Rex tab, in a worktree that holds exactly the commit to be reviewed, and reads what it writes at its end. They pass nothing and
reject nothing: asked for a verdict, one model refused nearly everything and another let a loosened guard through, while the faults that they name are often real.
Its implementer checks and mends them, and whether the change is applied is his decision in any case.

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

REVIEWERS = 2
PATIENCE_S = 25 * 60.0
MOST_FAULTS, MOST_CHARS = 3, 1500  # of one reviewer; of one part of a fault
PARTS = ("fault", "shown", "where")
NOWHERE = "file:///nonexistent/"

BRIEF = """You did not write the change in this worktree. Look for faults in it that the boss would meet. You decide nothing: nobody asks you whether it is good.

What he has said to Velody, his assistant, about it, in his own words, oldest first:
{words}

Work in this order.
1. Before you look at the change: write down what he meets today that he wants gone, or does not get and wants to have, as something that can be observed. Take it from his words
   and not from anybody's explanation of them. {journal}
2. Find in the code the whole path that leads there, from the place where it reaches him back to its cause, with every other way into the same thing.
3. Now read the change: `git diff $(git merge-base origin/main HEAD) HEAD`. Its commit messages, its change log and its tests say what its author believes; they prove nothing.
4. Look for faults of these kinds, each with a probe under {folder} that goes through the real path with the fakes the tests in `backend/tests` use:
   - What he asked for does not happen, for his own sentence or for others that he would mean the same way: change what it is about as well as how it is said, take it back ("하지 마"),
     let the outside world be slow or refuse.
   - Something that needed his yes before is done without it now, or on words that are no order.
   - Something private gets out, or he is told something that is not true.
   - Something that worked before is broken.
5. Run each probe on this commit and on the one before the change (`mkdir {folder}/before && git archive $(git merge-base origin/main HEAD) | tar -x -C {folder}/before`).
   Copy `backend/.native` from the review tree into the baseline if present. If either revision still needs its Rust module, run `PATH="$HOME/.cargo/bin:$PATH" CARGO_NET_OFFLINE=true tools/native/build.sh`
   inside its archive under {folder} (extract HEAD separately if needed); do not build in the review worktree. Report a blocked probe if the local toolchain or cached crates are missing.

A fault counts only when your probe has SHOWN it on this commit. Leave out: style, wishes, missing tests, what was the same before the change unless it is the very thing he asked for,
and what a test older than the change holds on purpose. To find none is a good answer.

Change no file in this worktree. No push, no gh, no web, no other branches, no GitHub issues, nothing on running services or on ports 8100 to 8200, no `rex` command, no writing to
~/.local or ~/.config, no `adb` and nothing on any phone. No whole test suite and no gradle: single test files at most.
Write {out}, at the very end and in one go: a JSON list of at most {most} objects, worst first, or [] when you have found none.
[{{"fault": "what he would meet, in one or two sentences", "shown": "the command and what came out, short", "where": "path:line"}}]
"""
JOURNAL = """The logs of the last days show the times he met it: `journalctl --user -u velody-gateway --since "-3 days" --no-pager`. What was said and what
   went wrong there are your first cases."""
NO_JOURNAL = "Read no journal and no log, and nothing under ~/.local, ~/.config or ~/.omp: private words stand there, and you do not run on his computer."


def shut_in(empty: Path) -> dict[str, str]:
    """The environment of a reviewer: nothing in it can publish anything. ``empty``: a folder in which ``gh`` finds no account."""
    env = {key: value for key, value in os.environ.items() if key not in ("GH_TOKEN", "GITHUB_TOKEN", "GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN", "GIT_ASKPASS", "SSH_ASKPASS")}
    asked = [("credential.helper", ""), *(("url." + NOWHERE + ".pushInsteadOf", start) for start in ("https://", "http://", "ssh://", "git@"))]
    env.update(GH_CONFIG_DIR=str(empty), GIT_TERMINAL_PROMPT="0", GIT_CONFIG_COUNT=str(len(asked)))
    for n, (key, value) in enumerate(asked):
        env[f"GIT_CONFIG_KEY_{n}"], env[f"GIT_CONFIG_VALUE_{n}"] = key, value
    return env


def faults_in(file: Path) -> list[dict[str, str]] | None:
    """What a reviewer has found; None when it has not come to its end or nobody can read it, which is not the same as having found nothing."""
    try:
        told = json.loads(file.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    if not isinstance(told, list):
        return None
    text = lambda entry, part: str(entry.get(part) or "").strip()[:MOST_CHARS] if isinstance(entry.get(part), str) else ""  # noqa: E731
    faults = [{part: text(entry, part) for part in PARTS} for entry in told if isinstance(entry, dict) and text(entry, "fault")][:MOST_FAULTS]
    return faults if faults or not told else None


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
            files.append(own / "faults.json")
            (own / "brief.md").write_text(BRIEF.format(words=said, folder=own, out=files[-1], most=MOST_FAULTS, journal=JOURNAL if model.startswith("opencodex/local/") else NO_JOURNAL),
                                          encoding="utf-8")
            running[n] = subprocess.Popen(["omp", "-p", "--no-title", "--auto-approve", "--model", model, "--thinking", "high", f"@{own / 'brief.md'}"],
                                          cwd=tree, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
        while running and time.monotonic() - began < patience:
            for n, process in list(running.items()):
                if process.poll() is not None:
                    del running[n]
                    found = faults_in(files[n - 1])
                    print(f"검토자 {n}: {'끝내지 못함' if found is None else f'지적 {len(found)}개'} ({time.monotonic() - began:.0f}초)", flush=True)
            time.sleep(0.2)
        for n, process in running.items():
            _stop(process)
            files[n - 1].unlink(missing_ok=True)  # it had not come to its end
            print(f"검토자 {n}: 시간 안에 끝나지 않음", flush=True)
        reviews = [faults_in(file) for file in files]
    part = out.with_name(f"{out.name}.part")
    part.write_text(json.dumps({"head": head, "reviews": reviews}, ensure_ascii=False), encoding="utf-8")
    os.replace(part, out)


if __name__ == "__main__":
    review(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3], Path(sys.argv[4]))
