//! What is made of the turns, from `backend/memory.py`: what a model distils about him, the cards of context, the pieces of work he
//! has handed over, and his archive by day and for the page.

use crate::memory::{Memory, begin, commit};
use crate::{Result, db};
use rusqlite::types::{Type, ValueRef};
use rusqlite::{Connection, OptionalExtension, Params, Row, params, params_from_iter};
use serde::Serialize;
use serde_json::{Map, Number, Value};
use std::collections::HashMap;
use std::path::{Component, Path};
use velody_logic::context_monitor::seconds;
use velody_logic::memory::{self, ARCHIVE_ROWS, Fact, Outcome, PAGE_ROWS, Suggestion, SuggestionStatus, Task, Turn};

/// The model that distils: it gets the system words and his, and answers what it wrote, or in words why it could not.
pub type Ask<'a> = &'a mut dyn FnMut(&[Value]) -> std::result::Result<Value, String>;

/// A suggestion that waits to be offered.
#[derive(Debug, Serialize)]
pub struct Pending {
    pub id: i64,
    pub ts: i64,
    pub text: String,
    pub reason: String,
    pub status: String,
}

/// The column as a JSON number: whole where it is kept whole.
fn number(row: &Row<'_>, column: usize) -> rusqlite::Result<Number> {
    let found = row.get_ref(column)?;
    let number = match found {
        ValueRef::Integer(whole) => Some(Number::from(whole)),
        ValueRef::Real(real) => Number::from_f64(real),
        ValueRef::Null | ValueRef::Text(_) | ValueRef::Blob(_) => None,
    };
    number.ok_or_else(|| rusqlite::Error::InvalidColumnType(column, "a number".to_owned(), found.data_type()))
}

/// The facts, the surest first where `sql` says so.
fn facts(db: &Connection, sql: &str) -> rusqlite::Result<Vec<Fact>> {
    db::rows(db, sql, [], |row| {
        Ok(Fact {
            key: row.get("key")?,
            value: row.get("value")?,
            kind: row.get("kind")?,
            confidence: row.get("confidence")?,
            evidence: row.get("evidence")?,
        })
    })
}

const SUREST: &str = "SELECT key, value, kind, confidence, evidence FROM facts ORDER BY confidence DESC, updated_ts DESC, key ASC";

fn style(db: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    db::rows(db, "SELECT key, value FROM style ORDER BY key ASC", [], |row| Ok((row.get("key")?, row.get("value")?)))
}

/// The turns of a query whose columns are `id, ts, role, text`.
fn turns(db: &Connection, sql: &str, params: impl Params) -> rusqlite::Result<Vec<Turn>> {
    db::rows(db, sql, params, |row| Ok(Turn { id: row.get("id")?, ts: number(row, 1)?, role: row.get("role")?, text: row.get("text")? }))
}

/// Every row of a query as an object, its columns in their order.
fn table(db: &Connection, sql: &str) -> rusqlite::Result<Value> {
    let mut statement = db.prepare(sql)?;
    let names: Vec<String> = statement.column_names().map(str::to_owned).collect();
    let rows = statement.query_map([], |row| {
        let mut object = Map::with_capacity(names.len());
        for (column, name) in names.iter().enumerate() {
            let value = match row.get_ref(column)? {
                ValueRef::Null => Value::Null,
                ValueRef::Text(_) => Value::String(row.get(column)?),
                ValueRef::Integer(_) | ValueRef::Real(_) => Value::Number(number(row, column)?),
                ValueRef::Blob(_) => return Err(rusqlite::Error::InvalidColumnType(column, name.clone(), Type::Blob)),
            };
            object.insert(name.clone(), value);
        }
        Ok(Value::Object(object))
    })?;
    rows.collect()
}

/// `Path(path).name`.
fn name_of(path: &str) -> String {
    match Path::new(path).components().next_back() {
        Some(Component::Normal(name)) => name.to_string_lossy().into_owned(),
        Some(Component::ParentDir) => "..".to_owned(),
        Some(Component::RootDir | Component::CurDir | Component::Prefix(_)) | None => String::new(),
    }
}

impl Memory {
    // ---------------------------------------------------------- distillation

    /// Has the model read what he has said since the last time, at most `max_turns` of it, and keeps what it finds. `ask` is
    /// `None` without a model. The database is not held while the model is asked, and `clock` is read when it has answered.
    pub fn distill(&self, max_turns: i64, clock: impl FnOnce() -> f64, ask: Option<Ask<'_>>) -> Result<Outcome> {
        if let Some(answer) = memory::not_distilled(ask.is_some(), max_turns) {
            return Ok(answer);
        }
        let done = Outcome { ok: true, ..Outcome::default() };
        let Some(ask) = ask else { return Ok(done) };
        let (ids, said, known) = {
            let db = self.open()?;
            // Only his own words tell something about him: Velody's lines repeat web pages, titles and other agents.
            let sql = "SELECT id, role, text FROM turns WHERE processed = 0 AND role = 'user' ORDER BY id DESC LIMIT ?";
            let mut rows: Vec<(i64, (String, String))> =
                db::rows(&db, sql, [max_turns], |row| Ok((row.get("id")?, (row.get("role")?, row.get("text")?))))?;
            rows.reverse();
            if rows.is_empty() {
                return Ok(done);
            }
            let known = facts(&db, "SELECT key, value, kind, confidence, evidence FROM facts ORDER BY key")?;
            let (ids, said): (Vec<i64>, Vec<(String, String)>) = rows.into_iter().unzip();
            (ids, said, known)
        };
        let written = match ask(&memory::distill_messages(&known, &said)) {
            Ok(written) => written,
            Err(why) => return Ok(Outcome { error: Some(why), ..Outcome::default() }), // the store stays whole when the gateway fails
        };
        let found = match written {
            Value::String(written) => memory::parse_json_object(&written),
            Value::Object(object) => Some(object),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => None,
        };
        let Some(found) = found else {
            return Ok(Outcome { error: Some("invalid_json".to_owned()), ..Outcome::default() });
        };
        let mut outcome = Outcome { turns: ids.len(), ..done };
        let found = self.patterns.distilled(&found);
        let now = seconds(clock())?;
        let db = self.open()?;
        for fact in &found.facts {
            let sql = "SELECT confidence, evidence FROM facts WHERE key = ?";
            let kept: Option<(f64, String)> =
                db.query_row(sql, [&fact.key], |row| Ok((row.get("confidence")?, row.get("evidence")?))).optional()?;
            match kept {
                None => {
                    begin(&db)?;
                    db.execute(
                        "INSERT INTO facts (key, value, kind, confidence, evidence, updated_ts) VALUES (?,?,?,?,?,?)",
                        params![fact.key, fact.value, fact.kind, fact.confidence, fact.evidence, now],
                    )?;
                }
                Some((confidence, evidence)) if fact.confidence > confidence => {
                    let evidence = if fact.evidence.is_empty() { &evidence } else { &fact.evidence };
                    begin(&db)?;
                    db.execute(
                        "UPDATE facts SET value = ?, kind = ?, confidence = ?, evidence = ?, updated_ts = ? WHERE key = ?",
                        params![fact.value, fact.kind, fact.confidence, evidence, now, fact.key],
                    )?;
                }
                Some(_) => continue,
            }
            outcome.facts = outcome.facts.saturating_add(1);
        }
        for (key, value) in &found.style {
            begin(&db)?;
            db.execute(
                "INSERT INTO style (key, value, updated_ts) VALUES (?,?,?) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_ts = excluded.updated_ts",
                params![key, value, now],
            )?;
            outcome.style = outcome.style.saturating_add(1);
        }
        for Suggestion { text, reason } in &found.suggestions {
            let sql = "SELECT 1 FROM suggestions WHERE text = ? AND status IN ('new','offered')";
            if db.query_row(sql, [text], |_| Ok(())).optional()?.is_some() {
                continue;
            }
            begin(&db)?;
            db.execute("INSERT INTO suggestions (ts, text, reason, status) VALUES (?,?,?,'new')", params![now, text, reason])?;
            outcome.suggestions = outcome.suggestions.saturating_add(1);
        }
        let places = vec!["?"; ids.len()].join(",");
        begin(&db)?;
        db.execute(&format!("UPDATE turns SET processed = 1 WHERE id IN ({places})"), params_from_iter(&ids))?;
        commit(&db)?;
        Ok(outcome)
    }

    // ------------------------------------------------------ context building

    /// What Velody knows about the boss. `topics` false leaves out the last requests: the gateway carries those itself, labelled
    /// as already handled.
    pub fn card_context(&self, max_chars: i64, topics: bool) -> Result<String> {
        let db = self.open()?;
        let facts = facts(&db, SUREST)?;
        let style = style(&db)?;
        let sql = "SELECT term FROM vocab ORDER BY count DESC, last_ts DESC, term ASC LIMIT 15";
        let vocab: Vec<String> = db::rows(&db, sql, [], |row| row.get("term"))?;
        let said: Vec<String> = if topics {
            db::rows(&db, "SELECT text FROM turns WHERE role = 'user' ORDER BY id DESC LIMIT 3", [], |row| row.get("text"))?
        } else {
            Vec::new()
        };
        Ok(memory::card_context(&facts, &style, &vocab, &said, max_chars))
    }

    pub fn agent_context(&self, max_chars: i64) -> Result<String> {
        let db = self.open()?;
        let facts = facts(&db, SUREST)?;
        let style = style(&db)?;
        let sql = "SELECT wrong, right, count FROM corrections ORDER BY count DESC, wrong ASC";
        let corrections: Vec<(String, String, i64)> =
            db::rows(&db, sql, [], |row| Ok((row.get("wrong")?, row.get("right")?, row.get("count")?)))?;
        let sql = "SELECT text, reason FROM suggestions WHERE status IN ('new','offered') ORDER BY id ASC";
        let suggestions = db::rows(&db, sql, [], |row| Ok(Suggestion { text: row.get("text")?, reason: row.get("reason")? }))?;
        Ok(memory::agent_context(&facts, &style, &corrections, &suggestions, max_chars))
    }

    // ----------------------------------------------------------- suggestions

    pub fn pending_suggestions(&self, limit: i64) -> Result<Vec<Pending>> {
        let sql = "SELECT id, ts, text, reason, status FROM suggestions WHERE status = 'new' ORDER BY id ASC LIMIT ?";
        Ok(db::rows(&self.open()?, sql, [limit], |row| {
            Ok(Pending {
                id: row.get("id")?,
                ts: row.get("ts")?,
                text: row.get("text")?,
                reason: row.get("reason")?,
                status: row.get("status")?,
            })
        })?)
    }

    pub fn mark_suggestion(&self, id: i64, status: SuggestionStatus) -> Result<bool> {
        let sql = "UPDATE suggestions SET status = ? WHERE id = ?";
        Ok(self.open()?.execute(sql, params![status.as_str(), id])? > 0)
    }

    // --------------------------------------------------------------- archive

    /// A piece of work he handed over, as it stands now. Lines of the result that hold a secret are left out, and an order that
    /// holds one is not kept. `files`: where the documents it has placed for him are.
    #[expect(clippy::too_many_arguments, reason = "one column each, and Python's own")]
    pub fn keep_task(&self, job: &str, order: &str, state: &str, at: f64, ended: f64, result: &str, files: &[String]) -> Result<()> {
        let Some(result) = self.patterns.kept_result(order, result) else {
            return Ok(());
        };
        let db = self.open()?;
        begin(&db)?;
        db.execute(
            "INSERT INTO tasks (job, ts, ended, order_text, state, result) VALUES (?,?,?,?,?,?) \
             ON CONFLICT(job) DO UPDATE SET ended = excluded.ended, state = excluded.state, result = excluded.result",
            params![job, at, ended, order, state, result],
        )?;
        let count = i64::try_from(files.len()).unwrap_or(i64::MAX);
        db.execute("DELETE FROM task_files WHERE job = ? AND n >= ?", params![job, count])?;
        let mut place = db.prepare("INSERT OR REPLACE INTO task_files (job, n, path) VALUES (?,?,?)")?;
        for (n, path) in (0_i64..).zip(files) {
            place.execute(params![job, n, path])?;
        }
        commit(&db)?;
        Ok(())
    }

    /// What he and Velody have said to each other and what he handed over from `since` up to `until`, the oldest first. What
    /// others said around him and what he touched on a button ("system") is none of it. `about`: only what holds one of its words.
    pub fn archive(&self, since: f64, until: f64, about: &str) -> Result<Value> {
        let db = self.open()?;
        let sql = "SELECT id, ts, role, text FROM turns WHERE role != 'system' AND ts >= ? AND ts < ? ORDER BY id DESC LIMIT ?";
        let turns = turns(&db, sql, params![since, until, ARCHIVE_ROWS])?;
        let sql =
            "SELECT ts, order_text, state, result FROM tasks WHERE state != 'replaced' AND ts >= ? AND ts < ? ORDER BY ts DESC LIMIT ?";
        let tasks = db::rows(&db, sql, params![since, until, ARCHIVE_ROWS], |row| {
            Ok(Task {
                job: String::new(), // Velody is told no names of jobs
                at: row.get("ts")?,
                order: row.get("order_text")?,
                state: row.get("state")?,
                result: row.get("result")?,
            })
        })?;
        Ok(memory::archive(&self.patterns, &turns, &tasks, about)?)
    }

    // ----------------------------------------------- the archive on the page

    /// His archive for the page, the latest first: the work he has handed over and what was said. With `words`, what holds all of
    /// them, however old.
    pub fn kept(&self, words: &str) -> Result<Value> {
        // -1: all of them
        let looked_at = if velody_logic::py::text::split(words).is_empty() { ARCHIVE_ROWS } else { -1 };
        let db = self.open()?;
        let sql =
            "SELECT job, MAX(ts, ended) AS at, order_text, state, result FROM tasks WHERE state != 'replaced' ORDER BY at DESC LIMIT ?";
        let tasks = db::rows(&db, sql, [looked_at], |row| {
            Ok(Task {
                job: row.get("job")?,
                at: row.get("at")?,
                order: row.get("order_text")?,
                state: row.get("state")?,
                result: row.get("result")?,
            })
        })?;
        let sql = "SELECT id, ts, role, text FROM turns WHERE role != 'system' ORDER BY id DESC LIMIT ?";
        let turns = turns(&db, sql, [looked_at])?;
        let mut names: HashMap<String, Vec<String>> = HashMap::new();
        let placed = db::rows(&db, "SELECT job, path FROM task_files ORDER BY job, n", [], |row| {
            Ok((row.get::<_, String>("job")?, row.get::<_, String>("path")?))
        })?;
        for (job, path) in placed {
            names.entry(job).or_default().push(name_of(&path));
        }
        Ok(memory::kept(&self.patterns, &turns, &tasks, &names, words, PAGE_ROWS))
    }

    /// Where the `n`th document of a piece of work is; "": there is none.
    pub fn kept_file(&self, job: &str, n: i64) -> Result<String> {
        let sql = "SELECT path FROM task_files JOIN tasks USING (job) WHERE job = ? AND n = ? AND tasks.state != 'replaced'";
        let path = self.open()?.query_row(sql, params![job, n], |row| row.get("path")).optional()?;
        Ok(path.unwrap_or_default())
    }

    /// How much work has come to an end since this phone last opened the archive. What he stopped himself is no news to him.
    pub fn fresh(&self, device: &str) -> Result<i64> {
        let sql = "SELECT COUNT(*) FROM tasks WHERE state IN ('done', 'failed') AND ended > COALESCE((SELECT ts FROM looked WHERE device = ?), 0)";
        Ok(self.open()?.query_row(sql, [device], |row| row.get(0))?)
    }

    /// This phone opens the archive now. Returns when it did before; 0: never.
    pub fn look(&self, device: &str, now: f64) -> Result<f64> {
        let db = self.open()?;
        let before = db.query_row("SELECT ts FROM looked WHERE device = ?", [device], |row| row.get("ts")).optional()?;
        db.execute("INSERT INTO looked VALUES (?, ?) ON CONFLICT(device) DO UPDATE SET ts = excluded.ts", params![device, now])?;
        Ok(before.unwrap_or(0.0))
    }

    // ------------------------------------------------------- export / forget

    pub fn export(&self) -> Result<Value> {
        let db = self.open()?;
        let tables = [
            ("turns", "SELECT id, ts, session, role, text, source, processed FROM turns ORDER BY id ASC"),
            ("facts", "SELECT key, value, kind, confidence, evidence, updated_ts FROM facts ORDER BY key ASC"),
            ("vocab", "SELECT term, count, last_ts FROM vocab ORDER BY count DESC, term ASC"),
            ("corrections", "SELECT wrong, right, count, updated_ts FROM corrections ORDER BY wrong ASC"),
            ("style", "SELECT key, value, updated_ts FROM style ORDER BY key ASC"),
            ("suggestions", "SELECT id, ts, text, reason, status FROM suggestions ORDER BY id ASC"),
            ("tasks", "SELECT job, ts, ended, order_text, state, result FROM tasks ORDER BY ts ASC"),
            ("task_files", "SELECT job, n, path FROM task_files ORDER BY job, n"),
        ];
        let mut all = Map::with_capacity(tables.len());
        for (name, sql) in tables {
            all.insert(name.to_owned(), table(&db, sql)?);
        }
        Ok(Value::Object(all))
    }

    pub fn forget(&self, key: &str) -> Result<bool> {
        Ok(self.open()?.execute("DELETE FROM facts WHERE key = ?", [key])? > 0)
    }
}
