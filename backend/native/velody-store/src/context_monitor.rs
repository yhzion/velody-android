//! What is kept of his Rex panes, from `backend/context_monitor.py`: their captures, and one document for each that the "quick" model
//! writes from them. The documents are the long-lived memory the voice manager can cite even when nobody asked at the moment the work
//! happened. To capture a pane and to ask the model is the caller's: both are handed in.

use crate::{Result, db};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use velody_logic::context_monitor::{
    Ask, CAPTURE_INTERVAL_S, COMPACT_INTERVAL_S, Captured, MAX_BLOCKS_PER_CYCLE, MAX_CAPTURE_CHARS, MAX_CAPTURES_IN_PROMPT,
    MAX_CAPTURES_PER_BLOCK, Session, brief_line, clean, content, doc_text, question, seconds, wrapped,
};

const SCHEMA: &str = r#"
                CREATE TABLE IF NOT EXISTS captures (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    session_id TEXT NOT NULL,
                    block_id TEXT NOT NULL,
                    session_label TEXT NOT NULL,
                    title TEXT NOT NULL,
                    state TEXT NOT NULL,
                    captured_at INTEGER NOT NULL,
                    text TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS captures_block_time
                    ON captures (session_id, block_id, captured_at DESC);
                CREATE TABLE IF NOT EXISTS docs (
                    session_id TEXT NOT NULL,
                    block_id TEXT NOT NULL,
                    session_label TEXT NOT NULL,
                    title TEXT NOT NULL,
                    updated_at INTEGER NOT NULL,
                    content TEXT NOT NULL,
                    last_capture_id INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (session_id, block_id)
                );
                "#;

pub struct ContextMonitor {
    path: PathBuf,
    /// For every session, the pane the next cycle begins with.
    cursor: HashMap<String, usize>,
}

/// A pane with captures that its document does not tell of yet.
struct Changed {
    session_id: String,
    block_id: String,
    session_label: String,
    title: String,
    last_capture_id: i64,
}

#[derive(Debug, Serialize)]
pub struct DocSize {
    pub session_id: String,
    pub block_id: String,
    pub session_label: String,
    pub title: String,
    pub updated_at: i64,
    pub chars: i64,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub ok: bool,
    pub captures: i64,
    pub docs: Vec<DocSize>,
    pub capture_interval_s: f64,
    pub compact_interval_s: f64,
}

#[derive(Debug, Serialize)]
pub struct Doc {
    pub session_id: String,
    pub block_id: String,
    pub session_label: String,
    pub title: String,
    pub updated_at: i64,
    pub content: String,
    pub last_capture_id: i64,
}

#[derive(Debug, Serialize)]
pub struct Answer {
    pub ok: bool,
    pub doc: Option<Doc>,
}

impl ContextMonitor {
    pub fn new(path: impl Into<PathBuf>) -> Result<Self> {
        let monitor = Self { path: path.into(), cursor: HashMap::new() };
        db::make_parent(&monitor.path)?;
        monitor.open()?.execute_batch(SCHEMA)?;
        Ok(monitor)
    }

    fn open(&self) -> rusqlite::Result<Connection> {
        db::connect(&self.path)
    }

    /// Keeps what the panes show now, where it is new; returns how many captures were kept. `capture` gets the session, the pane and
    /// how many characters are wanted, and answers nothing for a pane that cannot be read. All of a cycle is written at once.
    pub fn capture_once(
        &mut self,
        snapshot: &[Session],
        now: f64,
        mut capture: impl FnMut(&str, &str, usize) -> Option<String>,
    ) -> Result<usize> {
        let now = seconds(now)?;
        let db = self.open()?;
        let mut writing = false;
        let mut count = 0_usize;
        for session in snapshot {
            let sid = session.session_id.as_str();
            if sid.is_empty() {
                continue;
            }
            let len = session.blocks.len();
            let start = wrapped(self.cursor.get(sid).copied().unwrap_or(0), len);
            let (before, from) = session.blocks.split_at_checked(start).unwrap_or_default();
            for (offset, block) in from.iter().chain(before).enumerate() {
                if count >= MAX_BLOCKS_PER_CYCLE {
                    self.cursor.insert(sid.to_owned(), wrapped(start.saturating_add(offset), len));
                    break;
                }
                let Some((state, title)) = block.looked_at() else { continue };
                let bid = block.block_id.as_str();
                let Some(shown) = capture(sid, bid, MAX_CAPTURE_CHARS) else { continue };
                let text = clean(&shown)?;
                if text.is_empty() {
                    continue;
                }
                let sql = "SELECT text FROM captures WHERE session_id=? AND block_id=? ORDER BY captured_at DESC, id DESC LIMIT 1";
                let last: Option<String> = db.query_row(sql, [sid, bid], |row| row.get("text")).optional()?;
                if last.as_ref() == Some(&text) {
                    continue;
                }
                if !writing {
                    db.execute_batch("BEGIN")?; // a connection that is dropped before the COMMIT takes it all back
                    writing = true;
                }
                db.execute(
                    "INSERT INTO captures (session_id, block_id, session_label, title, state, captured_at, text) VALUES (?, ?, ?, ?, ?, ?, ?)",
                    params![sid, bid, session.label, title, state, now, text],
                )?;
                db.execute(
                    "DELETE FROM captures WHERE session_id=? AND block_id=? AND id NOT IN (SELECT id FROM captures WHERE session_id=? AND block_id=? ORDER BY captured_at DESC, id DESC LIMIT ?)",
                    params![sid, bid, sid, bid, MAX_CAPTURES_PER_BLOCK],
                )?;
                count = count.saturating_add(1);
            }
        }
        if writing {
            db.execute_batch("COMMIT")?;
        }
        Ok(count)
    }

    /// Writes anew the document of every pane with new captures; returns how many. `ask` answers nothing when the model could not.
    pub fn compact_once(&self, mut clock: impl FnMut() -> f64, mut ask: impl FnMut(&Ask) -> Option<Value>) -> Result<usize> {
        let now = seconds(clock())?;
        let sql = "SELECT c.session_id, c.block_id, c.session_label, c.title, MAX(c.id) AS last_capture_id, d.last_capture_id AS doc_capture_id \
                   FROM captures c LEFT JOIN docs d ON d.session_id = c.session_id AND d.block_id = c.block_id \
                   GROUP BY c.session_id, c.block_id HAVING d.last_capture_id IS NULL OR MAX(c.id) > d.last_capture_id";
        let changed = db::rows(&self.open()?, sql, [], |row| {
            Ok(Changed {
                session_id: row.get("session_id")?,
                block_id: row.get("block_id")?,
                session_label: row.get("session_label")?,
                title: row.get("title")?,
                last_capture_id: row.get("last_capture_id")?,
            })
        })?;
        let mut docs = 0_usize;
        for pane in &changed {
            let Some(doc) = self.build_doc(pane, &mut clock, &mut ask)? else { continue };
            self.open()?.execute(
                "INSERT INTO docs (session_id, block_id, session_label, title, updated_at, content, last_capture_id) VALUES (?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT(session_id, block_id) DO UPDATE SET session_label=excluded.session_label, title=excluded.title, updated_at=excluded.updated_at, content=excluded.content, last_capture_id=excluded.last_capture_id",
                params![pane.session_id, pane.block_id, pane.session_label, pane.title, now, doc, pane.last_capture_id],
            )?;
            docs = docs.saturating_add(1);
        }
        Ok(docs)
    }

    fn build_doc(
        &self,
        pane: &Changed,
        clock: &mut impl FnMut() -> f64,
        ask: &mut impl FnMut(&Ask) -> Option<Value>,
    ) -> Result<Option<String>> {
        let db = self.open()?;
        let of = [pane.session_id.as_str(), pane.block_id.as_str()];
        let sql =
            "SELECT captured_at, state, text FROM captures WHERE session_id=? AND block_id=? ORDER BY captured_at DESC, id DESC LIMIT ?";
        let captures = db::rows(&db, sql, params![of[0], of[1], MAX_CAPTURES_IN_PROMPT], |row| {
            Ok(Captured { captured_at: row.get("captured_at")?, state: row.get("state")?, text: row.get("text")? })
        })?;
        let old: Option<String> =
            db.query_row("SELECT content FROM docs WHERE session_id=? AND block_id=?", of, |row| row.get("content")).optional()?;
        drop(db); // nothing is held while the model thinks
        if captures.is_empty() {
            return Ok(None);
        }
        let Some(answer) = ask(&question(old.as_deref(), &captures)?) else { return Ok(None) };
        let content = content(&answer);
        if content.is_empty() {
            return Ok(None);
        }
        Ok(Some(doc_text(&content, clock().trunc(), &pane.session_label, &pane.title)?))
    }

    pub fn status(&self) -> Result<Status> {
        let db = self.open()?;
        let sql =
            "SELECT session_id, block_id, session_label, title, updated_at, LENGTH(content) AS chars FROM docs ORDER BY updated_at DESC";
        let docs = db::rows(&db, sql, [], |row| {
            Ok(DocSize {
                session_id: row.get("session_id")?,
                block_id: row.get("block_id")?,
                session_label: row.get("session_label")?,
                title: row.get("title")?,
                updated_at: row.get("updated_at")?,
                chars: row.get("chars")?,
            })
        })?;
        let captures = db.query_row("SELECT COUNT(*) AS n FROM captures", [], |row| row.get("n"))?;
        Ok(Status { ok: true, captures, docs, capture_interval_s: CAPTURE_INTERVAL_S, compact_interval_s: COMPACT_INTERVAL_S })
    }

    pub fn doc(&self, session_id: &str, block_id: &str) -> Result<Answer> {
        let doc = |row: &Row<'_>| {
            Ok(Doc {
                session_id: row.get("session_id")?,
                block_id: row.get("block_id")?,
                session_label: row.get("session_label")?,
                title: row.get("title")?,
                updated_at: row.get("updated_at")?,
                content: row.get("content")?,
                last_capture_id: row.get("last_capture_id")?,
            })
        };
        let doc = self.open()?.query_row("SELECT * FROM docs WHERE session_id=? AND block_id=?", [session_id, block_id], doc).optional()?;
        Ok(Answer { ok: doc.is_some(), doc })
    }

    pub fn brief_lines(&self, limit: i64) -> Result<Vec<String>> {
        let sql = "SELECT session_label, title, updated_at, content FROM docs ORDER BY updated_at DESC LIMIT ?";
        Ok(db::rows(&self.open()?, sql, [limit], |row| {
            let (label, title, content): (String, String, String) = (row.get("session_label")?, row.get("title")?, row.get("content")?);
            Ok(brief_line(&label, &title, &content))
        })?)
    }
}
