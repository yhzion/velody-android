//! What the sessions on the workstation do, did and wait for, as the observer keeps it (`lookup.rex_sessions`); read only.

use crate::{Error, Result, db};
use rusqlite::types::{Value as Kept, ValueRef};
use serde_json::{Map, Value};
use std::path::Path;
use std::time::Duration;

/// A tab with its row, and the last lines of its course, the newest first.
pub struct Tab {
    pub row: Map<String, Value>,
    pub past: Vec<Value>,
}

fn value(kept: ValueRef<'_>) -> rusqlite::Result<Value> {
    Ok(match kept {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => Value::from(n),
        ValueRef::Real(n) => Value::from(n),
        ValueRef::Text(bytes) => Value::from(std::str::from_utf8(bytes).map_err(|why| rusqlite::Error::Utf8Error(0, why))?),
        // The observer writes no bytes.
        ValueRef::Blob(_) => return Err(rusqlite::Error::InvalidQuery),
    })
}

/// The tabs that have moved since `since` (seconds of the wall clock), the latest first.
pub fn recent(path: &Path, since: f64) -> Result<Vec<Tab>> {
    let db = db::read_only(path, Duration::from_secs(2))?;
    let found = db::rows(&db, "SELECT * FROM rex_tabs WHERE updated_at > ? ORDER BY updated_at DESC LIMIT 24", [since], |row| {
        let mut columns = Map::new();
        for (at, name) in row.as_ref().column_names().enumerate() {
            columns.insert((*name).to_owned(), value(row.get_ref(at)?)?);
        }
        Ok((columns, row.get::<_, Kept>("tab_id")?))
    })?;
    found
        .into_iter()
        .map(|(row, id)| {
            let past =
                db::rows(&db, "SELECT text FROM rex_timeline WHERE tab_id=? AND kind='flow' ORDER BY id DESC LIMIT 4", [id], |row| {
                    value(row.get_ref(0)?)
                })?;
            Ok::<_, Error>(Tab { row, past })
        })
        .collect()
}
