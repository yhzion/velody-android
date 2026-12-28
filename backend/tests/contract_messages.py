"""The messages the backend writes down, read as they stand and held against their contracts.

Every ``msg("kind", key=...)`` call and every dict with a constant ``"type"``
handed to a narrow place -- ``StageLink._send``, ``PhoneSession._to_stage``,
``Session.send``, ``Session.tell``, ``Session._pass_on``,
``Session._tell_watchers``, ``Session.show_watchers`` and
``ws.send(json.dumps({...}))`` -- is judged with jsonschema against the
``$def`` of its type, as the runtime watch judges what runs: a key the
``$def`` does not have, a required key that is missing, a constant value
against its field, and the ``if``/``then`` needs of the ``$def``. What is
written out stands in the message as it stands; a key whose value only a run
knows leaves every required list and takes any value, so that its presence is
judged and its value is not. A message with a ``**spread`` loosens its ``$def``
of required and branch choice as well. A dict that a local name holds is
followed to the narrow call that takes it, and the calls in the head of a
compound statement (``if await session.send_json(...) is False:``) are read
like any other. ``Session.send`` fills ``id`` on ``moment`` and ``clear`` and
``seq`` on ``cue`` itself; those keys count as written there.

What this cannot see: a type or a field that only a run knows (``msg(kind,
**fields)``), anything behind a ``**spread``, a condition whose field is
written dynamically, and dicts that reach a narrow place through anything
but a local name; the runtime watch (``contract_watch``) judges those.

The page's JavaScript is read as text, the text of the file and not its lines,
so that a literal set over several of them is read all the same: every
``send({ type: 'x', ... })``, ``tell({ type: 'x', ... })`` and
``JSON.stringify({ type: 'x', ... })`` is judged as a Python message is: a key
the ``$def`` does not have and, unless it spreads, a required key that is
missing, a refusal; a key of an object the message carries is not a key of the
message, and a key written bare (``{ type: 'x', a }``) counts. A value written
out as a constant (``action: 'resume'``, ``on: true``, a number) is judged
against the ``const``, ``enum`` and ``type`` of its field; any other
expression only a run knows, so it takes any value. Kotlin is not read this
way: its keys sit in ``.put(...)`` chains over several lines and behind
conditions (``WireCodec.kt``), so a simple reader cannot pair them; what the
app sends is held to the text scan only.
"""
import ast
import copy
import importlib.util
import json
import re
from pathlib import Path

from jsonschema import Draft202012Validator

# line/direction of every narrow place: call name -> direction, per source file.
PHONE = "phone/gateway-to-phone"
TO_STAGE = "stage-control/gateway-to-stage"
TO_GATEWAY = "stage-control/stage-to-gateway"
TO_PAGE = "stage-page/stage-to-page"
BY_FIRST_ARG = "by first argument"  # _pass_on: a page when its first argument says page or ws
TO_SENDER = "cast/stage-to-sender"
TO_RECEIVER = "cast/stage-to-receiver"

# the page's JavaScript, read as text
PAGE_TO_STAGE = "stage-page/page-to-stage"
PAGE_TO_APP = "page-app/page-to-app"
JS_CALL = re.compile(r"\b(send|tell|JSON\.stringify)\(\{\s*type:\s*'([A-Za-z_]+)'")
JS_ENTRY = re.compile(r"([A-Za-z_][A-Za-z0-9_]*)\s*:\s*(.*)", re.DOTALL)
JS_NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")

# What any file of backend/ itself may call; a new file is read without being named here.
ANYWHERE = {"msg": PHONE, "_to_stage": TO_STAGE}
# Files with places of their own. A new file of backend/stage/ that speaks to a page or to the gateway is added here.
PLACES = {
    "stage_link.py": {"_send": TO_STAGE},
    "stage/cast.py": {"send": TO_SENDER, "_tell_receivers": TO_RECEIVER},
    "stage/director.py": {"send": TO_PAGE, "tell": TO_GATEWAY, "_tell_watchers": TO_PAGE, "show_watchers": TO_PAGE,
                          "_pass_on": BY_FIRST_ARG, "ws.send": TO_GATEWAY},
    "stage/cards.py": {"send": TO_PAGE, "tell": TO_GATEWAY, "_pass_on": BY_FIRST_ARG},
    "stage/lesson.py": {"send": TO_PAGE, "tell": TO_GATEWAY},
    "stage/performance.py": {"send": TO_PAGE, "tell": TO_GATEWAY, "_send": TO_PAGE,
                             "_pass_on": BY_FIRST_ARG},
}

# keys a narrow place fills in itself: Session.send stamps the screen number on moment and clear, and a cue's order.
FILLED = {(rel, TO_PAGE): {"moment": ["id"], "clear": ["id"], "cue": ["seq"]}
          for rel in ("stage/director.py", "stage/lesson.py", "stage/performance.py")}


def _changes(name):
    """What a refusal says leads on: the file of the schema and "How to change" in the README."""
    return f'see backend/contracts/{name}.schema.json and "How to change" in backend/contracts/README.md'


def _js_constant(text):
    """The JSON value of a constant written out, else None: anything else only a run knows."""
    t = text.strip()
    if t in ("true", "false", "null") or re.fullmatch(r"-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?", t):
        return json.loads(t)
    m = re.fullmatch(r"'([^'\\\n]*)'|\"([^\"\\\n]*)\"", t)
    return None if m is None else (m[1] if m[1] is not None else m[2])


def _written(text, start):
    """The keys of an object literal with the text of each value; `None` where the key stands
    bare. Strings and nestings are counted: a key of what it carries is not a key of the message."""
    written, spread, buf, depth, quote = {}, False, [], 1, ""

    def take():
        nonlocal spread
        entry = "".join(buf).strip(); buf.clear()
        if entry.startswith("..."):
            spread = True
        elif (m := JS_ENTRY.fullmatch(entry)):
            written[m[1]] = m[2]
        elif JS_NAME.fullmatch(entry):
            written[entry] = None

    i = start
    while i < len(text):
        c = text[i]
        if quote:
            buf.append(c)
            if c == "\\" and i + 1 < len(text):
                buf.append(text[i + 1]); i += 1
            elif c == quote:
                quote = ""
        elif c in "'\"":
            quote = c; buf.append(c)
        elif c in "{[":
            depth += 1; buf.append(c)
        elif c == "}" and depth == 1:
            break
        elif c in "}]":
            depth -= 1; buf.append(c)
        elif c == "," and depth == 1:
            take()
        else:
            buf.append(c)
        i += 1
    take()
    return written, spread


def _constant(node):
    """The JSON value of a node written out as constants, or None while one part of it is not."""
    if isinstance(node, ast.Constant):
        return node.value
    if isinstance(node, (ast.List, ast.Tuple)):
        items = [_constant(e) for e in node.elts]
        return items if None not in items else None
    if isinstance(node, ast.Dict) and all(k is not None for k in node.keys):
        keys = [_constant(k) for k in node.keys]
        values = [_constant(v) for v in node.values]
        if None not in keys and None not in values:
            return dict(zip(keys, values))
    return None


_spec = importlib.util.spec_from_file_location("contract_check_read", Path(__file__).resolve().parent.parent / "contracts/check.py")
check = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(check)


def _schemas(root):
    """(line/direction, name) -> the $def, and (line/direction) -> the whole schema, read once."""
    defs, schemas = {}, {}
    dirs, rows = check.directions(str(Path(root) / "backend" / "contracts"))
    assert not rows, rows
    wanted = {d for table in (ANYWHERE, *PLACES.values()) for d in table.values() if d != BY_FIRST_ARG} \
        | {TO_PAGE, TO_GATEWAY, PAGE_TO_STAGE, PAGE_TO_APP}
    for line, direction, _spec in dirs:
        name = f"{line}/{direction}"
        if name not in wanted:
            continue
        ok, schema, why = check.load_schema(Path(root) / "backend" / "contracts" / line / f"{direction}.schema.json", direction)
        assert ok, f"{line}/{direction}: {why}"
        schemas[name] = schema
        for def_name, body in check.defs_of(schema).items():
            defs[(name, def_name)] = body
    return defs, schemas


def _instance(msg, fills):
    """The message as it stands: the values written out; a key only a run knows, or one the place stamps, is None and relaxed."""
    instance, relaxed = {}, set()
    for key, node in msg.keys.items():
        value = _constant(node)
        if value is None and not isinstance(node, ast.Constant):
            relaxed.add(key)
            instance[key] = None
        else:
            instance[key] = value
    for key in fills:
        instance.setdefault(key, None)
        relaxed.add(key)
    return instance, relaxed


def _drop_required(node):
    """Every required list and branch choice gone, for a message that spreads."""
    if isinstance(node, dict):
        node.pop("required", None)
        node.pop("oneOf", None)
        for sub in node.values():
            _drop_required(sub)
    elif isinstance(node, list):
        for sub in node:
            _drop_required(sub)


def _relax(node, keys):
    """A relaxed key takes any value and leaves every required list; the walk stays out of properties and items."""
    if isinstance(node, dict):
        known = node.get("properties")
        if isinstance(known, dict):
            for key in keys & known.keys():
                node["properties"][key] = {}
        if isinstance(node.get("required"), list):
            node["required"] = [k for k in node["required"] if k not in keys]
        for name, sub in node.items():
            if name not in ("properties", "items"):
                _relax(sub, keys)
    elif isinstance(node, list):
        for sub in node:
            _relax(sub, keys)


_VALIDATORS = {}


def _validator(schemas, name, kind, relaxed, spread):
    """The one validator of a $def; a relaxed key takes any value, a spread loosens required and branch choice."""
    key = (name, kind, frozenset(relaxed), spread)
    if key not in _VALIDATORS:
        schema = copy.deepcopy(schemas[name])
        if spread:
            _drop_required(schema["$defs"][kind])
        _relax(schema["$defs"][kind], relaxed)
        _VALIDATORS[key] = Draft202012Validator({"$schema": check.URI, "$defs": schema["$defs"], "$ref": f"#/$defs/{kind}"})
    return _VALIDATORS[key]


def _line(name, kind, place, error):
    """The one line about a message that its $def does not take."""
    path = check.first_reason([error])
    if error.validator == "required":
        what = "the $def requires it -- write it here"
    elif error.validator in ("additionalProperties", "unevaluatedProperties"):
        what = "the $def has no such key -- write the key the contract names"
    else:
        what = check.one_line(error.message)
    return f"{name} {kind} at {place}: refused at {path}: {what} -- {_changes(name)}"


def _lines(schemas, name, kind, instance, relaxed, spread, place):
    """The lines about one message that its $def does not take, one per refusal path."""
    lines, told = [], set()
    for error in _validator(schemas, name, kind, relaxed, spread).iter_errors(instance):
        path = check.first_reason([error])
        if path not in told:
            told.add(path)
            lines.append(_line(name, kind, place, error))
    return lines


def _judge(defs, schemas, name, kind, msg, place, spread, fills):
    """The lines about one message that its $def does not take."""
    if (name, kind) not in defs:
        return [f"{name} {kind} at {place}: refused at /type: the schema has no $def for {kind}; add the $def or remove the sender -- {_changes(name)}"]
    instance, relaxed = _instance(msg, fills)
    return _lines(schemas, name, kind, instance, relaxed, spread, place)


def _judge_js(defs, schemas, name, kind, written, spread, place):
    """The lines about one page message that its $def does not take."""
    if (name, kind) not in defs:
        return [f"{name} {kind} at {place}: refused at /type: the schema has no $def for {kind}; add the $def or remove the sender -- {_changes(name)}"]
    instance, relaxed = {"type": kind}, set()
    for key, value in written.items():
        value = _js_constant(value) if value is not None else None
        if value is None:  # a bare key, an expression, or null: only its presence is judged
            relaxed.add(key)
        instance[key] = value
    return _lines(schemas, name, kind, instance, relaxed, spread, place)


class Read:
    """A refusal line per message a contract does not take, and per direction how many were read."""

    def __init__(self):
        self.refusals, self.counts = [], {}

    def seen(self, name):
        self.counts[name] = self.counts.get(name, 0) + 1


class _Field:
    """A dict or a msg call written in the source: the type it names, its keys, whether it spreads."""

    def __init__(self, kind, keys, spread):
        self.type, self.keys, self.spread = kind, keys, spread


def _typed_dict(node):
    """The type of a dict literal that writes "type" as a constant, else None."""
    for key, value in zip(node.keys, node.values):
        if isinstance(key, ast.Constant) and key.value == "type" and isinstance(value, ast.Constant) \
                and isinstance(value.value, str):
            return value.value
    return None


def _calls_of(node):
    """The calls in a statement, without the calls of functions defined inside it."""
    out = []
    for child in ast.iter_child_nodes(node):
        if isinstance(child, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef, ast.Lambda)):
            continue
        if isinstance(child, ast.Call):
            out.append(child)
        out += _calls_of(child)
    return out


class _Reader:
    def __init__(self, root, defs, schemas):
        self.root, self.defs, self.schemas, self.out = Path(root), defs, schemas, Read()

    def read(self):
        backend = self.root / "backend"
        for rel in sorted({path.name for path in backend.glob("*.py")} | PLACES.keys()):
            tree = ast.parse((backend / rel).read_text(encoding="utf-8"))
            self._functions(tree, rel)
        self._web()
        return self.out

    def _web(self):
        """The page's JavaScript messages, held against their contracts; the file's text is read, not its lines."""
        for path in sorted((self.root / "backend" / "stage" / "web").glob("*.js")):
            text = path.read_text(errors="replace")
            for m in JS_CALL.finditer(text):
                call, kind = m.group(1), m.group(2)
                no = text.count("\n", 0, m.start()) + 1
                name = PAGE_TO_APP if call == "tell" else PAGE_TO_STAGE
                written, spread = _written(text, m.end())
                self.out.seen(name)
                self.out.refusals += _judge_js(self.defs, self.schemas, name, kind, written, spread,
                                               f"backend/stage/web/{path.name}:{no}")

    def _functions(self, node, rel):
        """Functions at any depth, each once, with the statements of its own scope."""
        for child in ast.iter_child_nodes(node):
            if isinstance(child, (ast.FunctionDef, ast.AsyncFunctionDef)):
                self._body(child.body, {}, rel)
            self._functions(child, rel)

    def _body(self, stmts, held, rel):
        """One scope: what its names hold, and every narrow call in its statements."""
        for st in stmts:
            if isinstance(st, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                continue  # another reader pass walks it with a scope of its own
            targets = st.targets if isinstance(st, ast.Assign) else \
                [st.target] if isinstance(st, ast.AnnAssign) and st.value is not None else []
            value = st.value if targets else None
            if isinstance(value, ast.Dict) and _typed_dict(value) and all(isinstance(t, ast.Name) for t in targets):
                for target in targets:
                    held[target.id] = self._literal_field(value)
            if isinstance(st, ast.Try):
                blocks = [st.body, st.orelse, st.finalbody] + [h.body for h in st.handlers]
                heads = [h.type for h in st.handlers if h.type is not None]
            elif isinstance(st, (ast.With, ast.AsyncWith)):
                blocks = [st.body]; heads = [item.context_expr for item in st.items]
            elif isinstance(st, (ast.If, ast.While)):
                blocks = [st.body, st.orelse]; heads = [st.test]
            elif isinstance(st, (ast.For, ast.AsyncFor)):
                blocks = [st.body, st.orelse]; heads = [st.iter]
            elif isinstance(st, ast.Match):
                blocks = [case.body for case in st.cases]
                heads = [st.subject] + [case.guard for case in st.cases if case.guard is not None]
            else:
                blocks = heads = None
            if blocks:
                for head in heads:  # a narrow call in the head is judged too
                    for call in _calls_of(head):
                        self._call(call, held, rel)
                for block in blocks:  # what a name holds flows into the blocks below it
                    if block:
                        self._body(block, held, rel)
            else:
                for call in _calls_of(st):
                    self._call(call, held, rel)

    def _call(self, call, held, rel):
        table = PLACES.get(rel, ANYWHERE)
        func = call.func
        if isinstance(func, ast.Attribute) and func.attr == "send" and "ws.send" in table \
                and ast.unparse(func.value) == "ws":
            self._dict_args(call, table["ws.send"], held, rel)
            return
        name = func.attr if isinstance(func, ast.Attribute) else getattr(func, "id", None)
        if name not in table:
            return
        direction = table[name]
        if direction == BY_FIRST_ARG:
            if not call.args:
                return
            first = ast.unparse(call.args[0])
            if "page" not in first and first != "ws":
                return  # a control link is judged at run time, by who holds it
            direction = TO_PAGE
        if name == "msg":
            self._msg_call(call, direction, rel)
        else:
            self._dict_args(call, direction, held, rel)

    def _msg_call(self, call, direction, rel):
        """msg("kind", key=..., **rest): the type is the first argument, the keys the keywords."""
        if not call.args or not isinstance(call.args[0], ast.Constant) or not isinstance(call.args[0].value, str):
            return  # the type is only known at run time; the watch judges it there
        keys, spread = {}, False
        for keyword in call.keywords:
            if keyword.arg is None:
                spread = True
            else:
                keys[keyword.arg] = keyword.value
        field = _Field(call.args[0].value, {"type": call.args[0], **keys}, spread)
        self._hold(direction, field.type, field, rel, call)

    def _dict_args(self, call, direction, held, rel):
        """Dicts with a constant type handed to the place, directly or through a name of this scope."""
        for arg in call.args:
            if isinstance(arg, ast.Call) and isinstance(arg.func, ast.Attribute) and arg.func.attr == "dumps" \
                    and ast.unparse(arg.func.value) == "json":
                arg = arg.args[0]  # ws.send(json.dumps({...})): the dict is what the message is
            field = None
            if isinstance(arg, ast.Dict) and _typed_dict(arg) is not None:
                field = self._literal_field(arg)
            elif isinstance(arg, ast.Name) and isinstance(held.get(arg.id), _Field):
                field = held[arg.id]
            if field is not None:
                self._hold(direction, field.type, field, rel, call)
        for keyword in call.keywords:
            if keyword.arg is not None and isinstance(keyword.value, ast.Dict) and _typed_dict(keyword.value):
                self._hold(direction, _typed_dict(keyword.value), self._literal_field(keyword.value), rel, call)

    def _literal_field(self, node):
        keys, spread = {}, False
        for key, value in zip(node.keys, node.values):
            if key is None:
                spread = True
            elif isinstance(key, ast.Constant) and isinstance(key.value, str):
                keys[key.value] = value
        return _Field(_typed_dict(node), keys, spread)

    def _hold(self, direction, kind, field, rel, call):
        place = f"backend/{rel}:{call.lineno}"
        fills = FILLED.get((rel, direction), {}).get(kind, [])
        lines = _judge(self.defs, self.schemas, direction, kind, field, place, field.spread, fills)
        self.out.seen(direction)
        self.out.refusals += lines


def read(root):
    """Read the backend sources under `root` and hold every written message against its contract."""
    defs, schemas = _schemas(root)
    return _Reader(root, defs, schemas).read()
