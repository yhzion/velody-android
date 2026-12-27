"""The Python, Kotlin and JavaScript sources against the contracts, both ways.

Every message type a sender site names has a $def, and every $def is named by
a sender site or stands in EXCEPTIONS with a reason (sender sites only:
receiver branches -- kind == ..., parse, decode -- drop unknown types, so they
are not senders). Kotlin and JavaScript are read as text. The messages the
backend writes down are held against their $def by contract_messages; what
runs is judged by contract_watch, put on by _run_one.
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

K = "app/src/main/java/io/github/yhzion/velody"
STAGE_FILES = ["backend/stage/director.py", "backend/stage/cards.py",
               "backend/stage/lesson.py", "backend/stage/performance.py"]

# direction -> list of (file glob, regex, group). Files are relative to ROOT.
SCANS = {
    "phone-to-gateway": [(K + "/voice/WireCodec.kt", r'put\("type", "([A-Za-z_]+)"', 1)],
    "gateway-to-phone": [
        ("backend/voice_gateway.py", r"\bmsg\(\"([a-z_]+)", 1),
        ("backend/actions.py", r"\bmsg\(\"([a-z_]+)", 1),
        ("backend/speech.py", r"\bmsg\(\"([a-z_]+)", 1),
        ("backend/connectors.py", r'\bmsg\("([a-z_]+)', 1),
        ("backend/connectors.py", r'return "([a-z_]+)",', 1),
        ("backend/navigation.py", r"\bmsg\(\"([a-z_]+)", 1),
    ],
    "gateway-to-stage": [
        (f, r'_(?:send|to_stage)\(\{"type": "([a-z_]+)', 1)
        for f in ("backend/stage_link.py", "backend/voice_gateway.py",
                  "backend/actions.py", "backend/support.py")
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

def _exchange_found():
    text = "\n".join((ROOT / p).read_text(errors="replace") for p in ("backend/server.py", "backend/media_route.py"))
    methods = {"GET" if "def do_GET" in text else "", "POST" if "def do_POST" in text else ""}
    paths = {"/health" if 'self.path == "/health"' in text else "", "/media/" if '"/media/"' in text else ""}
    codes = set(re.findall(r"_send\(\s*(\d{3})", text))
    for args in re.findall(r"send_response\(([^)]*)\)", text):
        codes.update(re.findall(r"\d{3}", args))
    return methods, paths, codes

def _exchange_check(schema):
    methods, paths, codes = _exchange_found()
    bad = []
    for name in check.defs_of(schema):
        m, rest = name.split("-", 1)
        code = rest.rsplit("-", 1)[-1]
        if m.upper() not in methods or code not in codes:
            bad.append(f"bridge/exchange {name}: no {m.upper()} site answering {code} in server.py or media_route.py")
        if rest.startswith("health") and "/health" not in paths:
            bad.append(f"bridge/exchange {name}: no /health site in server.py or media_route.py")
        if rest.startswith("media") and "/media/" not in paths:
            bad.append(f"bridge/exchange {name}: no /media/ site in server.py or media_route.py")
    return bad

class StaticTest(unittest.TestCase):
    def test_every_sender_type_has_a_def_and_every_def_has_a_sender(self):
        bad = []
        for line, direction, _spec in _dirs():
            schema = _load(line, direction)
            defs = set(check.defs_of(schema))
            if direction == "exchange":
                bad += _exchange_check(schema)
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


class CheckerTest(unittest.TestCase):
    """check.py itself, run as "How to change" in the README asks: lint, examples, and compat with the last release."""

    def test_lint_examples_and_compat(self):
        released = str(ROOT / "backend/contracts/rules/compat/released")
        for args in (["lint"], ["examples"], ["compat", released]):
            with self.subTest(mode=args[0]):
                said = subprocess.run([sys.executable, str(ROOT / "backend/contracts/check.py"), *args],
                                      capture_output=True, text=True, cwd=ROOT).stdout
                bad = [line for line in said.splitlines() if line.startswith("FAIL")]
                self.assertEqual([], bad, f"check.py {' '.join(args)} failed:\n{said}")


if __name__ == "__main__":
    unittest.main()
