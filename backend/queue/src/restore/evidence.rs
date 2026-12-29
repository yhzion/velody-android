//! Only the counters cross from an aside into a restore. SQLite never opens the
//! originals: even a read-only connection can rebuild their shared-memory index.

use super::{Fail, R, metadata, regular};
use crate::http::MAX_COUNTER;
use crate::{db, helpers};
use rusqlite::{Connection, ErrorCode, OpenFlags, PrepFlags, Row};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

#[derive(Default)]
pub(super) struct Floors {
    pub(super) order_no: i64,
    pub(super) gap_seq: i64,
    pub(super) news_seq: i64,
    pub(super) attempts: HashMap<String, i64>,
    /// One line for every value that was not taken, in the words of the operator.
    pub(super) unread: Vec<String>,
}

/// A floor the service could pass on, leaving room for the next increment.
/// Anything else is named and left out.
fn keep(n: i64, end: i64) -> Result<i64, String> {
    match n {
        n if n >= end => Err("is at its end".into()),
        n if n < 0 => Err("is below zero".into()),
        n => Ok(n),
    }
}

/// The higher of `high` and `n`; a value outside what the service accepts is
/// named and left out.
fn top(unread: &mut Vec<String>, from: &str, what: &str, high: i64, n: i64) -> i64 {
    match keep(n, MAX_COUNTER) {
        Ok(n) => high.max(n),
        Err(why) => {
            unread.push(format!("not taken from {from}: {what}: {n} {why}"));
            high
        }
    }
}

/// A fault of the file's content or shape: a damaged page, a file that is not
/// SQLite, a table or a value that is not ours. It costs the one value read.
/// Anything else, an I/O error of the scratch copy or a full disk, is the
/// machine's and stops the restore.
fn content(e: &rusqlite::Error) -> bool {
    match e.sqlite_error_code() {
        None => true,
        Some(code) => matches!(
            code,
            ErrorCode::Unknown | ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase
        ),
    }
}

/// One statement of the evidence. `None` when the file made it impossible; the
/// line is in `unread` then.
fn apart<T>(
    unread: &mut Vec<String>,
    from: &str,
    what: &str,
    read: rusqlite::Result<T>,
) -> R<Option<T>> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(e) if content(&e) => {
            unread.push(format!("not taken from {from}: {what}: {e}"));
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// Every row of `sql`, each converted by `take` on its own. A row the file
/// makes unreadable is named and passed over; from an unreadable page on, the
/// rest is named once. An I/O error stops the restore.
fn values<T>(
    conn: &Connection,
    unread: &mut Vec<String>,
    from: &str,
    what: &str,
    sql: &str,
    params: impl rusqlite::Params,
    take: impl Fn(&Row<'_>) -> rusqlite::Result<T>,
) -> rusqlite::Result<Vec<T>> {
    // A virtual table is never ours; it is refused before any of its code runs.
    let mut stmt = conn.prepare_with_flags(sql, PrepFlags::SQLITE_PREPARE_NO_VTAB)?;
    let mut rows = stmt.query(params)?;
    let mut out = Vec::new();
    let mut seen = 0usize;
    loop {
        let next = match rows.next() {
            Ok(next) => next,
            Err(e) if content(&e) => {
                unread.push(format!(
                    "not taken from {from}: {what}: from row {seen} on: {e}"
                ));
                return Ok(out);
            }
            Err(e) => return Err(e),
        };
        let Some(row) = next else {
            return Ok(out);
        };
        match take(row) {
            Ok(value) => out.push(value),
            Err(e) if content(&e) => {
                // The first column names the row when it reads: a job, a key.
                let who = row
                    .get::<_, String>(0)
                    .map(|first| format!(" ({first})"))
                    .unwrap_or_default();
                unread.push(format!(
                    "not taken from {from}: {what}: row {seen}{who}: {e}"
                ));
            }
            Err(e) => return Err(e),
        }
        seen = seen.saturating_add(1);
    }
}

/// The rows of one column; `None` when the statement was made impossible.
fn column<T: rusqlite::types::FromSql>(
    conn: &Connection,
    unread: &mut Vec<String>,
    from: &str,
    what: &str,
    sql: &str,
) -> R<Option<Vec<T>>> {
    let read = values::<T>(conn, unread, from, what, sql, [], |row| row.get(0));
    apart(unread, from, what, read)
}

impl Floors {
    fn attempt(&mut self, id: String, n: i64) {
        let high = self.attempts.entry(id).or_default();
        *high = (*high).max(n);
    }

    fn include(&mut self, other: Self) {
        self.order_no = self.order_no.max(other.order_no);
        self.gap_seq = self.gap_seq.max(other.gap_seq);
        self.news_seq = self.news_seq.max(other.news_seq);
        for (id, n) in other.attempts {
            self.attempt(id, n);
        }
        self.unread.extend(other.unread);
    }

    fn folders(&mut self, work: &Path, aside: &str) -> R<()> {
        let Some(info) = metadata(work)? else {
            return Ok(());
        };
        if !info.is_dir() {
            return Err(Fail::one(format!("not a work folder: {}", work.display())));
        }
        for job in fs::read_dir(work)? {
            let job = job?;
            if !job.file_type()?.is_dir() {
                continue;
            }
            let Ok(id) = job.file_name().into_string() else {
                continue;
            };
            let mut high = 0;
            for entry in fs::read_dir(job.path())? {
                let entry = entry?;
                let name = entry.file_name();
                let Some(digits) = name.to_str().and_then(|s| s.strip_prefix('a')) else {
                    continue;
                };
                if digits.is_empty()
                    || !digits.bytes().all(|b| b.is_ascii_digit())
                    || !entry.file_type()?.is_dir()
                {
                    continue;
                }
                let taken = digits
                    .parse::<i64>()
                    .map_err(|e| format!("is no number that fits: {e}"))
                    .and_then(|n| keep(n, i64::MAX));
                match taken {
                    Ok(n) => high = high.max(n),
                    Err(why) => self.unread.push(format!(
                        "not taken from {aside}/work/{id}: attempt folder a{digits} {why}"
                    )),
                }
            }
            if high > 0 {
                self.attempt(id, high);
            }
        }
        Ok(())
    }
}

/// Earlier schemas need not have all the tables. Each table and each row is
/// read on its own: what the file makes unreadable is named in `unread` and
/// costs that value alone.
fn read_copy(path: &Path, aside: &str) -> R<Floors> {
    let conn = db::connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.execute_batch("PRAGMA secure_delete = ON;")?;
    conn.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )?;
    let mut found = Floors::default();
    let mut unread = Vec::new();
    let from = format!("{aside}/queue.db");
    // Listing the tables is the first statement that needs the schema parsed.
    let listed = values::<String>(
        &conn,
        &mut unread,
        &from,
        "tables",
        "SELECT name FROM sqlite_schema WHERE type = 'table'",
        [],
        |row| row.get(0),
    );
    let Some(tables) = apart(&mut unread, &from, "its tables cannot be listed", listed)? else {
        found.unread = unread;
        return Ok(found);
    };
    let has = |table: &str| tables.iter().any(|name| name == table);
    if has("meta") {
        for (key, slot) in [
            ("order_no", &mut found.order_no),
            ("gap_seq", &mut found.gap_seq),
        ] {
            let what = format!("meta.{key}");
            let read = values::<String>(
                &conn,
                &mut unread,
                &from,
                &what,
                "SELECT value FROM meta WHERE key = ?1",
                [key],
                |row| row.get(0),
            );
            if let Some(texts) = apart(&mut unread, &from, &what, read)? {
                for text in texts {
                    let taken = text
                        .parse::<i64>()
                        .map_err(|e| format!("is no number: {e}"))
                        .and_then(|n| keep(n, MAX_COUNTER));
                    match taken {
                        Ok(n) => *slot = (*slot).max(n),
                        Err(why) => {
                            unread.push(format!("not taken from {from}: {what}: {text:?} {why}"));
                        }
                    }
                }
            }
        }
    }
    if has("sqlite_sequence") {
        let what = "sqlite_sequence.news";
        let read = column::<i64>(
            &conn,
            &mut unread,
            &from,
            what,
            "SELECT seq FROM sqlite_sequence WHERE name = 'news'",
        );
        if let Some(rows) = read? {
            found.news_seq = rows.into_iter().fold(found.news_seq, |high, n| {
                top(&mut unread, &from, what, high, n)
            });
        }
    }
    if has("news") {
        let what = "news.seq";
        let read = column::<i64>(&conn, &mut unread, &from, what, "SELECT seq FROM news");
        if let Some(rows) = read? {
            found.news_seq = rows.into_iter().fold(found.news_seq, |high, n| {
                top(&mut unread, &from, what, high, n)
            });
        }
    }
    if has("jobs") {
        let what = "jobs.order_no";
        let read = column::<i64>(&conn, &mut unread, &from, what, "SELECT order_no FROM jobs");
        if let Some(rows) = read? {
            found.order_no = rows.into_iter().fold(found.order_no, |high, n| {
                top(&mut unread, &from, what, high, n)
            });
        }
        let what = "jobs.current_attempt";
        let read = values::<(String, i64)>(
            &conn,
            &mut unread,
            &from,
            what,
            "SELECT id, current_attempt FROM jobs",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        );
        if let Some(rows) = apart(&mut unread, &from, what, read)? {
            for (id, n) in rows {
                match keep(n, i64::MAX) {
                    Ok(n) => found.attempt(id, n),
                    Err(why) => {
                        unread.push(format!(
                            "not taken from {from}: {what} of {id:?}: {n} {why}"
                        ));
                    }
                }
            }
        }
    }
    if has("attempts") {
        let what = "attempts.n";
        let read = values::<(String, i64)>(
            &conn,
            &mut unread,
            &from,
            what,
            "SELECT job, n FROM attempts",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        );
        if let Some(rows) = apart(&mut unread, &from, what, read)? {
            for (id, n) in rows {
                match keep(n, i64::MAX) {
                    Ok(n) => found.attempt(id, n),
                    Err(why) => {
                        unread.push(format!(
                            "not taken from {from}: {what} of {id:?}: {n} {why}"
                        ));
                    }
                }
            }
        }
    }
    found.unread = unread;
    Ok(found)
}

/// These names live only in this restore's private scratch directory. They
/// can survive a kill during a copy or during SQLite recovery of that copy.
pub(super) fn clean(scratch: &Path) -> R<()> {
    for name in ["read.db", "read.db-wal", "read.db-shm", "read.db-journal"] {
        match fs::remove_file(scratch.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// A whole file of an aside. The inner error is a disk that cannot read it any
/// more, the usual reason of a restore: it costs the counters of this aside,
/// and its folders still count. A fault of writing stops the restore.
fn copy(mut source: File, to: &Path) -> R<io::Result<()>> {
    let mut dest = helpers::create_private(to)?;
    let length = source.metadata()?.len();
    let mut copied = 0u64;
    let mut buf = [0u8; 65_536];
    loop {
        let n = match source.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Ok(Err(e)),
        };
        let chunk = buf.get(..n).ok_or_else(|| Fail::one("short read"))?;
        dest.write_all(chunk)?;
        copied = copied.saturating_add(u64::try_from(n).map_err(|e| Fail::one(e.to_string()))?);
    }
    if copied != length {
        return Err(Fail::one(format!("short copy for {}", to.display())));
    }
    dest.sync_all()?;
    Ok(Ok(()))
}

fn database(aside: &Path, name: &str, scratch: &Path) -> R<Option<Floors>> {
    let db = aside.join("queue.db");
    if metadata(&db)?.is_none() {
        return Ok(None);
    }
    // The queue lock and stopped units keep these bytes stable. The SHM is
    // derived, never input. Never retry without the WAL on a read failure.
    for suffix in ["", "-wal", "-journal"] {
        let path = aside.join(format!("queue.db{suffix}"));
        if !suffix.is_empty() && metadata(&path)?.is_none() {
            continue;
        }
        if let Err(e) = copy(regular(&path)?, &scratch.join(format!("read.db{suffix}")))? {
            let line = format!("not taken from {name}/queue.db{suffix}: {e}");
            return Ok(Some(Floors {
                unread: vec![line],
                ..Floors::default()
            }));
        }
    }
    Ok(Some(read_copy(&scratch.join("read.db"), name)?))
}

pub(super) fn collect(home: &Path, scratch: &Path) -> R<Floors> {
    let mut floors = Floors::default();
    for entry in fs::read_dir(home)? {
        let entry = entry?;
        if !entry.file_name().as_bytes().starts_with(b"aside-") || !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        floors.folders(&entry.path().join("work"), &name)?;
        let found = database(&entry.path(), &name, scratch);
        clean(scratch)?;
        if let Some(found) = found? {
            floors.include(found);
        }
    }
    Ok(floors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_the_disk_cannot_read_is_told_from_one_that_cannot_be_written() {
        let home = helpers::test_folder("evidence-unreadable");
        // Nothing is mapped at the first address of a process: reading there is an I/O error.
        let unreadable = || File::open("/proc/self/mem").unwrap();
        assert!(copy(unreadable(), &home.join("read.db")).unwrap().is_err());
        assert!(copy(unreadable(), &home.join("absent/read.db")).is_err());
    }

    #[test]
    fn only_counters_below_the_wire_end_are_kept_as_floors() {
        let home = helpers::test_folder("evidence-wire-end");
        let path = home.join("queue.db");
        let conn = db::connect_default(&path).unwrap();
        let below = MAX_COUNTER.checked_sub(1).unwrap();
        let above = MAX_COUNTER.checked_add(1).unwrap();
        conn.execute_batch(&format!(
            "CREATE TABLE meta (key TEXT, value TEXT);
             INSERT INTO meta VALUES ('order_no', '7'), ('order_no', '{MAX_COUNTER}'),
                 ('gap_seq', '{below}'), ('gap_seq', '{above}');
             CREATE TABLE jobs (id TEXT, order_no INTEGER, current_attempt INTEGER);
             INSERT INTO jobs VALUES ('q', {above}, 1);
             CREATE TABLE news (seq INTEGER PRIMARY KEY AUTOINCREMENT);
             INSERT INTO news VALUES (8), ({MAX_COUNTER});
             UPDATE sqlite_sequence SET seq = {above} WHERE name = 'news';"
        ))
        .unwrap();
        drop(conn);
        let found = read_copy(&path, "aside-fixture").unwrap();
        assert_eq!(
            (found.order_no, found.gap_seq, found.news_seq),
            (7, below, 8)
        );
        assert_eq!(found.unread.len(), 5);
        for name in [
            "meta.order_no",
            "meta.gap_seq",
            "jobs.order_no",
            "news.seq",
            "sqlite_sequence.news",
        ] {
            assert!(
                found.unread.iter().any(|line| line.contains(name)),
                "{name}: {:?}",
                found.unread
            );
        }
    }

    #[test]
    fn a_bad_attempt_number_does_not_hide_the_readable_rows_of_that_job() {
        let home = helpers::test_folder("evidence-attempts");
        let path = home.join("queue.db");
        let conn = db::connect_default(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE jobs (id TEXT, order_no INTEGER, current_attempt INTEGER);
             INSERT INTO jobs VALUES ('bad-text', 1, 'abc'), ('at-end', 2, 'abc');
             CREATE TABLE attempts (job TEXT, n INTEGER);
             INSERT INTO attempts VALUES ('bad-text', 8), ('bad-text', 'abc'), ('bad-text', 5),
                 ('at-end', 9), ('at-end', 9223372036854775807);",
        )
        .unwrap();
        drop(conn);
        let found = read_copy(&path, "aside-fixture").unwrap();
        assert_eq!(
            found.attempts,
            HashMap::from([("bad-text".into(), 8), ("at-end".into(), 9)])
        );
        for job in ["bad-text", "at-end"] {
            assert!(
                found
                    .unread
                    .iter()
                    .any(|line| line.contains("attempts.n") && line.contains(job)),
                "{job}: {:?}",
                found.unread
            );
        }
    }
}
