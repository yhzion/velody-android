"""Which task of the development loop (``dev_loop.py``) new words of the boss belong to, and what he is shown of all tasks.

The mind that talks with him hands an order over; only this decides whether a task that is there takes it, a new one is
made, or he is asked. A model reads the list of tasks, and what it says is taken only when it names one of them.
"""

from __future__ import annotations

import re
from dataclasses import dataclass

import phrases

STATES = {"queued": "waiting for another task", "implementing": "being built now", "reviewing": "built, being reviewed", "awaiting_approval": "built, waits for the boss's decision",
          "failed": "gave up, its pull request is still open"}


@dataclass
class Route:
    do: str  # "join" that task, "ask" him whether to join it, or make a "new" one
    task_id: str = ""  # for "join" and "ask"; for "new": the task it has to wait for, or nothing


def _listed(tasks: list) -> str:
    return "\n".join(f"{n}. [{STATES.get(t.stage, t.stage)}] {t.request[:200]}" + "".join(f" / added: {w[:120]}" for w in t.waiting)
                     + (f" / done: {t.summary[:200]}" if t.summary else "") for n, t in enumerate(tasks, 1))


async def route(order: str, tasks: list, think_json) -> Route:
    """``tasks``: those that are not over. ``think_json``: a small model that answers in JSON."""
    if not tasks:
        return Route("new")
    found = await think_json(
        "Work on the 벨로디 app is split into tasks. Decide where the boss's new request belongs.\n"
        f"Tasks:\n{_listed(tasks)}\n\nNew request (Korean): {order}\n\n"
        'Answer {"do": "join"|"ask"|"new", "task": number or null}.\n'
        "join: it changes, corrects or extends the very thing that task is about (same screen part or same feature).\n"
        "ask: it may well belong to that task, but the boss could also mean a separate piece of work.\n"
        'new: it is about something else. Set "task" only if the new work edits the same part as that task and must be built after it.', 200)
    number = found.get("task") if isinstance(found, dict) else None
    task = tasks[number - 1] if isinstance(number, int) and 0 < number <= len(tasks) else None
    if task is None:
        return Route("new")
    do = found.get("do")
    return Route(do if do in ("join", "ask") else "new", task.id)


async def twins(tasks: list, think_json) -> dict[str, list[str]]:
    """For each task the others that want the very same thing, so that applying one closes the rest."""
    if len(tasks) < 2:
        return {}
    found = await think_json(
        "These tasks each made their own pull request. List the groups that ask for the same change, so that only one of a group "
        "should be applied. Tasks that merely touch the same screen are no group.\n"
        f"{_listed(tasks)}\n\n" 'Answer {"groups": [[numbers], ...]}; an empty list when there are none.', 300)
    result: dict[str, list[str]] = {}
    for group in (found.get("groups") or []) if isinstance(found, dict) else []:
        ids = [tasks[n - 1].id for n in group if isinstance(n, int) and 0 < n <= len(tasks)] if isinstance(group, list) else []
        for one in ids:
            result[one] = [other for other in ids if other != one]
    return result


def line(task) -> str:
    """What is to be decided, in one line: what the change does as its implementer has put it (the first sentence, without the version), else his own words."""
    told = "" if task.stage == "asked" else re.sub(r"\s*\(\d+(?:\.\d+)+\)", "", task.summary or "").strip()
    said = next(iter(phrases.sentences(told)), "") or task.request
    return said if len(said) <= 90 else said[:89].rstrip() + "…"


def proposal(task) -> list:
    """What he decides about. A change that differs in any of it is another one, and no older answer counts for it."""
    return [getattr(task, key, None) for key in ("repo", "pr_number", "branch", "round", "approval_head")] + [list(getattr(task, "said", []))]


def twins_of(task, tasks: list) -> list:
    """Those that are closed when it is applied. One that may have been merged is not among them."""
    return [t for t in tasks if t.id in task.twins and t.stage in ("awaiting_approval", "failed") and not getattr(t, "unsure", False)]


def what_is_left(task) -> str:
    """What he has to know of the review before he decides; nothing when all that it has found is mended."""
    left = getattr(task, "left", [])
    return (f"검토에서 나온 지적 {len(left)}개는 고치지 않았어요. " if left else "") + ("검토에서 지적이 나왔는데, 고쳤는지는 확인하지 못했어요. " if getattr(task, "unaccounted", False) else "")


def card_text(task, tasks: list, why: str) -> str:
    """What he reads of the first decision that waits."""
    if task.stage == "asked":
        other = next((t.request for t in tasks if t.id == task.after), "")
        return f"'{task.request[:80]}'\n'{other[:60]}' 작업에 더할까요, 따로 할까요?"
    lines = [f"'{task.request[:80]}'"]
    if task.summary:
        lines.append(task.summary)
    if getattr(task, "unsure", False):
        lines.append(task.error)
    elif why or task.stage == "failed" and task.error:
        lines.append(f"아직 적용하지 못했어요: {why or task.error}")
    if getattr(task, "unchecked", False):
        lines.append("검토하지 못한 변경이에요.")
    if told := what_is_left(task).strip():
        lines += [told, *(f"· {one}" for one in getattr(task, "left", []))]
    if task.waiting:
        lines.append("아직 담기지 않은 말: " + ", ".join(f"'{words[:60]}'" for words in task.waiting))
    if not getattr(task, "unsure", False) and (same := twins_of(task, tasks)):
        lines.append("같은 일: " + ", ".join(f"'{t.request[:40]}'" for t in same) + " (이것을 적용하면 닫아요)")
    return "\n".join(lines)
