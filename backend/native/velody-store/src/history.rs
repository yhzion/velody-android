//! What the stage reads of the gateway's memory to foresee his next words (`foresight.py` `_history`), without touching it.

use crate::{Result, db};
use rusqlite::Row;
use rusqlite::types::ValueRef;
use serde_json::{Number, Value};
use std::path::Path;
use std::time::Duration;

/// What it read: what he said, the last first, and the best known facts that are not of a project.
pub struct History {
    /// (ts, text)
    pub said: Vec<(Value, Value)>,
    pub known: Vec<Value>,
}

/// One column as Python's `sqlite3` gives it; bytes, which its `json` cannot write, are not read.
fn column(row: &Row<'_>, at: usize) -> rusqlite::Result<Value> {
    Ok(match row.get_ref(at)? {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => n.into(),
        ValueRef::Real(n) => Number::from_f64(n).map_or(Value::Null, Value::Number),
        ValueRef::Text(text) => String::from_utf8(text.to_vec())
            .map_err(|why| rusqlite::Error::FromSqlConversionFailure(at, rusqlite::types::Type::Text, Box::new(why)))?
            .into(),
        ValueRef::Blob(_) => return Err(rusqlite::Error::InvalidColumnType(at, "blob".into(), rusqlite::types::Type::Blob)),
    })
}

pub fn read(path: &Path, limit: u32) -> Result<History> {
    let db = db::read_only(path, Duration::from_secs(5))?;
    let said = db
        .prepare("SELECT ts, text FROM turns WHERE role = 'user' ORDER BY id DESC LIMIT ?")?
        .query_map([limit], |row| Ok((column(row, 0)?, column(row, 1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let known = db
        .prepare("SELECT value FROM facts WHERE kind != 'project' ORDER BY confidence DESC LIMIT 20")?
        .query_map([], |row| column(row, 0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(History { said, known })
}
