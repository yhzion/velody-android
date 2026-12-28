"""Rebuild the compact store oracle from section 3, independently of the JSON fixtures."""

import re

TERM = r"`[a-z_]+`"
MOVE = (
    rf"{TERM}(?: \([^)]+\))?",
    rf"{TERM}(?:, {TERM})? or {TERM}(?: \([^)]+\))?",
    rf"{TERM} for work; effect: {TERM} or {TERM} \(7\)",
)
DEPENDS = (
    rf"{TERM} if eligible; otherwise no change",
    rf"{TERM}; {TERM} or {TERM} on payload loss \(7\); otherwise no change or rejected",
    rf"{TERM}; otherwise no change or rejected \([^)]+\)",
    rf"{TERM}, {TERM} or {TERM} \(7, 10\); otherwise no change or rejected \(7\)",
    rf"{TERM} under 7; otherwise no change or rejected \(7\)",
    rf"no change to old job; new {TERM} job or rejection \(6\.4\)",
    r"no (?:state )?change or rejected \([^)]+\)",
)
REFUSALS = {
    "approve": "not_awaiting",
    "decline": "not_awaiting",
    "resolve_applied": "not_uncertain",
    "resolve_not_applied": "not_uncertain",
    "resolve_dismiss": "not_uncertain",
    "told": "contradiction",
    "user_retry": "retry_conflict",
    "replace": None,
}
CLEARS = {
    "clear retry_at": ("retry_at",),
    "clear approval timer": ("approval_deadline",),
    "clear stop timestamps": ("stop_sent_at", "stop_escalated_at"),
    "clear waiting timers": ("retry_at",),
}
CONDITIONS = ("Idempotency", "Approval response", "Decline response", "Resolve", "First eligible", "Retry due and age")
# The compact fixture omits Q3's exception list. Keep the exception with the rule,
# not in the data being checked: it still needs its one executable default.
EXCEPTIONS = {("retry_wait", "retry_due"): "The scheduler tests the clock and age before raising retry_due; the store has only the due outcome."}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def terms(text):
    return [word[1:-1] for word in re.findall(TERM, text)]


def tables(section):
    parts = []
    lines = iter(section.splitlines())
    for title in lines:
        match = re.fullmatch(r"\*\*M([123])(?:, part (\d+))?: raised by .+\*\*", title)
        if not match:
            continue
        group = int(match[1])
        parts.append((group, int(match[2] or 1)))
        header = next((line for line in lines if line.strip()), "")
        require(header.startswith("| State | Event | Next | Raised by | Guard | First durable write ") and next(lines, "") == "|---|---|---|---|---|---|---|", f"missing matrix header after {title}")
        for line in lines:
            if not line.strip():
                break
            fields = [part.strip() for part in line.strip("|").split("|")]
            require(len(fields) == 7 and all(re.fullmatch(TERM, field) for field in fields[:2]), f"bad matrix row: {line!r}")
            yield ("gateway", "scheduler", "recovery")[group - 1], fields
    require(parts == [(group, part) for group, count in enumerate((3, 3, 4), 1) for part in range(1, count + 1)], f"unexpected matrix tables: {parts}")


def transition(event, text, guard):
    if text == "no change":
        return ("refuse", "not_applicable", []) if guard.startswith("Event not applicable") else ("stay", None, [])
    if re.fullmatch(rf"rejected \d+ {TERM}", text):
        return "refuse", terms(text)[0], []
    destinations = list(dict.fromkeys(terms(text)))
    if any(re.fullmatch(pattern, text) for pattern in MOVE):
        return "move", None, destinations
    if any(re.fullmatch(pattern, text) for pattern in DEPENDS):
        require(event in REFUSALS, f"no conditional refusal rule for {event}")
        return "depends", REFUSALS[event], destinations
    raise ValueError(f"unrecognized Next for {event}: {text!r}")


def build(section):
    states_line = re.search(r"states\.\*\* Active: (.*?) Terminal: (.*?)\. Terminal states never change\.", section)
    events_line = re.search(r"The gateway raises, for him: (.*?)\. The scheduler raises: (.*?)\. Recovery raises, from what the unit left: (.*?)\. Workers raise nothing\.", section)
    require(states_line and events_line, "missing section 3 state or event declaration")
    states = dict(zip(("active", "terminal"), map(terms, states_line.groups())))
    events = dict(zip(("gateway", "scheduler", "recovery"), map(terms, events_line.groups())))
    require(list(map(len, states.values())) == [7, 8] and list(map(len, events.values())) == [11, 9, 8], "expected 7+8 states and 11+9+8 events")
    names = states["active"] + states["terminal"]
    pairs = {(s, e) for s in names for group in events.values() for e in group}
    require(len(pairs) == 420, "section 3 must declare 15 distinct states and 28 distinct events")
    cells, conditional = [], set()
    for group, (state, event, text, who, guard, write, _) in tables(section):
        key = state[1:-1], event[1:-1]
        state, event = key
        require(key in pairs, f"unknown or repeated section 3 pair {key}")
        pairs.remove(key)
        require(who == group and event in events[group], f"{key}: wrong event source {who} in {group}")
        kind, code, dest = transition(event, text, guard)
        require(all(s in names for s in dest), f"{key}: unknown Next state in {dest}")
        # Compare the entire write text as well as the job bit consumed by expect_cell.
        job = write.startswith("Settle commit") or write == "If eligible: admission transaction (1)." or bool(re.search(r"\bJ\b", write))
        require(job or write in ("none", "Section 2 evidence only.", "A launched_at if missing."), f"{key}: unrecognized write {write!r}")
        clears = [col for phrase, cols in CLEARS.items() if phrase in write for col in cols]
        cells.append(dict(state=state, event=event, kind=kind, next=dest, code=code, clears=clears, write_text=write, writes={"job": job}))
        if (
            kind == "depends"
            or len(dest) > 1
            or " for work" in text
            or guard.startswith(CONDITIONS)
            or "otherwise section 2 evidence only" in guard
            or "otherwise no change" in guard
            or "If eligible" in write
            or "if missing" in write
        ):
            conditional.add(key)
    require(not pairs, f"uncovered section 3 pairs: {sorted(pairs)[:3]}")
    require(len(conditional) == 139, f"expected 139 conditional cells, got {len(conditional)}")
    return dict(states=states, events=events, cells=cells), conditional


def check_timers(key, entry):
    state, event = key
    out = entry["out"]
    timers = entry.get("set", {}).get("timers", {})
    required = {}
    if out.get("state") == "retry_wait":
        required["retry_at"] = (0,) if event == "never_ran" else (30, 120)
    if out.get("state") == "uncertain":
        required["uncertain_deadline"] = (604800,)
    if out.get("state") == "awaiting_user":
        required["approval_deadline"] = (1200,)
    if out.get("merged") or (event == "approve" and out.get("state") == "queued"):
        required["age_deadline"] = (3600,)
    if out.get("merged") and state == "retry_wait":
        required["retry_at"] = (0,)
    for column, seconds in required.items():
        require(type(timers.get(column)) is int and timers[column] in seconds, f"{key} [{entry['name']}]: expected set.timers.{column} in {seconds}, got {timers}")


class UnderCovered(ValueError):
    pass


def check_branches(branches, expected, conditional, out_kinds):
    cells = {(cell["state"], cell["event"]) for cell in expected["cells"]}
    states = expected["states"]["active"] + expected["states"]["terminal"]
    paths = branches["paths"]
    require(all(isinstance(paths.get(state), list) for state in states), "missing default path for a state")
    by = {}
    for entry in branches["entries"]:
        key = tuple(entry["cell"].split(" × "))
        name, path, out = entry.get("name"), entry.get("path"), entry.get("out")
        require(key in cells, f"branch {name!r}: no such cell {key}")
        probes = by.setdefault(key, {})
        require(isinstance(name, str) and name.strip() and name not in probes, f"{key}: missing or duplicate branch name {name!r}")
        require(isinstance(path, list) or isinstance(paths.get(path), list), f"{key} [{name}]: no such path {path!r}")
        require(isinstance(entry.get("default", False), bool), f"{key} [{name}]: default must be a boolean")
        require(isinstance(out, dict) and sum(k in out for k in out_kinds) == 1, f"{key} [{name}]: expected one outcome, got {out}")
        kind = next(k for k in out_kinds if k in out)
        if kind == "state":
            require(out[kind] == "=" or out[kind] in states, f"{key} [{name}]: unknown state {out[kind]!r}")
        elif kind == "code":
            require(isinstance(out[kind], str) and out[kind].strip(), f"{key} [{name}]: missing refusal code")
        else:
            require(out[kind] is True, f"{key} [{name}]: expected {kind} true")
        check_timers(key, entry)
        # Only enqueue changes its input based on the expected refusal (different body).
        probe = (path, entry.get("order"), entry.get("subject"), entry.get("args"), key[1] == "enqueue" and kind == "code")
        require(all(probe != previous for previous, _ in probes.values()), f"{key} [{name}]: repeated branch input")
        probes[name] = (probe, entry.get("default", False))
    for key in sorted(conditional):
        probes = by.get(key, {})
        if len(probes) < 2 and not EXCEPTIONS.get(key, "").strip():
            raise UnderCovered(f"{key}: conditional cell has {len(probes)} branches and no reasoned exception")
        defaults = sum(default for _, default in probes.values())
        require(defaults == 1, f"{key}: expected one default branch, got {defaults}")
    return len(by)


def check_matrix(section, matrix, branches, out_kinds):
    expected, conditional = build(section)
    cells = matrix["cells"]
    require(len(cells) == len({(c["state"], c["event"]) for c in cells}) == 420, "store_matrix.json must contain 420 distinct state/event pairs")
    for want, got in zip(expected["cells"], cells):
        if got != want or got["writes"]["job"] is not want["writes"]["job"]:
            raise ValueError(f"{want['state']} × {want['event']}: section 3 requires {want}, store_matrix.json has {got}")
    require(matrix == expected, "store_matrix.json differs from the section 3 state or event declarations")
    covered = check_branches(branches, expected, conditional, out_kinds)
    # Drop just the alternative, leaving the default and every other pair intact.
    entries = branches["entries"]
    pruned = dict(branches, entries=[e for e in entries if e["cell"] != "retry_wait × cancel" or e.get("default")])
    try:
        check_branches(pruned, expected, conditional, out_kinds)
    except UnderCovered:
        pass
    else:
        raise ValueError("accepted a pruned retry_wait × cancel with only its default branch")
    refused = sum(c["kind"] == "refuse" for c in cells)
    return (
        f"{len(cells)} pairs, {len(cells) - refused} allowed, {refused} refused; {len(conditional)} conditional cells, "
        f"{len(entries)} branch entries over {covered} cells, {len(EXCEPTIONS)} exception; pruned copy rejected"
    )
