//! Every ported part answers its kept cases as before, and every function that is named as ported has cases.
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::{env, fs, io};
use velody_logic::figures::figure::Figure;
use velody_logic::figures::parse::{CallArg, Expr, Stmt, parse_expression, parse_statements};

fn files() -> io::Result<Vec<PathBuf>> {
    let mut all: Vec<_> = fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("cases"))?
        .map(|one| one.map(|one| one.path()))
        .collect::<Result<_, _>>()?;
    if all.is_empty() || all.iter().any(|file| !file.is_file() || file.is_symlink()) {
        return Err(io::Error::other("expected a non-empty directory of regular case files"));
    }
    all.sort();
    Ok(all)
}

#[expect(clippy::disallowed_methods, reason = "a test that waits for its own program")]
fn replay(files: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_velody-door")).arg("--check").args(files).output()
}

#[test]
fn guard_every_kept_case_is_answered_as_before() -> io::Result<()> {
    let done = replay(files()?)?;
    assert!(
        done.status.success(),
        "{}{}\nIs the change meant? Then `cargo run -p velody-door -- --renew FILE`, and look at the difference.",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    Ok(())
}

#[derive(Deserialize)]
struct Part {
    functions: Vec<String>,
    through: Option<String>,
}

struct Coverage {
    missing: BTreeSet<String>,
    figure: Option<Figure>,
}

impl Coverage {
    fn from_manifest(text: &str) -> io::Result<Self> {
        let parts: BTreeMap<String, Part> = toml::from_str(text).map_err(io::Error::other)?;
        let mut missing = BTreeSet::new();
        let mut figure = None;
        for (part, entry) in parts {
            if part.trim().is_empty() || entry.functions.is_empty() {
                return Err(io::Error::other(format!("empty part or functions in ported.toml: {part:?}")));
            }
            if let Some(through) = entry.through {
                if part != "figures" || through != "Figure.run" {
                    return Err(io::Error::other(format!("unknown case route {part}.{through}")));
                }
                figure = Some(Figure::new());
            }
            for name in entry.functions {
                if name.split('.').any(|word| word.trim().is_empty()) {
                    return Err(io::Error::other(format!("empty function name in {part}: {name:?}")));
                }
                // Private helpers and constructors are not separate fixture requirements.
                if !name.split('.').any(|word| word.starts_with('_')) && !missing.insert(format!("{part}.{name}")) {
                    return Err(io::Error::other(format!("duplicate ported function {part}.{name}")));
                }
            }
        }
        if missing.is_empty() {
            return Err(io::Error::other("ported.toml has no public functions"));
        }
        if figure.is_some() {
            missing.insert("figures.Figure.run".to_owned());
        }
        Ok(Self { missing, figure })
    }

    fn observe(&mut self, case: &Value) -> io::Result<()> {
        let call = case.get("call").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| io::Error::other("missing call"))?;
        let args = case.get("args").and_then(Value::as_array).ok_or_else(|| io::Error::other("missing args"))?;
        let answer = case.get("answer").and_then(Value::as_object).ok_or_else(|| io::Error::other("missing answer"))?;
        if answer.contains_key("not_asked") || answer.contains_key("got") == answer.contains_key("raises") {
            return Err(io::Error::other(format!("invalid answer for {call}")));
        }
        self.missing.remove(call);
        if self.figure.is_some() && call == "figures.Figure.run" {
            self.figure_run(args)?;
        }
        Ok(())
    }

    // Figure.run is a script of add calls and a query, not a waiver for the whole module. Only a draw
    // query exercises draw, and helpers like alike, width_of and words still need their own cases.
    fn figure_run(&mut self, args: &[Value]) -> io::Result<()> {
        let bad = || io::Error::other("invalid figures.Figure.run input");
        let [steps, Value::Array(query), ..] = args else { return Err(bad()) };
        let steps = steps.get("$list").or_else(|| steps.get("$tuple")).and_then(Value::as_array).ok_or_else(bad)?;
        for step in steps {
            let text = step.pointer("/$list/0/$str").and_then(Value::as_str).ok_or_else(bad)?;
            self.missing.remove("figures.Figure.add");
            // A syntax error is a legitimate case, but it does not ask any operation in the broken text.
            if let Ok(statements) = parse_statements(text.trim()) {
                for statement in statements {
                    match statement {
                        Stmt::Expr(expr) | Stmt::Assign(_, expr) => self.expression(&expr),
                        Stmt::Other => {}
                    }
                }
            }
        }
        let kind = query.first().and_then(Value::as_str).ok_or_else(bad)?;
        match kind {
            "draw" => {
                self.missing.remove("figures.draw");
            }
            "state" => {}
            "method" | "seen" | "numbers" | "told" | "measures" | "value" => {
                let method = if kind == "method" { query.get(1).and_then(Value::as_str).ok_or_else(bad)? } else { kind };
                self.missing.remove(&format!("figures.Figure.{method}"));
                if method == "value" {
                    let text = if kind == "method" { query.get(2).and_then(|v| v.get("$str")) } else { query.get(1) };
                    if let Ok(expr) = parse_expression(text.and_then(Value::as_str).ok_or_else(bad)?.trim()) {
                        self.expression(&expr);
                    }
                }
            }
            _ => return Err(bad()),
        }
        Ok(())
    }

    // Use the figure language's parser: a quoted "point(...)" or a comment is not a call to do_point.
    fn expression(&mut self, expr: &Expr) {
        match expr {
            Expr::Call(function, args, keywords) => {
                let Expr::Name(name) = function.as_ref() else { return };
                // An unknown operation is a valid negative case, but the evaluator never calls it or its arguments.
                if self.figure.as_ref().and_then(|figure| figure.do_name(name)).is_none() {
                    return;
                }
                self.missing.remove(&format!("figures.Figure.do_{name}"));
                for arg in args {
                    if let CallArg::Pos(inner) = arg {
                        self.expression(inner);
                    }
                }
                for keyword in keywords.iter().filter(|k| k.arg.is_some()) {
                    self.expression(&keyword.value);
                }
            }
            Expr::Bin(_, a, b) => {
                self.expression(a);
                self.expression(b);
            }
            Expr::Unary(_, inner) => self.expression(inner),
            Expr::Compare(first, _, others) => {
                self.expression(first);
                for other in others {
                    self.expression(other);
                }
            }
            Expr::List(items) | Expr::Tuple(items) | Expr::BoolOp(_, items) => {
                for item in items {
                    self.expression(item);
                }
            }
            Expr::Const(_)
            | Expr::Name(_)
            | Expr::Subscript(..)
            | Expr::Attr(..)
            | Expr::Starred(_)
            | Expr::Dict(_)
            | Expr::Set(_)
            | Expr::If(..)
            | Expr::Named(..)
            | Expr::Lambda
            | Expr::Comp
            | Expr::Other => {}
        }
    }
}

#[test]
fn guard_every_ported_function_has_kept_cases() -> io::Result<()> {
    let ported = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../ported.toml"))?;
    let mut coverage = Coverage::from_manifest(&ported)?;
    for file in files()? {
        let mut input = BufReader::new(fs::File::open(&file)?);
        let mut line = Vec::new();
        let mut number = 0_usize;
        loop {
            // Match the door's per-record bound even when the file contains no newlines.
            const LINE_BYTES: usize = 16 * 1024 * 1024;
            line.clear();
            let bytes = input.by_ref().take(LINE_BYTES as u64 + 1).read_until(b'\n', &mut line)?;
            if bytes == 0 {
                break;
            }
            number = number.saturating_add(1);
            if bytes > LINE_BYTES {
                return Err(io::Error::other(format!("{}:{number}: case line too long", file.display())));
            }
            let case = serde_json::from_slice(&line)?;
            coverage.observe(&case).map_err(|e| io::Error::other(format!("{}:{number}: {e}", file.display())))?;
        }
        if number == 0 {
            return Err(io::Error::other(format!("{}: empty case file", file.display())));
        }
    }
    assert!(coverage.missing.is_empty(), "ported, but no case asks them: {:?}", coverage.missing);
    Ok(())
}

#[test]
fn reordered_multiline_manifest_still_requires_each_public_call() -> io::Result<()> {
    let mut coverage = Coverage::from_manifest(
        r#"
        [ figures ] # The route comes after the array.
        functions=[ 'alike', 'Figure.add', 'Figure.do_point', 'Figure.value',
            'draw', 'Figure.do_line', 'Figure.part_of', 'words', '_placed',
        ]
        through = 'Figure.run'
        [cues]
        functions  =  ["CueParser.__init__", "CueParser.feed"]
        "#,
    )?;
    assert!(coverage.missing.contains("figures.Figure.run"));
    let run = |steps: Value, query: Value| serde_json::json!({"call":"figures.Figure.run","args":[steps,query],"answer":{"got":null}});
    let steps = serde_json::json!({"$list":[{"$list":[{"$str":"A = point(0,0)"},{"$int":1}]}]});
    coverage.observe(&run(steps, serde_json::json!(["value", "'line(A, B)'"])))?;
    assert_eq!(
        coverage.missing,
        BTreeSet::from(
            ["cues.CueParser.feed", "figures.Figure.do_line", "figures.Figure.part_of", "figures.alike", "figures.draw", "figures.words"]
                .map(str::to_owned)
        )
    );
    let empty = serde_json::json!({"$list":[]});
    coverage.observe(&run(empty.clone(), serde_json::json!(["value", "unknown(line(A, B))"])))?;
    coverage.observe(&run(empty.clone(), serde_json::json!(["draw", 100, 100])))?;
    coverage.observe(&run(empty, serde_json::json!(["method", "part_of", {"$none":true}])))?;
    assert_eq!(
        coverage.missing,
        BTreeSet::from(["cues.CueParser.feed", "figures.Figure.do_line", "figures.alike", "figures.words"].map(str::to_owned))
    );
    Ok(())
}

#[test]
fn an_empty_or_malformed_inventory_cannot_pass_by_asking_nothing() {
    for bad in ["", "[roles]", "[roles]\nfunctions=[]", "[roles]\nfunctions=['']", "[roles]\nfunctions=['one']\nthrough='one'"] {
        assert!(Coverage::from_manifest(bad).is_err(), "{bad}");
    }
}

struct ReplayFolder(PathBuf);

impl ReplayFolder {
    fn new() -> io::Result<Self> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("velody-door-replay-{}-{id}", std::process::id()));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self(path))
    }
}

impl Drop for ReplayFolder {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

// Keep a good first record so the checker must reach the offending record and report its line.
struct ReplayFixture {
    path: PathBuf,
    cases: Vec<Value>,
}

impl ReplayFixture {
    fn new(folder: &ReplayFolder, name: &str, lines: &[usize]) -> io::Result<Self> {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("cases").join(name);
        let mut cases = Vec::new();
        for (index, line) in BufReader::new(fs::File::open(&source)?).lines().enumerate() {
            let number = index.saturating_add(1);
            if lines.contains(&number) {
                cases.push(serde_json::from_str(&line?)?);
            }
            if cases.len() == lines.len() {
                break;
            }
        }
        assert_eq!(cases.len(), lines.len(), "missing recorded fixture: {}:{lines:?}", source.display());
        Ok(Self { path: folder.0.join(name), cases })
    }

    fn write(&self, replacement: Option<(usize, &Value)>) -> io::Result<()> {
        let mut out = BufWriter::new(fs::File::create(&self.path)?);
        for (index, original) in self.cases.iter().enumerate() {
            let case = replacement.filter(|(at, _)| *at == index).map_or(original, |(_, case)| case);
            serde_json::to_writer(&mut out, case)?;
            out.write_all(b"\n")?;
        }
        out.flush()
    }

    fn rejects(&self, label: &str, index: usize, reason: &str, mutate: impl FnOnce(&mut Value)) -> io::Result<()> {
        let original = self.cases.get(index).ok_or_else(|| io::Error::other(format!("{label}: no fixture at index {index}")))?;
        let mut changed = original.clone();
        mutate(&mut changed);
        assert_ne!(&changed, original, "{label} did not change its fixture");
        self.write(Some((index, &changed)))?;
        let location = format!("{}:{}: {reason}", self.path.display(), index.saturating_add(1));
        assert_rejection(replay([&self.path])?, label, &location);
        Ok(())
    }
}

fn assert_rejection(done: Output, label: &str, location: &str) {
    let stdout = String::from_utf8_lossy(&done.stdout);
    let stderr = String::from_utf8_lossy(&done.stderr);
    assert_eq!(done.status.code(), Some(1), "{label}: {stdout}{stderr}");
    assert!(
        stdout
            .lines()
            .chain(stderr.lines().map(|line| line.strip_prefix("velody-door: ").unwrap_or(line)))
            .any(|line| line.starts_with(location)),
        "{label}: expected diagnostic starting with {location:?}, got {stdout}{stderr}"
    );
}

#[test]
fn replay_names_the_case_for_each_independent_change() -> io::Result<()> {
    let folder = ReplayFolder::new()?;
    let phrases = ReplayFixture::new(&folder, "phrases.jsonl", &[1, 2])?;
    // The second figure raises; the third asks for the area of a polygon built from earlier steps.
    let figures = ReplayFixture::new(&folder, "figures.jsonl", &[308, 309, 312])?;
    let cues = ReplayFixture::new(&folder, "cues.jsonl", &[1, 2])?;
    for fixture in [&phrases, &figures, &cues] {
        fixture.write(None)?;
    }
    let honest = replay([&phrases.path, &figures.path, &cues.path])?;
    assert!(
        honest.status.success(),
        "honest replay: {}{}",
        String::from_utf8_lossy(&honest.stdout),
        String::from_utf8_lossy(&honest.stderr)
    );

    let phrase_case = r#"{"call":"phrases.normalize""#;
    let figure_case = r#"{"call":"figures.Figure.run""#;
    let cue_case = r#"{"call":"cues.CueParser.feed""#;
    phrases.rejects("return value", 1, phrase_case, |case| {
        *case.pointer_mut("/answer/got").unwrap() = "wrong return".into();
    })?;
    figures.rejects("exception text", 1, figure_case, |case| {
        *case.pointer_mut("/answer/raises/1").unwrap() = "wrong exception text".into();
    })?;
    figures.rejects("figure return value", 2, figure_case, |case| {
        *case.pointer_mut("/answer/got/$float").unwrap() = "7.0".into();
    })?;
    cues.rejects("post-call buffer", 1, cue_case, |case| {
        *case.pointer_mut("/answer/after/0/buf").unwrap() = "wrong buffer".into();
    })?;
    figures.rejects("step argument", 2, figure_case, |case| {
        *case.pointer_mut("/args/0/$list/1/$list/0/$str").unwrap() = "B = point(8, 0)".into();
    })?;
    figures.rejects("step order", 2, figure_case, |case| {
        case.pointer_mut("/args/0/$list").and_then(Value::as_array_mut).unwrap().swap(0, 3);
    })?;
    figures.rejects("removed step", 2, figure_case, |case| {
        drop(case.pointer_mut("/args/0/$list").and_then(Value::as_array_mut).unwrap().remove(3));
    })?;

    phrases.rejects("missing case answer", 1, "missing answer", |case| {
        drop(case.as_object_mut().unwrap().shift_remove("answer"));
    })?;
    figures.rejects("unsupported script", 2, "not_asked: unknown query unsupported", |case| {
        *case.pointer_mut("/args/1/0").unwrap() = "unsupported".into();
    })?;
    figures.rejects("unsupported step", 2, "not_asked: bad step", |case| {
        *case.pointer_mut("/args/0/$list/1").unwrap() = serde_json::json!({"$int": 1});
    })?;
    phrases.rejects("unknown call", 1, "not_asked: unknown phrases function: unknown", |case| {
        case["call"] = "phrases.unknown".into();
    })?;

    phrases.write(None)?;
    let missing = folder.0.join("missing.jsonl");
    assert_rejection(replay([&phrases.path, &missing])?, "missing case file", &format!("{}:", missing.display()));
    Ok(())
}
