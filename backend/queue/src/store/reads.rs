//! The reads of 9.2: what the door shows of a job, the list, the counters and what the
//! start finds. Each reads through the types of `apply` first, so nothing that does not
//! read is handed on. No transaction of their own.

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::admission::Admitted;
use super::rules::{Attempt, Effect, Job, Slot};
use super::{Error, State, rows};

/// Columns no rule reads back, read to see that they read.
#[derive(Deserialize)]
#[allow(dead_code)]
struct Unread {
    state: Option<State>,
    applied: Option<Vec<i64>>,
    answer: Option<Admitted>,
}

/// Section 4.6: the tables of section 10 and every value of our own, before any write.
pub fn check(conn: &Connection, version: i64) -> Result<(), Error> {
    let tables = "meta jobs order_keys attempts effects slots news stray_limits";
    // A version 1 file has `meta` alone; before it there is nothing of ours.
    let known = [0, 1, 8][version.clamp(0, 2) as usize];
    let sql = "SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1";
    let mut found = conn.prepare(sql)?;
    for table in tables.split(' ').take(known) {
        if !found.exists([table])? {
            return Err(Error::Corrupt(format!("no table {table}")));
        }
    }
    if version < 2 {
        return Ok(());
    }
    counters(conn)?;
    rows::all::<Job>(conn, "SELECT * FROM jobs", [])?;
    rows::all::<Attempt>(conn, "SELECT * FROM attempts", [])?;
    rows::all::<Effect>(conn, "SELECT * FROM effects", [])?;
    rows::all::<Slot>(conn, "SELECT * FROM slots", [])?;
    rows::all::<Unread>(conn, "SELECT state, applied FROM news", [])?;
    rows::all::<Unread>(conn, "SELECT answer FROM order_keys", [])?;
    Ok(())
}

/// What the file holds now (9.2 operation 11). `latest_seq` is the high-water of
/// `sqlite_sequence`, not the greatest `seq` left after pruning.
#[derive(Debug, PartialEq, Serialize)]
pub struct Counters {
    pub latest_seq: i64,
    pub order_no: i64,
    pub gap_seq: i64,
    pub unfinished: i64,
}

pub fn counters(conn: &Connection) -> Result<Counters, Error> {
    let sql = "SELECT seq FROM sqlite_sequence WHERE name = 'news'";
    // No row: no news was ever written.
    let latest_seq: Option<i64> = conn.query_row(sql, [], |r| r.get(0)).optional()?;
    if latest_seq == Some(i64::MAX) {
        return Err(Error::Corrupt("news.seq is at its end".into()));
    }
    Ok(Counters {
        latest_seq: latest_seq.unwrap_or(0),
        order_no: rows::meta_int(conn, "order_no")?,
        gap_seq: rows::meta_int(conn, "gap_seq")?,
        unfinished: rows::unfinished(conn)?,
    })
}

/// Section 9.2, operation 3: the job, its attempts and its effects by number; strict
/// payload text is a file (Q4, Q5).
pub fn get(conn: &Connection, id: &str) -> Result<Value, Error> {
    rows::facts(conn, rows::job(conn, id)?.ok_or(Error::NotFound)?)?;
    let sql = "SELECT id, seq, order_no, kind, state, title, device, strict, revision, gpu,
        request, result, result_state, last_code, never_ran, admitted_at, ended_at, told_at,
        retry_of, replaced_by FROM jobs WHERE id = ?1";
    let mut job: Value = rows::one(conn, sql, [id])?.ok_or(Error::NotFound)?;
    job["strict"] = json!(job["strict"] != 0);
    job["attempts"] = rows::all::<Value>(
        conn,
        "SELECT n, kind, effect_n, outcome, exit_result, exit_code, exit_status, result,
         receipt FROM attempts WHERE job = ?1 ORDER BY n",
        [id],
    )?
    .into();
    job["effects"] = rows::all::<Value>(
        conn,
        "SELECT n, state, receiver, keyed, payload_hash, resolved FROM effects
         WHERE job = ?1 ORDER BY n",
        [id],
    )?
    .into();
    Ok(json!({"ok": true, "job": job}))
}

pub fn list(conn: &Connection) -> Result<Value, Error> {
    rows::all::<Job>(conn, "SELECT * FROM jobs", [])?;
    let sql = "SELECT id, seq, order_no, kind, state, title, device, strict FROM jobs ORDER BY seq";
    Ok(json!({"ok": true, "jobs": rows::all::<Value>(conn, sql, [])?}))
}

/// What the start finds, as far as the database alone can say it (4.5 step 4): the
/// unfinished count, the jobs whose current attempt has no outcome, the slots.
pub fn startup(conn: &Connection) -> Result<Value, Error> {
    rows::all::<Job>(conn, "SELECT * FROM jobs", [])?;
    let to_settle = rows::all::<Value>(
        conn,
        "SELECT j.id AS id, j.current_attempt AS attempt, j.state AS state FROM jobs j
         JOIN attempts a ON a.job = j.id AND a.n = j.current_attempt
         WHERE j.state IN ('starting', 'running', 'cancelling') AND a.outcome IS NULL
         ORDER BY j.seq",
        [],
    )?;
    let sql = "SELECT resource, job, attempt_n FROM slots ORDER BY resource";
    let slots = rows::all::<Value>(conn, sql, [])?;
    let unfinished = rows::unfinished(conn)?;
    Ok(json!({"unfinished": unfinished, "to_settle": to_settle, "slots": slots}))
}
