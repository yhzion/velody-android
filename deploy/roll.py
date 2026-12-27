"""Brings the live server to a released version without disturbing the boss, and back again when the new one does not work.

    python3 deploy/roll.py [--to origin/main] [--wait HOURS] [--dry]

It looks at the new code first, in a folder of its own. Then it waits until nobody talks, listens or waits for anything, moves the checkout the services run from, and restarts
only those whose files have changed, one after another; the phone is back on its line within some seconds and conversation support goes on where it was. When one of them does
not come back, all of it returns to the version before. The gateway starts this apart from itself (``dev_loop.py``), because it is restarted here, too.

It never merges, tags or releases anything, and it leaves the checkout alone when somebody works in it."""

from __future__ import annotations

import argparse
import fcntl
import json
import re
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

LIVE = Path.home() / "yhzion/velody-android"
UNITS = Path.home() / ".config/systemd/user"
STATE = Path.home() / ".local/state/velody"
GATEWAY, STAGE, SENSES, EARS = "http://127.0.0.1:8121/health", "http://127.0.0.1:8122/", "http://127.0.0.1:8131/health", "http://127.0.0.1:8130/"
SOLIDS = "http://127.0.0.1:8189/system_stats"
EYES = "http://127.0.0.1:8132/health"
ORDER = ("velody-senses", "velody-stt", "velody-images", "velody-vectors", "velody-solids", "velody-eyes", "velody-songs", "velody-bridge", "velody-stage", "velody-gateway")  # who is needed comes first
DOORS = {"velody-gateway": GATEWAY, "velody-stage": STAGE, "velody-senses": SENSES, "velody-stt": EARS, "velody-solids": SOLIDS, "velody-eyes": EYES}
QUIET_S = 20  # nobody has wanted anything for so long
COMES_BACK_S, STAYS_S = 90, 6
LOOK = "import sys; sys.path[:0] = ['backend/stage', 'backend']; import voice_gateway, actions, director"


def run(*argv: str, cwd: Path | None = None, timeout: float = 120, check: bool = True) -> str:
    done = subprocess.run(argv, stdin=subprocess.DEVNULL, cwd=cwd, capture_output=True, text=True, timeout=timeout)
    if check and done.returncode:
        raise RuntimeError(f"{' '.join(argv[:4])}: {(done.stderr or done.stdout).strip()[-400:]}")
    return done.stdout.strip()


def runs(unit_file: str) -> str:
    """The file of the repository that a unit starts, "" when it is another."""
    found = re.search(r"^ExecStart=.*?%h/yhzion/velody-android/(\S+)", unit_file, re.MULTILINE)
    return found[1] if found else ""


def touched(changed: list[str], starts: dict[str, str]) -> list[str]:
    """Whom the changed files concern. ``starts``: service -> the file it starts."""
    found = {service for service, file in starts.items() if file in changed or any(Path(c).name == f"{service}.service" and "systemd" in c for c in changed)}
    others = {file for service, file in starts.items() if service not in ("velody-gateway", "velody-stage")}
    if own := [c for c in changed if c.startswith("backend/") and not c.startswith("backend/tests/") and c not in others]:
        found |= {"velody-stage"} if all(c.startswith("backend/stage/") for c in own) else {"velody-stage", "velody-gateway"}  # the stage reads some of the gateway's modules
    return [service for service in ORDER if service in found]


def fetch(url: str) -> bytes:
    with urllib.request.urlopen(url, timeout=5) as answer:
        return answer.read()


def busy() -> bool:
    try:
        return bool(json.loads(fetch(GATEWAY)).get("busy"))
    except (OSError, ValueError):
        return False  # a gateway that is down disturbs nobody


def wait_for_quiet(hours: float, busy=busy, now=time.monotonic, sleep=time.sleep) -> bool:
    end, quiet_since = now() + hours * 3600, None
    while now() < end:
        if busy():
            quiet_since = None
        elif quiet_since is None:
            quiet_since = now()
        elif now() - quiet_since >= QUIET_S:
            return True
        sleep(2)
    return False


def active(service: str) -> bool:
    return run("systemctl", "--user", "is-active", service, check=False) == "active"


def restarts(service: str) -> str:
    return run("systemctl", "--user", "show", service, "-p", "NRestarts", "--value", check=False)


def answers(url: str) -> bool:
    try:
        fetch(url)
    except urllib.error.HTTPError:
        return True  # it speaks
    except OSError:
        return False
    return True


def restart(service: str) -> None:
    """Returns when the service answers and has not fallen over again."""
    run("systemctl", "--user", "restart", service)
    end = time.monotonic() + COMES_BACK_S
    while not (active(service) and (service not in DOORS or answers(DOORS[service]))):
        if time.monotonic() > end:
            raise RuntimeError(f"{service} does not come back")
        time.sleep(0.5)
    before = restarts(service)
    time.sleep(STAYS_S)
    if not active(service) or restarts(service) != before:
        raise RuntimeError(f"{service} falls over again")


def units(root: Path) -> dict[str, Path]:
    return {file.stem: file for folder in ("deploy/systemd", "tools/systemd") for file in (root / folder).glob("*.service")}


def put_units(root: Path, changed: list[str]) -> None:
    for file in changed:
        if "systemd/" in file and (root / file).is_file() and (UNITS / Path(file).name).is_file():  # one that is not installed is not wanted here
            (UNITS / Path(file).name).write_bytes((root / file).read_bytes())
    run("systemctl", "--user", "daemon-reload")


def look_at(target: str) -> None:
    """The new code can be loaded at all."""
    with tempfile.TemporaryDirectory(prefix="velody-roll-") as folder:
        at = Path(folder) / "new"
        run("git", "worktree", "add", "--detach", str(at), target, cwd=LIVE)
        try:
            run(sys.executable, "-c", LOOK, cwd=at)
        finally:
            run("git", "worktree", "remove", "--force", str(at), cwd=LIVE, check=False)


def roll(to: str, hours: float, dry: bool) -> dict:
    run("git", "fetch", "origin", "main", "--tags", cwd=LIVE)
    old, new = (run("git", "rev-parse", name, cwd=LIVE) for name in ("HEAD", f"{to}^{{commit}}"))
    told = {"from": old, "to": new, "services": [], "ok": True, "problem": ""}
    if old == new:
        return told
    if (branch := run("git", "branch", "--show-current", cwd=LIVE)) != "main":
        raise RuntimeError(f"the live checkout is on {branch or 'no branch'}")
    changed = run("git", "diff", "--name-only", old, new, cwd=LIVE).splitlines()
    look_at(new)
    starts = {name: runs(file.read_text()) for name, file in units(LIVE).items()}
    told["services"] = [service for service in touched(changed, starts) if active(service)]
    if dry:
        return told
    if told["services"] and not wait_for_quiet(hours):
        raise RuntimeError("it was never quiet long enough")
    run("git", "merge", "--ff-only", new, cwd=LIVE)
    done = []
    try:
        put_units(LIVE, changed)
        for service in told["services"]:
            done.append(service)
            restart(service)
    except RuntimeError as exc:
        run("git", "reset", "--keep", old, cwd=LIVE)  # keeps what somebody may have begun meanwhile, and refuses when it cannot
        put_units(LIVE, changed)
        for service in done:
            run("systemctl", "--user", "restart", service, check=False)
        return {**told, "ok": False, "problem": str(exc)}
    return told


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--to", default="origin/main")
    parser.add_argument("--wait", type=float, default=12.0, help="hours to wait for a quiet moment")
    parser.add_argument("--dry", action="store_true", help="only say what would be done")
    asked = parser.parse_args()
    STATE.mkdir(parents=True, exist_ok=True)
    with (STATE / "roll.lock").open("w") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            print("another one is under way", file=sys.stderr)
            return 2
        try:
            told = roll(asked.to, asked.wait, asked.dry)
        except (RuntimeError, subprocess.SubprocessError, OSError) as exc:
            told = {"ok": False, "problem": str(exc)}
        print(json.dumps(told))
        if not asked.dry:
            (STATE / "roll.json").write_text(json.dumps({**told, "at": time.time()}))
            if not told["ok"]:
                sys.path.insert(0, str(LIVE / "backend"))
                import growth

                growth.Repairs().propose(f"roll {told.get('to')}", "서버를 새 버전으로 바꾸지 못해서 쓰던 버전 그대로 두었어요. 원인을 찾아서 고쳐 볼까요?",
                                         f"벨로디 서버를 새 버전으로 바꾸는 deploy/roll.py가 실패했어. 원인을 찾아서 고쳐 줘. 결과는 이 컴퓨터의 {STATE / 'roll.json'}에 있어.")
    return 0 if told["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
