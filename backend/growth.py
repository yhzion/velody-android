"""How Velody gets better by being used: what he does with her cards decides which ones come, and her own mistakes become proposals to repair her.

Nothing here changes her by itself. A repair is an order for the development loop (``dev_loop.py``), which is applied only after he has pressed the button for it."""

from __future__ import annotations

import fcntl
import hashlib
import json
import logging
import re
import subprocess
import time
from collections import Counter
from contextlib import contextmanager, suppress
from pathlib import Path
from typing import Iterator

log = logging.getLogger("velody.growth")

LOOK_BACK_S = 30 * 86400
ENOUGH = 6  # so many cards of a kind must have been seen before anything is made of it
PUT_AWAY, KEPT = 0.5, 0.35

SERVICES = ("velody-gateway", "velody-stage", "velody-stt", "velody-senses", "velody-images", "velody-vectors", "velody-bridge")
FOUND = Path.home() / ".local/state/velody/growth.json"
OFTEN = 3  # an error that has come so often since yesterday is no accident
AGAIN_S = 14 * 86400  # what he has decided about is left alone for so long
ASK_AGAIN_S = 20 * 3600


def habits(outcomes: dict[str, dict[str, int]]) -> dict[str, str]:
    """For the kinds of cards he has a clear mind about: "less" when he puts them away unread, "more" when he keeps them."""
    found = {}
    for kind, how in outcomes.items():
        seen = sum(how.values())
        if seen < ENOUGH:
            continue
        if how.get("away", 0) / seen >= PUT_AWAY:
            found[kind] = "less"
        elif how.get("kept", 0) / seen >= KEPT:
            found[kind] = "more"
    return found


def told(liked: dict[str, str]) -> str:
    """The same for the model that chooses the cards."""
    less, more = ([kind for kind, how in liked.items() if how == want] for want in ("less", "more"))
    return " ".join(filter(None, (f"He mostly puts away cards of kind {', '.join(less)}: only when it really matters." if less else "",
                                  f"He likes to keep cards of kind {', '.join(more)}." if more else "")))


# ------------------------------------------------------------------ her own mistakes

_FRAME = re.compile(r'\s+File ".*?/((?:backend|tools|deploy)/[\w/]+\.py)", line \d+, in (\S+)')
_KIND = re.compile(r"(?:\w+\.)*([A-Za-z_]\w*)(?=:|\s*$)")  # whatever it is called: SignInRequired holds no "Error", and eleven of them were not seen


def errors(service: str, lines: list[str]) -> Counter:
    """What went wrong in a log: for every traceback that passes through code of this repository, its kind and the place. The words of the message are left out: what stands here
    becomes a public issue when he has it repaired, and a message may hold his words."""
    found, place = Counter(), None
    for line in lines:
        if line.startswith("Traceback"):
            place = ""
        elif place is not None and (frame := _FRAME.match(line)):
            place = f"{frame[1]}, {frame[2]}"
        elif place is not None and line and not line[0].isspace():
            if place and (kind := _KIND.match(line)):
                found[f"{service}: {kind[1]} in {place}"] += 1
            place = None
    return found


def journal(service: str, since: str = "yesterday") -> list[str]:
    done = subprocess.run(["journalctl", "--user", "-u", f"{service}.service", "--since", since, "-o", "cat", "--no-pager"], stdin=subprocess.DEVNULL, capture_output=True, text=True, errors="replace", timeout=60)
    return done.stdout.splitlines()


class Repairs:
    """What she would like to have repaired, until he has decided. One thing at a time, and at most one a day."""

    def __init__(self, path: Path = FOUND):
        self.path = path

    @contextmanager
    def _open(self) -> Iterator[dict]:
        """What is kept, to be read and changed by one at a time: the night's look and the gateway are two processes, and he may press a button twice."""
        self.path.parent.mkdir(parents=True, exist_ok=True)
        with self.path.with_suffix(".lock").open("w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            kept = {"known": {}, "waiting": [], "asked_at": 0.0}
            with suppress(OSError, ValueError):
                kept |= json.loads(self.path.read_text())
            before = json.dumps(kept)
            yield kept
            if json.dumps(kept) != before:
                new = self.path.with_suffix(".new")
                new.write_text(json.dumps(kept, ensure_ascii=False))
                new.replace(self.path)

    def propose(self, what: str, text: str, order: str, now: float | None = None) -> bool:
        """``what``: names it, so that it is not proposed again for two weeks. ``order``: what the development loop is told when he agrees."""
        now, key = time.time() if now is None else now, hashlib.sha1(what.encode()).hexdigest()[:12]
        with self._open() as kept:
            if now - kept["known"].get(key, 0.0) < AGAIN_S:
                return False
            kept["known"][key] = now
            kept["waiting"].append({"key": key, "text": text, "order": order})
            return True

    def next(self, now: float | None = None) -> dict | None:
        """The one to ask him about now, if there is one and he was not asked today."""
        now = time.time() if now is None else now
        with self._open() as kept:
            if not kept["waiting"] or now - kept["asked_at"] < ASK_AGAIN_S:
                return None
            kept["asked_at"] = now
            return kept["waiting"][0]

    def decided(self, key: str) -> dict | None:
        """He has decided about it; returns it, once."""
        with self._open() as kept:
            one = next((w for w in kept["waiting"] if w["key"] == key), None)
            if one:
                kept["waiting"].remove(one)
            return one


def look(repairs: Repairs, services: tuple[str, ...] = SERVICES, read=journal, now: float | None = None) -> list[str]:
    """Once a night (``velody-growth.timer``): the most frequent new mistake of each service is laid ready for him."""
    made = []
    for service in services:
        try:
            found = errors(service, read(service))
        except (OSError, subprocess.SubprocessError) as exc:
            log.warning("no log of %s: %s", service, exc)
            continue
        for mistake, times in found.most_common():
            if times >= OFTEN and repairs.propose(mistake, f"제 안에서 같은 오류가 어제부터 {times}번 났어요. 원인을 찾아서 고쳐 볼까요? 적용하기 전에 다시 여쭤볼게요.",
                                                  f"벨로디 서버에서 되풀이되는 오류를 고쳐 줘. 어제부터 {times}번: {mistake}. 원인을 찾고 재현하는 테스트를 먼저 써 줘.", now):
                made.append(mistake)
                break
    return made


if __name__ == "__main__":  # velody-growth.timer
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(levelname)s %(message)s")
    log.info("laid ready: %s", look(Repairs()) or "nothing")
