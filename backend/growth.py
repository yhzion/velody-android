"""How Velody gets better by being used: what he does with her cards decides which ones come, and her own mistakes become proposals to repair her.

Nothing here changes her by itself. A repair is an order for the development loop (``dev_loop.py``), which is applied only after he has pressed the button for it."""

from __future__ import annotations

import hashlib
import json
import logging
import re
import subprocess
import time
from collections import Counter
from pathlib import Path

log = logging.getLogger("velody.growth")

LOOK_BACK_S = 30 * 86400
ENOUGH = 6  # so many cards of a kind must have been seen before anything is made of it
PUT_AWAY, KEPT = 0.5, 0.35

SERVICES = ("velody-gateway", "velody-stage", "velody-stt", "velody-senses", "velody-images", "velody-vectors", "velody-bridge")
FOUND = Path.home() / ".local/state/velody/growth.json"
OFTEN = 3  # an error that has come so often since yesterday is no accident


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

_VARIES = re.compile(r"0x[0-9a-f]+|\b[0-9a-f]{8,}\b|\d+|'[^']*'|\"[^\"]*\"")


def errors(service: str, lines: list[str]) -> Counter:
    """What went wrong in a log: the last line of every traceback, and lines written as errors that have none. Numbers, names and ids are taken out, so that the same
    mistake is one."""
    found, inside = Counter(), False
    for line in lines:
        if line.startswith("Traceback"):
            inside = True
        elif inside and re.match(r"\w+(?:\.\w+)*(?:Error|Exception|Exit|Interrupt|Timeout)\b", line):
            found[f"{service}: {_VARIES.sub('…', line)[:160]}"] += 1
            inside = False
        elif not inside and re.search(r"\b(?:ERROR|CRITICAL)\b", line):
            found[f"{service}: {_VARIES.sub('…', line.split('ERROR')[-1])[:160].strip()}"] += 1
    return found


def journal(service: str, since: str = "yesterday") -> list[str]:
    done = subprocess.run(["journalctl", "--user", "-u", f"{service}.service", "--since", since, "-o", "cat", "--no-pager"], capture_output=True, text=True, errors="replace", timeout=60)
    return done.stdout.splitlines()


def proposals(found: Counter, known: dict[str, float], now: float) -> list[dict]:
    """The mistakes worth repairing that were not proposed in the last two weeks, the most frequent first."""
    out = []
    for mistake, times in found.most_common():
        key = hashlib.sha1(mistake.encode()).hexdigest()[:12]
        if times >= OFTEN and now - known.get(key, 0.0) > 14 * 86400:
            out.append({"key": key, "mistake": mistake, "times": times})
    return out


def look(memory, services: tuple[str, ...] = SERVICES, read=journal, now: float | None = None, kept: Path = FOUND) -> list[dict]:
    """Once a night (``velody-growth.timer``): the most frequent new mistake of each service becomes one suggestion, which she offers him when it is quiet."""
    now = time.time() if now is None else now
    try:
        known = json.loads(kept.read_text())
    except (OSError, ValueError):
        known = {}
    made = []
    for service in services:
        try:
            found = errors(service, read(service))
        except (OSError, subprocess.SubprocessError) as exc:
            log.warning("no log of %s: %s", service, exc)
            continue
        for one in proposals(found, known, now)[:1]:
            memory.suggest(f"제 안에서 같은 오류가 되풀이돼요. 고쳐 볼까요? ({one['mistake']})", f"어제부터 {one['times']}번")
            known[one["key"]] = now
            made.append(one)
    kept.parent.mkdir(parents=True, exist_ok=True)
    kept.write_text(json.dumps(known))
    return made


if __name__ == "__main__":  # velody-growth.timer
    import memory

    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(levelname)s %(message)s")
    for one in look(memory.Memory()):
        log.info("%d times: %s", one["times"], one["mistake"])
