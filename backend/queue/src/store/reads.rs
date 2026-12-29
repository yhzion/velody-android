//! The reads of 9.2: what the door shows of a job, the list, the counters and what the
//! start finds. The handshake writes its watermarks and reads its list in one transaction.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::admission::Admitted;
use super::rules::{Attempt, Effect, Job, Now, Slot, flag};
use super::table::{EffectState, Outcome, Receipt, ResolveAnswer};
use super::{Error, State, rows, transaction};

/// Columns no rule reads back, read to see that they read.
#[derive(Deserialize)]
#[allow(
    dead_code,
    reason = "columns read only to prove the stored shape deserializes"
)]
struct Unread {
    state: Option<State>,
    applied: Option<Vec<i64>>,
    answer: Option<Admitted>,
}

/// Section 4.6: the tables of section 10 and every value of our own, before any write.
pub fn check(conn: &Connection, version: i64) -> Result<(), Error> {
    match version {
        0 => {
            if conn.prepare("SELECT 1 FROM sqlite_schema")?.exists([])? {
                return Err(Error::Corrupt("schema 0 is not empty".into()));
            }
            return Ok(());
        }
        1 => return check_schema_one(conn),
        2 => {}
        _ => return Err(Error::Corrupt(format!("unsupported schema {version}"))),
    }
    let tables = "meta jobs order_keys attempts effects slots news stray_limits";
    let sql = "SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1";
    let mut found = conn.prepare(sql)?;
    for table in tables.split(' ') {
        if !found.exists([table])? {
            return Err(Error::Corrupt(format!("no table {table}")));
        }
    }
    counters(conn)?;
    restore_pending(conn)?;
    rows::all::<Job>(conn, "SELECT * FROM jobs", [])?;
    rows::all::<Attempt>(conn, "SELECT * FROM attempts", [])?;
    rows::all::<Effect>(conn, "SELECT * FROM effects", [])?;
    rows::all::<Slot>(conn, "SELECT * FROM slots", [])?;
    rows::all::<Unread>(conn, "SELECT state, applied FROM news", [])?;
    rows::all::<Unread>(conn, "SELECT answer FROM order_keys", [])?;
    Ok(())
}

/// Only `meta` and its implicit primary-key index belong to schema 1. Check the
/// old declaration, not just table_info: an extra CHECK can silently suppress
/// the INSERT OR IGNORE seeds, and a trigger could change the migrated data.
fn check_schema_one(conn: &Connection) -> Result<(), Error> {
    let sql = "SELECT sql FROM sqlite_schema WHERE type = 'table' AND name = 'meta'
        AND (SELECT count(*) FROM sqlite_schema WHERE sql IS NOT NULL) = 1";
    let ddl: Option<String> = conn.query_row(sql, [], |row| row.get(0)).optional()?;
    // The two releases spell whitespace around punctuation differently.
    fn words(ddl: &str) -> impl Iterator<Item = &str> {
        ddl.split(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '(' | ')' | ','))
            .filter(|word| !word.is_empty())
    }
    let columns = ddl.is_some_and(|sql| {
        let mut expected = words(crate::db::SCHEMA_1);
        words(&sql).all(|word| {
            expected
                .next()
                .is_some_and(|w| w.eq_ignore_ascii_case(word))
        }) && expected.next().is_none()
    });
    let invalid = "SELECT 1 FROM meta WHERE typeof(key) <> 'text' OR typeof(value) <> 'text'";
    if !columns || conn.prepare(invalid)?.exists([])? {
        return Err(Error::Corrupt("invalid schema 1 meta".into()));
    }
    let mut present = conn.prepare("SELECT 1 FROM meta WHERE key = ?1")?;
    for key in ["order_no", "gap_seq", "episode_order_no"] {
        if present.exists([key])? {
            rows::meta_int(conn, key)?;
        }
    }
    restore_pending(conn)?;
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
    if latest_seq.is_some_and(|n| !(0..i64::MAX).contains(&n)) {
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
/// payload text is a file.
pub fn get(conn: &Connection, id: &str) -> Result<Value, Error> {
    rows::facts(conn, rows::job(conn, id)?.ok_or(Error::NotFound)?)?;
    let sql = "SELECT id, seq, order_no, kind, state, title, device, strict, revision, gpu,
        request, result, result_state, last_code, never_ran, admitted_at, ended_at, told_at,
        retry_of, replaced_by, version FROM jobs WHERE id = ?1";
    let mut job: Value = rows::one(conn, sql, [id])?.ok_or(Error::NotFound)?;
    let Some(fields) = job.as_object_mut() else {
        return Err(Error::Corrupt("a job is no object".into()));
    };
    let strict = fields.get("strict").is_some_and(|v| v != &json!(0));
    fields.insert("strict".into(), json!(strict));
    let attempts = rows::all::<Value>(
        conn,
        "SELECT n, kind, effect_n, outcome, exit_result, exit_code, exit_status, result,
         receipt FROM attempts WHERE job = ?1 ORDER BY n",
        [id],
    )?;
    fields.insert("attempts".into(), json!(attempts));
    let effects = rows::all::<Value>(
        conn,
        "SELECT n, state, receiver, keyed, payload_hash, resolved FROM effects
         WHERE job = ?1 ORDER BY n",
        [id],
    )?;
    fields.insert("effects".into(), json!(effects));
    Ok(json!({"ok": true, "job": job}))
}

pub fn list(conn: &Connection) -> Result<Value, Error> {
    rows::all::<Job>(conn, "SELECT * FROM jobs", [])?;
    let sql = "SELECT id, seq, order_no, kind, state, title, device, strict FROM jobs ORDER BY seq";
    Ok(json!({"ok": true, "jobs": rows::all::<Value>(conn, sql, [])?}))
}

#[derive(Deserialize, Serialize)]
pub struct JobState {
    pub state: State,
    pub last_code: Option<String>,
}

pub fn job_state(conn: &Connection, id: &str) -> Result<JobState, Error> {
    rows::one(
        conn,
        "SELECT state, last_code FROM jobs WHERE id = ?1",
        [id],
    )?
    .ok_or(Error::NotFound)
}

#[derive(Deserialize, Serialize)]
struct Summary {
    id: String,
    seq: i64,
    order_no: i64,
    kind: String,
    state: State,
    title: String,
    device: String,
    #[serde(deserialize_with = "flag")]
    strict: bool,
    #[serde(skip_deserializing)]
    s: Option<&'static str>,
}

#[derive(Serialize)]
pub struct Snapshot {
    latest_seq: i64,
    jobs: Vec<Summary>,
}

pub fn snapshot(
    conn: &mut Connection,
    order_no: i64,
    after: i64,
    episode: Option<&str>,
) -> Result<Snapshot, Error> {
    transaction(conn, |tx| {
        let c = counters(tx)?;
        if order_no >= c.order_no {
            meta_set(tx, "order_no", order_no.saturating_add(1))?;
        }
        let latest_seq = c.latest_seq.max(after.saturating_add(1));
        if latest_seq > c.latest_seq {
            let changed = tx.execute(
                "UPDATE sqlite_sequence SET seq = ?1 WHERE name = 'news'",
                [latest_seq],
            )?;
            if changed == 0 {
                tx.execute(
                    "INSERT INTO sqlite_sequence (name, seq) VALUES ('news', ?1)",
                    [latest_seq],
                )?;
            }
        }
        if let Some(id) = episode {
            adopt_episode(tx, id, order_no.saturating_add(1), Now::take(), true)?;
        }
        if restore_pending(tx)? {
            meta_set(tx, "gap_seq", c.gap_seq.max(latest_seq))?;
            meta_set(tx, "restore_pending", 0)?;
        }
        let jobs = summaries(tx)?;
        Ok(Snapshot { latest_seq, jobs })
    })
}

/// The list of the handshake (9.4): the unfinished and the untold terminal jobs, with pills (9.5).
fn summaries(conn: &Connection) -> Result<Vec<Summary>, Error> {
    let sql = "SELECT id, seq, order_no, kind, state, title, device, strict FROM jobs
        WHERE told_at IS NULL OR state IN ('queued','retry_wait','starting','running','cancelling','awaiting_user','uncertain') ORDER BY seq";
    let mut jobs: Vec<Summary> = rows::all(conn, sql, [])?;
    for j in &mut jobs {
        j.s = match j.state {
            State::Queued | State::RetryWait => Some("wait"),
            State::Starting | State::Running | State::Cancelling => Some("run"),
            State::AwaitingUser | State::Uncertain => Some("ask"),
            State::Succeeded
            | State::Failed
            | State::Cancelled
            | State::Declined
            | State::Unanswered
            | State::Expired
            | State::Replaced
            | State::Unknown => None,
        };
    }
    Ok(jobs)
}

/// What a 410 carries (9.4): the watermark and the handshake's list.
#[derive(Serialize)]
pub struct Gone {
    pub latest_seq: i64,
    jobs: Vec<Summary>,
}

/// The cursor of a stream, or why it is gone: none, below `gap_seq` or above `latest_seq`
/// (9.4). The list comes from the same read as the verdict, as the handshake's would.
pub fn gone(conn: &mut Connection, after: Option<i64>) -> Result<Result<i64, Gone>, Error> {
    let tx = conn.transaction()?;
    let c = counters(&tx)?;
    if let Some(after) = after.filter(|after| (c.gap_seq..=c.latest_seq).contains(after)) {
        return Ok(Ok(after));
    }
    Ok(Err(Gone {
        latest_seq: c.latest_seq,
        jobs: summaries(&tx)?,
    }))
}

/// One row of `news` as a frame shows it (9.4): nothing else leaves.
#[derive(Deserialize, Serialize)]
pub struct News {
    pub seq: i64,
    id: String,
    state: State,
    at: String,
    applied: Vec<i64>,
}

/// The rows above `sent`, in order, at most `limit` of them. `None`: pruning took rows the
/// reader had not sent; it ends and comes back by the handshake.
pub fn news(conn: &Connection, sent: i64, limit: i64) -> Result<Option<Vec<News>>, Error> {
    if rows::meta_int(conn, "gap_seq")? > sent {
        return Ok(None);
    }
    let sql = "SELECT seq, job AS id, state, at, applied FROM news
        WHERE seq > ?1 ORDER BY seq LIMIT ?2";
    rows::all(conn, sql, params![sent, limit]).map(Some)
}

fn meta(conn: &Connection, key: &str) -> Result<Option<String>, Error> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()?)
}

/// Restored jobs wait for the snapshot that reconciles their counters (9.4).
pub(crate) fn restore_pending(conn: &Connection) -> Result<bool, Error> {
    match meta(conn, "restore_pending")?.as_deref() {
        Some("1") => Ok(true),
        None | Some("0") => Ok(false),
        _ => Err(Error::Corrupt("invalid restore flag".into())),
    }
}

fn meta_set(conn: &Connection, key: &str, value: impl ToString) -> Result<(), Error> {
    conn.execute(
        "INSERT INTO meta VALUES (?1, ?2) ON CONFLICT DO UPDATE SET value = excluded.value",
        params![key, value.to_string()],
    )?;
    Ok(())
}

/// A snapshot names the replay target; a told only adopts if it is not older.
pub(super) fn adopt_episode(
    conn: &Connection,
    id: &str,
    order: i64,
    now: Now,
    snapshot: bool,
) -> Result<(), Error> {
    let floor = match meta(conn, "episode_order_no")? {
        Some(_) => rows::meta_int(conn, "episode_order_no")?,
        None => 0,
    };
    if !snapshot && order < floor {
        return Ok(());
    }
    if meta(conn, "episode_id")?.as_deref() != Some(id) {
        meta_set(conn, "episode_id", id)?;
        meta_set(conn, "episode_since", now.text())?;
    }
    meta_set(conn, "episode_order_no", order.max(floor))
}

#[derive(Deserialize, Serialize)]
pub struct Inspect {
    #[serde(flatten)]
    summary: JobView,
    pub attempts: Vec<AttemptView>,
    pub effects: Vec<EffectView>,
    resolve_effect: Option<i64>,
    pub result_text: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub struct JobView {
    id: String,
    seq: i64,
    order_no: i64,
    kind: String,
    pub state: State,
    title: String,
    device: String,
    #[serde(deserialize_with = "flag")]
    pub strict: bool,
    revision: i64,
    gpu: Option<i64>,
    request: Value,
    result: Option<Value>,
    pub result_state: String,
    last_code: Option<String>,
    never_ran: i64,
    admitted_at: String,
    ended_at: Option<String>,
    pub told_at: Option<String>,
    retry_of: Option<String>,
    replaced_by: Option<String>,
    #[serde(skip_serializing, deserialize_with = "flag")]
    restore_question: bool,
    #[serde(skip_serializing, deserialize_with = "flag")]
    pub text_due: bool,
}

#[derive(Deserialize, Serialize)]
pub struct AttemptView {
    n: i64,
    kind: String,
    effect_n: Option<i64>,
    outcome: Option<Outcome>,
    exit_result: Option<String>,
    exit_code: Option<String>,
    exit_status: Option<String>,
    result: Option<Value>,
    receipt: Option<Receipt>,
}

#[derive(Deserialize, Serialize)]
pub struct EffectView {
    pub n: i64,
    pub state: EffectState,
    receiver: String,
    #[serde(deserialize_with = "flag")]
    keyed: bool,
    pub payload_hash: String,
    pub payload_text: Option<String>,
    resolved: Option<ResolveAnswer>,
}

impl Inspect {
    pub fn job(&mut self) -> &mut JobView {
        &mut self.summary
    }

    pub fn proposed(&mut self) -> Option<&mut EffectView> {
        if self.summary.state != State::AwaitingUser {
            return None;
        }
        self.effects
            .iter_mut()
            .find(|e| e.state == EffectState::Proposed)
    }
}

pub fn inspect(conn: &mut Connection, id: &str) -> Result<Inspect, Error> {
    let tx = conn.transaction()?;
    let sql = "SELECT id, seq, order_no, kind, state, title, device, strict, revision, gpu,
       request, result, result_state, last_code, never_ran, admitted_at, ended_at, told_at,
       retry_of, replaced_by, restore_question,
       coalesce(unixepoch(ended_at) + 43200 > unixepoch(), 0) AS text_due FROM jobs WHERE id = ?1";
    let mut summary: JobView = rows::one(&tx, sql, [id])?.ok_or(Error::NotFound)?;
    let mut attempts: Vec<AttemptView> = rows::all(
        &tx,
        "SELECT n, kind, effect_n, outcome, exit_result, exit_code, exit_status, result, receipt
         FROM attempts WHERE job = ?1 ORDER BY n",
        [id],
    )?;
    let effects: Vec<EffectView> = rows::all(
        &tx,
        "SELECT n, state, receiver, keyed, payload_hash, resolved FROM effects WHERE job = ?1 ORDER BY n",
        [id],
    )?;
    tx.commit()?;
    if summary.strict {
        summary.result = None;
        for a in &mut attempts {
            a.result = None;
        }
    }
    let mut resolve_effect = None;
    if summary.state == State::Uncertain {
        resolve_effect = if summary.restore_question {
            Some(0)
        } else {
            effects
                .iter()
                .find(|e| e.state == EffectState::Unknown)
                .map(|e| e.n)
        };
    }
    Ok(Inspect {
        summary,
        attempts,
        effects,
        resolve_effect,
        result_text: None,
    })
}

#[derive(Deserialize)]
pub struct ApprovalRead {
    pub version: i64,
    #[serde(deserialize_with = "flag")]
    pub strict: bool,
    pub hash: Option<String>,
}

/// File evidence is needed only for the displayed proposal. `apply` still decides.
pub fn approval(conn: &Connection, id: &str, n: i64) -> Result<ApprovalRead, Error> {
    let sql = "SELECT version, strict, (SELECT CASE WHEN n = ?2 AND approved_at IS NULL
        THEN payload_hash END FROM effects WHERE job = ?1 AND state = 'proposed' AND jobs.state = 'awaiting_user'
        ORDER BY n LIMIT 1) AS hash FROM jobs WHERE id = ?1";
    rows::one(conn, sql, params![id, n])?.ok_or(Error::NotFound)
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
    }
}

#[cfg(test)]
mod guard_recovery {
    use super::*;

    #[test]
    fn reopened_timed_jobs_keep_their_fences_and_deadlines() {
        let home = crate::helpers::test_folder("timed-recovery");
        let storage = crate::db::prepare_storage(&home).unwrap();
        let mut db = crate::db::open_database(&storage.db_path, &storage.backups_dir).unwrap();
        let conn = db.ready().unwrap();
        let cases = [
            ("queued", 7, Some("2030-01-01T00:00:00Z"), None, None, None),
            (
                "retry_wait",
                8,
                Some("2030-01-02T00:00:00Z"),
                None,
                None,
                Some("2030-01-01T00:00:30Z"),
            ),
            (
                "awaiting_user",
                9,
                None,
                Some("2030-01-03T00:00:00Z"),
                None,
                None,
            ),
            (
                "uncertain",
                10,
                None,
                None,
                Some("2030-01-04T00:00:00Z"),
                None,
            ),
        ];
        let mut expected = Vec::new();
        for (state, version, age, approval, uncertain, retry) in cases {
            let job = admit_job(conn, state);
            conn.execute(
                "UPDATE jobs SET state=?2, version=?3, age_deadline=?4, approval_deadline=?5,
                 uncertain_deadline=?6, retry_at=?7 WHERE id=?1",
                params![job, state, version, age, approval, uncertain, retry],
            )
            .unwrap();
            expected.push(json!([
                job, version, state, age, approval, uncertain, retry
            ]));
        }
        drop(db);
        let mut db = crate::db::open_database(&storage.db_path, &storage.backups_dir).unwrap();
        let actual = timed(db.ready().unwrap()).map(|rows| {
            rows.into_iter()
                .map(|r| {
                    json!([
                        r.id,
                        r.version,
                        r.state,
                        r.age_deadline,
                        r.approval_deadline,
                        r.uncertain_deadline,
                        r.retry_at
                    ])
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(
            actual.map_err(|err| err.to_string()),
            Ok(expected),
            "recovered timers carry their versions and deadlines"
        );
    }

    fn admit_job(conn: &mut Connection, key: &str) -> String {
        let order = json!({"kind": "podcast", "match_key": key, "gpu": 1});
        super::super::admit(conn, key, super::super::Submission::read(&order))
            .unwrap()
            .id
    }

    #[test]
    fn job_detail_keeps_job_and_attempt_codes_after_reopen() {
        let home = crate::helpers::test_folder("code-recovery");
        let storage = crate::db::prepare_storage(&home).unwrap();
        let mut db = crate::db::open_database(&storage.db_path, &storage.backups_dir).unwrap();
        let conn = db.ready().unwrap();
        let job = admit_job(conn, "diagnostics");
        conn.execute(
            "UPDATE jobs SET state='failed', last_code='voices_failed', current_attempt=2
             WHERE id=?1",
            [&job],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO attempts (job,n,kind,unit,boot_id,revision,dispatched_at,outcome,exit_code)
             VALUES (?1,1,'work','u1','b',1,'2020-01-01T00:00:00Z','retryable','exited'),
                    (?1,2,'work','u2','b',1,'2020-01-01T00:00:00Z','fatal','killed')",
            [&job],
        )
        .unwrap();
        drop(db);
        let mut db = crate::db::open_database(&storage.db_path, &storage.backups_dir).unwrap();
        let actual = get(db.ready().unwrap(), &job).map(|detail| {
            let row = &detail["job"];
            if let Some(attempts) = row["attempts"].as_array()
                && let [first, second] = attempts.as_slice()
            {
                Some(json!([
                    row["last_code"],
                    first["exit_code"],
                    second["exit_code"]
                ]))
            } else {
                None
            }
        });
        assert_eq!(
            actual.map_err(|err| err.to_string()),
            Ok(Some(json!(["voices_failed", "exited", "killed"]))),
            "recovered job detail carries job and attempt codes"
        );
    }
}
