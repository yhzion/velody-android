//! O4: `velody_out::microsoft`, asked as `slices/microsoft.py` asks the Python.

use crate::made_up::{self, Heard};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::io;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use velody_logic::private_read::Search;
use velody_logic::py::date::DateTime;
use velody_logic::sys;
use velody_out::microsoft::{Error, Microsoft, Scope, State};

/// The other program of a race while today's Python is judged against: the old code, on the same files.
const OTHER: &str = "import sys, json, datetime\nsys.path.insert(0, sys.argv[1])\nimport microsoft\n\
    first, last = (datetime.datetime.fromisoformat(at) for at in sys.argv[2:4])\n\
    print(json.dumps(microsoft.events(first, last), ensure_ascii=False))";

/// The sign-in of one case: what it takes for chance is counted, so that both sides make the same marks.
pub(crate) fn account() -> Microsoft {
    // The sandbox of the judge shuts every new file to others; the machine's own mask does not, so that a file the product
    // should have shut and did not is seen.
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
    let counted = Arc::new(AtomicU8::new(0));
    Microsoft::new(
        sys::home_dir().join(".config/velody"),
        Box::new(move |bytes| {
            // The four bytes of a part file's name are never seen.
            let byte = if bytes.len() == 4 { 0 } else { counted.fetch_add(1, Ordering::Relaxed).wrapping_add(1) };
            bytes.fill(byte);
            true
        }),
    )
}

pub(crate) fn said(error: &Error) -> Value {
    let kind = match error {
        Error::Trouble(_) => "Trouble",
        Error::NotSignedIn(label) => return json!({"raises": "NotSignedIn", "text": label}),
        Error::Shut(_) => "Shut",
        Error::Failed(_) => return json!({"raises": "failed"}),
    };
    json!({"raises": kind, "text": error.to_string()})
}

pub(crate) fn got(value: impl Serialize) -> Value {
    serde_json::to_value(value).map_or_else(|why| json!({"not_said": why.to_string()}), |v| json!({"got": v}))
}

fn told(result: Result<impl Serialize, Error>) -> Value {
    match result {
        Ok(value) => got(value),
        Err(error) => said(&error),
    }
}

fn scope(word: &str) -> Option<Scope> {
    Scope::ALL.into_iter().find(|scope| scope.name() == word)
}

pub(crate) fn time(value: Option<&Value>) -> Option<DateTime> {
    DateTime::fromisoformat(value?.as_str()?).ok()
}

pub(crate) fn search(value: Option<&Value>) -> Option<Search> {
    serde_json::from_value(value?.clone()).ok()
}

/// The calendar read by two programs at once, on one token file. The one started first is today's Python while it is judged
/// against; a replay of kept cases has none, and then it is another of this program.
async fn race(microsoft: &Microsoft, first: &str, last: &str, head_start: Duration) -> io::Result<Value> {
    let python = sys::env_var("VELODY_WORLD_OTHER").is_ok_and(|other| other == "python");
    let mut other = if python {
        let mut other = tokio::process::Command::new("/usr/bin/python3");
        other.args(["-c", OTHER, concat!(env!("CARGO_MANIFEST_DIR"), "/../.."), first, last]);
        other
    } else {
        let mut other = tokio::process::Command::new(std::env::current_exe()?);
        other.arg("microsoft");
        other
    };
    other.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut other = sys::tokio_spawn(&mut other)?;
    if let Some(mut input) = other.stdin.take() {
        let case = json!({"calls": [{"call": "microsoft.events", "args": [first, last]}]});
        if !python {
            input.write_all(format!("{case}\n").as_bytes()).await?;
        }
    }
    tokio::time::sleep(head_start).await;
    let (Ok(from), Ok(to)) = (DateTime::fromisoformat(first), DateTime::fromisoformat(last)) else {
        return Err(io::Error::other("no times"));
    };
    let mine = told(microsoft.events(from, to).await);
    let theirs = other.wait_with_output().await?;
    let mut theirs: Value = serde_json::from_slice(&theirs.stdout).unwrap_or(Value::Null);
    if !python {
        theirs = theirs.pointer_mut("/results/0/got").map(Value::take).unwrap_or_default();
    }
    Ok(json!({"got": [mine, {"got": theirs}]}))
}

pub(crate) async fn call(microsoft: &Microsoft, heard: &Heard, name: &str, args: &[Value]) -> Value {
    if let Some(done) = made_up::call(heard, name, args) {
        return done;
    }
    let text = |at: usize| args.get(at).and_then(Value::as_str);
    let flag = |at: usize| args.get(at).and_then(Value::as_bool);
    let object = |at: usize| args.get(at).and_then(Value::as_object);
    let answer = async {
        Some(match name {
            "microsoft.state" => told(microsoft.state().map(|state| match state {
                State::Unregistered => "unregistered",
                State::Off => "off",
                State::On => "on",
                State::Expired => "expired",
                State::Admin => "admin",
                State::Other => "other",
            })),
            "microsoft.account" => got(microsoft.account()),
            "microsoft.reads" => told(microsoft.reads(scope(text(0)?)?)),
            "microsoft.lapsed" => told(microsoft.lapsed(scope(text(0)?)?)),
            "microsoft.missing" => told(microsoft.missing().map(|missing| missing.into_iter().map(Scope::name).collect::<Vec<_>>())),
            "microsoft.forget" => told(microsoft.forget().await),
            "microsoft.begin" => told(microsoft.begin(text(0)?)),
            "microsoft.waits" => got(microsoft.waits(text(0)?)),
            "microsoft.finish" => told(microsoft.finish(text(0)?, object(1).unwrap_or(&Map::new())).await),
            "microsoft.check" => told(microsoft.check(flag(0)?).await),
            "microsoft.admin_link" => got(microsoft.admin_link()),
            "microsoft.events" => told(microsoft.events(time(args.first())?, time(args.get(1))?).await),
            "microsoft.mails" => told(microsoft.mails(&search(args.first())?).await),
            "microsoft.mail" => told(microsoft.mail(text(0)?).await),
            "race" => {
                let head_start = Duration::try_from_secs_f64(args.get(2)?.as_f64()?).ok()?;
                race(microsoft, text(0)?, text(1)?, head_start).await.unwrap_or_else(|why| json!({"not_done": why.to_string()}))
            }
            _ => return None,
        })
    }
    .await;
    answer.unwrap_or_else(|| json!({"not_asked": name}))
}
