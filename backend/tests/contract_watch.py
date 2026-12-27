"""The contract watch. Importing this module puts it on: every later call
through a narrow place is held against the $def of its type, and a refusal
is recorded, not raised. No product code changes: wrappers only, installed
on the classes and modules already imported (or imported here, after the
test module, which ``run.py`` imports first, so that tests set their
environment before the wrappers go on).

A refusal is excused only by a line in ``contract_excused.json`` naming
this test file, direction, type and refusal path. An excuse that matched
nothing in this file is printed as a hint, not a failure.
"""
import importlib.util
import json
import sys
from pathlib import Path

from jsonschema import Draft202012Validator

HERE = Path(__file__).resolve().parent
BACKEND = HERE.parent
ROOT = HERE.parents[1]
for _p in (str(BACKEND), str(BACKEND / "stage")):
    if _p not in sys.path:
        sys.path.insert(0, _p)

_spec = importlib.util.spec_from_file_location("contract_check_watch", ROOT / "backend/contracts/check.py")
check = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(check)

TEST = ""  # test file stem, set by run.py before the suite runs
INSTALLED = False
REFUSALS = []  # unexcused: (direction, type, path, place)
USED_EXCUSES = set()  # indices into EXCUSES that matched in this file

_EXCUSE_PATH = HERE / "contract_excused.json"
EXCUSES = []
if _EXCUSE_PATH.is_file():
    EXCUSES = json.loads(_EXCUSE_PATH.read_text(encoding="utf-8"))

_SCHEMAS = {}  # (line, direction) -> schema
_VALIDATORS = {}  # (line, direction, type) -> Draft202012Validator
_VERDICTS = {}  # (line, direction, canonical json) -> None (ok) or (path, type)


def _schema(line, direction):
    key = (line, direction)
    if key not in _SCHEMAS:
        ok, schema, why = check.load_schema(ROOT / "backend/contracts" / line / f"{direction}.schema.json", direction)
        if not ok:
            raise RuntimeError(f"{line}/{direction}: {why}")
        _SCHEMAS[key] = schema
    return _SCHEMAS[key]


def _validator(line, direction, name):
    key = (line, direction, name)
    if key not in _VALIDATORS:
        schema = _schema(line, direction)
        _VALIDATORS[key] = Draft202012Validator(
            {"$schema": check.URI, "$defs": check.defs_of(schema), "$ref": f"#/$defs/{name}"})
    return _VALIDATORS[key]


def _excused(line, direction, name, path):
    for i, entry in enumerate(EXCUSES):
        if (entry.get("test") == TEST and entry.get("direction") == f"{line}/{direction}"
                and entry.get("type") == name and entry.get("path") == path):
            USED_EXCUSES.add(i)
            return True
    return False


def _paths(errors):
    """Every refusal path of one message, in the order of their kind, none twice."""
    return list(dict.fromkeys(check.first_reason([e]) for e in errors))


def judge(line, direction, place, inst):
    """Hold one built message against the $def of its type; every refusal path kept, record, never raise."""
    if not isinstance(inst, dict):
        _record(line, direction, place, inst, "/type")
        return
    name = inst.get("type")
    try:
        key = (line, direction, json.dumps(inst, sort_keys=True, ensure_ascii=False))
    except (TypeError, ValueError):
        key = None
    if key is not None and key in _VERDICTS:
        verdict = _VERDICTS[key]
    else:
        if not isinstance(name, str) or name not in check.defs_of(_schema(line, direction)):
            verdict = ("/type",)
        else:
            verdict = tuple(_paths(_validator(line, direction, name).iter_errors(inst)))
        if key is not None:
            _VERDICTS[key] = verdict
    for path in verdict:
        _record(line, direction, place, inst, path)


def _record(line, direction, place, inst, path, name=None):
    if name is None:
        name = inst.get("type") if isinstance(inst, dict) else "?"
    if not isinstance(name, str):
        name = "?"
    if _excused(line, direction, name, path):
        return
    row = (f"{line}/{direction}", name, path, place)
    if not any(r[:3] == row[:3] for r in REFUSALS):  # one report per direction/type/path
        REFUSALS.append(row)


def see(name):
    """What a refusal says leads on: the file of the schema and "How to change" in the README."""
    return f'see backend/contracts/{name}.schema.json and "How to change" in backend/contracts/README.md'


def _judge_exchange(self, code, obj):
    """Handler._send: judge the JSON exchange against its $def by method, path, status; the server goes on whatever the watch does."""
    name = None
    try:
        method, path = self.command, self.path
        if method == "GET" and path == "/health" and code == 200:
            name = "get-health-200"
        elif method == "GET" and code == 404:
            name = "get-404"
        elif method == "POST" and code == 404:
            name = "post-404"
        else:
            return  # media exchanges go out through media_route, not _send
        body = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        inst = {"request": {"headers": dict(self.headers), "method": method, "path": path},
                "response": {"body": obj, "status": code,
                             "headers": {"Content-Type": "application/json; charset=utf-8",
                                         "Content-Length": str(len(body)), "Connection": "close"}}}
        for p in _paths(_validator("bridge", "exchange", name).iter_errors(inst)):
            _record("bridge", "exchange", "Handler._send", inst, p, name)
    except Exception as error:
        _record("watch", "error", f"Handler._send ({check.one_line(error)})", None, "/watch", "contract_watch")


def install():
    global INSTALLED
    if INSTALLED:
        return
    import protocol
    import stage_link
    import test_stage_sandbox  # noqa: F401 (first: the stage gets an empty home and not the live one)
    import voice_gateway
    import director
    import server

    orig_msg = protocol.msg

    def msg(kind, **fields):
        judge("phone", "gateway-to-phone", "protocol.msg", {"type": kind, **fields})
        return orig_msg(kind, **fields)

    protocol.msg = msg
    voice_gateway.msg = msg

    orig_send_json = voice_gateway.PhoneSession.send_json

    async def send_json(self, payload):
        try:
            judge("phone", "gateway-to-phone", "PhoneSession.send_json", json.loads(payload))
        except (ValueError, TypeError):
            pass
        return await orig_send_json(self, payload)

    voice_gateway.PhoneSession.send_json = send_json

    orig_to_stage = voice_gateway.PhoneSession._to_stage

    def to_stage(self, message):
        judge("stage-control", "gateway-to-stage", "PhoneSession._to_stage", message)
        return orig_to_stage(self, message)

    voice_gateway.PhoneSession._to_stage = to_stage

    orig_stage_send = stage_link.StageLink._send

    def stage_send(self, message):
        judge("stage-control", "gateway-to-stage", "StageLink._send", message)
        return orig_stage_send(self, message)

    stage_link.StageLink._send = stage_send

    orig_pass_on = director.Session._pass_on

    @staticmethod
    async def pass_on(link, msg):
        if link in director.CONTROLS:
            judge("stage-control", "stage-to-gateway", "Session._pass_on", msg)
        else:
            judge("stage-page", "stage-to-page", "Session._pass_on", msg)
        return await orig_pass_on(link, msg)

    director.Session._pass_on = pass_on

    orig_tell = director.Session.tell

    async def tell(self, msg):
        judge("stage-control", "stage-to-gateway", "Session.tell", msg)
        return await orig_tell(self, msg)

    director.Session.tell = tell

    orig_watchers = director.Session._tell_watchers

    def tell_watchers(self, *msgs):
        for m in msgs:
            judge("stage-page", "stage-to-page", "Session._tell_watchers", m)
        return orig_watchers(self, *msgs)

    director.Session._tell_watchers = tell_watchers

    orig_handler_send = server.Handler._send

    def handler_send(self, code, obj):
        _judge_exchange(self, code, obj)
        return orig_handler_send(self, code, obj)

    server.Handler._send = handler_send
    INSTALLED = True


install()
