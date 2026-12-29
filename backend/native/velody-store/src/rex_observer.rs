//! The documents of every Rex tab, from `backend/rex_observer.py`: a tab whose program is an agent is followed through its session
//! log, read on from where the last look stopped, and the summary the flow pane writes of it; a shell is captured and summed up by
//! the context monitor. Both keep what they have in one database of the workstation. What is read there is private: none of it
//! reaches a log. To ask Rex, the clock and the model is the caller's (`Outside`).

use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt;
use std::fs::{self, DirBuilder, File, Permissions};
use std::io::{self, BufRead, BufReader, Seek, SeekFrom};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, Params, Row, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Number, Value};
use velody_logic::context_monitor::{Ask, Block, COMPACT_INTERVAL_S, Session, seconds, unescaped};
use velody_logic::py::{num::NumError, raised::Raised, re::ReError, text, value};
use velody_logic::rex_observer::{self as rules, Before, Flow, Heard};

use crate::context_monitor::ContextMonitor;
use crate::db;

const MAX_TIMELINE_EVENTS: u32 = 2000;
const MAX_DOC_TIMELINE_ROWS: u32 = 500;

const SCHEMA: &str = r#"
                CREATE TABLE IF NOT EXISTS rex_tabs (
                    tab_id TEXT PRIMARY KEY,
                    session_id TEXT NOT NULL DEFAULT '',
                    session_label TEXT NOT NULL DEFAULT '',
                    block_id TEXT NOT NULL DEFAULT '',
                    block_label TEXT NOT NULL DEFAULT '',
                    title TEXT NOT NULL DEFAULT '',
                    kind TEXT NOT NULL DEFAULT '',
                    session_file TEXT NOT NULL DEFAULT '',
                    status TEXT NOT NULL DEFAULT 'idle',
                    goal TEXT NOT NULL DEFAULT '',
                    doing TEXT NOT NULL DEFAULT '',
                    next_step TEXT NOT NULL DEFAULT '',
                    waiting_question TEXT NOT NULL DEFAULT '',
                    open_json TEXT NOT NULL DEFAULT '[]',
                    updated_at INTEGER NOT NULL DEFAULT 0,
                    flow_hash TEXT NOT NULL DEFAULT ''
                );
                CREATE TABLE IF NOT EXISTS rex_timeline (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    tab_id TEXT NOT NULL,
                    ts INTEGER NOT NULL,
                    kind TEXT NOT NULL,
                    text TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS rex_timeline_tab
                    ON rex_timeline (tab_id, id);
                CREATE TABLE IF NOT EXISTS rex_file_offsets (
                    path TEXT PRIMARY KEY,
                    offset INTEGER NOT NULL DEFAULT 0,
                    inode INTEGER NOT NULL DEFAULT 0,
                    updated_at INTEGER NOT NULL DEFAULT 0
                );
                "#;

/// Where the observer reads and writes.
#[derive(Debug)]
pub struct Places {
    /// `~/.local/share/velody/context/context.db`
    pub db: PathBuf,
    /// The summaries of the flow pane, one for each session log.
    pub flow: PathBuf,
    /// The briefing sheets of the agents.
    pub briefing: PathBuf,
    /// Where the flow pane says which session runs in which pane.
    pub runtime: PathBuf,
    pub home: PathBuf,
}

/// What the observer asks of others.
pub trait Outside {
    /// What `rex` says to these arguments.
    ///
    /// # Errors
    /// When it says nothing.
    fn rex(&mut self, argv: &[&str]) -> Result<String, Unanswered>;
    /// `time.time()`.
    fn now(&mut self) -> f64;
    /// What the "quick" model says of a shell; nothing when it cannot.
    fn ask(&mut self, ask: &Ask) -> Option<Value>;
    /// A line of the log `velody.rex`: what could not be had and the class of the error, never a word of what was read.
    fn note(&mut self, line: fmt::Arguments<'_>);
}

/// A program that gave no answer: Python's class of the error, and words that hold nothing of what it read.
#[derive(Debug)]
pub struct Unanswered {
    pub class: &'static str,
    pub words: String,
}

/// Why a look at the tabs ended before its end, or a question about them could not be answered.
#[derive(Debug)]
pub enum Failed {
    Store(crate::Error),
    Program(Unanswered),
    Rule(Raised),
}

impl Failed {
    /// The class and the words with which Python says the same failure.
    pub fn as_python(&self) -> (&'static str, String) {
        match self {
            Self::Store(error) => error.as_python(),
            Self::Program(none) => (none.class, none.words.clone()),
            Self::Rule(Raised::Python(class)) => (class, String::new()),
            Self::Rule(Raised::Ours(class, words)) => (class, words.clone()),
            Self::Rule(Raised::Pattern(error)) => ("error", error.to_string()),
        }
    }
}

impl fmt::Display for Failed {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (class, words) = self.as_python();
        write!(out, "{class}: {words}")
    }
}

impl std::error::Error for Failed {}

macro_rules! from {
    ($($of:ty => $variant:ident),*) => {$(
        impl From<$of> for Failed {
            fn from(error: $of) -> Self {
                Self::$variant(error.into())
            }
        }
    )*};
}
from!(crate::Error => Store, rusqlite::Error => Store, io::Error => Store, NumError => Store, Raised => Rule, ReError => Rule, Unanswered => Program);

/// What one look has done.
#[derive(Debug, Default, Serialize)]
pub struct Counts {
    pub tabs: usize,
    pub events: usize,
    pub flow: usize,
    pub captures: usize,
    pub docs: usize,
}

/// A pane of Rex, with what is known of the program in it.
struct Pane {
    session_id: String,
    session_label: String,
    block_id: String,
    block_label: String,
    title: String,
    state: String,
    state_ts: i128,
    /// The briefing sheet of its agent; an empty one is none.
    sheet: Option<Map<String, Value>>,
    session_file: String,
    /// An agent runs there, else it is a shell.
    agent: bool,
}

/// What Rex holds now.
struct Live {
    panes: Vec<Pane>,
    snapshot: Vec<Session>,
    /// Every pane Rex lists, blank ones too; `None` when it did not say.
    open: Option<HashSet<String>>,
    /// The sessions it did not say it for.
    unread: HashSet<String>,
}

/// The writes of a `with self._db()`: Python's `sqlite3` begins a transaction before the first one, and it is committed at the end.
/// A connection that is dropped before takes it all back.
struct Writes {
    db: Connection,
    begun: bool,
}

impl Writes {
    fn open(path: &Path) -> rusqlite::Result<Self> {
        Ok(Self { db: db::connect(path)?, begun: false })
    }

    fn write(&mut self, sql: &str, params: impl Params) -> rusqlite::Result<usize> {
        if !self.begun {
            self.db.execute_batch("BEGIN")?;
            self.begun = true;
        }
        self.db.execute(sql, params)
    }

    fn commit(self) -> rusqlite::Result<()> {
        if self.begun { self.db.execute_batch("COMMIT") } else { Ok(()) }
    }

    fn trim_timeline(&mut self, tab_id: &str) -> rusqlite::Result<()> {
        self.write(
            "DELETE FROM rex_timeline WHERE tab_id=? AND id NOT IN (SELECT id FROM rex_timeline WHERE tab_id=? ORDER BY id DESC LIMIT ?)",
            params![tab_id, tab_id, MAX_TIMELINE_EVENTS],
        )?;
        Ok(())
    }
}

/// `dict(row)`.
fn cells(row: &Row<'_>) -> rusqlite::Result<Map<String, Value>> {
    let statement = row.as_ref();
    (0..statement.column_count())
        .map(|at| {
            let value = match row.get_ref(at)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => Value::from(n),
                ValueRef::Real(x) => Number::from_f64(x).map_or(Value::Null, Value::Number),
                ValueRef::Text(said) | ValueRef::Blob(said) => Value::String(String::from_utf8_lossy(said).into_owned()),
            };
            Ok((statement.column_name(at)?.to_owned(), value))
        })
        .collect()
}

fn found(db: &Connection, sql: &str, params: impl Params) -> rusqlite::Result<Option<Map<String, Value>>> {
    db.query_row(sql, params, cells).optional()
}

fn whole(n: i128) -> Result<i64, NumError> {
    i64::try_from(n).map_err(|_wide| NumError::Overflow)
}

/// `json.loads(path.read_text())`, nothing for a file that cannot be read or holds no JSON.
fn read_json(path: &Path) -> Option<Value> {
    rules::loads(&fs::read_to_string(path).ok()?)
}

fn object(path: &Path) -> Option<Map<String, Value>> {
    let Value::Object(map) = read_json(path)? else { return None };
    Some(map)
}

/// `for item in value or []`: the items of a list; what Python would walk through besides holds no dict.
fn listed(value: Option<&Value>) -> Result<&[Value], Raised> {
    match value {
        Some(Value::Array(items)) => Ok(items),
        Some(other @ (Value::Number(_) | Value::Bool(_))) if value::truthy(other) => Err(Raised::Python("TypeError")),
        _ => Ok(&[]),
    }
}

/// `self._rex_json(argv)`: nothing for an answer that is empty or no JSON.
fn rex_json(outside: &mut impl Outside, argv: &[&str]) -> Result<Option<Value>, Unanswered> {
    Ok(rules::loads(text::strip(&outside.rex(argv)?)))
}

/// What Rex and the files say of one pane.
fn pane(places: &Places, outside: &mut impl Outside, sid: &str, label: &str, bid: &str, block_label: &str) -> Result<Pane, Failed> {
    let mut title = String::new();
    let mut state = "idle".to_owned();
    let mut state_ts = 0;
    let mut owner = None;
    match rex_json(outside, &["block", "call", "-s", sid, "-b", bid, "title", "{}"]) {
        Ok(Some(Value::Object(said))) => {
            title = rules::clean_title(&value::said(&said, "title"))?;
            owner = rules::owner_pid(&said);
        }
        Ok(_) => {}
        Err(none) => outside.note(format_args!("a pane without its title: {}", none.class)),
    }
    match rex_json(outside, &["block", "call", "-s", sid, "-b", bid, "program_status", "{}"]) {
        Ok(said) => {
            let records = said.as_ref().and_then(|said| said.get("records")).and_then(Value::as_array);
            if let Some(record) = records.and_then(|records| records.last()) {
                let empty = Map::new();
                let record = record.as_object().unwrap_or(&empty);
                state = value::str_or(record.get("state"), "idle");
                state_ts = record.get("updated_at").map_or(Ok(0), rules::parse_ts).unwrap_or(0);
                owner = rules::owner_pid(record).or(owner);
            }
        }
        Err(none) => outside.note(format_args!("a pane without its state: {}", none.class)),
    }

    let owner = owner.filter(|pid| *pid != 0);
    let flow_state = owner.and_then(|pid| object(&places.runtime.join(format!("state-{pid}.json")))).filter(|data| {
        let anchor = value::said(data, "anchor");
        anchor.is_empty() || anchor == bid
    });
    let block_sheet = format!("block-{}.json", rules::safe_name(&Value::from(bid))?);
    let sheet = object(&places.briefing.join(block_sheet))
        .or_else(|| owner.and_then(|pid| object(&places.briefing.join(format!("pid-{pid}.json")))))
        .filter(|sheet| !sheet.is_empty());
    let flow_file = flow_state.as_ref().map(|data| value::said(data, "sessionFile")).unwrap_or_default();
    let agent = !flow_file.is_empty() || sheet.is_some();
    let session_file =
        if flow_file.is_empty() { sheet.as_ref().map(|sheet| value::said(sheet, "sessionFile")).unwrap_or_default() } else { flow_file };
    Ok(Pane {
        session_id: sid.to_owned(),
        session_label: label.to_owned(),
        block_id: bid.to_owned(),
        block_label: block_label.to_owned(),
        title,
        state,
        state_ts,
        sheet,
        session_file,
        agent,
    })
}

fn collect_live(places: &Places, outside: &mut impl Outside) -> Result<Live, Failed> {
    let data = rex_json(outside, &["ls", "--json"])?;
    let sessions = data.as_ref().and_then(|data| data.get("sessions"));
    let mut live = Live {
        panes: Vec::new(),
        snapshot: Vec::new(),
        open: sessions.is_some_and(Value::is_array).then(HashSet::new),
        unread: HashSet::new(),
    };
    for session in listed(sessions)? {
        let Some(session) = session.as_object() else { continue };
        let sid = value::said(session, "session_id");
        let label = value::said(session, "label");
        if sid.is_empty() {
            continue;
        }
        let said = rex_json(outside, &["block", "ls", "-s", &sid, "--json"]).unwrap_or_else(|none| {
            outside.note(format_args!("a tab without its panes: {}", none.class));
            None
        });
        let blocks = said.as_ref().and_then(|said| said.get("blocks"));
        if !blocks.is_some_and(Value::is_array) {
            live.unread.insert(sid.clone());
        }
        let mut shown = Vec::new();
        for block in listed(blocks)? {
            let Some(block) = block.as_object() else { continue };
            let bid = value::said(block, "block_id");
            if bid.is_empty() {
                continue;
            }
            if let Some(open) = &mut live.open {
                open.insert(bid.clone());
            }
            let block_label = value::said(block, "label");
            let pane = pane(places, outside, &sid, &label, &bid, &block_label)?;
            if pane.title.is_empty() && pane.state == "idle" && pane.session_file.is_empty() && pane.sheet.is_none() {
                continue;
            }
            let sheet_source = match (pane.agent, &pane.sheet) {
                (true, Some(_)) => "briefing",
                (true, None) => "session-jsonl",
                (false, _) => "",
            };
            let title = if pane.title.is_empty() { block_label.clone() } else { pane.title.clone() };
            shown.push(Block {
                block_id: bid,
                state: pane.state.clone(),
                flow_title: String::new(),
                title,
                label: if block_label.is_empty() { "tab".to_owned() } else { block_label },
                session_file: if pane.agent { pane.session_file.clone() } else { String::new() },
                sheet_source: sheet_source.to_owned(),
            });
            live.panes.push(pane);
        }
        live.snapshot.push(Session { session_id: sid, label, blocks: shown });
    }
    Ok(live)
}

/// The end of what a shell shows, without its colours and its lines with a secret.
fn capture(outside: &mut impl Outside, sid: &str, bid: &str, most: usize) -> Option<String> {
    let shown = match outside.rex(&["capture", "-s", sid, "-b", bid, "--trim"]) {
        Ok(shown) => shown,
        Err(none) => {
            outside.note(format_args!("a pane that cannot be read: {}", none.class));
            return None;
        }
    };
    match unescaped(&shown).and_then(|plain| rules::drop_secret_lines(&plain)) {
        Ok(mut plain) => {
            if let Some((from, _)) = plain.char_indices().rev().nth(most.saturating_sub(1)) {
                plain.drain(..from);
            }
            Some(plain)
        }
        Err(wrong) => {
            outside.note(format_args!("a pane that cannot be read: {}", Failed::from(wrong).as_python().0));
            None
        }
    }
}

/// What `rules::events` tells: when, kind, words.
type Events = Vec<(i128, &'static str, String)>;

/// What the whole lines of a log tell from `offset` on, and where the next one begins; nothing when the file cannot be read. A line
/// that is still being written waits for the next look.
fn new_events(path: &str, offset: i64, now: i64) -> Result<Option<(Events, i64)>, Raised> {
    let Ok(mut file) = File::open(path) else { return Ok(None) };
    let Ok(from) = u64::try_from(offset) else { return Ok(None) };
    if file.seek(SeekFrom::Start(from)).is_err() {
        return Ok(None);
    }
    let mut file = BufReader::new(file);
    let (mut line, mut events, mut at) = (Vec::new(), Vec::new(), offset);
    loop {
        line.clear();
        let Ok(read) = file.read_until(b'\n', &mut line) else { return Ok(None) };
        if !line.ends_with(b"\n") {
            return Ok(Some((events, at)));
        }
        at = at.saturating_add_unsigned(u64::try_from(read).unwrap_or(u64::MAX));
        let said = String::from_utf8_lossy(&line);
        if let Some(Value::Object(row)) = rules::loads(text::strip(&said)) {
            events.extend(rules::events(&row, now.into())?);
        }
    }
}

/// Reads the log of a tab on into its timeline; returns how much is new and when the newest of it was.
fn ingest_session(places: &Places, tab_id: &str, session_file: &str, now: i64) -> Result<(usize, i128), Failed> {
    if session_file.is_empty() {
        return Ok((0, 0));
    }
    let path = rules::pure_path(session_file);
    let Ok(about) = fs::metadata(&path) else { return Ok((0, 0)) };
    if !about.is_file() {
        return Ok((0, 0));
    }
    let mut writes = Writes::open(&places.db)?;
    let saved: Option<(i64, i64)> = writes
        .db
        .query_row("SELECT offset, inode FROM rex_file_offsets WHERE path=?", [&path], |row| Ok((row.get("offset")?, row.get("inode")?)))
        .optional()?;
    let (mut offset, inode) = saved.unwrap_or_default();
    let mut reset = false;
    // Another file under this name, or one that was cut: it is read from its beginning.
    if saved.is_some() && ((inode != 0 && i128::from(about.ino()) != i128::from(inode)) || i128::from(about.len()) < i128::from(offset)) {
        offset = 0;
        reset = true;
    }
    let Some((events, new_offset)) = new_events(&path, offset, now)? else { return Ok((0, 0)) };
    if new_offset != offset || reset || saved.is_none() {
        writes.write(
            "INSERT INTO rex_file_offsets (path, offset, inode, updated_at) VALUES (?, ?, ?, ?) ON CONFLICT(path) DO UPDATE SET offset=excluded.offset, inode=excluded.inode, updated_at=excluded.updated_at",
            params![path, new_offset, whole(about.ino().into())?, now],
        )?;
    }
    let (mut count, mut latest) = (0_usize, 0);
    for (ts, kind, said) in events {
        writes.write("INSERT INTO rex_timeline (tab_id, ts, kind, text) VALUES (?, ?, ?, ?)", params![tab_id, whole(ts)?, kind, said])?;
        count = count.saturating_add(1);
        latest = latest.max(ts);
    }
    if count != 0 {
        writes.trim_timeline(tab_id)?;
    }
    writes.commit()?;
    Ok((count, latest))
}

/// Takes the flow summary of a session into the timeline when it says something new; returns how many events, the summary and when
/// it was written.
fn ingest_flow(places: &Places, tab_id: &str, session_file: &str, now: i64) -> Result<(usize, Option<Flow>, i128), Failed> {
    if session_file.is_empty() {
        return Ok((0, None, 0));
    }
    let path = places.flow.join(rules::flow_file(session_file));
    let Some(data) = object(&path) else { return Ok((0, None, 0)) };
    let Some(Value::Object(summary)) = data.get("summary") else { return Ok((0, None, 0)) };
    let flow = rules::flow(summary)?;
    let digest = flow.digest();
    let written = || fs::metadata(&path).ok().map(|about| about.mtime() as f64 + about.mtime_nsec() as f64 * 1e-9);
    let ts = rules::flow_ts(data.get("updatedTs").unwrap_or(&Value::Null), written)?;
    let mut added = 0_usize;
    let mut writes = Writes::open(&places.db)?;
    let previous: Option<String> =
        writes.db.query_row("SELECT flow_hash FROM rex_tabs WHERE tab_id=?", [tab_id], |row| row.get("flow_hash")).optional()?;
    if previous.unwrap_or_default() != digest {
        let said = flow.event_text();
        if !said.is_empty() && !rules::has_secret(&said)? {
            let at = if ts == 0 { now } else { whole(ts)? };
            writes.write("INSERT INTO rex_timeline (tab_id, ts, kind, text) VALUES (?, ?, 'flow', ?)", params![tab_id, at, said])?;
            writes.trim_timeline(tab_id)?;
            added = 1;
        }
    }
    writes.write(
        "INSERT INTO rex_tabs (tab_id, flow_hash) VALUES (?, ?) ON CONFLICT(tab_id) DO UPDATE SET flow_hash=excluded.flow_hash",
        [tab_id, &digest],
    )?;
    writes.commit()?;
    Ok((added, Some(flow), ts))
}

/// Reads what is new of a tab with an agent and writes how it stands; returns how many events, and how many of them of its flow.
fn observe_agent(places: &Places, pane: &Pane, now: i64) -> Result<(usize, usize), Failed> {
    let tab_id = pane.block_id.as_str();
    let (events, latest) = ingest_session(places, tab_id, &pane.session_file, now)?;
    let (flows, flow, flow_ts) = ingest_flow(places, tab_id, &pane.session_file, now)?;

    let mut writes = Writes::open(&places.db)?;
    let before = found(&writes.db, "SELECT * FROM rex_tabs WHERE tab_id=?", [tab_id])?;
    let before = before.map_or_else(Before::default, |row| Before {
        title: value::said(&row, "title"),
        doing: value::said(&row, "doing"),
        goal: value::said(&row, "goal"),
        next_step: value::said(&row, "next_step"),
        open_json: value::said(&row, "open_json"),
        flow_hash: value::said(&row, "flow_hash"),
        updated_at: row.get("updated_at").and_then(Value::as_i64).unwrap_or(0),
    });
    let sql = "SELECT text FROM rex_timeline WHERE tab_id=? AND kind='assistant' ORDER BY id DESC LIMIT 1";
    let last: Option<String> = writes.db.query_row(sql, [tab_id], |row| row.get("text")).optional()?;
    let updated_at = before.updated_at;
    let heard = Heard {
        title: &pane.title,
        block_label: &pane.block_label,
        state: &pane.state,
        flow: flow.as_ref(),
        sheet: pane.sheet.as_ref(),
        last_assistant: last.as_deref().unwrap_or_default(),
    };
    let told = rules::told(&heard, before)?;
    let updated_at = [latest, flow_ts, pane.state_ts, told.sheet_ts].into_iter().fold(i128::from(updated_at), i128::max);
    writes.write(
        "INSERT INTO rex_tabs (tab_id, session_id, session_label, block_id, block_label, title, kind, session_file, status, goal, doing, next_step, waiting_question, open_json, updated_at, flow_hash) \
         VALUES (?, ?, ?, ?, ?, ?, 'omp', ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(tab_id) DO UPDATE SET session_id=excluded.session_id, session_label=excluded.session_label, \
         block_id=excluded.block_id, block_label=excluded.block_label, title=excluded.title, kind=excluded.kind, session_file=excluded.session_file, status=excluded.status, \
         goal=excluded.goal, doing=excluded.doing, next_step=excluded.next_step, waiting_question=excluded.waiting_question, open_json=excluded.open_json, \
         updated_at=excluded.updated_at, flow_hash=excluded.flow_hash",
        params![
            tab_id,
            pane.session_id,
            pane.session_label,
            pane.block_id,
            pane.block_label,
            told.title,
            pane.session_file,
            told.status,
            told.goal,
            told.doing,
            told.next_step,
            told.waiting,
            told.open_json,
            whole(updated_at)?,
            told.flow_hash,
        ],
    )?;
    writes.commit()?;
    Ok((events.saturating_add(flows), flows))
}

/// A tab that is no longer in Rex asks nothing of the boss. What it did stays in the timeline.
fn close_gone_tabs(places: &Places, live: &Live) -> Result<(), Failed> {
    let Some(open) = &live.open else { return Ok(()) };
    let mut writes = Writes::open(&places.db)?;
    let tabs: Vec<(String, String)> =
        db::rows(&writes.db, "SELECT tab_id, session_id FROM rex_tabs WHERE status != 'closed'", [], |row| {
            Ok((row.get("tab_id")?, row.get("session_id")?))
        })?;
    for (tab_id, session_id) in tabs {
        if !open.contains(&tab_id) && !live.unread.contains(&session_id) {
            writes.write("UPDATE rex_tabs SET status='closed', waiting_question='', open_json='[]' WHERE tab_id=?", [tab_id])?;
        }
    }
    writes.commit()?;
    Ok(())
}

fn refresh_shells(places: &Places, live: &Live) -> Result<(), Failed> {
    let mut writes = Writes::open(&places.db)?;
    for pane in live.panes.iter().filter(|pane| !pane.agent) {
        let of = [pane.session_id.as_str(), pane.block_id.as_str()];
        let doc = found(&writes.db, "SELECT updated_at, content, title, session_label FROM docs WHERE session_id=? AND block_id=?", of)?;
        let captured: Option<i64> = writes
            .db
            .query_row(
                "SELECT captured_at FROM captures WHERE session_id=? AND block_id=? ORDER BY captured_at DESC, id DESC LIMIT 1",
                of,
                |row| row.get("captured_at"),
            )
            .optional()?;
        let mut title = [pane.title.as_str(), &pane.block_label].into_iter().find(|title| !title.is_empty()).unwrap_or("탭").to_owned();
        let mut label = pane.session_label.clone();
        let mut doing = String::new();
        let mut doc_ts = 0;
        if let Some(doc) = &doc {
            doc_ts = doc.get("updated_at").and_then(Value::as_i64).unwrap_or(0);
            let said = value::said(doc, "title");
            if !said.is_empty() {
                title = said;
            }
            let said = value::said(doc, "session_label");
            if !said.is_empty() {
                label = said;
            }
            doing = rules::doc_body_first_line(&value::said(doc, "content"))?;
        }
        let tab_id = pane.block_id.as_str();
        let before = found(&writes.db, "SELECT updated_at, doing FROM rex_tabs WHERE tab_id=?", [tab_id])?;
        let previous = before.as_ref().and_then(|row| row.get("updated_at")?.as_i64()).unwrap_or(0);
        let updated_at = whole(i128::from(doc_ts.max(captured.unwrap_or(0)).max(previous)).max(pane.state_ts))?;
        if let Some(before) = before.filter(|_| doing.is_empty()) {
            doing = value::said(&before, "doing");
        }
        let status = if pane.state.is_empty() { "idle" } else { &pane.state };
        writes.write(
            "INSERT INTO rex_tabs (tab_id, session_id, session_label, block_id, block_label, title, kind, session_file, status, doing, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, 'shell', '', ?, ?, ?) ON CONFLICT(tab_id) DO UPDATE SET session_id=excluded.session_id, session_label=excluded.session_label, \
             block_id=excluded.block_id, block_label=excluded.block_label, title=excluded.title, kind='shell', status=excluded.status, doing=excluded.doing, updated_at=excluded.updated_at",
            params![
                tab_id,
                pane.session_id,
                label,
                pane.block_id,
                pane.block_label,
                rules::safe_text(&Value::String(title), 160)?,
                status,
                rules::safe_text(&Value::String(doing), 300)?,
                updated_at,
            ],
        )?;
    }
    writes.commit()?;
    Ok(())
}

/// The folder of the database is nobody else's, and is made so; a folder that is everybody's stays as it is.
fn private_folder(places: &Places) -> io::Result<()> {
    let folder = places.db.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if let Some(above) = folder.parent() {
        fs::create_dir_all(above)?;
    }
    DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
    if [Path::new("/"), Path::new("/tmp"), Path::new("/var/tmp"), places.home.as_path()].contains(&folder) {
        return Ok(());
    }
    fs::set_permissions(folder, Permissions::from_mode(0o700))
}

/// What looks at the tabs, one look after the other.
pub struct Observer {
    places: Places,
    monitor: ContextMonitor,
    last_compact: f64,
}

impl Observer {
    /// # Errors
    /// When the database cannot be opened or laid.
    pub fn new(places: Places) -> Result<Self, Failed> {
        private_folder(&places)?;
        let monitor = ContextMonitor::new(&places.db)?;
        db::connect(&places.db)?.execute_batch(SCHEMA)?;
        // As in Python, a file system that takes no modes is no reason to do without.
        drop(fs::set_permissions(&places.db, Permissions::from_mode(0o600)));
        Ok(Self { places, monitor, last_compact: 0.0 })
    }

    /// Looks at every tab of Rex once.
    ///
    /// # Errors
    /// What ends a look: Rex does not list its sessions, the database, or a file that no rule reads. What was written stays.
    pub fn observe_once(&mut self, outside: &mut impl Outside) -> Result<Counts, Failed> {
        let live = collect_live(&self.places, outside)?;
        close_gone_tabs(&self.places, &live)?;
        let mut counts = Counts::default();
        for pane in &live.panes {
            counts.tabs = counts.tabs.saturating_add(1);
            if pane.agent {
                let (events, flow) = observe_agent(&self.places, pane, seconds(outside.now())?)?;
                counts.events = counts.events.saturating_add(events);
                counts.flow = counts.flow.saturating_add(flow);
            }
        }
        let now = outside.now();
        counts.captures = self.monitor.capture_once(&live.snapshot, now, |sid, bid, most| capture(outside, sid, bid, most))?;
        if outside.now() - self.last_compact >= COMPACT_INTERVAL_S {
            let outside = RefCell::new(&mut *outside);
            counts.docs = self.monitor.compact_once(|| outside.borrow_mut().now(), |ask| outside.borrow_mut().ask(ask))?;
            self.last_compact = outside.borrow_mut().now();
        }
        refresh_shells(&self.places, &live)?;
        Ok(counts)
    }
}

/// One line for each open tab, the latest first; at most `limit`.
///
/// # Errors
/// When the database cannot be read.
pub fn tab_brief(path: &Path, limit: usize) -> Result<Vec<String>, Failed> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let sql = "SELECT session_label, title, block_label, status, doing, next_step, waiting_question FROM rex_tabs WHERE status != 'closed' ORDER BY updated_at DESC, session_label ASC, title ASC LIMIT ?";
    let rows = db::rows(&db::connect(path)?, sql, [i64::try_from(limit).unwrap_or(i64::MAX)], cells)?;
    Ok(rows.iter().map(rules::tab_line).collect::<Result<_, _>>()?)
}

/// The tabs whose agent waits for him.
///
/// # Errors
/// When the database cannot be read.
pub fn waiting_decisions(path: &Path) -> Result<Vec<Map<String, Value>>, Failed> {
    let sql = "SELECT session_id, session_label, block_id, title, status, waiting_question FROM rex_tabs WHERE waiting_question != '' OR status = 'waiting_user' ORDER BY updated_at DESC, tab_id ASC";
    let rows = db::rows(&db::connect(path)?, sql, [], cells)?;
    rows.into_iter()
        .map(|mut row| {
            let question = rules::asked_of_him(&row.remove("waiting_question").unwrap_or_default())?;
            let mut take = |name: &str| row.remove(name).unwrap_or_default();
            Ok([
                ("session_id", take("session_id")),
                ("session_label", take("session_label")),
                ("block_id", take("block_id")),
                ("title", take("title")),
                ("state", take("status")),
                ("question", Value::String(question)),
            ]
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect())
        })
        .collect()
}

fn typed<T: DeserializeOwned>(rows: Vec<Map<String, Value>>) -> Result<Vec<T>, Failed> {
    rows.into_iter()
        .map(|row| serde_json::from_value(Value::Object(row)).map_err(|wrong| Failed::Store(crate::Error::Json(wrong))))
        .collect()
}

/// What is known of the tab nearest to `query`, "" when none is.
///
/// # Errors
/// When the database cannot be read.
pub fn tab_document(path: &Path, query: &str) -> Result<String, Failed> {
    let tokens = rules::query_tokens(query)?;
    if tokens.is_empty() {
        return Ok(String::new());
    }
    let db = db::connect(path)?;
    let tabs = db::rows(&db, "SELECT * FROM rex_tabs ORDER BY updated_at DESC, tab_id ASC", [], cells)?;
    let (mut best, mut best_score) = (None, 0);
    for tab in tabs {
        let timeline = db::rows(
            &db,
            "SELECT ts, kind, text FROM rex_timeline WHERE tab_id=? ORDER BY id DESC LIMIT ?",
            params![value::said(&tab, "tab_id"), MAX_DOC_TIMELINE_ROWS],
            cells,
        )?;
        let (mut shell_doc, mut shells) = (String::new(), Vec::new());
        if tab.get("kind").and_then(Value::as_str) == Some("shell") {
            let of = [value::said(&tab, "session_id"), value::said(&tab, "block_id")];
            let doc = found(&db, "SELECT content FROM docs WHERE session_id=? AND block_id=?", params![of[0], of[1]])?;
            shell_doc = doc.map(|doc| value::said(&doc, "content")).unwrap_or_default();
            shells = db::rows(
                &db,
                "SELECT captured_at, state, text FROM captures WHERE session_id=? AND block_id=? ORDER BY captured_at DESC, id DESC LIMIT 20",
                params![of[0], of[1]],
                cells,
            )?;
        }
        let score = rules::score(&tokens, &tab, &timeline, &shell_doc, &shells)?;
        if score > best_score {
            best_score = score;
            best = Some((tab, timeline, shell_doc, shells));
        }
    }
    let Some((tab, timeline, shell_doc, shells)) = best else { return Ok(String::new()) };
    let mut tab = typed(vec![tab])?;
    let Some(tab) = tab.pop() else { return Ok(String::new()) };
    Ok(rules::tab_document(&tab, &typed::<rules::Event>(timeline)?, &shell_doc, &typed::<rules::Capture>(shells)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> io::Result<Self> {
            let path = std::env::temp_dir().join(format!("velody-rex-{}-{name}", std::process::id()));
            fs::create_dir_all(&path)?;
            Ok(Self(path))
        }

        fn observer(&self) -> Result<Observer, Failed> {
            Observer::new(Places {
                db: self.0.join("context/context.db"),
                flow: self.0.join("flow"),
                briefing: self.0.join("brief"),
                runtime: self.0.join("run"),
                home: self.0.clone(),
            })
        }

        fn write(&self, name: &str, content: &str) -> io::Result<()> {
            let path = self.0.join(name);
            path.parent().map_or(Ok(()), fs::create_dir_all)?;
            let mut file = File::options().append(true).create(true).open(path)?;
            io::Write::write_all(&mut file, content.as_bytes())
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            drop(fs::remove_dir_all(&self.0));
        }
    }

    /// One agent in one pane, one shell in another; `rex` cannot read the shell, and says why in his words.
    struct Rex {
        notes: Vec<String>,
    }

    impl Outside for Rex {
        fn rex(&mut self, argv: &[&str]) -> Result<String, Unanswered> {
            let said = match argv {
                ["ls", ..] => json!({"sessions": [{"session_id": "s", "label": "velo"}]}),
                ["block", "ls", ..] => json!({"blocks": [{"block_id": "a"}, {"block_id": "h"}]}),
                ["block", "call", _, _, _, "a", "title", ..] => json!({"title": "작업", "owner": {"pid": 7}}),
                ["block", "call", _, _, _, "h", "title", ..] => json!({"title": "shell"}),
                ["block", "call", ..] => json!({}),
                _ => return Err(Unanswered { class: "RuntimeError", words: "his secret words".to_owned() }),
            };
            Ok(said.to_string())
        }

        fn now(&mut self) -> f64 {
            1000.0
        }

        fn ask(&mut self, _ask: &Ask) -> Option<Value> {
            None
        }

        fn note(&mut self, line: fmt::Arguments<'_>) {
            self.notes.push(line.to_string());
        }
    }

    fn row(said: &str) -> String {
        json!({"type": "message", "message": {"role": "user", "content": said}}).to_string() + "\n"
    }

    fn told(folder: &Folder) -> Result<Vec<String>, Failed> {
        let db = db::connect(&folder.0.join("context/context.db"))?;
        Ok(db::rows(&db, "SELECT text FROM rex_timeline ORDER BY id", [], |row| row.get("text"))?)
    }

    #[test]
    fn a_log_is_read_on_line_by_line_and_anew_when_another_file_takes_its_name() -> Result<(), Box<dyn std::error::Error>> {
        let folder = Folder::new("log")?;
        let log = folder.0.join("a.jsonl");
        folder.write("run/state-7.json", &json!({"anchor": "a", "sessionFile": log}).to_string())?;
        // the second row is still being written, and half an emoji stands in the third
        let second = row("둘째");
        let (head, tail) = second.split_at_checked(10).ok_or("a short row")?;
        folder.write("a.jsonl", &(row("첫째") + head))?;
        let (mut observer, mut rex) = (folder.observer()?, Rex { notes: Vec::new() });
        assert_eq!(observer.observe_once(&mut rex)?.events, 1);
        folder.write("a.jsonl", tail)?;
        folder.write("a.jsonl", "{\"type\": \"message\", \"message\": {\"role\": \"user\", \"content\": \"셋 \\ud83d\"}}\n")?;
        assert_eq!(observer.observe_once(&mut rex)?.events, 2);
        // longer than what was read, so only its inode tells
        folder.write("new.jsonl", &(row("새 파일의 첫째") + &row("password = hunter2") + &row(&"긴".repeat(400))))?;
        fs::remove_file(&log)?;
        fs::hard_link(folder.0.join("new.jsonl"), &log)?;
        assert_eq!(observer.observe_once(&mut rex)?.events, 2);
        assert_eq!(told(&folder)?, ["첫째", "둘째", "셋 \u{fffd}", "새 파일의 첫째", &"긴".repeat(300)]);
        Ok(())
    }

    #[test]
    fn what_rex_said_of_a_pane_it_could_not_read_reaches_no_log_and_the_folder_is_his_alone() -> Result<(), Box<dyn std::error::Error>> {
        let folder = Folder::new("notes")?;
        let mut rex = Rex { notes: Vec::new() };
        folder.observer()?.observe_once(&mut rex)?;
        assert_eq!(rex.notes, ["a pane that cannot be read: RuntimeError", "a pane that cannot be read: RuntimeError"]);
        let mode = |path: &str| fs::metadata(folder.0.join(path)).map(|about| about.mode() & 0o777);
        assert_eq!((mode("context")?, mode("context/context.db")?), (0o700, 0o600));
        Ok(())
    }
}
