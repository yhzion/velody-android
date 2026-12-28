//! What the cases of O4 and O5 do to the made-up world between two calls, as `slices/made_up.py` does it for the Python: a file
//! of HOME is changed, the clock moves on, the token file is looked at, and the logs are searched for what may not stand there.

use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tracing::field::{Field, Visit};
use velody_logic::sys;

/// Every line the product has logged, and every word it has answered.
#[derive(Clone, Default)]
pub(crate) struct Heard(Arc<Mutex<Vec<String>>>);

impl Heard {
    pub(crate) fn note(&self, line: String) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(line);
    }
}

struct Line(String);

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0.push_str(&format!("{}={value:?} ", field.name()));
    }
}

impl tracing::Subscriber for Heard {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut line = Line(String::new());
        event.record(&mut line);
        self.note(line.0);
    }
    fn enter(&self, _span: &tracing::span::Id) {}
    fn exit(&self, _span: &tracing::span::Id) {}
}

fn home(path: &str) -> PathBuf {
    sys::home_dir().join(path)
}

/// The token file as both sides can compare it: the times it holds counted in minutes from now.
fn kept() -> io::Result<Value> {
    let folder = home(".config/velody");
    let path = folder.join("microsoft-token.json");
    let mode = |name: &str| fs::metadata(folder.join(name)).map(|file| file.permissions().mode() & 0o777).ok();
    let mut left: Vec<String> = match fs::read_dir(&folder) {
        Ok(entries) => {
            entries.map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned())).collect::<io::Result<_>>()?
        }
        Err(_) => Vec::new(),
    };
    left.sort();
    let found = json!({"mode": mode("microsoft-token.json"), "lock": mode("microsoft.lock"), "files": left});
    let Ok(written) = fs::read_to_string(&path) else { return Ok(found) };
    let Ok(Value::Object(mut token)) = serde_json::from_str::<Value>(&written) else { return Ok(found) };
    let now = sys::wall_secs();
    for key in ["until", "looked"] {
        if let Some(at) = token.get(key).and_then(Value::as_f64) {
            token.insert(key.into(), json!(format!("{:.0} min", ((at - now) / 60.0).round() + 0.0)));
        }
    }
    let mut sorted: Vec<_> = token.into_iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let token: serde_json::Map<_, _> = sorted.into_iter().collect();
    // A case may have shut the file against writing; then it stays as the product left it.
    if let Ok(mut file) = OpenOptions::new().write(true).truncate(true).open(&path) {
        file.write_all(Value::Object(token).to_string().as_bytes())?;
    }
    Ok(found)
}

/// Moves the clock of this process, wall and steady alike.
fn jump(seconds: f64) -> io::Result<()> {
    let face = sys::env_var("VELODY_WORLD_CLOCK").map_err(io::Error::other)?;
    let written = fs::read(&face)?;
    let by = Duration::try_from_secs_f64(seconds).map_err(io::Error::other)?.as_nanos();
    let by = i64::try_from(by).map_err(io::Error::other)?;
    let (parts, _) = written.as_chunks::<8>();
    let moved: Vec<u8> = parts.iter().flat_map(|part| i64::from_ne_bytes(*part).saturating_add(by).to_ne_bytes()).collect();
    OpenOptions::new().write(true).open(&face)?.write_all(&moved)
}

fn done(result: io::Result<Value>) -> Value {
    match result {
        Ok(value) => json!({"got": value}),
        Err(why) => json!({"not_done": why.to_string()}),
    }
}

/// The calls every slice of this kind has; `None` for another one.
pub(crate) fn call(heard: &Heard, name: &str, args: &[Value]) -> Option<Value> {
    let text = |at: usize| args.get(at).and_then(Value::as_str).unwrap_or_default();
    Some(match name {
        "chmod" => done(
            fs::set_permissions(home(text(0)), fs::Permissions::from_mode(u32::from_str_radix(text(1), 8).unwrap_or(0o600)))
                .map(|()| Value::Null),
        ),
        "write" => done(
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(home(text(0)))
                .and_then(|mut file| file.write_all(text(1).as_bytes()))
                .map(|()| Value::Null),
        ),
        "jump" => done(jump(args.first().and_then(Value::as_f64).unwrap_or(0.0)).map(|()| Value::Null)),
        "kept" => done(kept()),
        "leaks" => {
            let lines = heard.0.lock().unwrap_or_else(PoisonError::into_inner);
            let found: Vec<&str> =
                args.iter().filter_map(Value::as_str).filter(|needle| lines.iter().any(|line| line.contains(needle))).collect();
            json!({"got": found})
        }
        _ => return None,
    })
}
