//! The finder's catalogue of 3D models (`models.db`): searched read only, built anew by `prepare`.

use crate::Result;
use rusqlite::types::{Assign, ValueRef};
use rusqlite::{Connection, OpenFlags, ToSql, params_from_iter};
use serde_json::{Map, Value};
use std::path::Path;

/// `sqlite3.connect(f"file:{path}?mode=ro", uri=True)`.
pub struct Catalogue(Connection);

fn value(of: ValueRef<'_>) -> Value {
    match of {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => Value::from(n),
        ValueRef::Real(x) => Value::from(x),
        ValueRef::Text(text) | ValueRef::Blob(text) => Value::String(String::from_utf8_lossy(text).into_owned()),
    }
}

impl Catalogue {
    pub fn open(path: &Path) -> Result<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        #[expect(clippy::disallowed_methods, reason = "a read-only open: db::connect opens for writing")]
        let db = Connection::open_with_flags(format!("file:{}?mode=ro", path.display()), flags)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Self(db))
    }

    /// The models whose words match, at most `limit`, in the order of `key(far, likes)` (none first, ties as found).
    /// The bundled SQLite has no `ln`, so the order is made here. Each row carries every column and `far`.
    pub fn found(&self, words: &str, limit: usize, key: impl Fn(f64, &Value) -> Option<f64>) -> Result<Vec<Map<String, Value>>> {
        let mut search = self.0.prepare(
            "select model.id, bm25(words, 10, 3, 1) as far, model.likes from words join model on model.id = words.rowid
             where words match ?1",
        )?;
        let mut hits = search
            .query_map([words], |row| {
                let far: f64 = row.get(1)?;
                Ok((key(far, &value(row.get_ref(2)?)), row.get::<_, i64>(0)?, far))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        hits.sort_by(|a, b| match (a.0, b.0) {
            (Some(a), Some(b)) => a.total_cmp(&b),
            (a, b) => a.is_some().cmp(&b.is_some()),
        });
        hits.truncate(limit);
        let mut one = self.0.prepare("select * from model where id = ?1")?;
        let names: Vec<String> = one.column_names().map(str::to_owned).collect();
        hits.into_iter()
            .map(|(_, id, far)| {
                let mut row: Map<String, Value> = one.query_row([id], |row| {
                    names
                        .iter()
                        .enumerate()
                        .map(|(i, name)| Ok((name.clone(), value(row.get_ref(i)?))))
                        .collect::<rusqlite::Result<Map<_, _>>>()
                })?;
                row.insert("far".to_owned(), Value::from(far));
                Ok(row)
            })
            .collect()
    }
}

/// A value of a row, as `sqlite3` binds Python's.
struct Bound<'v>(&'v Value);

impl ToSql for Bound<'_> {
    fn to_sql(&self, to: Assign<'_>) -> rusqlite::Result<()> {
        let value = match self.0 {
            Value::Null => ValueRef::Null,
            Value::Bool(on) => ValueRef::Integer(i64::from(*on)),
            Value::Number(n) => match (n.as_i64(), n.as_f64()) {
                (Some(n), _) => ValueRef::Integer(n),
                (None, Some(x)) => ValueRef::Real(x),
                (None, None) => return Err(rusqlite::Error::ToSqlConversionFailure("too large a number".into())),
            },
            Value::String(text) => ValueRef::Text(text.as_bytes()),
            Value::Array(_) | Value::Object(_) => return Err(rusqlite::Error::ToSqlConversionFailure("no SQL type".into())),
        };
        value.to_sql(to)
    }
}

/// The catalogue being built; nothing is kept before `commit`.
pub struct Builder(Connection);

impl Builder {
    pub fn create(path: &Path) -> Result<Self> {
        let db = crate::db::connect(path)?;
        db.execute_batch(
            "create table model(id integer primary key, source, name, tags, about, url, page, thumb, by, license, bytes int, faces int, likes int);
             create virtual table words using fts5(name, tags, about, content='model', content_rowid='id', tokenize='porter unicode61 remove_diacritics 2');",
        )?;
        Ok(Self(db))
    }

    /// Adds these rows, all or none; returns how many.
    pub fn add(&mut self, rows: &[[Value; 12]]) -> Result<usize> {
        let changes = self.0.transaction()?;
        {
            let mut insert = changes.prepare(
                "insert into model(source,name,tags,about,url,page,thumb,by,license,bytes,faces,likes) values(?,?,?,?,?,?,?,?,?,?,?,?)",
            )?;
            for row in rows {
                insert.execute(params_from_iter(row.iter().map(Bound)))?;
            }
        }
        changes.commit()?;
        Ok(rows.len())
    }

    pub fn finish(self) -> Result<()> {
        self.0.execute_batch("insert into words(words) values('rebuild'); insert into words(words) values('optimize');")?;
        self.0.close().map_err(|(_, why)| why.into())
    }
}
