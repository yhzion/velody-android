"""The rules of the contract tools on small contracts in a temporary folder: what check.py lint, examples and compat
must refuse or let through, and what changes the source ID of velody_native.id_of. Each test names its rule and holds
a control that shows the instrument can see a change. guards/incidents/rust-checker.toml puts the faults back into
check.py and velody_native.py and asks these tests.
"""

import importlib.util
import json
import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "backend"))

_spec = importlib.util.spec_from_file_location("contract_rules_check", ROOT / "backend/contracts/check.py")
check = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(check)

BINARY = {"encoding": "pcm_s16le", "sample_rate": 24000, "channels": 1}
# a messages line whose app lags: the new examples are played against the released schema, loosened
APP_LAGS = {"line": {"older": "app", "directions": {"d": {"kind": "messages", "from": "gateway", "to": "app"}}}}
# the same line whose gateway lags: the released examples are played against the new schema, strict
GATEWAY_LAGS = {"line": {"older": "gateway", "directions": {"d": {"kind": "messages", "from": "gateway", "to": "app"}}}}
# a bridge line whose client lags: the new exchanges are answered by the released $defs, loosened
CLIENT_LAGS = {"bridge": {"older": "client", "directions": {"exchange": {"kind": "exchange", "from": "bridge", "to": "client"}}}}
# a bridge route: name -> the method and path its request pins, the status its response pins, the field its body requires
ROUTES = {"health": ("GET", "/health", 200, "gateway"), "media_range": ("GET", "/media/x", 206, "range"), "not_found": ("GET", "/none", 404, "error"), "sessions": ("GET", "/sessions", 200, "ok")}


def put(root, rel, value):
    """A file under ROOT: JSON, or the text itself."""
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(value if isinstance(value, str) else json.dumps(value), encoding="utf-8")


def field(kind="string", **more):
    """A property schema, with the description lint asks of an optional field."""
    return {"type": kind, "description": "what it holds", **more}


def closed(properties, required=()):
    """An object closed with additionalProperties: false."""
    return {"type": "object", "required": list(required), "properties": properties, "additionalProperties": False}


def message(name, properties, required=("type",), **extra):
    """A message $def: properties.type.const is its name. `extra` lands on the $def itself."""
    return {"type": "object", "required": list(required), "properties": {"type": {"const": name}, **properties}, "additionalProperties": False, **extra}


def direction(defs, **root):
    """A direction schema: oneOf of every $def once, under unevaluatedProperties: false."""
    return {"$schema": check.URI, "oneOf": [{"$ref": f"#/$defs/{n}"} for n in defs], "$defs": defs, "unevaluatedProperties": False, **root}


def route(name, path=None, body=None):
    """An exchange $def of the route NAME: the request pins its method and path by const, the response its status, and
    the body is an object closed around the fields it requires (`body`, else the route's own)."""
    method, pinned, status, own = ROUTES[name]
    fields = [own] if body is None else body
    return closed(
        {
            "request": closed({"method": {"const": method}, "path": {"const": pinned if path is None else path}}, ("method", "path")),
            "response": closed({"status": {"const": status}, "body": closed({n: field() for n in fields}, fields)}, ("status", "body")),
        },
        ("request", "response"),
    )


def bridge(names):
    return direction({name: route(name) for name in names})


def answer(name, whole=True):
    """An example of the route NAME; with whole=False the body lacks the field the route requires."""
    method, path, status, own = ROUTES[name]
    return {"request": {"method": method, "path": path}, "response": {"status": status, "body": {own: "x"} if whole else {}}}


def lint(schemas, lines=APP_LAGS):
    """The verdicts of lint on a contract folder that holds `schemas` (path -> schema or text): path -> reasons, none when taken."""
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        put(root, "lines.json", lines)
        for rel, schema in schemas.items():
            put(root, rel, schema)
        return {path: reasons for _, path, reasons in check.lint_mode(root)}


def examples(schema, files, lines=CLIENT_LAGS):
    """The verdicts of examples on the one line of `lines`, holding `schema` and `files` (example name -> value): path -> (status, reasons)."""
    line, spec = next(iter(lines.items()))
    d = next(iter(spec["directions"]))
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        put(root, "lines.json", lines)
        put(root, f"{line}/{d}.schema.json", schema)
        for name, value in files.items():
            put(root, f"{line}/examples/{d}/{name}", value)
        return {path: (status, reasons) for status, path, reasons in check.example_mode(root)}


def compat(released, new, lines):
    """The verdicts of compat OLD NEW on two contract folders (`released`, `new`: path -> schema or example): path -> (status, reasons)."""
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        put(root, "lines.json", lines)
        old, fresh = root / "released", root / "new"
        for tree, files in ((old, released), (fresh, new)):
            for rel, value in files.items():
                put(tree, rel, value)
        return {path: (status, reasons) for status, path, reasons in check.compat_mode(old, fresh, root)}


class LintTest(unittest.TestCase):
    def test_a_pattern_has_no_lookaround_or_group(self):
        """A pattern is `^`, pieces and `$`, and nothing else reads alike in the two validators: every lookaround, a
        group, an alternation, a class shorthand and a missing anchor are refused. The control carries a class, a
        quantifier and an escaped dot, and is taken."""
        why = "pattern at /$defs/m/properties/x uses a form the two validators read differently"
        for pattern in ("^(?!x)[a-z]+$", "^(?=x)[a-z]+$", "^(?<=x)[a-z]+$", "^(?<!x)[a-z]+$", "^(?:ab)+$", "^[a-z]+|[0-9]+$", r"^\D+$", "^[a-z]+"):
            with self.subTest(pattern=pattern):
                said = lint({"line/d.schema.json": direction({"m": message("m", {"x": field(pattern=pattern)}, ("type", "x"))})})
                self.assertEqual([why], said["line/d.schema.json"])
        taken = lint({"line/d.schema.json": direction({"m": message("m", {"x": field(pattern=r"^[A-Za-z]{1,10}\.rs$")}, ("type", "x"))})})
        self.assertEqual([], taken["line/d.schema.json"])

    def test_a_condition_under_if_is_neither_closed_nor_described(self):
        """A node with properties under `if` is a condition and describes no object: lint asks neither
        additionalProperties: false nor a description. Under then, else or not the same node is an object and is asked
        to be closed. All of them are seen: an unknown keyword under if, under then or in a nested unevaluatedProperties
        is refused like anywhere else."""
        condition = {"properties": {"done": {"const": True}}, "required": ["done"]}
        for name, schema in (
            ("a closed condition", message("q", {}, **{"if": condition})),
            ("a condition that names no required field", message("q", {}, **{"if": {"properties": {"done": {"const": True}}}})),
        ):
            with self.subTest(taken=name):
                self.assertEqual([], lint({"line/d.schema.json": direction({"q": schema})})["line/d.schema.json"])
        for key in ("then", "else", "not"):
            with self.subTest(under=key):
                said = lint({"line/d.schema.json": direction({"q": message("q", {}, **{"if": condition, key: condition})})})
                self.assertEqual([f"/$defs/q/{key} missing additionalProperties: false"], said["line/d.schema.json"])
        shut = {**condition, "additionalProperties": False}
        seen = {
            "if": message("q", {}, **{"if": {**condition, "format": "email"}}),
            "then": message("q", {}, **{"if": condition, "then": {**shut, "format": "email"}}),
            "properties/bag/unevaluatedProperties": message("q", {"bag": {"type": "object", "description": "a map", "unevaluatedProperties": {**field(), "format": "email"}}}),
        }
        for where, schema in seen.items():
            with self.subTest(unknown_under=where):
                self.assertEqual([f"unknown keyword format at /$defs/q/{where}"], lint({"line/d.schema.json": direction({"q": schema})})["line/d.schema.json"])

    def test_an_optional_field_says_what_happens_without_it(self):
        """An optional field carries a description that says when it is absent and what the receiver does then: one
        that is absent or empty is refused. A saying description, or a field the sender always sends, is taken."""
        missing = "/$defs/m/properties/x missing description"
        for name, prop in (("absent", {"type": "string"}), ("empty", {"type": "string", "description": ""})):
            with self.subTest(description=name):
                said = lint({"line/d.schema.json": direction({"m": message("m", {"x": prop})})})
                self.assertEqual([missing], said["line/d.schema.json"])
        for name, schema in (("a saying description", direction({"m": message("m", {"x": field()})})), ("a required field", direction({"m": message("m", {"x": {"type": "string"}}, ("type", "x"))}))):
            with self.subTest(taken=name):
                self.assertEqual([], lint({"line/d.schema.json": schema})["line/d.schema.json"])

    def test_a_ref_names_a_def_and_not_an_empty_one(self):
        """A $ref names a $def of its own file, and whole: an empty name is refused even when a $def is so named, as
        are a $def that is not there and a path into one. A $ref that names a $def is taken."""
        why = "must name a $def in this file"
        hello, other = message("hello", {"x": field()}), message("other", {"x": field()})
        cases = (
            ("an empty name", {"": message("", {"x": field()}), "hello": hello}, f"$ref '#/$defs/' at /oneOf/0 {why}"),
            ("a $def that is not there", {"hello": message("hello", {"x": {**field(), "$ref": "#/$defs/missing"}}), "other": other}, f"$ref '#/$defs/missing' at /$defs/hello/properties/x {why}"),
            (
                "a path into one",
                {"hello": message("hello", {"x": {**field(), "$ref": "#/$defs/other/properties/x"}}), "other": other},
                f"$ref '#/$defs/other/properties/x' at /$defs/hello/properties/x {why}",
            ),
        )
        for name, defs, wanted in cases:
            with self.subTest(ref=name):
                self.assertEqual([wanted], lint({"line/d.schema.json": direction(defs)})["line/d.schema.json"])
        taken = direction({"hello": message("hello", {"x": {**field(), "$ref": "#/$defs/other"}}), "other": other})
        self.assertEqual([], lint({"line/d.schema.json": taken})["line/d.schema.json"])


class ExamplesTest(unittest.TestCase):
    def test_a_refused_exchange_is_explained_by_its_own_route(self):
        """A -valid exchange that its schema refuses is explained by the $def its file names, the one that pins its
        request: two routes answer 200 with different bodies, and a missing field is reported at its own place, never
        by a $def picked from the response status. The answer each route declares is ok."""
        for whole, verdict in ((False, "lacking its field"), (True, "complete")):
            said = examples(bridge(ROUTES), {f"{name}-valid.json": answer(name, whole) for name in ROUTES})
            for name, (_, _, _, own) in ROUTES.items():
                with self.subTest(route=name, answer=verdict):
                    path = f"bridge/examples/exchange/{name}-valid.json"
                    self.assertEqual(("ok", []) if whole else ("FAIL", [f"/response/body/{own}"]), said[path])


class CompatTest(unittest.TestCase):
    def test_a_released_non_object_schema_fails(self):
        path = "line/d.schema.json"
        good = direction({"m": message("m", {})})
        self.assertEqual({f"released:{path}": ("FAIL", ["not an object"])}, compat({path: []}, {path: good}, APP_LAGS))

    def test_a_released_binary_descriptor_stays_on_both_sides(self):
        """A direction's binary descriptor is part of its contract: one that is gone, added or changed between the
        released and the new schema is breaking, whichever side lags. Equal descriptors pass, including when the
        sample rate has an equal-valued float spelling on one side."""

        def with_binary(**root):
            return direction({"m": message("m", {"x": field()})}, **root)

        for lines in (APP_LAGS, GATEWAY_LAGS):
            for word, released, new in (
                ("gone", with_binary(binary=BINARY), with_binary()),
                ("added", with_binary(), with_binary(binary=BINARY)),
                ("changed", with_binary(binary=BINARY), with_binary(binary={**BINARY, "sample_rate": 16000})),
            ):
                with self.subTest(lags=lines["line"]["older"], descriptor=word):
                    said = compat({"line/d.schema.json": released}, {"line/d.schema.json": new}, lines)
                    self.assertEqual(("FAIL", [f"binary {word}"]), said["new:line/d.schema.json"])
            same = with_binary(binary=BINARY)
            self.assertEqual(("ok", []), compat({"line/d.schema.json": same}, {"line/d.schema.json": same}, lines)["new:line/d.schema.json"])
            as_float = with_binary(binary={**BINARY, "sample_rate": 24000.0})
            self.assertEqual(("ok", []), compat({"line/d.schema.json": same}, {"line/d.schema.json": as_float}, lines)["new:line/d.schema.json"])

    def test_a_new_route_or_type_is_free(self):
        """A route that no released $def pins is new and free: its new exchange passes compat. So does a new type of a
        messages line where the older side receives. A released route is still judged by its released response: a new
        example that lacks a field the released body requires is refused. A schema under rules/ is linted as the line
        and direction its folders name."""
        released, added = bridge(("health", "not_found")), bridge(ROUTES)
        old_side = {"bridge/exchange.schema.json": released, "bridge/examples/exchange/health-valid.json": answer("health")}
        said = compat(
            old_side,
            {"bridge/exchange.schema.json": added, "bridge/examples/exchange/health-valid.json": answer("health"), "bridge/examples/exchange/sessions-valid.json": answer("sessions")},
            CLIENT_LAGS,
        )
        self.assertEqual(("ok", []), said["new:bridge/examples/exchange/sessions-valid.json"])
        thin = direction({"health": route("health", body=[]), "not_found": route("not_found")})
        said = compat(old_side, {"bridge/exchange.schema.json": thin, "bridge/examples/exchange/health-valid.json": answer("health", whole=False)}, CLIENT_LAGS)
        self.assertEqual(("FAIL", ["/response/body/gateway"]), said["new:bridge/examples/exchange/health-valid.json"])
        hello, bye = message("hello", {"x": field()}), message("bye", {"x": field()})
        said = compat(
            {"line/d.schema.json": direction({"hello": hello})},
            {"line/d.schema.json": direction({"hello": hello, "bye": bye}), "line/examples/d/hello-valid.json": {"type": "hello"}, "line/examples/d/bye-valid.json": {"type": "bye"}},
            APP_LAGS,
        )
        self.assertEqual(("ok", []), said["new:line/examples/d/bye-valid.json"])
        said = lint({"bridge/exchange.schema.json": released, "rules/compat/released/bridge/exchange.schema.json": released, "rules/compat/released/unknown/foo.schema.json": released}, CLIENT_LAGS)
        self.assertEqual([], said["rules/compat/released/bridge/exchange.schema.json"])
        self.assertEqual(["rules schema names no line and direction"], said["rules/compat/released/unknown/foo.schema.json"])

    def test_a_file_says_its_name_and_not_a_type(self):
        """A line of files has no `type` in what it holds: an example belongs to the $def of its file name. The same record passes, one that lost a
        field the older reader requires does not, whichever side lags."""
        whole, thin = (direction({"exit": closed({n: field() for n in fields}, fields)}) for fields in (["code", "at"], ["code"]))
        for older, side, released, new in (("worker", "new", whole, thin), ("queue", "released", thin, whole)):
            lines = {"line": {"older": older, "directions": {"d": {"kind": "files", "from": "queue", "to": "worker"}}}}
            example = "line/examples/d/exit-valid.json"
            with self.subTest(older=older):
                full = {"line/d.schema.json": whole, example: {"code": "0", "at": "x"}}
                self.assertEqual(("ok", []), compat(full, full, lines)[f"{side}:{example}"])
                record = {"code": "0", "at": "x"} if released is whole else {"code": "0"}
                other = {"code": "0"} if new is thin else {"code": "0", "at": "x"}
                said = compat({"line/d.schema.json": released, example: record}, {"line/d.schema.json": new, example: other}, lines)
                self.assertEqual(("FAIL", ["/at"]), said[f"{side}:{example}"])

    def test_the_status_of_an_answer_of_several_shapes_is_found_in_them(self):
        """An answer that is one of several shapes pins its status in each: the same contract passes, another status is another route."""

        def refused(status):
            shapes = [closed({"status": {"const": status}, "body": closed({n: field()}, (n,))}, ("status", "body")) for n in ("signed", "plain")]
            whole = route("health")
            return direction({"health": {**whole, "properties": {**whole["properties"], "response": {"type": "object", "required": ["status", "body"], "oneOf": shapes}}}})

        example = {"bridge/examples/exchange/health-valid.json": {**answer("health"), "response": {"status": 400, "body": {"plain": "x"}}}}
        released = {"bridge/exchange.schema.json": refused(400), **example}
        self.assertEqual({("ok", ())}, {(status, tuple(why)) for status, why in compat(released, released, CLIENT_LAGS).values()})
        said = compat(released, {"bridge/exchange.schema.json": refused(422), **example}, CLIENT_LAGS)
        self.assertEqual("FAIL", said["new:bridge/exchange.schema.json"][0])

    def test_the_loosening_reaches_array_elements(self):
        """Where the older side receives, a new field inside an array element is free: the closed element is loosened
        wherever it stands, under items, prefixItems, anyOf or oneOf. A field the released element requires is still
        demanded of the new example."""

        def frames(hold, fields):
            """An array property whose elements are the closed object of `fields`, held by `hold` beside another shape."""
            return {"type": "array", "description": "frames", **hold(closed({n: field() for n in fields}, fields), closed({"part": field()}, ("part",)))}

        holds = {
            "items": lambda element, other: {"items": element},
            "prefixItems": lambda element, other: {"prefixItems": [element], "items": False},
            "anyOf": lambda element, other: {"items": {"anyOf": [element, other]}},
            "oneOf": lambda element, other: {"items": {"oneOf": [element, other]}},
        }
        for name, hold in holds.items():
            with self.subTest(under=name):
                released = direction({"m": message("m", {"frames": frames(hold, ["text"])}, ("type", "frames"))})
                new = direction({"m": message("m", {"frames": frames(hold, ["text", "note"])}, ("type", "frames"))})
                example = {"type": "m", "frames": [{"text": "a", "note": "n"}]}
                said = compat({"line/d.schema.json": released}, {"line/d.schema.json": new, "line/examples/d/m-valid.json": example}, APP_LAGS)
                self.assertEqual(("ok", []), said["new:line/examples/d/m-valid.json"])
        released = direction({"m": message("m", {"frames": frames(holds["items"], ["text"])}, ("type", "frames"))})
        new = direction({"m": message("m", {"frames": frames(holds["items"], ["note"])}, ("type", "frames"))})
        said = compat({"line/d.schema.json": released}, {"line/d.schema.json": new, "line/examples/d/m-valid.json": {"type": "m", "frames": [{"note": "n"}]}}, APP_LAGS)
        self.assertEqual(("FAIL", ["/frames/0/text"]), said["new:line/examples/d/m-valid.json"])

    def test_a_const_of_another_type_pins_no_string(self):
        """A route is pinned by a const equal to the method and the path of a request, which are strings: a number or a
        boolean never pins its string spelling. A string const, the same JSON value, an enum of strings and a pattern pin."""
        for node, value in (({"const": 200}, "200"), ({"const": 0}, "0"), ({"const": 1.5}, "1.5"), ({"const": True}, "True"), ({"const": False}, "False"), ({"enum": [200, "GET"]}, "200")):
            with self.subTest(pins=node, of=value):
                self.assertFalse(check.pinned_value(node, value))
        for node, value in (({"const": "GET"}, "GET"), ({"const": 200}, 200), ({"enum": ["GET", "POST"]}, "GET"), ({"pattern": "^/h"}, "/health")):
            with self.subTest(pins=node, of=value):
                self.assertTrue(check.pinned_value(node, value))
        schema = direction({"health": route("health"), "odd": route("health", path=200)})
        self.assertEqual(["health"], check.pinning_defs(schema, {"request": {"method": "GET", "path": "/health"}}))
        self.assertEqual([], check.pinning_defs(schema, {"request": {"method": "GET", "path": "200"}}))


class SourceIdTest(unittest.TestCase):
    def test_what_changes_the_source_id(self):
        """The source ID follows the workspace manifests and the Rust sources of the members' src folders: a directory
        link to a folder of sources, a link to a source, a folder named target under src and a file named target leave
        it as it was, and a Rust source changes it. A source whose name is not UTF-8 changes it by the bytes of its
        name, not by a lossy spelling, which is the name of another file."""
        from velody_native import id_of

        def workspace(name=b"lib.rs"):
            """A workspace of one crate with one Rust source, NAME in the bytes of the file system."""
            root = Path(tempfile.mkdtemp(prefix="velody-source-id-"))
            self.addCleanup(shutil.rmtree, root, True)
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["logic"]\n')
            src = root / "logic/src"
            src.mkdir(parents=True)
            (root / "logic/Cargo.toml").write_text('[package]\nname = "logic"\n')
            (src / os.fsdecode(name)).write_text("fn main() {}")
            return root, src

        def leaves(added, make, undo):
            """What `make` adds under src leaves the ID as it was."""
            with self.subTest(added=added):
                make()
                try:
                    self.assertEqual(before, id_of(root))
                finally:
                    undo()

        root, src = workspace()
        elsewhere = root / "elsewhere"
        elsewhere.mkdir()
        (elsewhere / "real.rs").write_text("fn other() {}")
        before = id_of(root)
        link, alias, target = src / "linked", src / "alias.rs", src / "target"

        def build_output():
            target.mkdir()
            (target / "out.rs").write_text("fn out() {}")

        leaves("a directory link to a folder with a Rust source", lambda: link.symlink_to(elsewhere, target_is_directory=True), link.unlink)
        leaves("a link to a Rust source", lambda: alias.symlink_to(elsewhere / "real.rs"), alias.unlink)
        leaves("a folder named target under src", build_output, lambda: shutil.rmtree(target))
        leaves("a file named target", lambda: target.write_text("build output"), target.unlink)
        (src / "new.rs").write_text("fn new() {}")
        self.assertNotEqual(before, id_of(root))
        raw, _ = workspace(b"caf\xe9.rs")
        spelled, _ = workspace("caf\ufffd.rs".encode())
        self.assertNotEqual(id_of(raw), id_of(spelled))


if __name__ == "__main__":
    unittest.main()
