//! The observer of the tabs in a script: `rex`, the clock and the model are the script's, and so is the world of files it looks at,
//! the folder `world` beside the database's. `$F` in a text stands for the script's folder.

use std::collections::VecDeque;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{Map, Value, json};
use velody_logic::context_monitor::Ask;
use velody_store::rex_observer::{self as tabs, Failed, Observer, Outside, Places, Unanswered};

use super::Said;
use crate::args::value;

/// The observer and its files.
pub(super) struct Watch {
    observer: Observer,
    db: PathBuf,
    folder: String,
}

fn world(db: &Path) -> (String, PathBuf) {
    let folder = db.parent().and_then(Path::parent).unwrap_or(db);
    (folder.to_string_lossy().into_owned(), folder.join("world"))
}

impl Watch {
    pub(super) fn new(db: &Path) -> velody_store::Result<Self> {
        let (folder, world) = world(db);
        let places =
            Places { db: db.to_owned(), flow: world.join("flow"), briefing: world.join("brief"), runtime: world.join("run"), home: world };
        let observer = Observer::new(places).map_err(|failed| match failed {
            Failed::Store(error) => error,
            other @ (Failed::Program(_) | Failed::Rule(_)) => velody_store::Error::Rules(other.to_string()),
        })?;
        Ok(Self { observer, db: db.to_owned(), folder })
    }
}

/// One thing that happens to a file of the world.
#[derive(Deserialize)]
pub(super) struct Change {
    op: Op,
    path: String,
    #[serde(default)]
    text: String,
    /// Bytes that are no text, written after `text`.
    #[serde(default)]
    hex: String,
    #[serde(default)]
    mtime: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Op {
    Write,
    Append,
    /// Another file takes the name.
    Rotate,
    Remove,
    Folder,
}

fn bytes(hex: &str) -> Vec<u8> {
    hex.as_bytes().chunks(2).filter_map(|two| u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok()).collect()
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        Ok(()) | Err(_) => Ok(()),
    }
}

fn change(folder: &str, one: &Change) -> io::Result<()> {
    let path = Path::new(folder).join("world").join(&one.path);
    if let Some(above) = path.parent() {
        fs::create_dir_all(above)?;
    }
    let mut content = one.text.replace("$F", folder).into_bytes();
    content.extend(bytes(&one.hex));
    let written = |mut file: File| -> io::Result<()> {
        file.write_all(&content)?;
        if let Some(at) = one.mtime.and_then(|at| Duration::try_from_secs_f64(at).ok()).and_then(|at| UNIX_EPOCH.checked_add(at)) {
            file.set_modified(at)?;
        }
        Ok(())
    };
    match one.op {
        Op::Write => written(File::create(&path)?),
        Op::Append => written(File::options().append(true).create(true).open(&path)?),
        Op::Rotate => {
            let mut beside = path.clone().into_os_string();
            beside.push(".new");
            let beside = PathBuf::from(beside);
            written(File::create(&beside)?)?;
            // The new file exists while the old one does, so it has another inode.
            remove(&path)?;
            fs::hard_link(&beside, &path)?;
            remove(&beside)
        }
        Op::Remove => remove(&path),
        Op::Folder => fs::create_dir_all(&path),
    }
}

/// What the script says `rex` and the model answer, and what they were asked.
struct Script<'a> {
    folder: &'a str,
    rex: &'a Map<String, Value>,
    clock: f64,
    answers: VecDeque<(Value, f64)>,
    asked: Vec<Value>,
    prompts: Vec<Value>,
    notes: Vec<String>,
}

fn none_said() -> Unanswered {
    Unanswered { class: "RuntimeError", words: "no answer".to_owned() }
}

/// The name of what is asked: `ls`, `blocks:<session>`, `title:<pane>`, `status:<pane>`, `capture:<pane>`.
fn key(argv: &[&str]) -> String {
    match argv {
        ["ls", ..] => "ls".to_owned(),
        ["block", "ls", "-s", sid, ..] => format!("blocks:{sid}"),
        ["block", "call", "-s", _, "-b", bid, "title", ..] => format!("title:{bid}"),
        ["block", "call", "-s", _, "-b", bid, ..] => format!("status:{bid}"),
        ["capture", "-s", _, "-b", bid, ..] => format!("capture:{bid}"),
        _ => String::new(),
    }
}

impl Outside for Script<'_> {
    fn rex(&mut self, argv: &[&str]) -> Result<String, Unanswered> {
        self.asked.push(json!(argv));
        let said = self.rex.get(&key(argv)).and_then(Value::as_str).ok_or_else(none_said)?;
        Ok(said.replace("$F", self.folder))
    }

    fn now(&mut self) -> f64 {
        self.clock
    }

    fn ask(&mut self, ask: &Ask) -> Option<Value> {
        self.prompts.push(serde_json::to_value(ask).unwrap_or_default());
        let (answer, then) = self.answers.pop_front()?;
        self.clock = then;
        Some(answer).filter(|answer| !answer.is_null())
    }

    fn note(&mut self, line: fmt::Arguments<'_>) {
        self.notes.push(line.to_string());
    }
}

#[derive(Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
pub(super) enum Call {
    Files {
        changes: Vec<Change>,
    },
    ObserveOnce {
        rex: Map<String, Value>,
        now: f64,
        #[serde(default)]
        answers: VecDeque<(Value, f64)>,
    },
    TabBrief {
        #[serde(default = "twelve")]
        limit: i64,
    },
    WaitingDecisions,
    TabDocument {
        query: String,
    },
}

fn twelve() -> i64 {
    12
}

fn failed<T: serde::Serialize>(done: Result<T, Failed>) -> Said {
    match done {
        Ok(got) => Said::Got(value(got)),
        Err(Failed::Store(error)) => Said::Failed(error),
        Err(other) => {
            let (class, words) = other.as_python();
            Said::Refused(class, words)
        }
    }
}

pub(super) fn watch(watch: &mut Watch, call: Call) -> Said {
    match call {
        Call::Files { changes } => {
            let done = changes.iter().try_for_each(|one| change(&watch.folder, one));
            failed(done.map_err(|error| Failed::Store(error.into())))
        }
        Call::ObserveOnce { rex, now, answers } => {
            let mut script =
                Script { folder: &watch.folder, rex: &rex, clock: now, answers, asked: Vec::new(), prompts: Vec::new(), notes: Vec::new() };
            let done = watch.observer.observe_once(&mut script);
            let Script { asked, prompts, notes, .. } = script;
            failed(done.map(|counts| json!({"counts": counts, "asked": asked, "prompts": prompts, "notes": notes})))
        }
        Call::TabBrief { limit } => failed(tabs::tab_brief(&watch.db, usize::try_from(limit).unwrap_or(0))),
        Call::WaitingDecisions => failed(tabs::waiting_decisions(&watch.db)),
        Call::TabDocument { query } => failed(tabs::tab_document(&watch.db, &query)),
    }
}
