//! The reads of 9.2: what the door shows of a job, the list, the counters and what the
//! start finds. Each reads through the types of `apply` first, so nothing that does not
//! read is handed on. No transaction of their own.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::admission::Admitted;
use super::rules::{Attempt, Effect, Job, Slot, flag};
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

// What the scheduler reads (4.5, 6.2). Nothing here writes.

/// An attempt without an outcome of a `starting`, `running` or `cancelling` job, with what
/// settling and stopping read of the two.
#[derive(Debug, Deserialize)]
pub struct Unsettled {
    pub job: String,
    pub n: i64,
    pub state: State,
    #[serde(deserialize_with = "flag")]
    pub strict: bool,
    pub unit: String,
    pub boot_id: String,
    pub claim: Option<String>,
    pub launched_at: Option<String>,
    pub effect_n: Option<i64>,
    pub keyed: Option<i64>,
    pub cancel_at: Option<String>,
    pub stop_sent_at: Option<String>,
    pub stop_escalated_at: Option<String>,
}

pub fn unsettled(conn: &Connection) -> Result<Vec<Unsettled>, Error> {
    let sql = "SELECT j.id AS job, a.n, j.state, j.strict, a.unit, a.boot_id, a.claim,
        a.launched_at, a.effect_n, e.keyed, j.cancel_at, j.stop_sent_at, j.stop_escalated_at
        FROM jobs j
        JOIN attempts a ON a.job = j.id AND a.n = j.current_attempt
        LEFT JOIN effects e ON e.job = a.job AND e.n = a.effect_n
        WHERE j.state IN ('starting', 'running', 'cancelling') AND a.outcome IS NULL
        ORDER BY j.seq";
    rows::all(conn, sql, [])
}

/// What `order.json` and the unit of one attempt are made of (4.1 step 2).
#[derive(Debug, Deserialize)]
pub struct Dispatch {
    pub kind: String,
    #[serde(deserialize_with = "flag")]
    pub strict: bool,
    pub request: Value,
    pub title: String,
    pub revision: i64,
    pub gpu: Option<i64>,
    pub unit: String,
    pub effect_n: Option<i64>,
    pub receiver_key: Option<String>,
    pub payload_hash: Option<String>,
}

pub fn dispatch(conn: &Connection, job: &str, n: i64) -> Result<Dispatch, Error> {
    let sql = "SELECT j.kind, j.strict, j.request, j.title, j.revision, j.gpu, a.unit,
        a.effect_n, e.receiver_key, e.payload_hash FROM attempts a
        JOIN jobs j ON j.id = a.job
        LEFT JOIN effects e ON e.job = a.job AND e.n = a.effect_n
        WHERE a.job = ?1 AND a.n = ?2";
    rows::one(conn, sql, params![job, n])?.ok_or(Error::NotFound)
}

/// The job still waits for the launch of this number: no cancellation was committed (4.1).
pub fn starting(conn: &Connection, job: &str, n: i64) -> Result<bool, Error> {
    let sql = "SELECT 1 FROM jobs WHERE id = ?1 AND state = 'starting' AND current_attempt = ?2";
    Ok(conn.prepare(sql)?.exists(params![job, n])?)
}

pub fn version(conn: &Connection, job: &str) -> Result<i64, Error> {
    let sql = "SELECT version FROM jobs WHERE id = ?1";
    let version = conn.query_row(sql, [job], |r| r.get(0)).optional()?;
    version.ok_or(Error::NotFound)
}

#[derive(Debug, Deserialize)]
pub struct Queued {
    pub id: String,
    pub gpu: Option<i64>,
    pub age_deadline: Option<String>,
    /// An approved or dispatched effect waits: the attempt is that effect's, on a CPU slot.
    #[serde(deserialize_with = "flag")]
    pub effect: bool,
}

/// The `queued` jobs in `seq` order.
pub fn queued(conn: &Connection) -> Result<Vec<Queued>, Error> {
    let sql = "SELECT id, gpu, age_deadline, EXISTS (SELECT 1 FROM effects e
        WHERE e.job = jobs.id AND e.state IN ('approved', 'dispatched')) AS effect
        FROM jobs WHERE state = 'queued' ORDER BY seq";
    rows::all(conn, sql, [])
}

/// The resources a slot holds.
pub fn taken(conn: &Connection) -> Result<Vec<String>, Error> {
    let mut statement = conn.prepare("SELECT resource FROM slots")?;
    let taken = statement.query_map([], |r| r.get(0))?;
    Ok(taken.collect::<rusqlite::Result<_>>()?)
}

/// A job that a stored time can move (6.1), at the version that was read: a merge or an
/// approval that comes in between is not undone.
#[derive(Debug, Deserialize)]
pub struct Timed {
    pub id: String,
    pub version: i64,
    pub state: State,
    pub age_deadline: Option<String>,
    pub approval_deadline: Option<String>,
    pub uncertain_deadline: Option<String>,
    pub retry_at: Option<String>,
}

pub fn timed(conn: &Connection) -> Result<Vec<Timed>, Error> {
    let sql = "SELECT id, version, state, age_deadline, approval_deadline, uncertain_deadline,
        retry_at FROM jobs
        WHERE state IN ('queued', 'retry_wait', 'awaiting_user', 'uncertain') ORDER BY seq";
    rows::all(conn, sql, [])
}

/// The GPU of the job and whether the attempt is an effect's: what its unit holds (4.4).
/// `None`: there is no such attempt, so it is not known.
pub fn holder(conn: &Connection, job: &str, n: i64) -> Result<Option<(Option<i64>, bool)>, Error> {
    let sql = "SELECT j.gpu, a.effect_n IS NOT NULL FROM attempts a
        JOIN jobs j ON j.id = a.job WHERE a.job = ?1 AND a.n = ?2";
    let holder = conn.query_row(sql, params![job, n], |r| Ok((r.get(0)?, r.get(1)?)));
    Ok(holder.optional()?)
}

/// A retry or an escalation is pending: the loop looks every second.
pub fn awaits_time(conn: &Connection) -> Result<bool, Error> {
    let sql = "SELECT 1 FROM jobs WHERE state IN ('retry_wait', 'cancelling')";
    Ok(conn.prepare(sql)?.exists([])?)
}

/// The attempt may still be running: its strict `tmp/` stays (8.1).
pub fn open(conn: &Connection, job: &str, n: i64) -> Result<bool, Error> {
    let sql = "SELECT 1 FROM attempts WHERE job = ?1 AND n = ?2 AND outcome IS NULL";
    Ok(conn.prepare(sql)?.exists(params![job, n])?)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::config::UnitPrefix;
    use crate::store::{Event, Submission, admit, apply};

    #[test]
    fn the_reads_say_what_one_started_job_holds() {
        let folder = crate::helpers::test_folder("reads");
        let db = crate::db::open_database(&folder.join("queue.db"), &folder);
        let Ok(crate::db::Database::Ready(mut conn)) = db else {
            panic!("no database");
        };
        assert_eq!(taken(&conn).unwrap(), Vec::<String>::new());
        assert!(!awaits_time(&conn).unwrap());
        let order = json!({"kind": "podcast", "match_key": "made-up", "gpu": 1});
        let job = admit(&mut conn, "key-1", Submission::read(&order));
        let job = job.unwrap().id;
        assert_eq!(list(&conn).unwrap()["jobs"][0]["id"], job.as_str());
        assert_eq!(startup(&conn).unwrap()["to_settle"], json!([]));
        assert!(!starting(&conn, &job, 1).unwrap(), "only queued");
        assert_eq!(holder(&conn, &job, 1).unwrap(), None);

        let prefix = UnitPrefix::parse("vqt-reads").unwrap();
        let resource = "gpu1".into();
        let event = Event::Start { resource };
        apply(&mut conn, &prefix, &job, 1, event).unwrap();
        assert_eq!(taken(&conn).unwrap(), ["gpu1"]);
        assert!(starting(&conn, &job, 1).unwrap());
        assert!(!starting(&conn, &job, 2).unwrap(), "another number");
        assert_eq!(startup(&conn).unwrap()["to_settle"][0]["id"], job.as_str());
        assert_eq!(holder(&conn, &job, 1).unwrap(), Some((Some(1), false)));
        assert!(open(&conn, &job, 1).unwrap());
        assert!(!open(&conn, &job, 2).unwrap());

        apply(&mut conn, &prefix, &job, 2, Event::Cancel {}).unwrap();
        assert!(
            !starting(&conn, &job, 1).unwrap(),
            "cancelled before the mark"
        );
        assert!(awaits_time(&conn).unwrap(), "an escalation is pending");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
