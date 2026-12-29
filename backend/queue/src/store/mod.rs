//! The storage of the queue: jobs, their states and their history (docs/job-queue.md
//! 1, 2, 3, 4.5, 6.1, 6.2, 6.4, 7, 9.2, 10). Changes run in `BEGIN IMMEDIATE`
//! transactions. A stale event can keep attempt evidence in a separate transaction.
//!
//! Read, decide, write: [`rows`] reads the facts of a job, [`rules`] changes them in
//! memory, [`rows`] writes what differs. The table of section 3 is [`table::cell`].

pub mod admission;
pub mod reads;
mod rows;
pub mod rules;
pub mod table;

pub use admission::{Admitted, Submission, admit};
pub use reads::{Counters, check, counters, get, list, startup};
pub use table::{Event, State};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;

use crate::config::UnitPrefix;
use crate::db::{self, Fault};
use rules::{Job, Now, Retried};

/// An error of the store; nothing was written. `Refused` carries the code of the matrix,
/// the fences or admission.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("refused: {0}")]
    Refused(&'static str),
    #[error("no such job")]
    NotFound,
    #[error("the database is busy")]
    Busy,
    #[error("the disk is full")]
    DiskFull,
    #[error("the database is corrupt: {0}")]
    Corrupt(String),
    #[error("database unavailable: {0:?}")]
    Degraded(db::DegradedReason),
    #[error("sqlite error: {0}")]
    Sqlite(rusqlite::Error),
}

impl Error {
    /// The code of the refusal the door answers with.
    pub fn code(&self) -> &'static str {
        match self {
            Error::Refused(code) => code,
            Error::NotFound => "not_found",
            Error::Busy => "busy",
            Error::DiskFull => "disk_full",
            Error::Corrupt(_) | Error::Degraded(_) => "degraded",
            Error::Sqlite(_) => "error",
        }
    }
}

/// A SQLite error through the one classification of the service (`db::fault`); a column
/// that does not read back as what we wrote is corruption too.
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        use rusqlite::Error as Sql;
        match db::fault(&e) {
            Fault::Busy => Error::Busy,
            Fault::DiskFull => Error::DiskFull,
            Fault::Corrupt => Error::Corrupt(e.to_string()),
            Fault::Other => {
                if matches!(
                    e,
                    Sql::FromSqlConversionFailure(..)
                        | Sql::InvalidColumnType(..)
                        | Sql::IntegralValueOutOfRange(..)
                ) {
                    Error::Corrupt(e.to_string())
                } else {
                    Error::Sqlite(e)
                }
            }
        }
    }
}

/// What `apply` answers: the job (after a user retry, the linked one) as it now stands.
#[derive(Debug, Serialize)]
pub struct Answer {
    pub state: State,
    pub version: i64,
    pub changed: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub already: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_of: Option<String>,
}

/// One `BEGIN IMMEDIATE` transaction; dropped without a commit it rolls back.
fn transaction<T>(
    conn: &mut Connection,
    work: impl FnOnce(&Connection) -> Result<T, Error>,
) -> Result<T, Error> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let answer = work(&tx)?;
    tx.commit()?;
    Ok(answer)
}

/// The job at the version the caller saw (section 2).
fn fenced(conn: &Connection, id: &str, version: i64) -> Result<Job, Error> {
    let job = rows::job(conn, id)?.ok_or(Error::NotFound)?;
    if job.version != version {
        return Err(Error::Refused("stale"));
    }
    Ok(job)
}

/// What `apply` says to a caller whose arguments made no `Event`: the fences come first.
pub fn refuse_args(conn: &mut Connection, id: &str, version: i64) -> Error {
    match transaction(conn, |tx| fenced(tx, id, version)) {
        Ok(_) => Error::Refused("bad_args"),
        Err(e) => e,
    }
}

/// The one door of section 2: begin, read, check the version, decide, write, commit. An
/// event at another version may keep evidence for its attempt, but still answers `stale`.
/// `prefix` names the unit of a `start`.
pub fn apply(
    conn: &mut Connection,
    prefix: &UnitPrefix,
    id: &str,
    expect_version: i64,
    event: Event,
) -> Result<Answer, Error> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let job = fenced(&tx, id, expect_version);
    match job {
        Ok(job) => finish(tx, prefix, job, event),
        Err(Error::Refused("stale")) => {
            tx.rollback()?;
            late(conn, id, event)?;
            Err(Error::Refused("stale"))
        }
        Err(error) => Err(error),
    }
}

/// Classify a recovery event from the job state inside the write transaction.
pub(crate) fn apply_recovery(
    conn: &mut Connection,
    prefix: &UnitPrefix,
    id: &str,
    classify: impl FnOnce(State) -> Event,
) -> Result<Answer, Error> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let job = rows::job(&tx, id)?.ok_or(Error::NotFound)?;
    let event = classify(job.state);
    finish(tx, prefix, job, event)
}

fn finish(
    tx: rusqlite::Transaction<'_>,
    prefix: &UnitPrefix,
    job: Job,
    event: Event,
) -> Result<Answer, Error> {
    let answer = decided(&tx, prefix, job, event)?;
    if answer.changed {
        tx.commit()?;
    } else {
        tx.rollback()?;
    }
    Ok(answer)
}

/// The pass of section 2 on the job at the caller's version: read, decide, write.
fn decided(tx: &Connection, prefix: &UnitPrefix, job: Job, event: Event) -> Result<Answer, Error> {
    let mut others = rows::others(tx, &job, &event)?;
    if matches!(event, Event::Start { .. }) {
        others.prefix = prefix.as_str().to_owned();
    }
    let before = rows::facts(tx, job)?;
    let mut after = before.clone();
    let episode = if let Event::Told { episode, .. } = &event {
        episode.as_ref().map(|e| (e.id.clone(), e.order_no))
    } else {
        None
    };
    let now = Now::take();
    let reply = rules::decide(&mut after, &mut others, event, now).map_err(Error::Refused)?;
    let mut answer = Answer {
        state: after.job.state,
        version: 0,
        changed: rows::write(tx, now, &before, &mut after, reply.touched)?,
        already: reply.already,
        attempt: reply.attempt,
        id: None,
        retry_of: None,
    };
    if let Some((episode, order_no)) = episode.filter(|_| !answer.already) {
        reads::adopt_episode(tx, &episode, order_no, now, false)?;
    }
    answer.version = after.job.version;
    match reply.retry {
        None => {}
        Some(Retried::Earlier(earlier)) => {
            (answer.state, answer.version) = (earlier.state, earlier.version);
            answer.already = true;
            (answer.id, answer.retry_of) = (Some(earlier.id), Some(before.job.id));
        }
        Some(Retried::New(mut retry)) => {
            answer.changed = rows::write_job(tx, now, None, &mut retry, &[], false)?;
            (answer.state, answer.version) = (retry.state, retry.version);
            (answer.id, answer.retry_of) = (Some(retry.id), Some(before.job.id));
        }
    }
    Ok(answer)
}

/// Section 2: reuse the evidence-only dispatch for recovery reports and launch replies.
/// On the in-memory copy, `Queued` routes reports to `Evidence` and makes `LaunchOk`
/// non-moving. Only the attempt changes are eligible to be written.
fn late(conn: &mut Connection, id: &str, event: Event) -> Result<(), Error> {
    let evidence = if matches!(event, Event::LaunchOk { .. }) {
        event
    } else {
        let Some((_, report)) = event.report() else {
            return Ok(());
        };
        if report.exit.is_none() && report.result.is_none() && report.receipt.is_none() {
            return Ok(());
        }
        Event::ExitOk(report)
    };
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let job = rows::job(&tx, id)?.ok_or(Error::NotFound)?;
    let before = rows::facts(&tx, job)?;
    let mut after = before.clone();
    after.job.state = State::Queued;
    rules::decide(
        &mut after,
        &mut rules::Others::default(),
        evidence,
        Now::take(),
    )
    .map_err(Error::Refused)?;
    if rows::write_evidence(&tx, &before, &after)? {
        tx.commit()?;
    } else {
        tx.rollback()?;
    }
    Ok(())
}

// The two writes that are the scheduler's own and no event of a job (4.4).

/// The committed cleanup limit of a stray, keyed by unit and invocation: one of the same
/// invocation stands, any other is set anew to `now`. Returns the limit that holds.
pub fn limit_stray(
    conn: &mut Connection,
    unit: &str,
    invocation: &str,
    now: &str,
) -> Result<String, Error> {
    transaction(conn, |tx| {
        let sql = "SELECT due_at FROM stray_limits WHERE unit = ?1 AND invocation = ?2";
        let held = tx.query_row(sql, [unit, invocation], |r| r.get(0));
        if let Some(due) = held.optional()? {
            return Ok(due);
        }
        let sql = "INSERT OR REPLACE INTO stray_limits VALUES (?1, ?2, ?3)";
        tx.execute(sql, [unit, invocation, now])?;
        Ok(now.to_owned())
    })
}

/// Drops the limits of every unit but these.
pub fn keep_strays(conn: &mut Connection, units: &[&str]) -> Result<(), Error> {
    let sql = "DELETE FROM stray_limits WHERE unit NOT IN (SELECT value FROM json_each(?1))";
    conn.execute(sql, [serde_json::json!(units).to_string()])?;
    Ok(())
}
