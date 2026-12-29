"""Running cases in sealed worlds and comparing what came of them: the kept answers against the Rust (replay, renew), and today's
Python against the Rust (judge). ``check.py`` seals and calls in here."""

import collections
import hashlib
import json
import math
import os
import re
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import vary  # noqa: E402
from outside import authority, certificate  # noqa: E402
from world import OUTSIDE  # noqa: E402

PYTHON = "/usr/bin/python3"
SHARDS = 8  # worlds of one slice side by side, when one slice is judged or recorded
WORKERS = 48  # worlds side by side in a replay of all slices: the cases mostly wait for answers and ends, they do not compute
KEPT_BYTES = 400_000  # Strict upper bound in velody-world-door/tests/cases.rs, including reaches and shared lines.
LANE_S = 8.0  # a world of a replay is given about this much waiting; a slice with more gets more worlds
TOOK_S, GAVE_UP_S = 0.45, 0.6  # how far apart the two sides may be in time
TIMED = ("call ", "gave up ")  # how a difference in time alone begins
OUTCOME = ("results", "requests", "programs", "files", "took")


class World:
    def __init__(self, room: Path, tree: Path):
        self.room, self.tree = room, tree
        self.python = PYTHON
        self.kept = tree / "backend/native/velody-world-door/cases"
        authority(room / "ca")

    def command(self, shard, side, slice_name, sides):
        """One side in network, mount and process spaces of its own; ``shard`` is its folder in the room."""
        home = self.room / "home-world"
        if side == "py":
            worker = [self.python, "-B", str(HERE / "pyworker.py"), str(self.tree / "backend"), str(HERE / "slices" / f"{slice_name}.py"), str(self.room / "original/backend")]
        else:
            worker = [str(self.room / "door"), slice_name]
        other = "python" if "py" in sides else ""
        return [
            "/usr/bin/env",
            f"VELODY_WORLD_SIDE={side}",
            f"VELODY_WORLD_TREE={self.tree}",
            f"VELODY_WORLD_DOOR={self.room / 'door'}",
            f"VELODY_WORLD_OTHER={other}",
            "/usr/bin/unshare",
            "-nmpf",
            "--mount-proc",
            "--kill-child",
            "--",
            PYTHON,
            "-B",
            str(HERE / "world.py"),
            str(home),
            str(self.room),
            str(self.tree),
            "--",
            PYTHON,
            "-B",
            str(HERE / "side.py"),
            str(self.room),
            str(shard),
            str(home),
            "--",
            *worker,
        ]

    def prepare(self, cases, ports):
        """The certificates of every name, once, here, rather than in eight sides at the same time."""
        for name in {entry["host"].rsplit(":", 1)[0] for case in cases for entry in case.get("answers", []) if "host" in entry}:
            certificate(self.room / "ca", name)
        certificate(self.room / "ca", OUTSIDE)
        for case in cases:
            case.setdefault("ports", ports)


def compact(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def snapshot(value):
    """Keep the adapter's exact JSON order and types. A literal digest-shaped value must not stand for the original."""
    data = compact(value).encode()
    if len(data) <= 512 and not (isinstance(value, dict) and "$json_bytes" in value):
        return value
    return {"$json_bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def space_result(result):
    """One snapshot per yield, chain step or large prompt. Keep the event order, times and exits readable."""
    got = result.get("got")
    if isinstance(got, dict):
        got = {key: [snapshot(step) for step in value] if key in ("steps", "yields") and isinstance(value, list) else snapshot(value) for key, value in got.items()}
    elif isinstance(got, list):
        got = [[snapshot(field) for field in event] if isinstance(event, list) else snapshot(event) for event in got]
    else:
        return result
    return {**result, "got": got}


def kept_outcome(slice_name, outcome):
    """Only storage and replay use snapshots. Live comparisons and the mutation search see the full observations."""
    if slice_name == "space":
        return {**outcome, "results": [space_result(result) for result in outcome["results"]]}
    return outcome


def shareable(case):
    """The lists of a case whose entries a kept file writes once when several cases hold the same: answers of the outside, and the
    results and requests of what was done."""
    want = case.get("want", {})
    return [one for one in (case.get("answers"), want.get("results"), want.get("requests")) if one]


def load(at):
    """The cases of a file. In a kept file a line ``{"shared": key, "value": ...}`` comes before the cases that name ``key``."""
    cases, shared = [], {}
    for number, line in enumerate(at.read_text().split("\n")):  # not splitlines: a text may hold U+2028
        if line.strip():
            case = json.loads(line)
            if "shared" in case:
                shared[case["shared"]] = compact(case["value"])
                continue
            for items in shareable(case):
                items[:] = [json.loads(shared[one]) if isinstance(one, str) else one for one in items]
            case.setdefault("name", f"line{number + 1}")
            case.setdefault("calls", [{"call": case.get("call"), "args": case.get("args", []), "kwargs": case.get("kwargs", {})}])
            for key in ("call", "args", "kwargs"):
                case.pop(key, None)
            cases.append(case)
    if twice := [name for name, count in collections.Counter(case["name"] for case in cases).items() if count > 1]:
        raise ValueError(f"{at}: {twice[:5]} name more than one case; what happened is kept by name")
    return cases


def named_in(slice_name, name):
    """A JSON list the adapter names on a line of its own (``PORTS``, ``MODULES``); read as text, so that replaying needs no product
    Python."""
    adapter = (HERE / "slices" / f"{slice_name}.py").read_text()
    if not (line := re.search(rf"^{name} = (\[.*\])$", adapter, re.M)):
        raise ValueError(f"slices/{slice_name}.py has no line {name} = [...]")
    return json.loads(line[1])


def varied(cases, per_answer):
    return [one for case in cases for one in vary.variants(case, per_answer)]


class Side:
    def __init__(self, line):
        self.process = subprocess.Popen(line, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        stdin, stdout = self.process.stdin, self.process.stdout
        if stdin is None or stdout is None:
            raise RuntimeError("a side without its pipes")
        self.stdin, self.stdout = stdin, stdout

    def give(self, case):
        self.stdin.write((json.dumps(case, ensure_ascii=False) + "\n").encode())
        self.stdin.flush()

    def read(self):
        line = self.stdout.readline()
        if not line:
            raise RuntimeError(f"a side ended with {self.process.wait()}")
        return json.loads(line)

    def end(self):
        self.stdin.close()
        self.process.wait(20)


def run(world, queues, lanes, sides, workers):
    """Does every job of ``queues`` ({slice: [jobs], the last one first}); a job is given ``ask(case)``, what happened on each of
    ``sides``. ``lanes`` names a slice once per world to start for it: each worker takes the next lane, and its world does jobs of that
    slice until none are left. Returns what broke."""
    lanes, lock, broken = list(reversed(lanes)), threading.Lock(), []

    def lane(slice_name):
        running = []
        try:
            own = Path(tempfile.mkdtemp(prefix="shard", dir=world.room))
            for side in sides:
                os.makedirs(own / f"side-{side}")
                running.append(Side(world.command(own, side, slice_name, sides)))

            def ask(case):
                for side in running:
                    side.give(case)
                return [side.read() for side in running]

            while True:
                with lock:
                    if not queues[slice_name] or broken:
                        break
                    job = queues[slice_name].pop()
                job(ask)
            for side in running:
                side.end()
        except Exception as error:  # noqa: BLE001 - said below, with the rest ended
            broken.append(f"{slice_name}: {type(error).__name__}: {error}")
            for side in running:
                side.process.kill()

    def worker():
        while True:
            with lock:
                if broken or not lanes:
                    return
                slice_name = lanes.pop()
                if not queues[slice_name]:
                    continue
            lane(slice_name)

    threads = [threading.Thread(target=worker) for _ in range(min(workers, len(lanes)))]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    return broken


def outcomes(world, slices, sides, lanes, workers):
    """What happened on each side with the cases of ``slices`` ({slice: cases}), ``lanes`` ({slice: worlds}) of them side by side:
    ({slice: {case name: [outcomes]}}, what broke)."""
    found = {slice_name: {} for slice_name in slices}

    def job(slice_name, case):
        return lambda ask: found[slice_name].__setitem__(case["name"], ask(case))

    queues = {slice_name: [job(slice_name, case) for case in reversed(cases)] for slice_name, cases in slices.items()}
    broken = run(world, queues, [slice_name for slice_name in slices for _ in range(min(lanes[slice_name], len(slices[slice_name])))], sides, workers)
    return found, broken


def agent(value):
    return re.sub(r"^Python-urllib/3\.\d+$", "Python-urllib/3", value)


def asked(record):
    """What tells two requests of one host apart, whenever each of them came."""
    return record["host"], record["method"], record["path"], json.dumps(record["body"], ensure_ascii=False)


def by_service(records, unordered):
    out = {}
    for record in sorted(records, key=asked) if unordered else records:
        record = {**record, "headers": [[name, agent(value)] for name, value in record["headers"]]}
        record.pop("gave_up", None)
        out.setdefault(record["host"], []).append(record)
    return dict(sorted(out.items()))


def canonical(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=False)


def short(value):
    text = canonical(value)
    return text if len(text) <= 300 else text[:300] + "..."


def first_difference(a, b, labels, at=""):
    """Where two values part, and what stands there on each side."""
    if isinstance(a, dict) and isinstance(b, dict) and list(a) == list(b):
        for key in a:
            if canonical(a[key]) != canonical(b[key]):
                return first_difference(a[key], b[key], labels, f"{at}.{key}")
    if isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        for index, (one, other) in enumerate(zip(a, b)):
            if canonical(one) != canonical(other):
                return first_difference(one, other, labels, f"{at}[{index}]")
    return f"{at or '.'}: {labels[0]} {short(a)} | {labels[1]} {short(b)}"


def compare(old, new, unordered=False, labels=("python", "rust"), at_once=False):
    """What differs between two outcomes of one case, as words; empty when nothing does. ``at_once``: programs that the product
    starts beside one another are compared by their arguments, not by who started first."""
    said = []
    if at_once:
        old, new = ({**side, "programs": sorted(side["programs"], key=lambda run: run["argv"])} for side in (old, new))
    if canonical(old["results"]) != canonical(new["results"]):
        said.append("result " + first_difference(old["results"], new["results"], labels))
    for what, one, other in (
        ("requests", by_service(old["requests"], unordered), by_service(new["requests"], unordered)),
        ("programs", old["programs"], new["programs"]),
        ("files", old["files"], new["files"]),
    ):
        if canonical(one) != canonical(other):
            said.append(f"{what} " + first_difference(one, other, labels))
    for label, side in zip(labels, (old, new)):
        for record in side["requests"] + side["programs"]:
            if record.get("unexpected"):
                said.append(f"{label} asked what nobody expected: {short(record)}")
    order = asked if unordered else lambda record: record["host"]
    gave = [[(r["host"], r.get("gave_up")) for r in sorted(side["requests"], key=order)] for side in (old, new)]
    for (host, one), (_, other) in zip(*gave):
        if (one is None) != (other is None) and max(one or 0, other or 0) > GAVE_UP_S or one is not None and other is not None and abs(one - other) > GAVE_UP_S:
            said.append(f"gave up on {host} after: {labels[0]} {one} s | {labels[1]} {other} s")
    for index, (one, other) in enumerate(zip(old["took"], new["took"])):
        if abs(one - other) > TOOK_S:
            said.append(f"call {index} took: {labels[0]} {one} s | {labels[1]} {other} s")
    return said


def waits(case):
    """About how long a case takes: the calls of its recording, and the start of a call. A "jump" moves the clock, and the time it
    seems to have taken is none."""
    if "want" not in case:
        return 1.0
    return sum(took for call, took in zip(case.get("calls") or [case], case["want"]["took"]) if call["call"] != "jump") + 0.05


def judged(world, slices, kept):
    """``slices`` is {slice: cases}. ({slice: {case name: (old, new)}}, what broke), old being the kept answer or what today's Python
    does now."""
    sides = ("rs",) if kept else ("py", "rs")

    def pairs(some, lanes, workers):
        asked = {name: [{k: v for k, v in case.items() if k not in ("want", "reaches")} for case in cases] for name, cases in some.items()}
        found, broken = outcomes(world, asked, sides, lanes, workers)
        both = {name: {} for name in some}
        for name, cases in some.items():
            for case in cases:
                if told := found[name].get(case["name"]):
                    both[name][case["name"]] = (case["want"], kept_outcome(name, told[0])) if kept else (told[0], told[1])
        return both, broken

    def late(name, case):
        """Whether the two part in nothing but time."""
        if case["name"] not in found[name]:
            return False
        said = compare(*found[name][case["name"]], unordered=case.get("unordered", False), at_once=case.get("unordered_programs", False))
        return bool(said) and all(one.startswith(TIMED) for one in said)

    # The slowest first, so that no world is left with a long case at the end.
    slices = {name: sorted(cases, key=waits, reverse=True) for name, cases in slices.items()}
    slices = dict(sorted(slices.items(), key=lambda one: -sum(map(waits, one[1]))))
    lanes = {name: math.ceil(sum(map(waits, cases)) / LANE_S) or 1 for name, cases in slices.items()} if kept else dict.fromkeys(slices, SHARDS)
    found, broken = pairs(slices, lanes, WORKERS if kept else SHARDS)
    # A difference in time alone may come from a loaded machine: those cases are asked once more, with few beside them.
    timed = {name: again for name, cases in slices.items() if (again := [case for case in cases if late(name, case)])}
    if timed:
        again, more = pairs(timed, dict.fromkeys(timed, 1), 4)
        for name, both in again.items():
            found[name] |= both
        broken += more
    return found, broken


def differing(cases, found, labels):
    differences = {}
    for case in cases:
        name = case["name"]
        if name not in found:
            differences[name] = ["not run"]
            continue
        old, new = found[name]
        if said := compare(old, new, case.get("unordered", False), labels, case.get("unordered_programs", False)):
            differences[name] = said
    return differences


def show(differences, broken, seen):
    for name, said in list(differences.items())[:seen]:
        print(f"--- {name}")
        for one in said[:4]:
            print("   ", one[:700])
    for one in broken:
        print(one)


def kept_cases(world, slice_name):
    cases = load(world.kept / f"{slice_name}.jsonl")
    world.prepare(cases, None)
    return cases


def write_kept(at, cases):
    """The whole file or nothing: a run that is cut short leaves the old answers. What several cases hold stands once, under a name
    taken from what it says, so that a renewed file differs only where an answer does."""
    held = {}
    for case in cases:
        for items in shareable(case):
            for item in items:
                held[text] = held.get(text := compact(item), 0) + 1
    names = {text: hashlib.sha256(text.encode()).hexdigest()[:12] for text, count in held.items() if count > 1 and len(text) > 40}
    lines = [f'{{"shared":"{name}","value":{text}}}' for text, name in sorted(names.items(), key=lambda one: one[1])]
    for case in cases:
        written = json.loads(compact(case))  # a copy: the caller keeps its cases whole
        for items in shareable(written):
            items[:] = [names.get(compact(item), item) for item in items]
        lines.append(compact(written))
    data = "".join(line + "\n" for line in lines).encode()
    if len(data) >= KEPT_BYTES:
        raise ValueError(f"{at.name}: {len(data)} bytes, must be under {KEPT_BYTES}; not written")
    part = at.with_name(at.name + ".new")
    part.write_bytes(data)
    os.replace(part, at)


def replay(world, names, seen=12, renew=False):
    """Whether the Rust does with every kept case of the slices ``names`` (none: all) what is kept; ``renew`` writes what it does now
    over what differs."""
    began = time.monotonic()
    slices = {name: kept_cases(world, name) for name in names or sorted(at.stem for at in world.kept.glob("*.jsonl"))}
    found, broken = judged(world, slices, kept=True)
    green = bool(slices) and not broken
    total = differ = 0
    for name in sorted(slices):
        cases = slices[name]
        differences = differing(cases, found[name], ("kept", "rust"))
        show(differences, [], seen)
        print(f"{name}: {len(cases)} kept cases, {len(differences)} differ, waits {sum(map(waits, cases)):.0f} s")
        total, differ = total + len(cases), differ + len(differences)
        green &= bool(cases) and not differences
        if renew and differences and not broken:
            for case in cases:
                if case["name"] in differences:
                    case["want"] = {key: found[name][case["name"]][1][key] for key in OUTCOME}
            write_kept(world.kept / f"{name}.jsonl", cases)
            print(f"{name}: the answers of {len(differences)} cases are now the Rust's; look at the difference of the file")
    show({}, broken, 0)
    print(f"world: {len(slices)} slices, {total} kept cases, {differ} differ, {time.monotonic() - began:.0f} s")
    print("verdict:", "GREEN" if green else "RED")
    return green or renew and not broken


def mail_requests(calls, results):
    """The mail adapter returns the connector transcript at each explicit drain, without HTTP."""
    if len(calls) != len(results):
        return 0
    count = 0
    for call, answer in zip(calls, results, strict=True):
        if call["call"] != "calls":
            continue
        rows = answer.get("got")
        if not isinstance(rows, list):
            return 0
        for row in rows:
            match row:
                case ["ask", str() as tool, [dict(), *_]] if tool:
                    count += 1
                case _:
                    return 0
    return count


def journal_requests(case, outcome):
    """Return None for an invalid transcript. A deliberately absent journalctl supplies no positive evidence."""
    calls, scripts = case["calls"], case.get("programs", [])
    runs, answers = outcome["programs"], outcome["results"]
    if not calls or len(calls) != len(answers) or outcome["requests"]:
        return None
    available = any(entry["program"] == "journalctl" for entry in scripts)
    if len(runs) != (len(calls) if available else 0):
        return None
    for index, (call, answer) in enumerate(zip(calls, answers, strict=True)):
        if call.get("call") != "growth.journal" or call.get("kwargs") or len(call.get("args", [])) not in (1, 2):
            return None
        if not available:
            if answer != {"raises": "FileNotFoundError"}:
                return None
            continue
        service, *since = call["args"]
        argv = ["--user", "-u", f"{service}.service", "--since", *(since or ["yesterday"]), "-o", "cat", "--no-pager"]
        script = next((item for item in scripts if item["program"] == "journalctl" and all(word in argv for word in item.get("argv_has", []))), None)
        run = runs[index]
        if not script or run.get("program") != "journalctl" or run.get("argv") != argv or run.get("unexpected") or run.get("running") is not False:
            return None
        if run.get("end") != f"exit {script.get('exit', 0)}" or run.get("stdin") != "" or answer != {"got": script.get("stdout", "").splitlines()}:
            return None
    return len(runs)


def judge(world, slice_name, cases_file, words):
    options = dict(word.split("=", 1) if "=" in word else (word, "") for word in words)
    cases = load(cases_file)
    if only := options.get("only"):
        cases = [case for case in cases if any(call["call"] in only.split(",") for call in case["calls"])]
    recorded = len(cases)
    if "recorded" not in options:
        cases += varied(cases, int(options.get("vary", 45)))
    world.prepare(cases, named_in(slice_name, "PORTS"))
    began = time.monotonic()
    found, broken = judged(world, {slice_name: cases}, kept=False)
    found = found[slice_name]
    differences = differing(cases, found, ("python", "rust"))
    show(differences, broken, int(options.get("seen", 12)))
    requests = sum(len(old["requests"]) for old, _ in found.values())
    if slice_name == "mail":
        requests = sum(mail_requests(case["calls"], found[case["name"]][0]["results"]) for case in cases if case["name"] in found)
    elif slice_name == "growth":
        requests = 0
        for case in cases:
            if case["name"] not in found:
                continue
            count = journal_requests(case, found[case["name"]][0])
            if count is None:
                print(f"{case['name']}: invalid journal transcript")
                return False
            requests += count
    raised = sum(any("raises" in result for result in old["results"]) for old, _ in found.values())
    print(
        f"{slice_name}: {len(cases)} cases ({recorded} recorded, {len(cases) - recorded} varied), {requests} requests of the old side, "
        f"{raised} cases that raise, {len(differences)} differ, {time.monotonic() - began:.0f} s"
    )
    green = not differences and not broken and requests > 0 and len(found) == len(cases)
    print("verdict:", "GREEN" if green else "RED")
    return green
