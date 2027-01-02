"""The Python, Kotlin and JavaScript sources against the contracts, both ways.

Every message type a sender site names has a $def, and every $def is named by
a sender site or stands in EXCEPTIONS with a reason (sender sites only:
receiver branches -- kind == ..., parse, decode -- drop unknown types, so they
are not senders). Kotlin and JavaScript are read as text. The messages the
backend writes down are held against their $def by contract_messages; what
runs is judged by contract_watch, put on by run.py.
"""
import importlib.util
import re
import subprocess
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT / "backend"))
sys.path.insert(0, str(HERE))

import contract_messages

_spec = importlib.util.spec_from_file_location("contract_check", ROOT / "backend/contracts/check.py")
check = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(check)
_spec = importlib.util.spec_from_file_location("cast_frames", ROOT / "backend/contracts/cast/frames.py")
frames = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(frames)

K = "app/src/main/java/io/github/yhzion/velody"
CAST = "backend/stage/cast.py"  # its own line: not one of STAGE_FILES
# A new file of backend/stage/ that speaks to a page or to the gateway is added here.
STAGE_FILES = ["backend/stage/director.py", "backend/stage/cards.py",
               "backend/stage/lesson.py", "backend/stage/performance.py"]

# direction -> list of (file glob, regex, group). Files are relative to ROOT.
SCANS = {
    "phone-to-gateway": [(K + "/voice/WireCodec.kt", r'put\("type", "([A-Za-z_]+)"', 1), (K + "/voice/WireCodec.kt", r'phoneToolFrame\("([A-Za-z_]+)"', 1)],
    "gateway-to-phone": [
        ("backend/native/velody-gateway/src/**/*.rs", r'\bmsg\(\s*"([a-z_]+)"', 1),
        ("backend/*.py", r"\bmsg\(\"([a-z_]+)", 1),
        ("backend/connectors.py", r'return "([a-z_]+)",', 1),
        ("backend/navigation.py", r"\bmsg\(\"([a-z_]+)", 1),
    ],
    "gateway-to-stage": [
        ("backend/*.py", r'_(?:send|to_stage)\(\{"type": "([a-z_]+)', 1),
    ],
    "stage-to-gateway": [
        (f, r'(?:tell|ws\.send\(json\.dumps)\(\{"type": "([a-z_]+)', 1)
        for f in STAGE_FILES
    ],
    "stage-to-page": [
        (f, r'"type": "([a-z_]+)', 1) for f in STAGE_FILES
    ],
    "page-to-stage": [
        ("backend/stage/web/**/*.js", r"(?:send|JSON\.stringify)\(\{\s*type:\s*'([A-Za-z_]+)'", 1),
    ],
    "page-to-app": [
        ("backend/stage/web/**/*.js", r"tell\(\{\s*type:\s*'([A-Za-z_]+)'", 1),
    ],
    "sender-to-stage": [(K + "/cast/CastCodec.kt", r'\{"type":"([a-z]+)"', 1)],
    "stage-to-sender": [(CAST, r'\.send\(json\.dumps\(\{"type": "([a-z]+)', 1)],
    "stage-to-receiver": [(CAST, r'_tell_receivers\(json\.dumps\(\{"type": "([a-z]+)', 1)],
    "receiver-to-stage": [],  # the receiver is the presentation, outside this repository
    "app-to-page": [
        (K + "/ui/**/*.kt", r'put\("type", "([a-z]+)"', 1),
        (K + "/ui/**/*.kt", r'\.tell\("([a-z]+)"', 1),
        (K + "/ui/StageLink.kt", r'receive\(\{"type":"([a-z]+)"', 1),
    ],
}

# $defs with no sender in this tree. Key: (direction, name) -> reason.
EXCEPTIONS = {
    ("page-to-stage", "rest"): "no page sender; stage keeps a branch that clears the screen",
    ("stage-to-page", "models"): "no stage sender in this tree",
    ("app-to-page", "postcard"): "nobody in this tree sends it; the page reads it",
    ("gateway-to-phone", "error"): "nobody in this tree sends it; the app reads it",
    ("receiver-to-stage", "hears"): "the presentation sends it, outside this repository",
    ("receiver-to-stage", "key"): "the presentation sends it, outside this repository",
    ("receiver-to-stage", "clock"): "the presentation sends it, outside this repository",
    ("stage-to-sender", "clock"): "cast.py hands on a receiver's text as it came",
    ("stage-to-receiver", "clock"): "cast.py hands on the sender's text as it came",
}


def _dirs():
    dirs, rows = check.directions(str(ROOT / "backend/contracts"))
    assert not rows, rows
    return dirs

def _load(line, direction):
    ok, schema, why = check.load_schema(ROOT / "backend/contracts" / line / f"{direction}.schema.json", direction)
    assert ok, f"{line}/{direction}: {why}"
    return schema

def _found(direction):
    out = set()
    for pat, rx, grp in SCANS[direction]:
        for f in sorted(ROOT.glob(pat)):
            text = f.read_text(errors="replace")
            if direction == "stage-to-page":
                for line in text.splitlines():
                    # stage-to-page: a tell()/ws.send() line is stage-to-gateway, not page.
                    if re.search(r"\.tell\(|ws\.send\(json\.dumps", line):
                        continue
                    out.update(m.group(grp) for m in re.finditer(rx, line))
            else:  # the text, not its lines: a literal may be set over several of them
                out.update(m.group(grp) for m in re.finditer(rx, text))
    return out

BRIDGE = tuple(f"backend/native/velody-bridge/src/{name}.rs" for name in ("http", "media", "health"))  # the bridge is the Rust program

# How the bridge spells what it answers with: hyper's names for the methods and the statuses, and its paths.
BRIDGE_ANSWERS = {"Method::GET": "GET", "Method::POST": "POST", '"/health"': "/health", '"/media/"': "/media/",
                  "StatusCode::OK": "200", "StatusCode::PARTIAL_CONTENT": "206", "StatusCode::NOT_FOUND": "404",
                  "StatusCode::NOT_IMPLEMENTED": "501"}

def _exchange_found():
    text = "\n".join((ROOT / p).read_text(errors="replace") for p in BRIDGE)
    return {want for spelled, want in BRIDGE_ANSWERS.items() if spelled in text}  # what the sources really answer with

def _exchange_check(schema):
    found = _exchange_found()
    bad = []
    for name in check.defs_of(schema):
        m, rest = name.split("-", 1)
        code = rest.rsplit("-", 1)[-1]
        if m.upper() not in found or code not in found:
            bad.append(f"bridge/exchange {name}: no {m.upper()} site answering {code} in the bridge's Rust sources")
        if rest.startswith("health") and "/health" not in found:
            bad.append(f"bridge/exchange {name}: no /health site in the bridge's Rust sources")
        if rest.startswith("media") and "/media/" not in found:
            bad.append(f"bridge/exchange {name}: no /media/ site in the bridge's Rust sources")
    return bad

def _errors_of(d):
    """The error names a $def answers with: of every branch its response or its body has."""
    names = []
    response = d.get("properties", {}).get("response", {})
    for answer in response.get("oneOf") or [response]:
        body = answer.get("properties", {}).get("body", {})
        for branch in body.get("oneOf") or [body]:
            err = branch.get("properties", {}).get("error")
            names += [err["const"]] if isinstance(err, dict) and "const" in err else err.get("enum", []) if isinstance(err, dict) else []
    return names

def _queue_error_names(schema):
    """error name -> the $defs whose body answers with it, of every error body in the schema."""
    names = {}
    for def_name, d in sorted(check.defs_of(schema).items()):
        for name in dict.fromkeys(_errors_of(d)):
            names.setdefault(name, []).append(def_name)
    return names

def _queue_check(schema):
    """The queue's Rust against its exchange schema: every `Failure::new(status, "name")` stands in the
    $def of its status, every error name of the schema is written in the Rust sources, and every
    operation's path stands in the router of backend/queue/src/http."""
    sources = "\n".join(p.read_text(errors="replace") for p in sorted((ROOT / "backend/queue/src").rglob("*.rs")))
    failures = set((int(m[1]), m[2]) for m in re.finditer(r'Failure::new\(\s*(\d{3}),\s*"([a-z_]+)"', sources))
    bad = []
    for status, name in sorted(failures):
        if name not in _errors_of(check.defs_of(schema).get(f"error-{status}") or {}):
            bad.append(f"queue/exchange error-{status}: the service answers {name} (Failure::new in the Rust sources) but the $def does not name it")
    for name, defs in sorted(_queue_error_names(schema).items()):
        if f'"{name}"' not in sources:
            bad.append(f"queue/exchange {', '.join(defs)}: {name} is named by the schema but stands in no Rust source")
    router = "\n".join(p.read_text(errors="replace") for p in sorted((ROOT / "backend/queue/src/http").glob("*.rs")))
    for def_name, d in sorted(check.defs_of(schema).items()):
        if def_name.startswith("error-"):
            continue
        path = d["properties"]["request"]["properties"]["path"].get("const") or d["properties"]["request"]["properties"]["path"].get("pattern")
        if not path.startswith("^"):  # a whole route: the router matches it literally
            if f'"{path}"' not in router:
                bad.append(f"queue/exchange {def_name}: no route {path} in backend/queue/src/http")
            continue
        words = [s for s in path.strip("^$").split("/") if s][3:]
        if not words:  # the job itself: the router strips "/v1/jobs/" and inspects
            if '"/v1/jobs/"' not in router or "inspect(" not in router:
                bad.append(f"queue/exchange {def_name}: no job route in backend/queue/src/http")
            continue
        for word in (w for w in words if not w.startswith("[")):  # the action of one: cancel, effects, approve
            if f'"{word}"' not in router:
                bad.append(f"queue/exchange {def_name}: no route {word} under /v1/jobs/ in backend/queue/src/http")
    return bad

class StaticTest(unittest.TestCase):
    def test_queue_schema_names_what_the_service_answers(self):
        bad = _queue_check(_load("queue", "exchange"))
        self.assertEqual([], bad)

    def test_every_sender_type_has_a_def_and_every_def_has_a_sender(self):
        bad = []
        for line, direction, spec in _dirs():
            schema = _load(line, direction)
            defs = set(check.defs_of(schema))
            kind = spec.get("kind")
            if kind == "exchange":
                if line != "bridge":  # the queue's senders are Rust, which this test of the Python, Kotlin and JavaScript sources does not read;
                    # the cast's one route is judged while the tests of the stage ask it (contract_watch)
                    continue
                bad += _exchange_check(schema)
                continue
            if kind != "messages":  # files: the contents are written and read by the queue's Rust and by the worker program
                continue
            found = _found(direction)
            for name in sorted(found - defs):
                bad.append(f"{line}/{direction} {name}: named by sender code but no $def in {direction}.schema.json -- add the $def per backend/contracts/README.md or remove the sender")
            for name in sorted(defs - found):
                if (direction, name) in EXCEPTIONS:
                    continue
                bad.append(f"{line}/{direction} {name}: $def has no sender in code -- add a sender, or list it in EXCEPTIONS with a reason")
            for (d, name), reason in sorted(EXCEPTIONS.items()):
                if d == direction and name in found:
                    bad.append(f"{line}/{direction} {name}: exception is stale, code sends it ({reason}) -- remove the exception")
                if d == direction and name not in defs:
                    bad.append(f"{line}/{direction} {name}: exception names no $def -- remove the exception")
        self.assertEqual([], bad)


class MessagesTest(unittest.TestCase):
    """The messages written down in the backend sources and the page, held against their contracts."""

    def test_written_messages_match_their_contracts(self):
        report = contract_messages.read(ROOT)
        bad = list(report.refusals)
        for name in sorted(report.counts):
            line, direction = name.split("/", 1)
            read, sent = report.counts[name], len(_found(direction))
            print(f"contract messages: {name}: {read} read, the end names {sent} types")
            if read < sent:
                bad.append(f"{name}: read {read} messages, the end names {sent} types -- a narrow place was "
                           "renamed or a source moved away; point contract_messages at it again")
        for refusal in report.refusals:
            print(refusal)  # whole, whatever the test summary does with long lines
        self.assertEqual([], bad)


class FramesTest(unittest.TestCase):
    """The examples of the cast's binary frames, which check.py does not read, against contracts/cast/frames.py."""

    def test_every_kind_has_frames_that_are_taken_and_refused(self):
        folder = ROOT / "backend/contracts/cast/frames"
        seen = set()
        for path in sorted(folder.iterdir()):
            name, kind = path.name.removesuffix(".bin").split("-")[:2]
            with self.subTest(path.name):
                data = path.read_bytes()
                why = frames.whole(data)
                self.assertEqual(kind == "valid", not why, why)
                if kind == "valid":
                    self.assertEqual(frames.NAMES[data[0]], name)
            seen.add((name, kind))
        self.assertEqual({(n, k) for n in frames.NAMES.values() for k in ("valid", "invalid")}, seen)


class CheckerTest(unittest.TestCase):
    """check.py itself, run as "How to change" in the README asks: lint, examples, and compat with the last release."""

    def test_lint_examples_and_compat(self):
        released = str(ROOT / "backend/contracts/rules/compat/released")
        # The contract with itself: a line or a form that compat cannot read would stop every change after its first release.
        for args in (["lint"], ["examples"], ["compat", released], ["compat", str(ROOT / "backend/contracts")]):
            with self.subTest(mode=args[0]):
                said = subprocess.run([sys.executable, str(ROOT / "backend/contracts/check.py"), *args],
                                      capture_output=True, text=True, cwd=ROOT).stdout
                bad = [line for line in said.splitlines() if line.startswith("FAIL")]
                self.assertEqual([], bad, f"check.py {' '.join(args)} failed:\n{said}")


if __name__ == "__main__":
    unittest.main()
