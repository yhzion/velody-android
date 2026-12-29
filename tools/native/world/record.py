"""Writes the kept cases of a slice from today's Python: of all cases and their variants the few that notice as much as all. What
notices is measured: the Python is changed in one place at a time (only the functions ``ported.toml`` names under ``outside``), and
for each change some cases that answer otherwise are sought."""

import ast
import collections
import json
import re
import time
import tomllib

import judge

BYTES, WAITS_S = 396_000, 180.0  # filled up to here; a kept slice weighs under 400 kB and its calls take under 100 s together
SECOND = 15_000  # a second of replay weighs as much as these many bytes
LONGEST_S = 35.0  # the longest one kept case may wait: a client that gives up after half a minute, not after a whole one
TRIES = 100  # cases tried for one change before it counts as unnoticed
SEEK_S = 90.0  # and no case is begun for a change this long after the first: a change that hangs what it runs would be hours
FAILS = ("500", "not-json", "cut", "silent")  # ways of vary.py of which every service of every call keeps one
RULES = [
    (r"(?<![<>=!])<(?![<=])", "<="),
    (r"<=", "<"),
    (r"(?<![<>=!-])>(?![>=])", ">="),
    (r">=", ">"),
    (r"==", "!="),
    (r"!=", "=="),
    (r"\band\b", "or"),
    (r"\bor\b", "and"),
    (r"\bnot\b ", ""),
    (r"\+ 1\b", "+ 2"),
    (r"- 1\b", "- 2"),
    (r"\b0\b", "1"),
    (r"\b1\b", "0"),
    (r"\[0\]", "[-1]"),
    (r"\bmin\(", "max("),
    (r"\bmax\(", "min("),
    (r"\bTrue\b", "False"),
    (r"\bFalse\b", "True"),
    (r" \+ ", " - "),
    (r" - ", " + "),
    (r" \* ", " / "),
    (r"\bbreak\b", "continue"),
]


def functions_of(source):
    """{qualified name: its lines} of every function and method of a module."""
    found = {}

    def walk(node, above):
        for child in ast.iter_child_nodes(node):
            if isinstance(child, (ast.FunctionDef, ast.AsyncFunctionDef)):
                found[above + child.name] = range(child.lineno, (child.end_lineno or child.lineno) + 1)
            walk(child, f"{above}{child.name}." if isinstance(child, ast.ClassDef) else above)

    walk(ast.parse(source), "")
    return found


def mutants(source, lines):
    """(line, the source with one place of that line changed), for every change that still compiles."""
    rows = source.splitlines(keepends=True)
    for number in sorted(lines):
        code = rows[number - 1].split("  # ")[0]
        if code.lstrip().startswith(("#", '"""')):
            continue
        for pattern, instead in RULES:
            for match in re.finditer(pattern, code):
                row = rows[number - 1]
                changed = "".join([*rows[: number - 1], row[: match.start()] + instead + row[match.end() :], *rows[number:]])
                try:
                    compile(changed, "mutant", "exec")
                except SyntaxError:
                    continue
                yield number, changed


def noticed(old, new, case):
    said = judge.compare(old, new, case.get("unordered", False), at_once=case.get("unordered_programs", False))
    return any(not one.startswith(judge.TIMED) for one in said)


def waits(cases, names):
    return sum(judge.waits(cases[name]) for name in names)


def choose(cases, killers, reaches, wanted):
    # A case that waits longer than this by itself would be the replay: those are judged (--judge), not kept.
    cases = {name: case for name, case in cases.items() if judge.waits(case) <= LONGEST_S}
    killers = [[name for name in found if name in cases] for found in killers]
    # What a case weighs in the kept file, exactly as ``judge.write_kept`` writes it: what is its own, and each thing it may share,
    # which is written where it stands when one case alone holds it. Only the first case that enters a function names it.
    own, items = {}, {}
    for name, case in cases.items():
        items[name] = collections.Counter(judge.compact(item) for one in judge.shareable(case) for item in one)
        whole = len(judge.compact({**case, "reaches": []}).encode()) + 1
        own[name] = whole - sum(len(text.encode()) * count for text, count in items[name].items())
    size = {name: own[name] + sum(len(text.encode()) * count for text, count in items[name].items()) for name in cases}
    held, weighed = collections.Counter(), [0]

    def written(text, count):
        """The bytes of a thing that stands ``count`` times."""
        length = len(text.encode())
        return length * count if count < 2 or len(text) <= 40 else length + 36 + 14 * count

    def more(name):
        """By how much the file grows with this case."""
        return own[name] + sum(written(text, held[text] + count) - written(text, held[text]) for text, count in items[name].items())

    def take(name):
        weighed[0] += more(name)
        held.update(items[name])
        keep.add(name)

    cost = {name: size[name] + SECOND * sum(case["want"]["took"]) for name, case in cases.items()}
    keep = set()
    # Cases marked "keep" where they are made: for what no change of the Python can show (a limit, a rounding, a caller who leaves).
    for name, case in cases.items():
        if case.get("keep") and "#" not in name:
            take(name)
    # Every function of the slice that any case enters.
    for function in sorted(wanted):
        entering = [name for name in cases if function in reaches[name]]
        if entering and not keep.intersection(entering):
            take(min(entering, key=cost.__getitem__))
    # The lightest case of every call for each kind of answer it gives.
    kinds = {}
    for name in sorted(cases, key=cost.__getitem__):
        for call, result in zip(cases[name]["calls"], cases[name]["want"]["results"]):
            kinds.setdefault((call["call"], result.get("raises", "got")), name)
    for name in kinds.values():
        if name not in keep:
            take(name)
    # Each way a service can fail, for each call and service: a change that only takes an error differently changes no line that could
    # have been mutated in the Python.
    failing = {}
    for name in sorted(cases, key=cost.__getitem__):
        index, _, way = name.partition("#")[2].partition(":")
        if way in FAILS:
            failing.setdefault((cases[name]["calls"][0]["call"], cases[name]["answers"][int(index)]["host"], way), name)
    for name in failing.values():
        if name not in keep:
            take(name)
    # A case for every change that is noticed, the ones that notice the most for their weight first.
    still = [set(found) for found in killers if found and not keep.intersection(found)]
    while still:
        gain = {}
        for found in still:
            for name in found:
                gain[name] = gain.get(name, 0) + 1
        best = max(gain, key=lambda name: (gain[name] / cost[name], name))
        take(best)
        still = [found for found in still if best not in found]
    # Then, while there is room: what was made by hand, the lightest first however long it waits (a case that waits was made for that),
    # and one of each way an answer was varied.
    ways = {}
    for name in sorted(cases, key=cost.__getitem__):
        way = re.sub(r"json\d+:.*?=", "json=", name.partition("#")[2].partition(":")[2])
        ways.setdefault((cases[name]["calls"][0]["call"], way), name)
    for name in [*sorted((name for name in cases if "#" not in name), key=size.__getitem__), *sorted(ways.values(), key=cost.__getitem__)]:
        if name not in keep and waits(cases, keep | {name}) <= WAITS_S and weighed[0] + more(name) <= BYTES:
            take(name)
    return [name for name in cases if name in keep], weighed[0]


def record(world, slice_name, cases_file):
    cases = judge.load(cases_file)
    cases += judge.varied(cases, 45)
    for case in cases:
        case.pop("vary", None)
    world.prepare(cases, judge.named_in(slice_name, "PORTS"))
    lanes = {slice_name: judge.SHARDS}
    found, broken = judge.outcomes(world, {slice_name: [{**case, "trace": True} for case in cases]}, ("py",), lanes, judge.SHARDS)
    found = found[slice_name]
    if broken or len(found) != len(cases):
        judge.show({}, broken or [f"{len(cases) - len(found)} cases were not run"], 0)
        return False
    modules = judge.named_in(slice_name, "MODULES")
    ported = tomllib.loads((world.tree / "backend/native/ported.toml").read_text())
    wanted, changes, traced = set(), [], {}
    # Parts and functions whose cases are not in the repository yet.
    not_yet = set(json.loads((world.tree / "tools/native/world/not_yet.json").read_text()))
    for module in modules:
        at = ported[module].get("file", f"backend/{module}.py").removeprefix("backend/")
        traced[at.removesuffix(".py").replace("/", ".")] = module  # the trace names a module by its file
        archived = world.room / "original/backend" / at
        source = (archived if archived.is_file() else world.tree / "backend" / at).read_text()
        functions = functions_of(source)
        lines = set()
        outside = ported[module].get("outside", [])
        for function in outside:
            if module in not_yet or f"{module}.{function}" in not_yet:
                continue
            wanted.add(f"{module}.{function}")
            lines.update(functions[function])
        if not outside:  # nothing of it reaches outside by itself: what notices a change of it is sought all the same
            for function in ported[module].get("functions", []):
                lines.update(functions[function])
        changes += [(module, at, number, changed) for number, changed in mutants(source, lines)]
    reaches, ran, by_name = {}, {}, {}
    for case in cases:
        (outcome,) = found[case["name"]]
        case["want"] = {key: outcome[key] for key in judge.OUTCOME}
        by_name[case["name"]] = case
        case["reaches"] = []  # it weighs in the kept file, too
        # What a function makes inside (a closure, a comprehension) counts as the function itself.
        for function in sorted({function.partition(".<")[0] for function in outcome.get("reaches", [])}):
            for prefix, module in traced.items():
                if function.startswith(prefix + "."):
                    case["reaches"].append(module + function[len(prefix) :])
        reaches[case["name"]] = case["reaches"]
        for line in outcome.get("lines", []):
            prefix, _, number = line.partition(":")
            if prefix in traced:
                ran.setdefault(f"{traced[prefix]}:{number}", []).append(case["name"])
    weight = {name: len(json.dumps(case)) + SECOND * sum(case["want"]["took"]) for name, case in by_name.items()}
    killers = [[] for _ in changes]

    def job(index, module, at, number, changed):
        def seek(ask):
            # A line that goes on from the one before is not told apart by the trace: the nearest one that ran stands for it.
            near = next((ran[f"{module}:{n}"] for n in range(number, number - 6, -1) if f"{module}:{n}" in ran), [])
            began = time.monotonic()
            for name in sorted(near, key=weight.__getitem__)[:TRIES]:
                if time.monotonic() - began > SEEK_S:
                    break
                case = by_name[name]
                (new,) = ask({**{k: v for k, v in case.items() if k != "want"}, "mutant": [at, changed]})
                if noticed(case["want"], new, case):
                    killers[index].append(name)
                    if len(killers[index]) == 3:
                        break

        return seek

    queue = [job(i, *change) for i, change in enumerate(changes)]
    broken = judge.run(world, {slice_name: queue[::-1]}, [slice_name] * judge.SHARDS, ("py",), judge.SHARDS)
    if broken:
        judge.show({}, broken, 0)
        return False
    # Weigh the representation that replay compares, but check repeatability against the full first run.
    for case in cases:
        case["want"] = judge.kept_outcome(slice_name, case["want"])
    # What is chosen is run once more, with few beside them: the Python has to do the same twice, or the case is left out and the
    # others are chosen anew. A call keeps the shorter of its two times, the one a loaded machine has added least to.
    wavering = set()
    while True:
        steady = {name: case for name, case in by_name.items() if name not in wavering}
        names, weight_kept = choose(steady, [[name for name in found if name in steady] for found in killers], reaches, wanted)
        again, broken = judge.outcomes(world, {slice_name: [{k: v for k, v in by_name[name].items() if k != "want"} for name in names]}, ("py",), {slice_name: 4}, 4)
        again = again[slice_name]
        unstable = {}
        for name in names:
            case = by_name[name]
            if told := again.get(name):
                first = found[name][0]
                if noticed(first, told[0], case):
                    unstable[name] = judge.compare(first, told[0], case.get("unordered", False), ("first", "again"), case.get("unordered_programs", False))
                case["want"]["took"] = [min(pair) for pair in zip(case["want"]["took"], told[0]["took"])]
            else:
                unstable[name] = ["not run again"]
        if broken or not unstable:
            break
        judge.show({name: ["the Python does not do the same twice: not kept", *said] for name, said in unstable.items()}, [], 4)
        wavering |= set(unstable)
    chosen = [by_name[name] for name in names]
    # A function that a kept case of another slice enters is guarded, too: ``cargo test`` asks for one such case in all.
    elsewhere = set()
    for other in world.kept.glob("*.jsonl"):
        if other.stem != slice_name:
            elsewhere.update(function for case in judge.load(other) for function in case["reaches"])
    named = set()
    for case in chosen:
        case["reaches"] = [function for function in case["reaches"] if function not in named]
        named.update(case["reaches"])
    missed = sorted(wanted - named - elsewhere)
    lost = sorted(name for name, case in by_name.items() if case.get("keep") and "#" not in name and name not in names)
    print(
        f"{slice_name}: {len(chosen)} of {len(cases)} cases kept, {weight_kept} bytes, waits {waits(by_name, names):.0f} s; "
        f"{sum(map(bool, killers))} of {len(changes)} changes of the Python are noticed by some case; {len(wavering)} left out as not the same twice"
    )
    # A kept case is replayed from any folder: one that holds this tree's path is red everywhere else.
    placed = sorted(case["name"] for case in chosen if str(world.tree) in judge.compact(case))
    if missed or lost or placed or weight_kept > BYTES or waits(by_name, names) > 200 or broken:
        judge.show({}, broken, 0)
        if placed:
            print(f"cases that hold the path of this tree: {placed[:8]}")
        if lost:
            print(f"cases marked keep wait too long or do not do the same twice: {lost}")
        print("not written:", f"{len(missed)} functions under outside are entered by no kept case {missed}" if missed else "see above")
        return False
    world.kept.mkdir(exist_ok=True)
    judge.write_kept(world.kept / f"{slice_name}.jsonl", chosen)
    return judge.replay(world, [slice_name])
