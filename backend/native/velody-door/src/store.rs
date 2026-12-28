//! A script of calls on a store, `{"store": "support_store", "folder": ..., "calls": [...]}`, answered in one line:
//! `{"got": [...]}`, one `{"got": ...}` or `{"raises": ..., "text": ...}` for each call. A call is its method's name under `call` and
//! its arguments under their Python names, with what Python takes from the computer beside them: the clock (`now`) and a new name.

mod rex_observer;

use crate::args::{Answer, NotAsked, value};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use velody_logic::context_monitor::Session;
use velody_logic::memory::{Role, SuggestionStatus};
use velody_logic::py::text::repr_str;
use velody_logic::support_store::Kind;
use velody_store::context_monitor::ContextMonitor;
use velody_store::memory::Memory;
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
            "memory" => each(calls, &folder.join("memory.db"), |path| Memory::new(path), memory),
            "rex_observer" => each(calls, &folder.join("context.db"), rex_observer::Watch::new, rex_observer::watch),
            other => crate::store_stage::script(other, &folder, calls).unwrap_or_else(|| Err(NotAsked(format!("unknown store: {other}")))),
        }
    };
    done().map_or_else(|no| Answer::NotAsked(no.0), Answer::Got)
}

/// What one call has come to.
pub(crate) enum Said {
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
pub(crate) fn each<C: DeserializeOwned, S>(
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

fn voice() -> String {
    "voice".to_owned()
}

fn transcript() -> i64 {
    1200
}

fn distilled() -> i64 {
    60
}

fn card() -> i64 {
    900
}

fn agent() -> i64 {
    3000
}

fn offered() -> i64 {
    3
}

const fn yes() -> bool {
    true
}

/// What the model of a script does when it is asked, and the turns that are recorded while it thinks.
#[derive(Deserialize)]
struct Model {
    #[serde(default)]
    says: Value,
    fails: Option<String>,
    #[serde(default)]
    meanwhile: Vec<String>,
}

#[derive(Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
enum Remember {
    Hush {
        seconds: f64,
        now: f64,
    },
    Record {
        role: String,
        text: String,
        session: String,
        #[serde(default = "voice")]
        source: String,
        now: f64,
    },
    LearnCorrection {
        wrong: String,
        right: String,
        now: f64,
    },
    ApplyCorrections {
        text: String,
    },
    DetectCorrection {
        text: String,
    },
    RecentTranscript {
        #[serde(default = "transcript")]
        max_chars: i64,
    },
    Distill {
        #[serde(default = "distilled")]
        max_turns: i64,
        now: f64,
        model: Option<Model>,
    },
    CardContext {
        #[serde(default = "card")]
        max_chars: i64,
        #[serde(default = "yes")]
        topics: bool,
    },
    AgentContext {
        #[serde(default = "agent")]
        max_chars: i64,
    },
    PendingSuggestions {
        #[serde(default = "offered")]
        limit: i64,
    },
    MarkSuggestion {
        suggestion_id: i64,
        status: String,
    },
    KeepTask {
        job_id: String,
        order: String,
        state: String,
        at: f64,
        #[serde(default)]
        ended: f64,
        #[serde(default)]
        result: String,
        #[serde(default)]
        files: Vec<String>,
    },
    Archive {
        since: f64,
        until: f64,
        #[serde(default)]
        about: String,
    },
    Kept {
        #[serde(default)]
        words: String,
    },
    KeptFile {
        job_id: String,
        n: i64,
    },
    Fresh {
        device: String,
    },
    Look {
        device: String,
        now: f64,
    },
    Export,
    Forget {
        key: String,
    },
}

/// `distill`, with what the model was asked beside what it has come to.
fn distill(memory: &Memory, max_turns: i64, now: f64, model: Option<Model>) -> Said {
    let mut asked = Vec::new();
    let done = match model {
        None => memory.distill(max_turns, || now, None),
        Some(model) => {
            let mut ask = |messages: &[Value]| {
                asked.push(json!(messages));
                for said in &model.meanwhile {
                    memory.record(Role::User, said, "meanwhile", "", now).map_err(|wrong| wrong.to_string())?;
                }
                model.fails.clone().map_or_else(|| Ok(model.says.clone()), Err)
            };
            memory.distill(max_turns, || now, Some(&mut ask))
        }
    };
    done.map(|outcome| json!({"outcome": outcome, "asked": asked})).into()
}

fn memory(store: &mut Memory, call: Remember) -> Said {
    use Remember as R;
    match call {
        R::Hush { seconds, now } => {
            store.hush(seconds, now);
            Said::Got(Ok(Value::Null))
        }
        R::Record { role, text, session, source, now } => match Role::of(&role) {
            None => Said::Refused("ValueError", format!("invalid role: {}", repr_str(&role))),
            Some(role) => store.record(role, &text, &session, &source, now).into(),
        },
        R::LearnCorrection { wrong, right, now } => store.learn_correction(&wrong, &right, now).into(),
        R::ApplyCorrections { text } => store.apply_corrections(&text).into(),
        R::DetectCorrection { text } => store.detect_correction(&text).into(),
        R::RecentTranscript { max_chars } => store.recent_transcript(max_chars).into(),
        R::Distill { max_turns, now, model } => distill(store, max_turns, now, model),
        R::CardContext { max_chars, topics } => store.card_context(max_chars, topics).into(),
        R::AgentContext { max_chars } => store.agent_context(max_chars).into(),
        R::PendingSuggestions { limit } => store.pending_suggestions(limit).into(),
        R::MarkSuggestion { suggestion_id, status } => match SuggestionStatus::of(&status) {
            None => Said::Refused("ValueError", format!("invalid suggestion status: {}", repr_str(&status))),
            Some(status) => store.mark_suggestion(suggestion_id, status).into(),
        },
        R::KeepTask { job_id, order, state, at, ended, result, files } => {
            store.keep_task(&job_id, &order, &state, at, ended, &result, &files).into()
        }
        R::Archive { since, until, about } => store.archive(since, until, &about).into(),
        R::Kept { words } => store.kept(&words).into(),
        R::KeptFile { job_id, n } => store.kept_file(&job_id, n).into(),
        R::Fresh { device } => store.fresh(&device).into(),
        R::Look { device, now } => store.look(&device, now).into(),
        R::Export => store.export().into(),
        R::Forget { key } => store.forget(&key).into(),
    }
}
