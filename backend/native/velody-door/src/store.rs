//! A script of calls on a store, `{"store": "support_store", "folder": ..., "calls": [...]}`, answered in one line:
//! `{"got": [...]}`, one `{"got": ...}` or `{"raises": ..., "text": ...}` for each call. A call is its method's name under `call` and
//! its arguments under their Python names, with what Python takes from the computer beside them: the clock (`now`) and a new name.

use crate::args::{Answer, NotAsked, value};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use velody_logic::context_monitor::Session;
use velody_logic::support_store::Kind;
use velody_store::context_monitor::ContextMonitor;
use velody_store::support_store::{Card, Search, Store};
use velody_store::{Error, Result};

pub(crate) fn script(line: &Value) -> Answer {
    let text = |name: &str| line.get(name).and_then(Value::as_str).ok_or_else(|| NotAsked(format!("missing {name}")));
    let done = || -> std::result::Result<Value, NotAsked> {
        let calls = line.get("calls").and_then(Value::as_array).ok_or_else(|| NotAsked("missing calls".to_owned()))?;
        let folder = Path::new(text("folder")?).join("velody");
        match text("store")? {
            "support_store" => each(calls, &folder.join("support.db"), |path| Store::new(path), support),
            "context_monitor" => each(calls, &folder.join("context.db"), |path| ContextMonitor::new(path), context),
            other => Err(NotAsked(format!("unknown store: {other}"))),
        }
    };
    done().map_or_else(|no| Answer::NotAsked(no.0), Answer::Got)
}

/// What one call has come to.
enum Said {
    Got(std::result::Result<Value, NotAsked>),
    Failed(Error),
    /// An exception that no store raises by itself, with its words.
    Refused(&'static str, String),
}

impl<T: serde::Serialize> From<Result<T>> for Said {
    fn from(done: Result<T>) -> Self {
        match done {
            Ok(got) => Said::Got(value(got)),
            Err(error) => Said::Failed(error),
        }
    }
}

/// The store is made before its first call, and anew by `init`, as after a restart.
fn each<C: DeserializeOwned, S>(
    calls: &[Value],
    path: &Path,
    make: impl Fn(&Path) -> Result<S>,
    ask: impl Fn(&mut S, C) -> Said,
) -> std::result::Result<Value, NotAsked> {
    let mut store = None;
    let mut answers = Vec::with_capacity(calls.len());
    for call in calls {
        if call.get("call").and_then(Value::as_str) == Some("init") {
            store = None;
        }
        let said = match store.take().map_or_else(|| make(path), Ok) {
            Ok(mut made) => {
                let said = if call.get("call").and_then(Value::as_str) == Some("init") {
                    Said::Got(Ok(Value::Null))
                } else {
                    ask(&mut made, C::deserialize(call).map_err(|wrong| NotAsked(format!("{call}: {wrong}")))?)
                };
                store = Some(made);
                said
            }
            Err(error) => Said::Failed(error),
        };
        answers.push(match said {
            Said::Got(got) => json!({"got": got?}),
            Said::Failed(error) => {
                let (class, words) = error.as_python();
                json!({"raises": class, "text": words})
            }
            Said::Refused(class, words) => json!({"raises": class, "text": words}),
        });
    }
    Ok(Value::Array(answers))
}

fn said() -> String {
    "said".to_owned()
}

fn every_line() -> i64 {
    20000
}

fn newest() -> i64 {
    500
}

fn listed() -> i64 {
    60
}

fn briefs() -> i64 {
    12
}

#[derive(Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
enum Support {
    Mode {
        device: String,
    },
    SetMode {
        device: String,
        on: bool,
        #[serde(default)]
        situation: String,
        #[serde(default)]
        hint: String,
        now: f64,
    },
    Begin {
        device: String,
        at: f64,
        name: String,
    },
    OpenRecord {
        device: String,
        since: f64,
    },
    Unfinished {
        device: String,
        since: f64,
    },
    Line {
        record: String,
        at: f64,
        text: String,
        #[serde(default = "said")]
        kind: String,
    },
    Place {
        record: String,
        situation: String,
        hint: String,
    },
    Card {
        record: String,
        card: Card,
        now: f64,
    },
    Drawn {
        card: String,
        form: Value,
    },
    Withdraw {
        card: String,
    },
    Outcome {
        card: String,
        how: String,
    },
    Outcomes {
        since: f64,
    },
    End {
        record: String,
    },
    Summarise {
        record: String,
        title: String,
        summary: Value,
        upto: i64,
    },
    Lines {
        record: String,
        #[serde(default)]
        after: i64,
        #[serde(default = "every_line")]
        limit: i64,
    },
    Record {
        record: String,
        #[serde(default)]
        after: i64,
    },
    Records {
        #[serde(default)]
        device: String,
        #[serde(default)]
        words: String,
        #[serde(default = "listed")]
        limit: i64,
        #[serde(default)]
        before: Option<f64>,
        #[serde(default)]
        since: Option<f64>,
    },
    Day {
        device: String,
        since: f64,
    },
    KeepDay {
        device: String,
        since: f64,
        upto: i64,
        summary: Value,
        records: Vec<String>,
        now: f64,
    },
    NewerLines {
        after: i64,
        #[serde(default = "newest")]
        limit: i64,
    },
    Forget {
        record: String,
    },
}

fn support(store: &mut Store, call: Support) -> Said {
    use Support as C;
    match call {
        C::Mode { device } => store.mode(&device).into(),
        C::SetMode { device, on, situation, hint, now } => store.set_mode(&device, on, &situation, &hint, now).into(),
        C::Begin { device, at, name } => store.begin(&name, &device, at).map(|()| name).into(),
        C::OpenRecord { device, since } => store.open_record(&device, since).into(),
        C::Unfinished { device, since } => store.unfinished(&device, since).into(),
        C::Line { record, at, text, kind } => match Kind::of(&kind) {
            Ok(kind) => store.line(&record, at, &text, kind).into(),
            Err(words) => Said::Refused("ValueError", words),
        },
        C::Place { record, situation, hint } => store.place(&record, &situation, &hint).into(),
        C::Card { record, card, now } => store.card(&record, &card, now).into(),
        C::Drawn { card, form } => store.drawn(&card, &form).into(),
        C::Withdraw { card } => store.withdraw(&card).into(),
        C::Outcome { card, how } => store.outcome(&card, &how).into(),
        C::Outcomes { since } => store.outcomes(since).into(),
        C::End { record } => store.end(&record).into(),
        C::Summarise { record, title, summary, upto } => store.summarise(&record, &title, &summary, upto).into(),
        C::Lines { record, after, limit } => store.lines(&record, after, limit).into(),
        C::Record { record, after } => store.record(&record, after).into(),
        C::Records { device, words, limit, before, since } => {
            store.records(&Search { device: &device, words: &words, limit, before, since }).into()
        }
        C::Day { device, since } => store.day(&device, since).into(),
        C::KeepDay { device, since, upto, summary, records, now } => store.keep_day(&device, since, upto, &summary, &records, now).into(),
        C::NewerLines { after, limit } => store.newer_lines(after, limit).into(),
        C::Forget { record } => store.forget(&record).into(),
    }
}

#[derive(Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
enum Context {
    CaptureOnce {
        snapshot: Vec<Session>,
        /// What the panes show, by `session/pane`, one for each time it is asked and then the last again; none for one that cannot be read.
        texts: HashMap<String, VecDeque<Option<String>>>,
        now: f64,
    },
    CompactOnce {
        /// What the model answers, one for each time it is asked (none: it could not), and what the clock shows then.
        answers: VecDeque<(Option<Value>, f64)>,
        now: f64,
    },
    Status,
    Doc {
        session_id: String,
        block_id: String,
    },
    BriefLines {
        #[serde(default = "briefs")]
        limit: i64,
    },
}

/// The answers of `capture_once` and `compact_once` say what was asked for too: it is what the other programs would have been given.
fn context(monitor: &mut ContextMonitor, call: Context) -> Said {
    match call {
        Context::CaptureOnce { snapshot, mut texts, now } => {
            let mut asked = Vec::new();
            let done = monitor.capture_once(&snapshot, now, |session, pane, most| {
                asked.push(json!([session, pane, most]));
                let shown = texts.get_mut(&format!("{session}/{pane}"))?;
                if shown.len() > 1 { shown.pop_front()? } else { shown.front()?.clone() }
            });
            done.map(|count| json!({"count": count, "asked": asked})).into()
        }
        Context::CompactOnce { mut answers, now } => {
            let clock = Cell::new(now);
            let mut asked = Vec::new();
            let done = monitor.compact_once(
                || clock.get(),
                |ask| {
                    asked.push(value(ask).ok());
                    let (answer, then) = answers.pop_front()?;
                    clock.set(then);
                    answer
                },
            );
            done.map(|count| json!({"count": count, "asked": asked})).into()
        }
        Context::Status => monitor.status().into(),
        Context::Doc { session_id, block_id } => monitor.doc(&session_id, &block_id).into(),
        Context::BriefLines { limit } => monitor.brief_lines(limit).into(),
    }
}
