"""House rules: what has gone wrong in Velody before and can be seen in the source, without running it.

    python3 guards/rules.py            what breaks a rule, with its place
    python3 guards/rules.py --tighten  writes down that there are fewer old cases now

Each rule names the failure that taught it. A rule reads the syntax tree and no line numbers or names of ours, so that it goes on holding while the code
around it changes. Where a rule must be broken, the line says why: ``# guard: <rule>: <reason>``. Old cases of a rule that came later are counted for every
file in ``debt.json``: the count may fall and never rise."""

from __future__ import annotations

import ast
import json
import re
import subprocess
import sys
from collections import Counter
from collections.abc import Callable, Iterator
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEBT = Path(__file__).with_name("debt.json")
_EXCUSE = re.compile(r"# guard: ([a-z-]+): \S.{7,}")  # a reason of a few words, not only the name of the rule
_OWN_WAY = {"silent-except": re.compile(r"# noqa: BLE001\s+\S.{7,}")}  # as it was written here before there was a rule


@dataclass(frozen=True)
class Found:
    file: str
    line: int
    rule: str
    why: str

    def __str__(self) -> str:
        return f"{self.file}:{self.line}: {self.rule}: {self.why}"


@dataclass(frozen=True)
class Rule:
    name: str
    taught_by: str  # the failure: a commit, an issue or a version
    find: Callable[[ast.Module], Iterator[tuple[ast.AST, str]]]
    tests: bool = False  # whether it is a rule for the tests, or for everything else


RULES: list[Rule] = []


def rule(name: str, taught_by: str, *, tests: bool = False):
    def keep(find):
        RULES.append(Rule(name, taught_by, find, tests))
        return find
    return keep


def _name(node: ast.AST) -> str:
    """``subprocess.run`` for the call of it, "" for what has no plain name."""
    return ast.unparse(node) if isinstance(node, (ast.Name, ast.Attribute)) else ""


def _calls(tree: ast.AST) -> Iterator[tuple[ast.Call, str, set]]:
    for node in ast.walk(tree):
        if isinstance(node, ast.Call):
            yield node, _name(node.func), {k.arg for k in node.keywords}  # None stands for **more


_RUN = {"subprocess.run", "subprocess.call", "subprocess.check_call", "subprocess.check_output"}
_START = {"subprocess.Popen", "asyncio.create_subprocess_exec", "asyncio.create_subprocess_shell"}


@rule("child-stdin", "390e054: ffmpeg had the stdin of the helper that started it and ate the next request; of four songs one was answered")
def child_stdin(tree):
    for call, name, given in _calls(tree):
        if name in _RUN | _START and not given & {"stdin", "input", None}:
            yield call, "says nothing of stdin: the child reads what is meant for its parent. Give stdin=subprocess.DEVNULL, or what it is to read"


@rule("child-timeout", "e8b28e8: a painter that hung cost the whole answer; 1.1.3: an agent that did not start was waited for for minutes")
def child_timeout(tree):
    for call, name, given in _calls(tree):
        if name in _RUN and not given & {"timeout", None}:
            yield call, "has no timeout: whoever waits for it waits for ever when it hangs"


@rule("url-timeout", "11794ce: a model server that stalled held up her answer")
def url_timeout(tree):
    for call, name, given in _calls(tree):
        if name.endswith("urlopen") and not given & {"timeout", None} and len(call.args) < 3:
            yield call, "has no timeout: a server that stalls holds up everything behind it"


@rule("buffered-select", "390e054: select() waited for rows that lay in a buffer already")
def buffered_select(tree):
    for call, name, _ in _calls(tree):
        if name in {"select.select", "select.poll"}:
            yield call, "sees only what is still in the pipe, not what a buffered reader has taken out of it"


_WAITS = {"asyncio.Queue": "maxsize", "queue.Queue": "maxsize", "queue.SimpleQueue": "maxsize", "deque": "maxlen", "collections.deque": "maxlen"}


@rule("no-bound", "#79, 5d9a0de: what waited for a phone that was away, and lyrics that had left, piled up without end")
def no_bound(tree):
    for node in ast.walk(tree):  # only what an object keeps: a queue of one call goes with the call
        if isinstance(node, ast.Assign | ast.AnnAssign) and node.value:
            targets = node.targets if isinstance(node, ast.Assign) else [node.target]
            pairs = [(t, node.value) for t in targets]
            for t in targets:
                if isinstance(t, ast.Tuple) and isinstance(node.value, ast.Tuple):
                    pairs += zip(t.elts, node.value.elts)
            for target, call in pairs:
                if isinstance(target, ast.Attribute) and isinstance(call, ast.Call) and (bound := _WAITS.get(_name(call.func))):
                    if len(call.args) < (2 if bound == "maxlen" else 1) and not {k.arg for k in call.keywords} & {bound, None}:
                        yield node, f"{_name(target)} has no {bound}: say how much may wait, or why it cannot grow"


def _broad(kind: ast.AST | None) -> bool:
    if isinstance(kind, ast.Tuple):
        return any(map(_broad, kind.elts))
    return kind is None or _name(kind) in {"Exception", "BaseException"}


def _tells(handler: ast.ExceptHandler) -> bool:
    """Whether anybody hears of what was caught: it is raised, logged, or handed on."""
    for node in ast.walk(ast.Module(handler.body, [])):
        if isinstance(node, ast.Raise) or handler.name and isinstance(node, ast.Name) and node.id == handler.name:
            return True
        if isinstance(node, ast.Call) and re.search(r"(^|\.)(log|logger|logging|_log)\b|\.exception$|^print$|print_exc$", _name(node.func)):
            return True
    return False


@rule("silent-except", "1c4d103: every order to the painter failed with a NameError and was taken for his absence; no picture was painted")
def silent_except(tree):
    for node in ast.walk(tree):
        if isinstance(node, ast.ExceptHandler) and _broad(node.type) and not _tells(node):
            yield node, "swallows every error, a misspelt name too. Name the errors that are meant, or log what was caught"
        elif isinstance(node, ast.With | ast.AsyncWith):
            for item in node.items:
                call = item.context_expr
                if isinstance(call, ast.Call) and _name(call.func) in {"suppress", "contextlib.suppress"} and any(map(_broad, call.args)):
                    yield call, "swallows every error, a misspelt name too. Name the errors that are meant"


_AWAITS = {"asyncio.sleep", "time.sleep", "settle"}
_THERE = {"assertEqual", "assertIn", "assertTrue", "assertIs", "assertIsNotNone", "assertGreater", "assertGreaterEqual", "assertIsInstance"}


def _nothing(node: ast.AST) -> bool:
    """Whether an assertion says that something has not come: for that one can only wait a while."""
    return isinstance(node, ast.Constant) and node.value in (None, False, 0, "") or isinstance(node, ast.List | ast.Tuple | ast.Set | ast.Dict) and not (
        node.values if isinstance(node, ast.Dict) else [e for e in node.elts if not _nothing(e)])


@rule("fixed-wait", "5931894, 4860185, ddd64ea: a tenth of a second was enough for the test, until the machine was busy; a release failed twice", tests=True)
def fixed_wait(tree):
    for node in ast.walk(tree):
        for field in ("body", "orelse", "finalbody"):
            rows = getattr(node, field, None)
            if not isinstance(rows, list):
                continue
            for wait, then in zip(rows, rows[1:]):
                call = wait.value if isinstance(wait, ast.Expr) else None
                call = call.value if isinstance(call, ast.Await) else call
                if not (isinstance(call, ast.Call) and _name(call.func) in _AWAITS) or [ast.unparse(a) for a in call.args] == ["0"]:
                    continue
                said = then.value if isinstance(then, ast.Expr) else None
                if isinstance(said, ast.Call) and _name(said.func).removeprefix("self.") in _THERE and not any(map(_nothing, said.args[:2])):
                    yield then, "asserts what has come after a fixed time: a busy machine takes longer. Wait until it is there, with an end to the patience"


@rule("known-place", "58071b3: the test client said where he is, and the gateway believed it")
def known_place(tree):
    for node in ast.walk(tree):
        if isinstance(node, ast.Dict):
            given = {k.value: v for k, v in zip(node.keys, node.values) if isinstance(k, ast.Constant)}
            if all(isinstance(v := given.get(k), ast.Constant) and isinstance(v.value, float) for k in ("lat", "lon")):
                yield node, "a place on earth stands in the code: whoever gets it takes it for where he is"


def files(tests: bool) -> list[str]:
    if (ROOT / ".git").exists():
        listed = subprocess.run(["git", "ls-files", "--cached", "--others", "--exclude-standard", "*.py"], cwd=ROOT, stdin=subprocess.DEVNULL, capture_output=True, text=True,
                                check=True, timeout=30).stdout.split()
    else:  # a copy (prove.py)
        listed = [str(f.relative_to(ROOT)) for f in ROOT.rglob("*.py")]
    return sorted(f for f in listed if ("/tests/" in f) == tests and (ROOT / f).is_file())


def broken(source: str, rules: list[Rule], file: str = "") -> list[Found]:
    """What breaks a rule in one source, but for the lines that say why."""
    lines = source.splitlines()
    found = []
    tree = ast.parse(source, file)
    for one in rules:
        for node, why in one.find(tree):
            near = lines[max(0, node.lineno - 2):node.lineno if one.name == "silent-except" else node.end_lineno]
            told = {m[1] for line in near if (m := _EXCUSE.search(line))}
            if one.name not in told and not (one.name in _OWN_WAY and any(map(_OWN_WAY[one.name].search, near))):
                found.append(Found(file, node.lineno, one.name, why))
    return found


def everywhere() -> list[Found]:
    return [f for tests in (False, True) for file in files(tests)
            for f in broken((ROOT / file).read_text(), [r for r in RULES if r.tests == tests], file)]


def main(args: list[str]) -> int:
    found = everywhere()
    now = Counter((f.rule, f.file) for f in found)
    debt = {tuple(k.split(" ", 1)): n for k, n in json.loads(DEBT.read_text()).items()} if DEBT.exists() else {}
    if "--tighten" in args:
        known = {r for r, _ in debt}  # a rule that is new brings its old cases with it, once
        kept = {f"{r} {f}": min(n, debt.get((r, f), 0 if r in known else n)) for (r, f), n in sorted(now.items())}
        kept = {k: n for k, n in kept.items() if n}
        DEBT.write_text(json.dumps(kept, indent=1, ensure_ascii=False) + "\n")
        return 0
    over = [f for f in found if now[f.rule, f.file] > debt.get((f.rule, f.file), 0)]
    print(*over, sep="\n", end="\n" if over else "")
    if over:
        print("\nWhere a rule has to be broken, the line says why: # guard: <rule>: <reason>")
    elif any(now[k] < n for k, n in debt.items()):
        print("fewer old cases than written down: python3 guards/rules.py --tighten")
    return bool(over)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
