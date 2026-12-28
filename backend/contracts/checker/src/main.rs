// Check contract examples against their schemas. Mode: examples.
use jsonschema::{error::ValidationErrorKind, validator_for, Validator};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

const URI: &str = "https://json-schema.org/draft/2020-12/schema";
type Row = (&'static str, String, Vec<String>);
static NO_DEFS: std::sync::LazyLock<Map<String, Value>> = std::sync::LazyLock::new(Map::new);

fn name_of(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}
/// JSON as UTF-8 text, read as Python reads it too: a float out of range, nesting deeper than 127 and a lone
/// surrogate are not JSON; `-0` and an integer beyond 64 bits are a float.
fn read(p: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", name_of(p)))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", name_of(p)))
}
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn esc(x: &str) -> String {
    x.replace('~', "~0").replace('/', "~1")
}
fn defs_of(v: &Value) -> &Map<String, Value> {
    v.as_object().and_then(|o| o.get("$defs")).and_then(Value::as_object).unwrap_or(&NO_DEFS)
}
fn sorted_keys(m: &Map<String, Value>) -> Vec<&String> {
    let mut k: Vec<_> = m.keys().collect();
    k.sort();
    k
}
/// A schema both tools can use: JSON, an object, `$schema` the 2020-12 URI, one the crate compiles; the direction
/// schemas this tool loads have a non-empty `$defs` of objects. What fails here is one FAIL line and is not guarded again.
fn load_schema(p: &Path) -> Result<(Value, Validator), String> {
    let schema = read(p)?;
    if !schema.is_object() {
        return Err("not an object".into());
    }
    if schema.get("$schema").and_then(Value::as_str) != Some(URI) {
        return Err(format!("$schema is {:?}", schema.get("$schema")));
    }
    let validator = validator_for(&schema).map_err(|e| format!("schema error: {}", one_line(&e.to_string())))?;
    let defs = defs_of(&schema);
    if defs.is_empty() || defs.values().any(|d| !d.is_object()) {
        return Err("$defs must hold at least one $def, each an object".into());
    }
    Ok((schema, validator))
}
fn load_lines(root: &Path) -> Result<Vec<(String, String)>, Vec<String>> {
    let v = read(&root.join("lines.json")).map_err(|e| vec![e])?;
    let Some(lines) = v.as_object().filter(|m| !m.is_empty()) else {
        return Err(vec!["lines.json must be an object with at least one line".into()]);
    };
    let mut reasons = Vec::new();
    let mut dirs = Vec::new();
    for line in sorted_keys(lines) {
        let spec = lines[line].as_object();
        let ds = spec.and_then(|s| s.get("directions")).and_then(Value::as_object).filter(|m| !m.is_empty());
        let Some(ds) = ds else {
            reasons.push(format!("{line} must be an object with at least one direction"));
            continue;
        };
        let mut ends = BTreeSet::new();
        for d in sorted_keys(ds) {
            let Some(dspec) = ds[d].as_object() else {
                reasons.push(format!("{line}/{d} is not an object"));
                continue;
            };
            let (from, to) = (dspec.get("from").and_then(Value::as_str), dspec.get("to").and_then(Value::as_str));
            if !matches!(dspec.get("kind").and_then(Value::as_str), Some("messages" | "exchange" | "files"))
                || from.is_none()
                || to.is_none()
            {
                reasons.push(format!("{line}/{d} kind must be messages, exchange or files and from and to must be names"));
            }
            if let (Some(from), Some(to)) = (from, to) {
                ends.extend([from.to_string(), to.to_string()]);
            }
            dirs.push((line.clone(), d.clone()));
        }
        if !spec.and_then(|s| s.get("older")).and_then(Value::as_str).is_some_and(|o| ends.contains(o)) {
            reasons.push(format!("{line} older must be from or to of its directions"));
        }
    }
    if reasons.is_empty() {
        Ok(dirs)
    } else {
        Err(reasons)
    }
}

// ---- validating: the whole schema decides, a $def only explains
fn first_reason(mut errors: Vec<jsonschema::ValidationError>) -> String {
    errors.sort_by(|a, b| {
        let prio = |e: &jsonschema::ValidationError| match e.kind().keyword() {
            "required" => 0,
            "type" | "enum" | "const" => 1,
            "additionalProperties" | "unevaluatedProperties" => 2,
            _ => 3,
        };
        (prio(a), a.instance_path().to_string(), a.to_string()).cmp(&(prio(b), b.instance_path().to_string(), b.to_string()))
    });
    let Some(e) = errors.first() else {
        return "several shapes accept it".into();
    };
    if let ValidationErrorKind::Required { property } = e.kind() {
        format!("{}/{}", e.instance_path(), esc(property.as_str().unwrap_or("")))
    } else if let ValidationErrorKind::AdditionalProperties { unexpected } | ValidationErrorKind::UnevaluatedProperties { unexpected } =
        e.kind()
    {
        let mut names: Vec<&str> = unexpected.iter().map(|x| x.as_str()).collect();
        names.sort();
        format!("{}/{}", e.instance_path(), esc(names.first().copied().unwrap_or("")))
    } else {
        let p = e.instance_path().to_string();
        if p.is_empty() {
            "/type".into()
        } else {
            p
        }
    }
}
/// (true, "") when the whole schema accepts; else (false, why): the first refusal of the whole schema, or of the
/// `$def` `name` read with all `$defs`, or "several shapes accept it" when that `$def` alone accepts.
fn explained(schema: &Value, validator: &Validator, inst: &Value, name: &str) -> (bool, String) {
    if validator.validate(inst).is_ok() {
        return (true, String::new());
    }
    let wrapper = serde_json::json!({"$schema": URI, "$defs": defs_of(schema), "$ref": format!("#/$defs/{name}")});
    let Ok(v) = validator_for(&wrapper) else {
        return (false, format!("bad $def {name}"));
    };
    let errors: Vec<_> = v.iter_errors(inst).collect();
    (false, if errors.is_empty() { "several shapes accept it".into() } else { first_reason(errors) })
}

// ---- comparing examples
fn tag(v: &Value) -> u8 {
    match v {
        Value::Bool(_) => 1,
        Value::Null => 2,
        Value::String(_) => 3,
        Value::Number(n) if n.is_i64() || n.is_u64() => 4,
        Value::Number(_) => 5,
        Value::Array(_) => 6,
        Value::Object(_) => 7,
    }
}
/// JSON equality for the count of edits: 1 and 1.0 differ, as do true and 1.
fn same(a: &Value, b: &Value) -> bool {
    if tag(a) != tag(b) {
        return false;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w))),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(u, w)| same(u, w)),
        _ => a == b,
    }
}
/// The JSON paths where `a` and `b` differ: a key added, removed or changed counts once, whatever stands under it.
fn diff(a: &Value, b: &Value, path: &str, out: &mut Vec<String>) {
    if same(a, b) {
        return;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for k in x.keys().chain(y.keys()).collect::<BTreeSet<_>>() {
                if let (Some(vx), Some(vy)) = (x.get(k), y.get(k)) {
                    diff(vx, vy, &format!("{path}/{}", esc(k)), out);
                } else {
                    out.push(format!("{path}/{}", esc(k)));
                }
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            for i in 0..x.len().max(y.len()) {
                if let (Some(vx), Some(vy)) = (x.get(i), y.get(i)) {
                    diff(vx, vy, &format!("{path}/{i}"), out);
                } else {
                    out.push(format!("{path}/{i}"));
                }
            }
        }
        _ => out.push(if path.is_empty() { "/".into() } else { path.into() }),
    }
}
/// (kind, NAME, format) of the name of an example file; None for a name of another form.
fn classify(fname: &str) -> Option<(&'static str, &str, &'static str)> {
    let (fmt, stem) = match (fname.strip_suffix(".json"), fname.strip_suffix(".pcm")) {
        (Some(stem), _) => ("json", stem),
        (_, Some(stem)) => ("pcm", stem),
        _ => return None,
    };
    for (sep, kind) in [("-invalid-", "invalid"), ("-valid-", "valid")] {
        if let Some(i) = stem.find(sep) {
            let (name, rest) = stem.split_at(i);
            return if !name.is_empty() && rest.strip_prefix(sep).is_some_and(|r| !r.is_empty()) { Some((kind, name, fmt)) } else { None };
        }
    }
    match stem.strip_suffix("-valid") {
        Some(name) if !name.is_empty() => Some(("valid", name, fmt)),
        _ => None,
    }
}
/// Bytes per sample of a `binary` descriptor: `pcm_s16le` with one channel is 2.
fn frame_size(binary: Option<&Value>) -> Option<u64> {
    let enc = binary?.as_object()?.get("encoding")?.as_str()?;
    let digits = match enc.as_bytes() {
        [b'p', b'c', b'm', b'_', b's' | b'u' | b'f', rest @ .., b'l' | b'b', b'e'] => std::str::from_utf8(rest).ok()?,
        _ => return None,
    };
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let bits: u64 = digits.parse().ok()?;
    let channels = binary?.as_object()?.get("channels")?.as_u64()?;
    if bits == 0 || !bits.is_multiple_of(8) {
        return None;
    }
    bits.checked_div(8)?.checked_mul(channels).filter(|size| *size > 0)
}
/// A frame of a whole number of samples is ok, a partial one in a -invalid slot is refused, anything else fails.
fn frame_row(path: String, data: &[u8], size: u64, kind: &str) -> Row {
    let why = || format!("frame of {} bytes, {size} bytes per sample", data.len());
    let length = u64::try_from(data.len()).unwrap_or(u64::MAX);
    match (length.is_multiple_of(size), kind == "valid") {
        (true, true) => ("ok", path, vec![]),
        (false, false) => ("refused", path, vec![why()]),
        _ => ("FAIL", path, vec![why()]),
    }
}

struct Example {
    os: OsString,
    name: String,
}
/// The files of a directory by name; the name keeps its bytes for opening and is lossy for printing.
fn examples_of(dir: &Path) -> Vec<Example> {
    let mut files: Vec<Example> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_file())
                .map(|e| Example { os: e.file_name(), name: e.file_name().to_string_lossy().into_owned() })
                .collect()
        })
        .unwrap_or_default();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    files
}
/// Every file of a direction's examples, then one row when a $def or the binary descriptor lacks an example.
/// A -invalid JSON example is refused when it differs from a -valid example of its NAME in exactly one JSON path.
fn check_examples(rows: &mut Vec<Row>, erel: &str, exdir: &Path, schema: &Value, validator: &Validator) {
    let defs = defs_of(schema);
    let size = frame_size(schema.get("binary"));
    let files = examples_of(exdir);
    let named: Vec<Option<(&'static str, &str, &'static str)>> =
        files.iter().map(|f| classify(&f.name).filter(|_| f.name.is_ascii())).collect();
    let reads: Vec<Result<Value, String>> = files
        .iter()
        .zip(&named)
        .map(|(f, c)| if c.is_some_and(|c| c.2 == "json") { read(&exdir.join(&f.os)) } else { Err(String::new()) })
        .collect();
    for (i, f) in files.iter().enumerate() {
        let path = format!("{erel}/{}", f.name);
        let Some(Some((kind, name, fmt))) = named.get(i).copied() else {
            let why = if f.name.is_ascii() { "unknown example name" } else { "file name is not ASCII" };
            rows.push(("FAIL", path, vec![why.into()]));
            continue;
        };
        if fmt == "pcm" {
            match (size, std::fs::read(exdir.join(&f.os))) {
                (None, _) => rows.push(("FAIL", path, vec!["no usable binary descriptor".into()])),
                (_, Err(e)) => rows.push(("FAIL", path, vec![e.to_string()])),
                (Some(size), Ok(data)) => rows.push(frame_row(path, &data, size, kind)),
            }
            continue;
        }
        let v = match reads.get(i) {
            Some(Ok(v)) => v,
            Some(Err(why)) => {
                rows.push(("FAIL", path, vec![why.clone()]));
                continue;
            }
            None => {
                rows.push(("FAIL", path, vec!["missing example read".into()]));
                continue;
            }
        };
        if !defs.contains_key(name) {
            rows.push(("FAIL", path, vec![format!("no $def for {name}")]));
        } else if kind == "valid" {
            let (good, why) = explained(schema, validator, v, name);
            rows.push(if good { ("ok", path, vec![]) } else { ("FAIL", path, vec![why]) });
        } else {
            let valids: Vec<(String, &Value)> = files
                .iter()
                .zip(&named)
                .zip(&reads)
                .filter(|((_, c), _)| c.is_some_and(|c| c.0 == "valid" && c.1 == name))
                .filter_map(|((f2, _), r)| r.as_ref().ok().map(|v| (f2.name.clone(), v)))
                .collect();
            rows.push(edit_row(erel, path, name, v, validator, valids));
        }
    }
    let has = |kind: &str, fmt: &str, name: Option<&str>| {
        named.iter().any(|c| c.as_ref().is_some_and(|c| c.0 == kind && c.2 == fmt && name.is_none_or(|n| c.1 == n)))
    };
    let mut miss: Vec<String> = Vec::new();
    for name in sorted_keys(defs) {
        for (kind, what) in [("valid", "valid"), ("invalid", "refused")] {
            if !has(kind, "json", Some(name)) {
                miss.push(format!("no {what} example for {name}"));
            }
        }
    }
    if size.is_some() {
        for (kind, what) in [("valid", "valid frame"), ("invalid", "refused frame")] {
            if !has(kind, "pcm", None) {
                miss.push(format!("no {what}"));
            }
        }
    }
    if !miss.is_empty() {
        rows.push(("FAIL", erel.into(), miss));
    }
}
fn edit_row(erel: &str, path: String, name: &str, v: &Value, validator: &Validator, valids: Vec<(String, &Value)>) -> Row {
    if validator.validate(v).is_ok() {
        return ("FAIL", path, vec!["passes its schema".into()]);
    }
    let edits = valids.iter().map(|(f2, vv)| {
        let mut paths = Vec::new();
        diff(vv, v, "", &mut paths);
        (paths.len(), format!("{erel}/{f2}"), paths)
    });
    let Some((n, vp, paths)) = edits.min_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1))) else {
        return ("FAIL", path, vec![format!("no valid example for {name}")]);
    };
    if n == 1 {
        let first = paths.first().map(String::as_str).unwrap_or("");
        ("refused", path, vec![format!("one edit from {vp}: {first}")])
    } else {
        ("FAIL", path, vec![format!("{n} edits from {vp}: {}", paths.join(", "))])
    }
}
fn example_mode(root: &Path) -> Vec<Row> {
    if !root.is_dir() {
        return vec![("FAIL", root.to_string_lossy().into_owned(), vec!["no such directory".into()])];
    }
    let dirs = match load_lines(root) {
        Ok(dirs) => dirs,
        Err(reasons) => return vec![("FAIL", "lines.json".into(), reasons)],
    };
    let mut rows = Vec::new();
    for (line, d) in &dirs {
        let rel = format!("{line}/{d}.schema.json");
        let (schema, validator) = match load_schema(&root.join(&rel)) {
            Ok(sv) => sv,
            Err(why) => {
                rows.push(("FAIL", rel, vec![why]));
                continue;
            }
        };
        let erel = format!("{line}/examples/{d}");
        if !root.join(&erel).is_dir() {
            rows.push(("FAIL", erel, vec!["missing examples directory".into()]));
            continue;
        }
        check_examples(&mut rows, &erel, &root.join(&erel), &schema, &validator);
    }
    rows
}
/// The directory of the tool: the nearest ancestor of the executable that holds lines.json.
fn default_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors() {
            if anc.join("lines.json").is_file() {
                return anc.to_path_buf();
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}
fn run(args: &[String]) -> Vec<Row> {
    let root = args.get(1).cloned().unwrap_or_else(|| default_root().to_string_lossy().into_owned());
    match args.first().map(String::as_str) {
        None => vec![("FAIL", "checker".into(), vec!["usage: checker examples [ROOT]".into()])],
        Some("examples") => example_mode(Path::new(&root)),
        Some(other) => vec![("FAIL", "checker".into(), vec![format!("unknown mode {other}")])],
    }
}
fn emit(out: &mut impl std::io::Write, text: &str) -> std::io::Result<()> {
    writeln!(out, "{text}")
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut rows = run(&args);
    rows.sort_by(|a, b| (&a.1, a.0).cmp(&(&b.1, b.0)));
    let mut out = std::io::stdout().lock();
    let mut failed_write = false;
    for (status, path, reasons) in &rows {
        if emit(&mut out, &format!("{status} {path}")).is_err() {
            failed_write = true;
            break;
        }
        for r in reasons {
            if emit(&mut out, &format!("  {r}")).is_err() {
                failed_write = true;
                break;
            }
        }
    }
    let count = |status: &str| rows.iter().filter(|r| r.0 == status).count();
    if !failed_write {
        let summary = format!("{} ok, {} refused, {} failed", count("ok"), count("refused"), count("FAIL"));
        if emit(&mut out, &summary).is_err() {
            failed_write = true;
        }
    }
    if failed_write || count("FAIL") > 0 {
        std::process::ExitCode::from(if failed_write { 2 } else { 1 })
    } else {
        std::process::ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{self, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> io::Result<Self> {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let base = std::env::temp_dir();
            loop {
                let n = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = base.join(format!("checker-test-{}-{n}", std::process::id()));
                match std::fs::create_dir(&path) {
                    Ok(()) => return Ok(Self(path)),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(e),
                }
            }
        }

        fn put(&self, name: &str, contents: &str) -> io::Result<PathBuf> {
            let path = self.0.join(name);
            std::fs::File::create(&path)?.write_all(contents.as_bytes())?;
            Ok(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            drop(std::fs::remove_dir_all(&self.0));
        }
    }

    #[test]
    fn malformed_manifest_has_one_failure_row() -> io::Result<()> {
        let root = Scratch::new()?;
        root.put("lines.json", "{")?;
        let rows = example_mode(&root.0);
        let verdicts: Vec<_> = rows.iter().map(|(status, path, _)| (*status, path.as_str())).collect();
        assert_eq!(verdicts, [("FAIL", "lines.json")], "malformed lines.json gets one failure row");
        Ok(())
    }

    #[test]
    fn unknown_example_definition_gets_a_failure_row() -> io::Result<()> {
        let examples = Scratch::new()?;
        examples.put("bridge-request-valid.json", "{}")?;
        let schema = json!({
            "$schema": URI,
            "$defs": {"sessions": {"type": "object"}},
            "$ref": "#/$defs/sessions"
        });
        let validator = validator_for(&schema).expect("compile sessions-only schema");

        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut rows = Vec::new();
            check_examples(&mut rows, "examples", &examples.0, &schema, &validator);
            rows
        }));
        std::panic::set_hook(hook);

        let path = "examples/bridge-request-valid.json";
        let row = result.ok().and_then(|rows| rows.into_iter().find(|(_, name, _)| name == path));
        assert_eq!(
            row,
            Some(("FAIL", path.into(), vec!["no $def for bridge-request".into()])),
            "an unknown example definition must be reported without panicking"
        );
        Ok(())
    }

    #[test]
    fn contracts_without_directions_cannot_pass() -> io::Result<()> {
        let root = Scratch::new()?;
        let cases = ["{}", r#"{"voice":{"older":"app","directions":{}}}"#, r#"{"voice":{"older":"app","directions":[]}}"#];
        let mut wrong = Vec::new();
        for contents in cases {
            root.put("lines.json", contents)?;
            let rows = example_mode(&root.0);
            if !matches!(rows.as_slice(), [("FAIL", path, _)] if path == "lines.json") {
                wrong.push(format!("{contents}: {rows:?}"));
            }
        }
        assert_eq!(wrong, Vec::<String>::new(), "a contract with no directions must report a manifest failure");
        Ok(())
    }

    #[test]
    fn a_matching_definition_cannot_override_one_of() {
        let schema = json!({
            "$schema": URI,
            "$defs": {"one": {"type": "integer"}, "two": {"minimum": 0}},
            "oneOf": [{"$ref": "#/$defs/one"}, {"$ref": "#/$defs/two"}]
        });
        let validator = validator_for(&schema).expect("compile overlapping definitions");
        let (accepted, _) = explained(&schema, &validator, &json!(1), "one");
        assert!(!accepted);
    }

    #[test]
    fn non_object_schemas_get_the_shape_diagnostic() -> io::Result<()> {
        let root = Scratch::new()?;
        let mut wrong = Vec::new();
        for contents in ["[]", "true", "42", "null"] {
            let path = root.put("direction.schema.json", contents)?;
            match load_schema(&path) {
                Err(reason) if reason == "not an object" => (),
                Err(reason) => wrong.push(format!("{contents}: {reason}")),
                Ok(_) => wrong.push(format!("{contents}: accepted")),
            }
        }
        assert_eq!(wrong, Vec::<String>::new(), "non-object schema documents must be diagnosed as not an object");
        Ok(())
    }

    #[test]
    fn example_names_follow_the_shared_grammar() {
        let cases = [
            ("hello-valid.json", Some(("valid", "hello", "json"))),
            ("hello-valid-alternate.json", Some(("valid", "hello", "json"))),
            ("audio-valid.pcm", Some(("valid", "audio", "pcm"))),
            ("audio-invalid-short.pcm", Some(("invalid", "audio", "pcm"))),
            ("hello-invalid-extra.json", Some(("invalid", "hello", "json"))),
            ("hello-valid-name-invalid-extra.json", Some(("invalid", "hello-valid-name", "json"))),
            ("hello-invalid.json", None),
            ("hello-invalid-.json", None),
            ("hello-invalid-not-valid.json", Some(("invalid", "hello", "json"))),
            ("hello-valid-note-valid.json", Some(("valid", "hello", "json"))),
            ("hello-valid-.json", None),
            ("-valid.json", None),
            ("-invalid-x.pcm", None),
            ("hello-valid.txt", None),
        ];
        let mut wrong = Vec::new();
        for (name, expected) in cases {
            let actual = classify(name);
            if actual != expected {
                wrong.push(format!("{name}: {actual:?}, expected {expected:?}"));
            }
        }
        assert_eq!(wrong, Vec::<String>::new(), "example filenames must follow the shared grammar");
    }

    #[test]
    fn nested_unevaluated_properties_are_rejected() -> io::Result<()> {
        let root = Scratch::new()?;
        let schema = json!({
            "$schema": URI,
            "$defs": {"payload": {"type": "object", "properties": {
                "body": {"type": "object", "properties": {"x": {"type": "integer"}}, "unevaluatedProperties": false}
            }, "required": ["body"]}},
            "$ref": "#/$defs/payload"
        });
        let path = root.put("direction.schema.json", &schema.to_string())?;
        let (_, validator) = load_schema(&path).expect("compile nested closed object");
        let good = validator.validate(&json!({"body": {"x": 1}})).is_ok();
        let extra = validator.validate(&json!({"body": {"x": 1, "extra": true}})).is_ok();
        assert_eq!((good, extra), (true, false), "an unevaluated property in a nested object must be refused");
        Ok(())
    }

    #[test]
    fn integer_to_float_changes_count_as_edits() {
        let mut wrong = Vec::new();
        for (before, after, expected) in [
            (json!({"binary": {"rate": 24000}}), json!({"binary": {"rate": 24000.0}}), "/binary/rate"),
            (json!({"response": {"status": 200.0}}), json!({"response": {"status": 200}}), "/response/status"),
        ] {
            let mut actual = Vec::new();
            diff(&before, &after, "", &mut actual);
            if actual != [expected] {
                wrong.push(format!("{before} -> {after}: {actual:?}, expected {expected}"));
            }
        }
        assert_eq!(wrong, Vec::<String>::new(), "equal-valued integers and floats still differ by one edit");
    }
}
