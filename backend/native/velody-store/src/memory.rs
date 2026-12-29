//! What he says and Velody answers, from `backend/memory.py`: the turns, the words that are often said, and the corrections he has
//! spoken. The same database is his archive and what is distilled about him: that is `memory_views.rs`. The gateway, the stage and
//! the podcast worker open the same file.

use crate::{Error, Result, db};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use velody_logic::context_monitor::seconds;
use velody_logic::memory::{self, Corrections, Patterns, Role};

const SCHEMA: &str = r#"
                CREATE TABLE IF NOT EXISTS turns (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    ts INTEGER NOT NULL,
                    session TEXT NOT NULL DEFAULT '',
                    role TEXT NOT NULL CHECK(role IN ('user','assistant','system')),
                    text TEXT NOT NULL,
                    source TEXT NOT NULL DEFAULT 'voice',
                    processed INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS facts (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    confidence REAL NOT NULL,
                    evidence TEXT NOT NULL DEFAULT '',
                    updated_ts INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS vocab (
                    term TEXT PRIMARY KEY,
                    count INTEGER NOT NULL,
                    last_ts INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS corrections (
                    wrong TEXT PRIMARY KEY,
                    right TEXT NOT NULL,
                    count INTEGER NOT NULL,
                    updated_ts INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS style (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL,
                    updated_ts INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS suggestions (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    ts INTEGER NOT NULL,
                    text TEXT NOT NULL,
                    reason TEXT NOT NULL DEFAULT '',
                    status TEXT NOT NULL CHECK(status IN ('new','offered','accepted','dismissed'))
                );
                CREATE INDEX IF NOT EXISTS idx_turns_processed ON turns(processed, id);
                CREATE INDEX IF NOT EXISTS idx_turns_ts ON turns(ts);
                CREATE TABLE IF NOT EXISTS tasks (
                    job TEXT PRIMARY KEY,
                    ts REAL NOT NULL,
                    ended REAL NOT NULL,
                    order_text TEXT NOT NULL,
                    state TEXT NOT NULL,
                    result TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS task_files (job TEXT NOT NULL, n INTEGER NOT NULL, path TEXT NOT NULL, PRIMARY KEY (job, n));
                CREATE TABLE IF NOT EXISTS looked (device TEXT PRIMARY KEY, ts REAL NOT NULL);
                "#;

pub struct Memory {
    path: PathBuf,
    pub(crate) patterns: Patterns,
    corrections: Corrections,
    /// Until when nothing Velody says is kept.
    hushed: Mutex<f64>,
}

/// A transaction begins before the first statement that writes, as with Python's `sqlite3`: what is read before it stands outside.
/// A connection that is dropped before the `COMMIT` takes it all back.
pub(crate) fn begin(db: &Connection) -> rusqlite::Result<()> {
    if db.is_autocommit() { db.execute_batch("BEGIN") } else { Ok(()) }
}

pub(crate) fn commit(db: &Connection) -> rusqlite::Result<()> {
    if db.is_autocommit() { Ok(()) } else { db.execute_batch("COMMIT") }
}

/// `collections.Counter`: how often each term stands there, in the order in which they first do.
fn counted(terms: Vec<&str>) -> Vec<(&str, i64)> {
    let mut places = HashMap::new();
    let mut counts: Vec<(&str, i64)> = Vec::new();
    for term in terms {
        let place = *places.entry(term).or_insert(counts.len());
        match counts.get_mut(place) {
            Some((_, count)) => *count = count.saturating_add(1),
            None => counts.push((term, 1)),
        }
    }
    counts
}

impl Memory {
    pub fn new(path: impl Into<PathBuf>) -> Result<Self> {
        let patterns = Patterns::load().map_err(Error::Rules)?;
        let corrections = Corrections::load().map_err(Error::Rules)?;
        let memory = Self { path: path.into(), patterns, corrections, hushed: Mutex::new(0.0) };
        db::make_parent(&memory.path)?;
        // what is said to her is nobody else's
        let folder = memory.path.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        fs::set_permissions(folder, Permissions::from_mode(0o700))?;
        memory.open()?.execute_batch(SCHEMA)?;
        fs::set_permissions(&memory.path, Permissions::from_mode(0o600))?;
        Ok(memory)
    }

    /// The file: `recall` reads it by itself.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn open(&self) -> rusqlite::Result<Connection> {
        db::connect(&self.path)
    }

    fn hushed(&self) -> MutexGuard<'_, f64> {
        self.hushed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // ------------------------------------------------------------ recording

    /// Velody tells him what stands in his mail, his calendar or his files: of what she says from now on nothing is kept for a while.
    pub fn hush(&self, seconds: f64, now: f64) {
        let mut hushed = self.hushed();
        *hushed = memory::hush(*hushed, now, seconds);
    }

    /// The id of the turn; 0: nothing is kept.
    pub fn record(&self, role: Role, said: &str, session: &str, source: &str, now: f64) -> Result<i64> {
        let Some(said) = memory::recorded(role, said, *self.hushed(), now) else {
            return Ok(0);
        };
        let at = seconds(now)?;
        let source = if source.is_empty() { "voice" } else { source };
        let db = self.open()?;
        begin(&db)?;
        db.execute(
            "INSERT INTO turns (ts, session, role, text, source, processed) VALUES (?,?,?,?,?,0)",
            params![at, session, role.as_str(), said, source],
        )?;
        let turn = db.last_insert_rowid();
        if role == Role::User {
            let mut add = db.prepare(
                "INSERT INTO vocab (term, count, last_ts) VALUES (?,?,?) \
                 ON CONFLICT(term) DO UPDATE SET count = count + excluded.count, \
                 last_ts = excluded.last_ts",
            )?;
            for (term, count) in counted(memory::extract_terms(said)) {
                add.execute(params![term, count, at])?;
            }
        }
        commit(&db)?;
        Ok(turn)
    }

    // ---------------------------------------------------------- corrections

    pub fn learn_correction(&self, wrong: &str, right: &str, now: f64) -> Result<()> {
        let Some((wrong, right)) = memory::to_learn(wrong, right) else {
            return Ok(());
        };
        let at = seconds(now)?;
        let db = self.open()?;
        let both = "SELECT 1 FROM corrections WHERE wrong = right AND wrong IN (?,?)";
        if db.query_row(both, [wrong, right], |_| Ok(())).optional()?.is_some() {
            return Ok(()); // he has said that both are words of his (`apply_corrections`)
        }
        db.execute(
            "INSERT INTO corrections (wrong, right, count, updated_ts) VALUES (?,?,1,?) \
             ON CONFLICT(wrong) DO UPDATE SET right = excluded.right, \
             count = count + 1, updated_ts = excluded.updated_ts",
            params![wrong, right, at],
        )?;
        Ok(())
    }

    pub fn apply_corrections(&self, said: &str) -> Result<String> {
        if said.is_empty() {
            return Ok(String::new());
        }
        let db = self.open()?;
        if let Some((wrong, right)) = self.corrections.detect(said)? {
            // "송영주 말고 홍영주", after 홍영주 was learned to be 송영주: both exist, and neither stands for the other from now on.
            begin(&db)?;
            db.execute("UPDATE corrections SET right = wrong WHERE wrong = ? AND right = ?", [right, wrong])?;
        }
        let pairs = db::rows(&db, "SELECT wrong, right FROM corrections", [], |row| Ok((row.get("wrong")?, row.get("right")?)))?;
        commit(&db)?;
        Ok(memory::correct(said, &pairs)?)
    }

    /// The wrong and the right word of a correction he has spoken.
    pub fn detect_correction(&self, said: &str) -> Result<Option<(String, String)>> {
        Ok(self.corrections.detect(said)?)
    }

    pub fn recent_transcript(&self, max_chars: i64) -> Result<String> {
        if max_chars <= 0 {
            return Ok(String::new());
        }
        let sql = "SELECT role, text FROM turns ORDER BY id DESC LIMIT 500";
        let rows: Vec<(String, String)> = db::rows(&self.open()?, sql, [], |row| Ok((row.get("role")?, row.get("text")?)))?;
        Ok(memory::recent_transcript(rows.iter().map(|(role, said)| (role.as_str(), said.as_str())), max_chars))
    }
}
