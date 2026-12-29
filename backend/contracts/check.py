#!/usr/bin/env python3
"""Check contract schemas and examples. Modes: examples, lint, compat."""
import copy, json, math, re, sys
from pathlib import Path
from jsonschema import Draft202012Validator
URI = "https://json-schema.org/draft/2020-12/schema"
KEYS = set("""$schema $comment title description default type properties required additionalProperties items prefixItems
minItems maxItems uniqueItems enum const oneOf anyOf allOf not if then else minimum maximum exclusiveMinimum exclusiveMaximum
multipleOf minLength maxLength pattern minProperties contains propertyNames dependentRequired $defs $ref unevaluatedProperties
binary""".split())
TOOL = Path(__file__).resolve().parent
LONE = re.compile("[\ud800-\udfff]")

# ---- one reader for every file. It reads what serde_json reads too, so that both tools see the same JSON: -0 and an
# integer beyond 64 bits are a float; a float out of range, nesting deeper than 127 and a lone surrogate written as a
# \uD800 escape are not JSON. It refuses also a key twice in one object, which the Rust tool takes as the last one.
# read gives (True, value, "") or (False, None, reason).
def integer(s): return float(s) if s == "-0" or not -2**63 <= int(s) < 2**64 else int(s)
def pairs(ps):
    """The object of the pairs of a JSON text; a key twice in one object is not JSON."""
    if len(dict(ps)) != len(ps): raise ValueError("a key twice in one object")
    return dict(ps)
def lossy(n): return LONE.sub("\ufffd", n)
def unreadable(v, depth=1):
    if isinstance(v, float) and not math.isfinite(v): return "a float out of range"
    if isinstance(v, str) and LONE.search(v): return "a lone surrogate"
    if isinstance(v, (dict, list)):
        if depth > 127: return "nesting deeper than 127"
        for k, x in (v.items() if isinstance(v, dict) else enumerate(v)):
            if why := unreadable(k, depth) or unreadable(x, depth + 1): return why
    return ""
def read(p):
    try:
        v = json.loads(Path(p).read_bytes().decode("utf-8"), parse_int=integer, object_pairs_hook=pairs)
        why = unreadable(v)
        return (False, None, f"{Path(p).name}: {why}") if why else (True, v, "")
    except (OSError, ValueError, RecursionError) as e:
        return False, None, f"{Path(p).name}: {' '.join(str(e).split())}"
def one_line(e): return " ".join(str(e).split())
def esc(x): return str(x).replace("~", "~0").replace("/", "~1")
def ptr(parts): return "".join("/" + esc(x) for x in parts)
def defs_of(schema): return schema["$defs"] if isinstance(schema, dict) and isinstance(schema.get("$defs"), dict) else {}
def load_schema(p, direction):
    """A schema both tools can use: JSON, an object, $schema the 2020-12 URI, accepted by check_schema; a direction
    schema has a non-empty $defs of objects. What fails here is one FAIL line and is not guarded again."""
    ok, schema, why = read(p)
    if not ok: return ok, schema, why
    if not isinstance(schema, dict): return False, None, "not an object"
    if schema.get("$schema") != URI: return False, None, f"$schema is {schema.get('$schema')!r}"
    try:
        Draft202012Validator.check_schema(schema)
        defs = schema.get("$defs", {})
        if direction and (not defs or any(not isinstance(d, dict) for d in defs.values())):
            return False, None, "$defs must hold at least one $def, each an object"
        return True, schema, ""
    except Exception as ex:
        at = ptr(list(getattr(ex, "absolute_path", []))) or "/"
        return False, None, f"schema error at {at}: {one_line(getattr(ex, 'message', ex))}"
def load_lines(root):
    ok, v, e = read(Path(root) / "lines.json")
    if not ok or not isinstance(v, dict) or not v:
        return None, [e] if not ok else ["lines.json must be an object with at least one line"]
    reasons, dirs = [], []
    for line, spec in sorted(v.items()):
        ds = spec.get("directions") if isinstance(spec, dict) else None
        if not isinstance(ds, dict) or not ds: reasons.append(f"{line} must be an object with at least one direction"); continue
        ends = set()
        for d in sorted(ds):
            s = ds[d]
            if not isinstance(s, dict): reasons.append(f"{line}/{d} is not an object"); continue
            if s.get("kind") not in ("messages", "exchange", "files") or not isinstance(s.get("from"), str) \
                    or not isinstance(s.get("to"), str):
                reasons.append(f"{line}/{d} kind must be messages, exchange or files and from and to must be names")
            else: ends.update((s["from"], s["to"]))
            dirs.append((line, d, {**s, "older": spec.get("older")}))
        if not isinstance(older := spec.get("older"), str) or older not in ends:
            reasons.append(f"{line} older must be from or to of its directions")
    return (None, reasons) if reasons else (dirs, [])
def directions(root):
    """The directions of lines.json under ROOT, and rows that stand in their place when they cannot be used."""
    if not Path(root).is_dir(): return None, [("FAIL", str(root), ["no such directory"])]
    dirs, errs = load_lines(root)
    return dirs, [("FAIL", "lines.json", errs)] if errs else []

# ---- validating: the whole schema decides, a $def only explains
def first_reason(errors):
    """A missing field first, then a wrong value, then an unknown field; each by its path."""
    prio = {"required": 0, "type": 1, "enum": 1, "const": 1, "additionalProperties": 2, "unevaluatedProperties": 2}
    errors.sort(key=lambda e: (prio.get(e.validator, 3), ptr(list(e.absolute_path)), e.message)); e = errors[0]
    if e.validator == "required":
        m = re.search(r"'([^']+)'", e.message); return ptr(list(e.absolute_path) + [m.group(1) if m else ""])
    if e.validator in ("additionalProperties", "unevaluatedProperties"):
        names = sorted(re.findall(r"'([^']+)'", e.message)); return ptr(list(e.absolute_path) + [names[0] if names else ""])
    return ptr(list(e.absolute_path)) or "/type"
def explained(schema, inst, name=None):
    """(True, "") when the whole schema accepts; else (False, why): the first refusal of the whole schema, or of the
    $def `name` read with all $defs, or 'several shapes accept it' when that $def alone accepts."""
    try:
        errors = list(Draft202012Validator(schema).iter_errors(inst))
        if not errors: return True, ""
        if name is None: return False, first_reason(errors)
        errors = list(Draft202012Validator({"$schema": URI, "$defs": defs_of(schema), "$ref": f"#/$defs/{name}"}).iter_errors(inst))
        return False, first_reason(errors) if errors else "several shapes accept it"
    except Exception as e: return False, f"bad schema: {one_line(e)}"

# ---- comparing examples
def same(a, b, edits=True):
    """JSON equality; only the count of edits (edits) tells 1 from 1.0. true never equals 1."""
    if isinstance(a, bool) or isinstance(b, bool): return isinstance(a, bool) and isinstance(b, bool) and a is b
    if isinstance(a, (int, float)) or isinstance(b, (int, float)):
        return isinstance(a, (int, float)) and isinstance(b, (int, float)) and a == b and (not edits or type(a) is type(b))
    if type(a) is not type(b): return False
    if isinstance(a, dict): return a.keys() == b.keys() and all(same(a[k], b[k], edits) for k in a)
    if isinstance(a, list): return len(a) == len(b) and all(same(x, y, edits) for x, y in zip(a, b))
    return a == b
def diff(a, b, path=""):
    """The JSON paths where `a` and `b` differ: a key added, removed or changed counts once, whatever stands under it."""
    if same(a, b): return []
    if isinstance(a, dict) and isinstance(b, dict):
        return [x for k in sorted(set(a) | set(b)) for x in
                ([f"{path}/{esc(k)}"] if k not in a or k not in b else diff(a[k], b[k], f"{path}/{esc(k)}"))]
    if isinstance(a, list) and isinstance(b, list):
        return [x for i in range(max(len(a), len(b))) for x in
                ([f"{path}/{i}"] if i >= len(a) or i >= len(b) else diff(a[i], b[i], f"{path}/{i}"))]
    return [path or "/"]
def classify(fn):
    """(kind, NAME, format) of the name of an example file, or None for a name of another form."""
    fmt, stem = ("json", fn[:-5]) if fn.endswith(".json") else ("pcm", fn[:-4]) if fn.endswith(".pcm") else (None, None)
    if fmt is None: return None
    for sep, kind in (("-invalid-", "invalid"), ("-valid-", "valid")):
        if sep in stem:
            i = stem.find(sep)
            return (kind, stem[:i], fmt) if stem[:i] and stem[i + len(sep):] else None
    return ("valid", stem[:-6], fmt) if stem.endswith("-valid") and stem[:-6] else None
def frame_size(binary):
    """Bytes per sample of a `binary` descriptor, or None when it names none: pcm_s16le with 1 channel is 2."""
    enc = binary.get("encoding") if isinstance(binary, dict) else None
    m = re.fullmatch(r"pcm_[suf]([0-9]{1,20})(?:le|be)", enc) if isinstance(enc, str) else None
    ch = binary.get("channels") if isinstance(binary, dict) else None
    if not m or int(m[1]) % 8 or type(ch) is not int or ch < 1: return None
    size = int(m[1]) // 8 * ch
    return size if size < 2**64 else None
def frame_row(path, data, size, kind):
    """A frame of a whole number of samples is ok, a partial one in a -invalid slot is refused, anything else fails."""
    why = f"frame of {len(data)} bytes, {size} bytes per sample"
    return (("ok", path, []) if kind == "valid" and len(data) % size == 0 else
            ("refused", path, [why]) if kind != "valid" and len(data) % size else ("FAIL", path, [why]))
def edit_row(erel, path, fn, v, schema, valids):
    if explained(schema, v)[0]: return ("FAIL", path, ["passes its schema"])
    if not valids: return ("FAIL", path, [f"no valid example for {classify(fn)[1]}"])
    edits = [(len(paths := diff(vv, v)), f"{erel}/{f2}", paths) for f2, vv in valids.items()]
    n, vp, paths = min(edits, key=lambda t: (t[0], t[1]))
    if n == 1: return ("refused", path, [f"one edit from {vp}: {paths[0]}"])
    return ("FAIL", path, [f"{n} edits from {vp}: {', '.join(paths)}"])
def check_examples(erel, exdir, schema):
    """Every file of a direction's examples; then a row when a $def or the binary descriptor lacks an example.
    A -invalid JSON example is refused when it differs from a -valid example of its NAME in exactly one JSON path."""
    defs, size, rows = defs_of(schema), frame_size(schema.get("binary")), []
    try: files = sorted(p.name for p in exdir.iterdir() if p.is_file())
    except OSError: files = []
    named = {fn: classify(fn) for fn in files if fn.isascii()}
    reads = {fn: read(exdir / fn) for fn in named if named[fn] and named[fn][2] == "json"}
    for fn in files:
        if fn not in named: rows.append(("FAIL", f"{erel}/{lossy(fn)}", ["file name is not ASCII"])); continue
        path, (kind, name, fmt) = f"{erel}/{fn}", named[fn] or (None, None, None)
        if kind is None: rows.append(("FAIL", path, ["unknown example name"])); continue
        if fmt == "pcm":
            if not size: rows.append(("FAIL", path, ["no usable binary descriptor"])); continue
            try: rows.append(frame_row(path, (exdir / fn).read_bytes(), size, kind))
            except OSError as ex: rows.append(("FAIL", path, [str(ex)]))
        elif not reads[fn][0]: rows.append(("FAIL", path, [reads[fn][2]]))
        elif name not in defs: rows.append(("FAIL", path, [f"no $def for {name}"]))
        elif kind == "valid":
            good, why = explained(schema, reads[fn][1], name)
            rows.append(("ok", path, []) if good else ("FAIL", path, [why]))
        else: rows.append(edit_row(erel, path, fn, reads[fn][1], schema, {f2: r[1] for f2, r in reads.items()
                                                                         if named[f2][0] == "valid" and r[0] and named[f2][1] == name}))
    has = lambda kind, fmt, name=None: any(c and c[0] == kind and c[2] == fmt and (name is None or c[1] == name)
                                           for c in named.values())
    miss = [m for n in sorted(defs) for m in (f"no valid example for {n}" if not has("valid", "json", n) else "",
            f"no refused example for {n}" if not has("invalid", "json", n) else "") if m]
    if size and not has("valid", "pcm"): miss.append("no valid frame")
    if size and not has("invalid", "pcm"): miss.append("no refused frame")
    if miss: rows.append(("FAIL", erel, miss))
    return rows

# ---- lint: the rules of the contracts, on top of the loader
def children(node, path):
    """The schema nodes under `node` with the keyword that holds them: the names under properties and $defs, single subschemas, and lists of them."""
    out = [(f"{path}/{key}/{esc(n)}", sub, key) for key in ("properties", "$defs") if isinstance(node.get(key), dict)
           for n, sub in sorted(node[key].items())]
    out += [(f"{path}/{key}", node[key], key) for key in ("items", "not", "if", "then", "else", "contains", "propertyNames",
            "additionalProperties", "unevaluatedProperties") if isinstance(node.get(key), dict)]
    out += [(f"{path}/{key}/{i}", sub, key) for key in ("oneOf", "anyOf", "allOf", "prefixItems") if isinstance(node.get(key), list)
            for i, sub in enumerate(node[key]) if isinstance(sub, dict)]
    return out
def walk_nodes(node, path="", cond=False):
    """Every schema node with its path and whether it stands under `if`, a condition that describes no object; objects under unevaluatedProperties and inside lists included."""
    if isinstance(node, dict):
        yield path, node, cond
        for child_path, child, key in children(node, path): yield from walk_nodes(child, child_path, cond or key == "if")
# ---- the grammar of a pattern is README's; nothing else compiles and reads alike in Python's re and in the Rust crate
GRAMMAR = re.compile(r"\^(?:(?:[A-Za-z0-9/ _:,\-]|\\[./\-+*?()\[\]{}|^$]|\."
                     r"|\[\^?(?:(?:[A-Za-z0-9/_.:]|[a-z]-[a-z]|[A-Z]-[A-Z]|[0-9]-[0-9])+-?|-)\])"
                     r"(?:[+*?]|\{\d{1,4}(?:,\d{1,4})?\})?)*\$$")
def bad_pattern(p): return not GRAMMAR.fullmatch(p)
def cyclic(defs):
    """The first $def that a $ref in the $defs reaches from itself, directly or through other $defs, or None."""
    refs = {n: {node["$ref"][8:] for _, node, _ in walk_nodes(d) if "$ref" in node} for n, d in defs.items()}
    reach = lambda n, trail: n in trail or any(reach(m, trail + [n]) for m in refs.get(n, ()) if m in defs)
    return next((n for n in defs if reach(n, [])), None)
def walk_check(schema, defs, direction):
    reasons = []
    for path, node, cond in walk_nodes(schema):
        at = path or "/"
        reasons += [f"unknown keyword {k} at {at}" for k in sorted(node) if k not in KEYS]
        if "binary" in node and (path or not direction): reasons.append("binary only at the root of a direction schema")
        v = node.get("$ref")
        if "$ref" in node and not (re.fullmatch(r"#/\$defs/[A-Za-z0-9_-]+", v) and v[8:] in defs):
            reasons.append(f"$ref {v!r} at {at} must name a $def in this file")
        if "pattern" in node and bad_pattern(node["pattern"]):
            reasons.append(f"pattern at {at} uses a form the two validators read differently")
        if "multipleOf" in node and type(node["multipleOf"]) is not int: reasons.append(f"multipleOf at {at} must be a whole number")
        if "properties" in node and not cond:
            if direction and node.get("additionalProperties") is not False: reasons.append(f"{at} missing additionalProperties: false")
            req = node.get("required", [])
            reasons += [f"{path}/properties/{esc(n)} missing description" for n in sorted(node["properties"])
                        if direction and n not in req and not (isinstance(node["properties"][n], dict)
                                                               and node["properties"][n].get("description"))]
    return reasons
def def_reasons(d, kind, n):
    if d.get("type") != "object" or not d.get("required") or d.get("additionalProperties") is not False:
        return [f"$defs.{n} must be an object with required and additionalProperties: false"]
    out, props = [], d.get("properties", {})
    t = props.get("type")
    if kind == "messages" and (not isinstance(t, dict) or t.get("const") != n or "type" not in d["required"]):
        out.append(f"$defs.{n} must have properties.type.const and type in required")
    if kind == "exchange" and not {"request", "response"} <= set(d["required"]):
        out.append(f"$defs.{n} must require request and response")
    return out
def lint_one(root, rel, kind):
    """One schema file: the loader, then the rules; `kind` is the kind of its direction, None under common/."""
    ok, schema, why = load_schema(Path(root) / rel, kind is not None)
    if not ok: return ("FAIL", rel, [why])
    defs, reasons = defs_of(schema), walk_check(schema, defs_of(schema), kind is not None)
    if loop := cyclic(defs): reasons.append(f"$defs.{loop} is reached from itself by $ref")
    if kind:
        if schema.get("unevaluatedProperties") is not False: reasons.append("unevaluatedProperties must be false at the root")
        one = schema.get("oneOf")
        if not isinstance(one, list) or not one or any(not isinstance(o, dict) or set(o) != {"$ref"} for o in one):
            reasons.append("oneOf must hold only $ref")
        else:
            refs = [o["$ref"] for o in one]
            if sorted(refs) != sorted(f"#/$defs/{n}" for n in defs):
                reasons.append("oneOf must name each $def once")
        reasons += [r for n in sorted(defs) for r in def_reasons(defs[n], kind, n)]
    if kind and "binary" in schema:
        ok, cs, cwhy = load_schema(Path(root) / "common/binary.schema.json", False)
        if not ok: reasons.append(f"binary: common/binary.schema.json is not usable: {cwhy}")
        elif not explained(cs, schema["binary"])[0]: reasons.append("binary descriptor does not satisfy common/binary.schema.json")
    return ("FAIL", rel, reasons) if reasons else ("ok", rel, [])
def lint_examples(root, p):
    """The files of the examples directory beside the schema `p`, read strictly: a name that is not ASCII and a .json that is not JSON fail."""
    erel = f"{p.parent.relative_to(root)}/examples/{p.name.removesuffix('.schema.json')}"
    try: files = sorted(f for f in (p.parent / "examples" / p.name.removesuffix(".schema.json")).iterdir() if f.is_file())
    except FileNotFoundError: return []
    except OSError as ex: return [("FAIL", erel, [str(ex)])]
    return [("FAIL", f"{erel}/{lossy(f.name)}", ["file name is not ASCII" if not f.name.isascii() else read(f)[2]])
            for f in files if not f.name.isascii() or (f.name.endswith(".json") and not read(f)[0])]
def lint_mode(root):
    """Every *.schema.json under ROOT: those lines.json names, those under common/ and those under rules/; their examples are read strictly."""
    dirs, rows = directions(root)
    if rows: return rows
    named = {f"{l}/{d}.schema.json": spec.get("kind") for l, d, spec in dirs}
    rows += [("FAIL", f"{l}/{d}", ["missing schema"]) for l, d, _ in dirs if not (Path(root) / f"{l}/{d}.schema.json").is_file()]
    for p in sorted(Path(root).rglob("*.schema.json")):
        rel = str(p.relative_to(root))
        if p.relative_to(root).parts[:2] == ("checker", "target"): continue
        if not rel.isascii(): rows.append(("FAIL", lossy(rel), ["file name is not ASCII"])); continue
        kind = named.get(rel)
        if kind is None and rel.startswith("rules/"):
            parts = rel.split("/"); kind = named.get(f"{parts[-2]}/{parts[-1].removesuffix('.schema.json')}.schema.json")
            if not kind: rows.append(("FAIL", rel, ["rules schema names no line and direction"])); continue
        if kind is None and not rel.startswith("common/"): rows.append(("FAIL", rel, ["not named by lines.json"])); continue
        rows += [lint_one(root, rel, kind)] + (lint_examples(root, p) if kind else [])
    return rows

# ---- examples
def example_mode(root):
    dirs, rows = directions(root)
    if rows: return rows
    for line, d, spec in dirs:
        rel, erel = f"{line}/{d}.schema.json", f"{line}/examples/{d}"
        ok, schema, why = load_schema(Path(root) / rel, True)
        if not ok: rows.append(("FAIL", rel, [why]))
        elif not (Path(root) / erel).is_dir(): rows.append(("FAIL", erel, ["missing examples directory"]))
        else: rows += check_examples(erel, Path(root) / erel, schema)
    return rows

# ---- compat: an older side with a newer one
def lenient(schema):
    """The schema without the boolean false of additionalProperties and unevaluatedProperties, wherever it stands."""
    s = copy.deepcopy(schema)
    for _, node, _ in list(walk_nodes(s)):
        for k in ("additionalProperties", "unevaluatedProperties"):
            if node.get(k) is False: node.pop(k)
    return s
def nav(v, *keys):
    for k in keys: v = v.get(k) if isinstance(v, dict) else None
    return v
def pinned_value(node, value):
    if not isinstance(node, dict): return False
    if "const" in node: return node["const"] == value
    if isinstance(node.get("enum"), list): return value in node["enum"]
    try: return isinstance(node.get("pattern"), str) and bool(re.search(node["pattern"], value))
    except re.error: return False
def pinning_defs(schema, inst):
    """The $defs that pin the method and the path of an exchange's request by const, enum or pattern."""
    req = nav(inst, "request")
    if not isinstance(req, dict) or not all(isinstance(req.get(k), str) for k in ("method", "path")):
        return []
    return [n for n in sorted(defs_of(schema)) if all(pinned_value(nav(defs_of(schema)[n], "properties", "request", "properties", k), req[k])
                                                      for k in ("method", "path"))]
def check_part(schema, name, part, inst, loose, keys=None):
    """(True, "") when the `part` subschema of the $def `name` accepts the example's `part`, else (False, its first refusal).
    With `keys`, only those properties of `part` are judged, each by its own subschema: the method and the path of a request, the status of a response.
    A part of several shapes (oneOf) says them in each shape."""
    sub = (nav(schema["$defs"][name], "properties") or {}).get(part, False)
    if keys is not None:
        shapes = [sub] if nav(sub, "properties") else nav(sub, "oneOf") or [sub]
        shapes = [{"type": "object", "properties": {k: (nav(one, "properties") or {}).get(k, False) for k in keys}} for one in shapes]
        sub = shapes[0] if len(shapes) == 1 else {"anyOf": shapes}
    frag = {"$schema": URI, "$defs": defs_of(schema), "type": "object", "required": [part], "properties": {part: sub}}
    try: errors = list(Draft202012Validator(lenient(frag) if loose else frag).iter_errors({part: nav(inst, part)}))
    except Exception as e: return False, f"bad $def {name}: {one_line(e)}"
    return (True, "") if not errors else (False, first_reason(errors))
def played(rows, src, pre, line, d, fmt):
    """The readable -valid examples of format `fmt` under `src` as (path, value); an unreadable one is a FAIL row."""
    exdir = Path(src) / line / "examples" / d
    try: names = sorted(p.name for p in exdir.iterdir() if p.is_file()) if exdir.is_dir() else []
    except OSError as ex: names = []; rows.append(("FAIL", f"{pre}{line}/examples/{d}", [str(ex)]))
    for fn in names:
        if not (c := classify(fn)) or c[0] != "valid" or c[2] != fmt: continue
        path, p = f"{pre}{line}/examples/{d}/{fn}", exdir / fn
        try: ok, v, why = (True, p.read_bytes(), "") if fmt == "pcm" else read(p)
        except OSError as ex: ok, v, why = False, None, str(ex)
        if ok: yield path, v
        else: rows.append(("FAIL", path, [why]))
def play_messages(rows, src, pre, target, own, receives, line, d, files=False):
    """Every -valid example of `src` against `target`: loosened where the older side receives, strict where it sends.
    A message says its $def in `type`; `files` say it in their name alone."""
    size, side = frame_size(target.get("binary")), pre[:-1]
    for path, data in played(rows, src, pre, line, d, "pcm"):
        why = f"no usable binary descriptor in the {side} schema"
        rows.append(frame_row(path, data, size, "valid") if size else ("FAIL", path, [why]))
    for path, v in played(rows, src, pre, line, d, "json"):
        name = (classify(path.rsplit("/", 1)[1]) or (None, None))[1] if files else v.get("type") if isinstance(v, dict) else None
        if not isinstance(name, str): rows.append(("FAIL", path, ["/type"])); continue
        if receives:
            if name not in defs_of(own): rows.append(("FAIL", path, ["/type"])); continue
            good, why = explained(own, v, name)
            if not good: rows.append(("FAIL", path, [why])); continue
        if name not in defs_of(target):
            rows.append(("ok", path, []) if receives else ("FAIL", path, [f"no $def for {name}"])); continue
        good, why = explained(lenient(target) if receives else target, v, name)
        rows.append(("ok", path, []) if good else ("FAIL", path, [why]))
def play_exchange(rows, src, pre, target, own, receives, line, d):
    """Every -valid exchange of `src`. Where the older side receives, its response is judged by the $defs of `target`
    that pin its route and by every other $def whose request accepts its request; where it sends, only its request,
    by the $defs that pin its route or, when none does, by all."""
    for path, v in played(rows, src, pre, line, d, "json"):
        if receives:
            pinned = pinning_defs(own, v)
            if not explained(own, v)[0]:
                rows.append(("FAIL", path, [explained(own, v, pinned[0])[1] if pinned else "no $def pins this route"])); continue
            pinned = pinning_defs(target, v)
            if not pinned: rows.append(("ok", path, [])); continue    # a route that no released $def pins is free
            judges = pinned + [n for n in sorted(defs_of(target)) if n not in pinned and check_part(target, n, "request", v, False)[0]]
            part, loose = "response", True
        else: judges, part, loose = pinning_defs(target, v) or sorted(defs_of(target)), "request", False
        verdicts = [check_part(target, n, part, v, loose) for n in judges]
        rows.append(("ok", path, []) if any(good for good, _ in verdicts) else ("FAIL", path, [verdicts[0][1]]))
def compat_mode(old, new, root):
    """OLD and NEW are roots of the contract; the lines, the kinds and the side that lags come from ROOT's lines.json."""
    dirs, rows = directions(root)
    if rows: return rows
    considered = [(l, d, s) for l, d, s in dirs if (Path(old) / f"{l}/{d}.schema.json").is_file()]
    if not considered: return [("FAIL", "released:lines.json", ["no direction of lines.json in the released root"])]
    for line, d, spec in considered:
        rel = f"{line}/{d}.schema.json"
        o_ok, osch, o_why = load_schema(Path(old) / rel, True)
        n_ok, nsch, n_why = load_schema(Path(new) / rel, True)
        if not (o_ok and n_ok): rows.append(("FAIL", f"{'released' if not o_ok else 'new'}:{rel}", [o_why or n_why])); continue
        rs = [f"{n} is gone" for n in sorted(defs_of(osch)) if n not in defs_of(nsch)]
        if not same(osch.get("binary"), nsch.get("binary"), False):
            rs.append("binary " + ("gone" if "binary" not in nsch else "added" if "binary" not in osch else "changed"))
        if spec.get("kind") == "exchange":     # the counterpart of a released $def is the $def of its name: its route must still fit a released example
            for path, v in played(rows, old, "released:", line, d, "json"):
                n = classify(path.rsplit("/", 1)[1])[1]
                if n not in defs_of(nsch): continue
                for part, keys in (("request", ("method", "path")), ("response", ("status",))):
                    if not (verdict := check_part(nsch, n, part, v, False, keys))[0]: rs.append(f"{n} takes another route than {path}: {verdict[1]}")
        rows.append(("FAIL", f"new:{rel}", rs) if rs else ("ok", f"new:{rel}", []))
        files = spec.get("kind") == "files"
        if spec.get("kind") == "exchange":
            play_exchange(rows, new, "new:", osch, nsch, True, line, d)
            play_exchange(rows, old, "released:", nsch, osch, False, line, d)
        elif spec.get("older") == spec.get("to"): play_messages(rows, new, "new:", osch, nsch, True, line, d, files)
        elif spec.get("older") == spec.get("from"): play_messages(rows, old, "released:", nsch, osch, False, line, d, files)
    return rows

def report(rows):
    for status, path, reasons in sorted(rows, key=lambda x: (x[1], x[0])):
        print(f"{status} {path}"); [print(f"  {r}") for r in reasons]
    counts = {s: sum(1 for x, _, _ in rows if x == s) for s in ("ok", "refused", "FAIL")}
    print(f"{counts['ok']} ok, {counts['refused']} refused, {counts['FAIL']} failed")
    return 1 if counts["FAIL"] else 0

def main(argv):
    arg = lambda i: argv[i] if len(argv) > i else str(TOOL)
    if len(argv) < 2: rows = [("FAIL", "check.py", ["usage: check.py examples|lint|compat ..."])]
    elif argv[1] == "examples": rows = example_mode(arg(2))
    elif argv[1] == "lint": rows = lint_mode(arg(2))
    elif argv[1] == "compat" and len(argv) < 3: print("usage: check.py compat OLD [NEW [ROOT]]"); return 2
    elif argv[1] == "compat": rows = compat_mode(arg(2), arg(3), arg(4))
    else: rows = [("FAIL", "check.py", [f"unknown mode {argv[1]}"])]
    return report(rows)

if __name__ == "__main__":
    sys.stdout.reconfigure(errors="backslashreplace"); sys.exit(main(sys.argv))
