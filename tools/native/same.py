"""Judges a port: the old Python (from git, by revision) against the wrapper over Rust, on cases and on variations.

    python3 tools/native/same.py [--cases CASES.jsonl] [--all | --sweep] [--git REPO] [--new TREE/backend]

The header names the file, import name and mapping of dotted call names to old revisions. The remaining lines are calls:
{"call": "memory.is_secret", "args": [...], "kwargs": {...}}. Arguments can use the "$make" objects defined below.

Each function is judged in separate processes against its own revision, imported from the whole git tree. Compare values, types,
exceptions and arguments; require each old branch line to run. The default runs a small, fixed sample per function. --all runs all
odd-character variations plus the configured random cases; --sweep compares configured string forms at every Unicode code point.
In sweep forms, {} stands for the code point. Exit 1 for a mismatch, 2 if a side cannot be asked.
Use --prepare --history DIR to extract and build old checkouts ahead of the timed runs that use --history DIR.
"""

from __future__ import annotations

import argparse
import ast
import copy
import importlib
import json
import os
import random
import re
import struct
import subprocess
import sys
import tempfile
from itertools import islice
from pathlib import Path
from typing import Any, Callable, cast

# Characters that tell regex engines apart: Python's \s has U+001C..U+001F and the regex crate's has not; Python's \w takes no
# combining mark and no join control, and the crate's does; Python's (?i) takes İ for i, and the crate's does not.
ODD = (" \t\n\r\f\v\x1c\x1d\x1e\x1f\x85\xa0\u1680\u2000\u200a\u2028\u2029\u202f\u205f\u3000"
       "비밀번호가힣ㄱ\u0301\u0345\u200c\u200d\u212a\u017f\u0130\u0131\uff10\uff21٣\U0001f600\ufeff\ud800\udfff")
TOKEN = re.compile(r"[A-Za-z]{2,}|[가-힣]+")
LETTERS = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_:='\"[](),.!"


class Boom(Exception):
    """Raised by the made objects below; no product code raises it."""


def make(spec: dict):
    """The object a case asks for with {"$make": ...}."""
    kind = spec["$make"]
    if kind == "int":
        return 10 ** spec["digits"]
    if kind == "bytes":
        return spec["text"].encode()
    if kind == "falsy_str":  # a text that is not true
        return type("Falsy", (str,), {"__bool__": lambda self: False})(spec["text"])
    if kind == "str_raiser":
        return type("Raiser", (), {"__str__": lambda self: (_ for _ in ()).throw(Boom("str"))})()
    if kind == "bool_raiser":
        return type("Raiser", (), {"__bool__": lambda self: (_ for _ in ()).throw(Boom("bool"))})()
    if kind == "long":  # a very long text, with something in the middle or at the end
        return spec["text"] * spec["times"] + spec.get("then", "") + spec["text"] * spec.get("after", 0)
    if kind == "str_sub":  # a str whose __str__ says something else
        return type("Sub", (str,), {"__str__": lambda self: spec["text"]})(spec["of"])
    raise ValueError(f"no such maker: {kind}")


def describe(value, depth=0):
    """A canonical, JSON-safe picture of a value: its type and everything one can see of it."""
    if depth > 12:
        return ["deep"]
    if value is None or isinstance(value, bool):
        return [type(value).__name__, value]
    if isinstance(value, int):
        return ["int", str(value) if value.bit_length() < 13000 else hex(value)]  # Python will not make text of a longer one
    if isinstance(value, float):
        return ["float", "nan" if value != value else struct.pack("<d", value).hex()]
    if isinstance(value, str):
        return ["str", value]
    if isinstance(value, (bytes, bytearray)):
        return [type(value).__name__, value.hex()]
    if isinstance(value, re.Pattern):
        return ["re.Pattern", value.pattern, value.flags]
    if isinstance(value, BaseException):
        return ["exc", type(value).__module__, type(value).__qualname__, [c.__qualname__ for c in type(value).__mro__], str(value),
                describe(list(value.args), depth + 1), not isinstance(value, Exception)]
    if isinstance(value, type):
        return ["type", value.__module__, value.__qualname__, [f"{c.__module__}.{c.__qualname__}" for c in value.__mro__]]
    if isinstance(value, dict):
        items = sorted(([describe(k, depth + 1), describe(v, depth + 1)] for k, v in value.items()), key=lambda item: json.dumps(item[0]))
        return ["dict", items]
    if isinstance(value, (set, frozenset)):
        return [type(value).__name__, sorted((describe(v, depth + 1) for v in value), key=json.dumps)]
    if isinstance(value, (list, tuple)):
        name = type(value).__name__ if type(value) in (list, tuple) else f"{type(value).__module__}.{type(value).__qualname__}"
        picture = [name, [describe(v, depth + 1) for v in value]]
        if (fields := getattr(value, "_fields", None)) is not None:
            picture.append([str(f) for f in fields])
        return picture
    if callable(value):
        return ["callable", getattr(value, "__module__", ""), getattr(value, "__qualname__", type(value).__qualname__)]
    own = vars(value) if hasattr(value, "__dict__") else None
    return ["object", f"{type(value).__module__}.{type(value).__qualname__}", describe(own, depth + 1) if own is not None else repr(value)]


def arguments(case: dict) -> tuple[list, dict]:
    """Fresh arguments for one call: a made object anew every time."""
    return [make(a) if isinstance(a, dict) and "$make" in a else copy.deepcopy(a) for a in case.get("args", [])], \
        {k: make(v) if isinstance(v, dict) and "$make" in v else copy.deepcopy(v) for k, v in case.get("kwargs", {}).items()}


# The asker: this file with --ask, in a process of its own for each side.


class Watch:
    """Lines and branch ways run in one file, through sys.monitoring (Python 3.12+)."""

    TOOL = 3

    def __init__(self, path: str):
        self.path, self.lines, self.ways, self.seen, self.offsets = path, set(), {}, set(), {}
        events = sys.monitoring.events
        sys.monitoring.use_tool_id(self.TOOL, "same")
        sys.monitoring.set_events(self.TOOL, events.PY_START)
        sys.monitoring.register_callback(self.TOOL, events.PY_START, self.start)
        sys.monitoring.register_callback(self.TOOL, events.LINE, lambda code, line: self.lines.add(line))
        sys.monitoring.register_callback(self.TOOL, events.BRANCH, self.branch)

    def start(self, code, offset):
        if code.co_filename == self.path and code.co_firstlineno not in self.seen:
            self.seen.add(code.co_firstlineno)
            sys.monitoring.set_local_events(self.TOOL, code, sys.monitoring.events.LINE | sys.monitoring.events.BRANCH)

    def branch(self, code, offset, destination):
        if code not in self.offsets:
            self.offsets[code] = {at: line for at, _, line in code.co_lines() if line is not None}
        before = [entry for entry in self.offsets[code].items() if entry[0] <= offset]  # the line of the last instruction that has one
        if before:
            self.ways.setdefault(str(max(before)[1]), set()).add(destination)


def import_from(backend: Path, module: str):
    sys.path[:0] = [str(backend), str(backend / "stage"), str(backend / "skills")]
    return importlib.import_module(module)


def resolve(imported, module: str, call: str) -> Callable[..., Any]:
    thing: Any = imported
    for part in call.removeprefix(module + ".").split("."):
        thing = getattr(thing, part)
    return cast(Callable[..., Any], thing)


def ask(backend: Path, module: str, cases_file: Path, old: str | None) -> int:
    watch = Watch(old) if old else None
    imported = import_from(backend, module)
    out = sys.stdout
    for case in (json.loads(line) for line in cases_file.read_text().splitlines() if line.strip()):
        if "call" not in case:
            continue
        args, kwargs = arguments(case)
        before = [describe(args), describe(kwargs)]
        thing = resolve(imported, module, case["call"])
        try:
            answer = ["ok", describe(thing(*args, **kwargs))]
        except BaseException as exc:  # PanicException is one: the port's own failure
            answer = ["exc", describe(exc)]
        kept = before == [describe(args), describe(kwargs)]
        out.write(json.dumps({"i": case["i"], "answer": answer, "args_kept": kept}, ensure_ascii=True) + "\n")
    out.flush()
    if watch:
        sys.monitoring.free_tool_id(watch.TOOL)
    out.write(json.dumps({"end": {"lines": sorted(watch.lines), "ways": {k: sorted(v) for k, v in watch.ways.items()}} if watch else {}}) + "\n")
    return 0


def ask_sweep(backend: Path, module: str, call: str, forms: list[str]) -> int:
    """One byte per answer, in the same code point/form order on both sides."""
    function = resolve(import_from(backend, module), module, call)
    shapes = [form.split("{}") for form in forms]
    result = bytearray()
    for point in range(0x110000):
        char = chr(point)
        for shape in shapes:
            answer = function(char.join(shape))
            if type(answer) is not bool:
                raise TypeError(f"{call} at U+{point:04X} did not return bool")
            result.append(answer)
    sys.stdout.buffer.write(result)
    return 0


# The judge.


def patterns_of(source: str) -> list[tuple[str, int]]:
    """Every literal given to re.compile in the old file, with its flags: what the variations are made of and what is counted."""
    found = []
    for node in ast.walk(ast.parse(source)):
        if isinstance(node, ast.Call) and node.args and isinstance(node.args[0], ast.Constant) and isinstance(node.args[0].value, str):
            name = node.func.attr if isinstance(node.func, ast.Attribute) else getattr(node.func, "id", "")
            if name == "compile":
                flags = 0
                for extra in node.args[1:]:
                    for part in getattr(extra, "attr", "").lower().split("_"):
                        flags |= {"ignorecase": re.IGNORECASE, "multiline": re.MULTILINE, "dotall": re.DOTALL}.get(part, 0)
                found.append((node.args[0].value, flags))
    return found


def functions_of(source: str) -> dict[str, ast.FunctionDef | ast.AsyncFunctionDef]:
    """The functions and methods of the old file, by their dotted names below the module."""
    found = {}

    def walk(body, prefix):
        for node in body:
            if isinstance(node, ast.ClassDef):
                walk(node.body, f"{prefix}{node.name}.")
            elif isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
                found[f"{prefix}{node.name}"] = node

    walk(ast.parse(source).body, "")
    return found


def branch_lines(function: ast.FunctionDef | ast.AsyncFunctionDef) -> list[int]:
    """The lines on which the old function decides something."""
    lines = set()
    for node in ast.walk(function):
        if isinstance(node, ast.match_case):
            lines.add(node.pattern.lineno)
        elif isinstance(node, (ast.If, ast.IfExp, ast.For, ast.AsyncFor, ast.While, ast.BoolOp, ast.Try, ast.TryStar)):
            lines.add(node.lineno)
        elif isinstance(node, ast.comprehension):
            lines.update(test.lineno for test in node.ifs)
    return sorted(lines)


def str_slots(cases: list[dict]):
    """Every text given to a call: (case, where it stands, text)."""
    for case in cases:
        for where, value in enumerate(case.get("args", [])):
            if type(value) is str:
                yield case, ("args", where), value
        for key, value in case.get("kwargs", {}).items():
            if type(value) is str:
                yield case, ("kwargs", key), value


def with_value(case: dict, slot, value) -> dict:
    """The case with ``value`` in the place of the old one; ``i`` is set by the caller."""
    other = copy.deepcopy(case)
    (other["args"] if slot[0] == "args" else other["kwargs"])[slot[1]] = value
    return other


def mutate(text: str, rng, alphabet: list[str], pieces: list[str]) -> str:
    for _ in range(rng.randint(1, 3)):
        kind = rng.random()
        if kind < 0.25 and text:
            at = rng.randrange(len(text))
            text = text[:at] + text[at + 1:]
        elif kind < 0.6:
            at = rng.randrange(len(text) + 1)
            text = text[:at] + rng.choice(alphabet) + text[at:]
        elif kind < 0.8 and text:
            at = rng.randrange(len(text))
            text = text[:at] + rng.choice(alphabet) + text[at + 1:]
        elif kind < 0.9 and text:
            at = rng.randrange(len(text))
            text = text[:at] + text[at].swapcase() + text[at + 1:]
        else:
            text = "".join(rng.choice(pieces + list(ODD) + ["", " ", "-", "_", ":"]) for _ in range(rng.randint(0, 7)))
    return text


def other_value(rng, texts: list[str], big: int):
    """An argument of another type than str, or one of the made objects."""
    if rng.random() < 0.4:
        return rng.choice([{"$make": "int", "digits": big + rng.randint(0, 50)}, {"$make": "falsy_str", "text": rng.choice(texts) if texts else "sk-abcd"},
                           {"$make": "str_raiser"}, {"$make": "bool_raiser"}, {"$make": "str_sub", "of": "plain", "text": rng.choice(texts) if texts else "ghp_abcd"},
                           {"$make": "bytes", "text": rng.choice(texts) if texts else "sk-abcd"}])
    return rng.choice([None, True, False, 0, 1, -1, rng.randint(-10**6, 10**6), 3.5, [], {}, "", "x" * rng.randint(1000, 3000), [texts[0]] if texts else []])


def variations(cases: list[dict], source: str, seed: int, count: int, big: int, full: bool) -> tuple[list[dict], int]:
    """Vary each function's first 30 short text slots, then generate seeded random calls."""
    texts = [text for _, _, text in str_slots(cases)]
    pieces = sorted({piece for pattern, _ in patterns_of(source) for piece in TOKEN.findall(pattern)} | {piece for text in texts for piece in TOKEN.findall(text)} - {""})
    alphabet = sorted({ch for text in texts for ch in text} | set(ODD) | set(LETTERS))
    slots = [(case, slot, text) for case, slot, text in str_slots(cases) if len(text) <= 200]
    short = [(case, slot, text) for case, slot, text in slots if len(text) <= 60][:30]
    total = sum((2 * len(text) + 1) * len(ODD) for _, _, text in short)
    rng = random.Random(seed)
    sample = range(total) if full else set(rng.sample(range(total), min(total, 600)))
    out = []
    i = 0
    for case, slot, text in short:
        for odd in ODD:
            for at in range(2 * len(text) + 1):
                if i in sample:
                    pos, replace = divmod(at, 2)
                    out.append(with_value(case, slot, text[:pos] + odd + text[pos + replace:]))
                i += 1
    odd = len(out)
    rng.seed(seed)
    for _ in range(count):
        if slots and rng.random() < 0.85:
            case, slot, text = rng.choice(slots)
            out.append(with_value(case, slot, mutate(text, rng, alphabet, pieces)))
        else:
            case = rng.choice(cases)
            if case.get("args"):
                out.append(with_value(case, ("args", rng.randrange(len(case["args"]))), other_value(rng, texts, big)))
            elif case.get("kwargs"):
                out.append(with_value(case, ("kwargs", rng.choice(list(case["kwargs"]))), other_value(rng, texts, big)))
    for n, case in enumerate(out):
        case["i"] = len(cases) + n
    return out, odd


def short_texts(cases: list[dict]):
    """The strings that can contribute to pattern coverage."""
    for case in cases:
        args, kwargs = arguments(case)
        for value in args + list(kwargs.values()):
            try:
                text = str(value)
            except (Boom, ValueError):  # the deliberate raising objects and oversized integers
                continue
            if len(text) <= 200:  # longer ones can make a lazy pattern take ages
                yield text


def reached(source: str, cases: list[dict]) -> list[list]:
    texts = list(islice(short_texts(cases), 60_000))
    compiled = [(re.compile(pattern, flags), flags) for pattern, flags in patterns_of(source)]
    return [[p.pattern, flags, sum(bool(p.search(text)) for text in texts)] for p, flags in compiled]


def old_tree(git: Path, revision: str, folder: Path) -> Path:
    """Extract the whole historical checkout; imports may need non-Python files anywhere in it."""
    folder.mkdir(parents=True)
    archive = subprocess.run(["git", "-C", str(git), "archive", revision], stdin=subprocess.DEVNULL, capture_output=True, check=True, timeout=60)
    subprocess.run(["tar", "-x", "-C", str(folder)], input=archive.stdout, check=True, timeout=60)
    if (builder := folder / "tools/native/build.sh").is_file():
        subprocess.run(["bash", str(builder)], cwd=folder, stdin=subprocess.DEVNULL, check=True, timeout=600)
    return folder / "backend"


def ask_side(python: str, backend: Path, module: str, cases_file: Path, old: Path | None) -> tuple[list[dict], dict]:
    argv = [python, __file__, "--ask", str(backend), module, str(cases_file), str(old) if old else "-"]
    done = run_side(argv, backend, timeout=120)
    lines = [json.loads(line) for line in done.stdout.splitlines() if line.strip()]
    if not lines or "end" not in lines[-1]:
        raise ValueError(f"{backend}: no end of answers")
    return lines[:-1], lines[-1]["end"]


def run_side(argv: list[str], backend: Path, timeout: int):
    env = {key: value for key, value in os.environ.items() if key != "PYTHONPATH"}
    return subprocess.run(argv, cwd=backend, env=env, stdin=subprocess.DEVNULL, capture_output=True, check=True, timeout=timeout)


def difference(old: dict, new: dict) -> str:
    for key in ("i", "answer", "args_kept"):
        if old.get(key) != new.get(key):
            left, right = json.dumps(old.get(key), ensure_ascii=True), json.dumps(new.get(key), ensure_ascii=True)
            at = next((n for n, (x, y) in enumerate(zip(left, right)) if x != y), 0)
            return f"{key}: old {left[max(0, at - 40):at + 200]} | new {right[max(0, at - 40):at + 200]}"
    return ""


def judge(args, file: Path, head: dict, call: str, cases: list[dict], old: Path, scratch: Path) -> bool:
    """True when this function agrees and all its historical branch lines ran."""
    path = old.parent / head["file"]
    source = path.read_text()
    function = python_function(head, call, source)
    for n, case in enumerate(cases):
        case["i"] = n
    seed = args.seed if args.seed is not None else head.get("seed", 20261227)
    count = args.random if args.random is not None else head.get("random", 20_000) if args.all else 300
    varied, odd = variations(cases, source, seed, count, args.big, args.all)
    all_cases = cases + varied
    case_file = scratch / "calls.jsonl"
    case_file.write_text("".join(json.dumps(case, ensure_ascii=True) + "\n" for case in all_cases))
    old_answers, old_end = ask_side(args.python, old, head["module"], case_file, path)
    new_answers, _ = ask_side(args.python, args.new, head["module"], case_file, None)

    wrong = [(a.get("i"), diff) for a, b in zip(old_answers, new_answers) if (diff := difference(a, b))]
    if len(old_answers) != len(new_answers) or len(old_answers) != len(all_cases):
        wrong.append((None, f"answers: old {len(old_answers)}, new {len(new_answers)}, cases {len(all_cases)}"))
    fatal = [b["i"] for b in new_answers if b["answer"][0] == "exc" and b["answer"][1][-1]]
    ways, ran = old_end.get("ways", {}), set(old_end.get("lines", []))
    branch = branch_lines(function)
    never = [n for n in branch if n not in ran]
    both = sum(len(ways.get(str(n), [])) >= 2 for n in branch)
    branches = {call: {"lines": len(branch), "run": len(branch) - len(never), "both": both, "never": never}}
    print(f"{file.name}: {call} at {head['old'][call]}: {len(all_cases)} calls ({len(cases)} hand, {odd} odd, {len(varied) - odd} random, seed {seed})")
    print(f"  {'DIFFERENT in ' + str(len(wrong)) + ' calls' if wrong else 'SAME'}; branch lines {len(branch)}, both ways {both}, never run {never}")
    for i, text in wrong[:10]:
        print(f"    call {i}: {text}")
    if fatal:
        print(f"    calls {fatal[:10]} raised something that is not an Exception")
    patterns = reached(source, all_cases)
    print("SUMMARY " + json.dumps({"same": not wrong and not fatal, "calls": len(all_cases), "hand": len(cases), "odd": odd,
                                   "random": len(varied) - odd, "seed": seed, "fatal": len(fatal), "branches": branches, "patterns": patterns}))
    return not (wrong or fatal or never)


def python_function(head: dict, call: str, source: str) -> ast.FunctionDef | ast.AsyncFunctionDef:
    if not call.startswith(head["module"] + "."):
        raise ValueError(f"{call} is not in {head['module']}")
    name = call.removeprefix(head["module"] + ".")
    function = functions_of(source)[name]
    if any(isinstance(node, ast.Name) and node.id == "velody_native" for node in ast.walk(function)):
        raise ValueError(f"{call} at {head['old'][call]} already calls the Rust port")
    return function


def sweep(args, module: str, call: str, forms: list[str], old: Path) -> bool:
    def answers(backend: Path) -> bytes:
        argv = [args.python, __file__, "--ask-sweep", str(backend), module, call, json.dumps(forms)]
        return run_side(argv, backend, timeout=600).stdout

    left, right = answers(old), answers(args.new)
    total = 0x110000 * len(forms)
    if len(left) != total or len(right) != total:
        raise ValueError(f"sweep of {call}: expected {total} answers, got {len(left)} and {len(right)}")
    diffs = 0
    if left != right:
        for i, (a, b) in enumerate(zip(left, right)):
            if a != b:
                diffs += 1
                if diffs <= 12:
                    point, form = divmod(i, len(forms))
                    print(f"  U+{point:04X}, {forms[form]!r}: {bool(a)} != {bool(b)}")
    print(f"{call}: {total} texts, {diffs} differ")
    return diffs == 0


def case_file(file: Path) -> tuple[dict, dict[str, list[dict]]]:
    lines = file.read_text().splitlines()
    head = json.loads(lines[0])
    grouped: dict[str, list[dict]] = {}
    for line in filter(str.strip, lines[1:]):
        case = json.loads(line)
        grouped.setdefault(case["call"], []).append(case)
    if not grouped or grouped.keys() != head["old"].keys():
        raise ValueError(f"{file}: give a revision and cases for each function")
    return head, grouped


def historical_backend(git: Path, revision: str, history: Path, prepare: bool) -> Path:
    commit = subprocess.run(["git", "-C", str(git), "rev-parse", "--verify", "--end-of-options", f"{revision}^{{commit}}"],
                            stdin=subprocess.DEVNULL, capture_output=True, text=True, check=True, timeout=10).stdout.strip()
    folder = history / commit
    if (folder / ".prepared").is_file():
        return folder / "backend"
    if not prepare:
        raise ValueError(f"{revision}: run --prepare with --history {history} before comparing")
    backend = old_tree(git, commit, folder)
    (folder / ".prepared").touch()
    return backend


def judge_file(args, file: Path) -> bool:
    head, grouped = case_file(file)
    forms = head.get("sweep", {})
    results = []
    with tempfile.TemporaryDirectory(prefix="velody-same-") as folder:
        scratch = Path(folder)
        for call, cases in grouped.items():
            if args.sweep and call not in forms:
                continue
            old = historical_backend(args.git, head["old"][call], args.history or scratch, prepare=args.history is None)
            if args.sweep:
                python_function(head, call, (old.parent / head["file"]).read_text())
            results.append(sweep(args, head["module"], call, forms[call], old) if args.sweep else judge(args, file, head, call, cases, old, scratch))
    if not results and args.cases:
        raise ValueError(f"{file}: no sweep forms")
    return all(results)


def main(argv=None) -> int:
    root = Path(__file__).resolve().parents[2]
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--git", type=Path, default=root, help="repository containing the old revisions")
    parser.add_argument("--new", type=Path, default=root / "backend", help="the backend/ folder of the port")
    parser.add_argument("--cases", type=Path)
    parser.add_argument("--history", type=Path, help="directory of prepared historical trees")
    parser.add_argument("--prepare", action="store_true", help="extract and build historical trees under --history")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--all", action="store_true")
    mode.add_argument("--sweep", action="store_true")
    parser.add_argument("--random", type=int)
    parser.add_argument("--seed", type=int)
    parser.add_argument("--big", type=int, default=4300, help="digit limit of integers printed by Python")
    parser.add_argument("--python", default=sys.executable)
    parser.add_argument("--ask", nargs=4, help=argparse.SUPPRESS)
    parser.add_argument("--ask-sweep", nargs=4, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    if args.ask:
        backend, module, cases, old = args.ask
        return ask(Path(backend), module, Path(cases), None if old == "-" else old)
    if args.ask_sweep:
        backend, module, call, forms = args.ask_sweep
        return ask_sweep(Path(backend), module, call, json.loads(forms))
    args.new = args.new.resolve()
    files = [args.cases] if args.cases else sorted((args.new / "tests/native").glob("*.jsonl"))
    if not files:
        parser.error("no case files")
    if args.prepare and args.history is None:
        parser.error("--prepare requires --history")
    try:
        if args.prepare:
            revisions = {revision for file in files for revision in case_file(file)[0]["old"].values()}
            for revision in sorted(revisions):
                historical_backend(args.git, revision, args.history, prepare=True)
            return 0
        return int(not all([judge_file(args, file) for file in files]))
    except subprocess.CalledProcessError as exc:
        print(f"A SIDE DID NOT ANSWER: {exc}", file=sys.stderr)
        if exc.stderr:
            print(exc.stderr.decode(errors="replace").strip(), file=sys.stderr)
    except (subprocess.TimeoutExpired, OSError, ValueError, KeyError) as exc:
        print(f"COULD NOT JUDGE: {exc}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
