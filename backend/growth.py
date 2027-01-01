"""How Velody gets better by being used: what he does with her cards decides which ones come, and her own mistakes become proposals to repair her.

Nothing here changes her by itself. A repair is an order for the development loop (``dev_loop.py``), which is applied only after he has pressed the button for it."""

from __future__ import annotations

import fcntl
import hashlib
import json
import time
from contextlib import contextmanager, suppress
from pathlib import Path
from typing import Callable, Iterator

LOOK_BACK_S = 30 * 86400
ENOUGH = 6  # so many cards of a kind must have been seen before anything is made of it
PUT_AWAY, KEPT = 0.5, 0.35

FOUND = Path.home() / ".local/state/velody/growth.json"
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

class Repairs:
    """What she would like to have repaired, until he has decided. One thing at a time, and at most one a day."""

    def __init__(self, path: Path = FOUND, patience: float | None = None):
        """``patience``: how many seconds to wait while another one has them; None: until it is done."""
        self.path, self.patience = path, patience

    @contextmanager
    def _open(self) -> Iterator[dict]:
        """What is kept, to be read and changed by one at a time: the night's look and the gateway are two processes, and he may press a button twice."""
        self.path.parent.mkdir(parents=True, exist_ok=True)
        with self.path.with_suffix(".lock").open("w") as lock:
            began = time.monotonic()
            while True:
                try:
                    fcntl.flock(lock, fcntl.LOCK_EX if self.patience is None else fcntl.LOCK_EX | fcntl.LOCK_NB)
                    break
                except BlockingIOError:
                    if self.patience is None or time.monotonic() - began >= self.patience:
                        raise
                    time.sleep(0.05)
            kept = {"known": {}, "waiting": [], "asked_at": 0.0}
            with suppress(OSError, ValueError):
                kept |= json.loads(self.path.read_text())
            before = json.dumps(kept)
            yield kept
            if json.dumps(kept) != before:
                new = self.path.with_suffix(".new")
                new.write_text(json.dumps(kept, ensure_ascii=False))
                new.replace(self.path)

    def propose(self, what: str, text: str, order: str, now: float | None = None, about: str = "") -> bool:
        """``what``: names it, so that it is not proposed again for two weeks. ``order``: what the development loop is told when he agrees.

        ``about``: for a proposal that may come to be untrue, what ``withdraw`` asks about."""
        now, key = time.time() if now is None else now, hashlib.sha1(what.encode()).hexdigest()[:12]
        with self._open() as kept:
            if now - kept["known"].get(key, 0.0) < AGAIN_S:
                return False
            kept["known"][key] = now
            kept["waiting"].append({"key": key, "text": text, "order": order} | ({"about": about} if about else {}))
            return True

    def withdraw(self, text: str, landed: Callable[[str], bool]) -> None:
        """Takes back what waits with ``text`` about something that ``landed`` says is done, and what else waits under its name. It may be proposed anew.

        What names nothing it is about stays: nothing shows that it is no longer true."""
        with self._open() as kept:
            done = {w["key"] for w in kept["waiting"] if w["text"] == text and "about" in w and landed(w["about"])}
            kept["waiting"] = [w for w in kept["waiting"] if w["key"] not in done]
            for key in done:
                kept["known"].pop(key, None)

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
