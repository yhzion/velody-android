//! The rows of the file: read into the structs of `rules` by column name, and one writer
//! for each table. `version + 1` and the news row happen in `write_job`, by comparing the
//! job before and after. Statements are fixed texts whose `:names` are the fields of the
//! struct written; a column we cannot read back is a corrupt database.

use rusqlite::types::{Type, Value as Sql};
use rusqlite::{Connection, OptionalExtension, Params, Row, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::Error;
use super::rules::{Attempt, Earlier, Effect, Facts, Ids, Job, Now, Others, Rival, Slot};
use super::table::{EffectState, Event, State};

/// A row as a JSON object of its columns; the columns we wrote as JSON come back parsed.
fn object(row: &Row) -> rusqlite::Result<Value> {
    let mut object = Map::new();
    for (i, name) in row.as_ref().column_names().enumerate() {
        let value = match (name, row.get_ref(i)?.data_type()) {
            (_, Type::Null) => Value::Null,
            (_, Type::Integer) => row.get::<_, i64>(i)?.into(),
            ("request" | "result" | "receipt" | "replaces" | "applied" | "answer", kind) => {
                let text: String = row.get(i)?;
                serde_json::from_str(&text)
                    .map_err(|e| rusqlite::Error::FromSqlConversionFailure(i, kind, Box::new(e)))?
            }
            _ => row.get::<_, String>(i)?.into(),
        };
        object.insert(name.to_string(), value);
    }
    Ok(Value::Object(object))
}

fn typed<T: DeserializeOwned>(row: Value) -> Result<T, Error> {
    serde_json::from_value(row)
        .map_err(|error| Error::Corrupt(format!("a stored row has an invalid value: {error}")))
}

pub(super) fn all<T: DeserializeOwned>(
    conn: &Connection,
    sql: &str,
    params: impl Params,
) -> Result<Vec<T>, Error> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params, object)?;
    rows.map(|row| typed(row?)).collect()
}

pub(super) fn one<T: DeserializeOwned>(
    conn: &Connection,
    sql: &str,
    params: impl Params,
) -> Result<Option<T>, Error> {
    let row = conn.query_row(sql, params, object).optional()?;
    row.map(typed).transpose()
}

fn fields(row: &impl Serialize) -> Result<Map<String, Value>, Error> {
    match serde_json::to_value(row) {
        Ok(Value::Object(fields)) => Ok(fields),
        _ => Err(Error::Corrupt("a row is no object".into())),
    }
}

/// Runs a fixed statement, each `:name` in it bound to the field of that name.
fn execute(conn: &Connection, sql: &str, row: &Map<String, Value>) -> Result<usize, Error> {
    let mut stmt = conn.prepare(sql)?;
    for i in 1..=stmt.parameter_count() {
        let field = stmt
            .parameter_name(i)
            .and_then(|name| name.strip_prefix(':'))
            .and_then(|name| row.get(name));
        let value = match field {
            None => return Err(Error::Corrupt(format!("no field for parameter {i}"))),
            Some(Value::Null) => Sql::Null,
            Some(Value::Bool(b)) => Sql::Integer((*b).into()),
            Some(Value::Number(n)) => n.as_i64().map_or(Sql::Null, Sql::Integer),
            Some(Value::String(s)) => Sql::Text(s.clone()),
            Some(json) => Sql::Text(json.to_string()),
        };
        stmt.raw_bind_parameter(i, value)?;
    }
    Ok(stmt.raw_execute()?)
}

pub(super) fn job(conn: &Connection, id: &str) -> Result<Option<Job>, Error> {
    one(conn, "SELECT * FROM jobs WHERE id = ?1", [id])
}

/// The waiting jobs of section 1, by `seq`: queued or retry_wait without an effect record.
pub(super) fn waiting(conn: &Connection) -> Result<Vec<Job>, Error> {
    let sql = "SELECT * FROM jobs WHERE state IN ('queued', 'retry_wait')
        AND NOT EXISTS (SELECT 1 FROM effects WHERE effects.job = jobs.id) ORDER BY seq";
    all(conn, sql, [])
}

pub(super) fn facts(conn: &Connection, job: Job) -> Result<Facts, Error> {
    let id = [&job.id];
    let attempts: Vec<Attempt> = all(conn, "SELECT * FROM attempts WHERE job = ?1 ORDER BY n", id)?;
    let effects: Vec<Effect> = all(conn, "SELECT * FROM effects WHERE job = ?1 ORDER BY n", id)?;
    let slot: Option<Slot> = one(conn, "SELECT * FROM slots WHERE job = ?1", id)?;
    Ok(Facts {
        job,
        attempts,
        effects,
        slot,
    })
}

fn meta_text(conn: &Connection, key: &str) -> Result<String, Error> {
    let sql = "SELECT value FROM meta WHERE key = ?1";
    let value = conn.query_row(sql, [key], |r| r.get(0)).optional()?;
    value.ok_or_else(|| Error::Corrupt(format!("meta has no {key}")))
}

/// A counter of `meta`; at its end it is corrupt, too (4.6).
pub(super) fn meta_int(conn: &Connection, key: &str) -> Result<i64, Error> {
    let number = meta_text(conn, key)?.parse().ok();
    number
        .filter(|n| (0..i64::MAX).contains(n))
        .ok_or_else(|| Error::Corrupt(format!("meta.{key} is no number, or at its end")))
}

pub(super) fn unfinished(conn: &Connection) -> Result<i64, Error> {
    let sql = "SELECT count(*) FROM jobs WHERE state IN
        ('queued','starting','running','awaiting_user','retry_wait','cancelling','uncertain')";
    Ok(conn.query_row(sql, [], |r| r.get(0))?)
}

/// A new job's id (16 random bytes), the last `seq` and the next `order_no`.
pub(super) fn next_ids(conn: &Connection) -> Result<Ids, Error> {
    let order_no = meta_int(conn, "order_no")?.saturating_add(1);
    let sql = "SELECT 'q-' || lower(hex(randomblob(16))) AS id, COALESCE(MAX(seq), 0) + 1 AS seq,
        ?1 AS order_no FROM jobs";
    let ids = one(conn, sql, [order_no])?;
    ids.ok_or_else(|| Error::Corrupt("no id for a new job".into()))
}

/// The waiting job of the same match key with the highest order number.
fn rival(conn: &Connection, job: &Job) -> Result<Option<Rival>, Error> {
    let sql = "SELECT id, order_no FROM jobs WHERE match_key = ?1 AND id <> ?2 AND kind = ?3
        AND state IN ('queued', 'retry_wait')
        AND NOT EXISTS (SELECT 1 FROM effects WHERE effects.job = jobs.id)
        ORDER BY order_no DESC LIMIT 1";
    one(conn, sql, [&job.match_key, &job.id, &job.kind])
}

/// What the rule of this event reads of the other jobs.
pub(super) fn others(conn: &Connection, job: &Job, event: &Event) -> Result<Others, Error> {
    let mut others = Others::default();
    match event {
        Event::Start { resource } => {
            let sql = "SELECT match_key FROM jobs WHERE id <> ?1
                AND state IN ('starting', 'running', 'cancelling')";
            let mut stmt = conn.prepare(sql)?;
            let keys = stmt.query_map([&job.id], |r| r.get(0))?;
            others.active_keys = keys.collect::<rusqlite::Result<_>>()?;
            let taken = "SELECT 1 FROM slots WHERE resource = ?1";
            others.taken = conn.prepare(taken)?.exists([resource])?;
            others.boot_id = meta_text(conn, "boot_id")?;
        }
        Event::UserRetry {} => {
            let sql = "SELECT id, state, version FROM jobs WHERE retry_of = ?1";
            others.retry = one::<Earlier>(conn, sql, [&job.id])?;
            others.rival = rival(conn, job)?;
            others.unfinished = unfinished(conn)?;
            others.next = next_ids(conn)?;
        }
        Event::NeverRan(_) | Event::ExitRetryable(_) | Event::AttemptLost(_) => {
            others.rival = rival(conn, job)?;
        }
        Event::Enqueue { .. }
        | Event::Merge { .. }
        | Event::Replace { .. }
        | Event::Cancel { .. }
        | Event::Approve { .. }
        | Event::Decline { .. }
        | Event::ResolveApplied { .. }
        | Event::ResolveNotApplied { .. }
        | Event::ResolveDismiss { .. }
        | Event::Told { .. }
        | Event::RetryDue { .. }
        | Event::LaunchOk { .. }
        | Event::LaunchUnconfirmed { .. }
        | Event::ApprovalDeadline { .. }
        | Event::AgeDeadline { .. }
        | Event::UncertainDeadline { .. }
        | Event::StopOverdue { .. }
        | Event::StopSent { .. }
        | Event::ExitOk(_)
        | Event::ExitProposal(_)
        | Event::ExitFatal(_)
        | Event::EffectUnknown(_)
        | Event::StopConfirmed(_) => {}
    }
    Ok(others)
}

/// Writes what differs between the two, the job last; true when anything was written.
pub(super) fn write(
    conn: &Connection,
    now: Now,
    before: &Facts,
    after: &mut Facts,
    touched: bool,
) -> Result<bool, Error> {
    let id = &before.job.id;
    let mut wrote = false;
    for a in &after.attempts {
        if !before.attempts.contains(a) {
            write_attempt(conn, id, a)?;
            wrote = true;
        }
    }
    for e in &after.effects {
        if !before.effects.contains(e) {
            write_effect(conn, id, e)?;
            wrote = true;
        }
    }
    if before.slot != after.slot {
        write_slot(conn, id, after.slot.as_ref())?;
        wrote = true;
    }
    let old = Some(&before.job);
    wrote |= write_job(conn, now, old, &mut after.job, &after.effects, touched)?;
    Ok(wrote)
}

/// Section 2, late evidence: of what the rule filled, only an attempt whose committed
/// outcome stands is written, as it now reads; the job, the slot, the effects and the news
/// are not touched. True when anything was written.
pub(super) fn write_evidence(
    conn: &Connection,
    before: &Facts,
    after: &Facts,
) -> Result<bool, Error> {
    let id = &before.job.id;
    let mut wrote = false;
    for (was, now) in before.attempts.iter().zip(&after.attempts) {
        if was.outcome == now.outcome && was != now {
            write_attempt(conn, id, now)?;
            wrote = true;
        }
    }
    Ok(wrote)
}

/// The writer of `jobs`: a new row, or the changed one at `version + 1`, only over the row
/// that was read. News for a new job, a new state and a merge; unspoken for a replaced job.
pub(super) fn write_job(
    conn: &Connection,
    now: Now,
    before: Option<&Job>,
    job: &mut Job,
    effects: &[Effect],
    touched: bool,
) -> Result<bool, Error> {
    if let Some(before) = before {
        if before == job && !touched {
            return Ok(false);
        }
        job.version = before.version.saturating_add(1);
    }
    let mut row = fields(job)?;
    let read = before.map(|b| (b.version, b.state));
    row.insert("read_version".into(), serde_json::json!(read.map(|r| r.0)));
    row.insert("read_state".into(), serde_json::json!(read.map(|r| r.1)));
    let written = execute(
        conn,
        "INSERT INTO jobs (id, seq, order_no, kind, strict, request, title, device, gpu,
         match_key, replaces, state, version, revision, restored, admitted_at, age_deadline,
         approval_deadline, uncertain_deadline, retry_at, never_ran, current_attempt, cancel_at,
         stop_sent_at, stop_escalated_at, ended_at, told_at, retry_of, replaced_by, last_code,
         result, result_state, restore_question, resolved)
         VALUES (:id, :seq, :order_no, :kind, :strict, :request, :title, :device, :gpu,
         :match_key, :replaces, :state, :version, :revision, :restored, :admitted_at,
         :age_deadline, :approval_deadline, :uncertain_deadline, :retry_at, :never_ran,
         :current_attempt, :cancel_at, :stop_sent_at, :stop_escalated_at, :ended_at, :told_at,
         :retry_of, :replaced_by, :last_code, :result, :result_state, :restore_question, :resolved)
         ON CONFLICT(id) DO UPDATE SET order_no = :order_no, request = :request, title = :title,
         device = :device, gpu = :gpu, replaces = :replaces, state = :state, version = :version,
         revision = :revision, age_deadline = :age_deadline, approval_deadline = :approval_deadline,
         uncertain_deadline = :uncertain_deadline, retry_at = :retry_at, never_ran = :never_ran,
         current_attempt = :current_attempt, cancel_at = :cancel_at,
         stop_sent_at = :stop_sent_at, stop_escalated_at = :stop_escalated_at,
         ended_at = :ended_at, told_at = :told_at, replaced_by = :replaced_by,
         last_code = :last_code, result = :result, resolved = :resolved
         WHERE version = :read_version AND state = :read_state",
        &row,
    )?;
    if written != 1 {
        return Err(Error::Refused("stale"));
    }
    if before.is_none_or(|b| b.order_no != job.order_no) {
        conn.execute(
            "UPDATE meta SET value = ?1 WHERE key = 'order_no'",
            [job.order_no.to_string()],
        )?;
    }
    if before.is_none_or(|b| b.state != job.state || b.revision != job.revision) {
        let applied = effects.iter().filter(|e| e.state == EffectState::Applied);
        row.insert("at".into(), now.text().into());
        let applied: Vec<i64> = applied.map(|e| e.n).collect();
        row.insert("applied".into(), applied.into());
        row.insert("told".into(), (job.state == State::Replaced).into());
        execute(
            conn,
            "INSERT INTO news (job, state, at, applied, told)
             VALUES (:id, :state, :at, :applied, :told)",
            &row,
        )?;
    } else if before.is_some_and(|b| b.told_at.is_none()) && job.told_at.is_some() {
        conn.execute("UPDATE news SET told = 1 WHERE job = ?1", [&job.id])?;
    }
    Ok(true)
}

fn write_attempt(conn: &Connection, id: &str, a: &Attempt) -> Result<(), Error> {
    let mut row = fields(a)?;
    row.insert("job".into(), id.into());
    let kind = if a.effect_n.is_some() {
        "effect"
    } else {
        "work"
    };
    row.insert("kind".into(), kind.into());
    execute(
        conn,
        "INSERT INTO attempts (job, n, kind, effect_n, unit, boot_id, revision, dispatched_at,
         claim, outcome, exit_result, exit_code, exit_status, result, receipt, launched_at,
         recorded_at)
         VALUES (:job, :n, :kind, :effect_n, :unit, :boot_id, :revision, :dispatched_at, :claim,
         :outcome, :exit_result, :exit_code, :exit_status, :result, :receipt, :launched_at,
         :recorded_at)
         ON CONFLICT(job, n) DO UPDATE SET claim = :claim, outcome = :outcome,
         exit_result = :exit_result, exit_code = :exit_code, exit_status = :exit_status,
         result = :result, receipt = :receipt, launched_at = :launched_at,
         recorded_at = :recorded_at",
        &row,
    )?;
    Ok(())
}

fn write_effect(conn: &Connection, id: &str, e: &Effect) -> Result<(), Error> {
    let mut row = fields(e)?;
    row.insert("job".into(), id.into());
    execute(
        conn,
        "INSERT INTO effects (job, n, payload_hash, receiver, keyed, state, approved_at,
         receiver_key, attempt_n, dispatched_at, receipt_at, resolved)
         VALUES (:job, :n, :payload_hash, :receiver, :keyed, :state, :approved_at,
         :receiver_key, :attempt_n, :dispatched_at, :receipt_at, :resolved)
         ON CONFLICT(job, n) DO UPDATE SET state = :state, approved_at = :approved_at,
         receiver_key = :receiver_key, attempt_n = :attempt_n, dispatched_at = :dispatched_at,
         receipt_at = :receipt_at, resolved = :resolved",
        &row,
    )?;
    Ok(())
}

/// The writer of `slots`: a job holds one or none.
fn write_slot(conn: &Connection, id: &str, slot: Option<&Slot>) -> Result<(), Error> {
    match slot {
        None => conn.execute("DELETE FROM slots WHERE job = ?1", [id])?,
        Some(s) => conn.execute(
            "INSERT INTO slots (resource, job, attempt_n, since) VALUES (?1, ?2, ?3, ?4)",
            params![s.resource, id, s.attempt_n, s.since],
        )?,
    };
    Ok(())
}
