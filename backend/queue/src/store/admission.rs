//! Admission, section 1, in one `BEGIN IMMEDIATE`: the stored key, a merge into a waiting
//! match, a new job unless 32 are unfinished, replacements, `order_keys`.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::rules::{self, Job, MAX_UNFINISHED, Now, Order};
use super::{Error, rows, transaction};

/// The body of an order: the hash its key is bound to, and the order it reads as.
pub struct Submission {
    hash: String,
    order: Option<Order>,
}

impl Submission {
    pub fn read(body: &Value) -> Self {
        let order = body.is_object().then(|| Order::deserialize(body).ok());
        Self {
            // `Value` prints with sorted keys and no spaces: the canonical body.
            hash: rules::sha256_hex(body.to_string().as_bytes()),
            order: order.flatten(),
        }
    }
}

/// The accepted answer, as `order_keys` keeps it.
#[derive(Debug, Serialize, Deserialize)]
pub struct Admitted {
    pub ok: bool,
    pub id: String,
    pub merged: bool,
    pub replaced: Vec<String>,
    /// The stored answer of an earlier call with this key.
    pub again: bool,
    pub changed: bool,
}

/// The answer a key already has; another body under it is a conflict.
fn stored(conn: &Connection, key: &str, hash: &str) -> Result<Option<Admitted>, Error> {
    let sql = "SELECT body_hash, answer FROM order_keys WHERE key = ?1";
    let row = conn
        .query_row(sql, [key], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .optional()?;
    let Some((stored_hash, answer)) = row else {
        return Ok(None);
    };
    if stored_hash != hash {
        return Err(Error::Refused("idempotency_conflict"));
    }
    let mut answer: Admitted =
        serde_json::from_str(&answer).map_err(|e| Error::Corrupt(e.to_string()))?;
    (answer.again, answer.changed) = (true, false);
    Ok(Some(answer))
}

pub fn admit(conn: &mut Connection, key: &str, body: Submission) -> Result<Admitted, Error> {
    transaction(conn, |tx| {
        if let Some(answer) = stored(tx, key, &body.hash)? {
            return Ok(answer);
        }
        let order = body.order.ok_or(Error::Refused("bad_args"))?;
        let now = Now::take();
        let replaces = order.replaces.clone();
        let mut waiting = rows::waiting(tx)?;
        let matches = |j: &&Job| j.kind == order.kind && j.match_key == order.match_key;
        let (id, merged) = match waiting.iter().find(matches) {
            Some(job) => (merge(tx, job, &order, now)?, true),
            None => {
                // A full queue refuses a new job; a merge is still taken.
                if rows::unfinished(tx)? >= MAX_UNFINISHED {
                    return Err(Error::Refused("queue_full"));
                }
                let mut job = Job::new(rows::next_ids(tx)?, order, None, now);
                rows::write_job(tx, now, None, &mut job, &[], false)?;
                (job.id, false)
            }
        };
        // Step 3: every other waiting job of a listed key is replaced.
        let mut replaced = Vec::new();
        for job in &mut waiting {
            if job.id != id && replaces.contains(&job.match_key) {
                let before = job.clone();
                rules::replace(job, &id, now);
                rows::write_job(tx, now, Some(&before), job, &[], false)?;
                replaced.push(before.id);
            }
        }
        let answer = Admitted {
            ok: true,
            id,
            merged,
            replaced,
            again: false,
            changed: true,
        };
        let text = serde_json::to_string(&answer).map_err(|e| Error::Corrupt(e.to_string()))?;
        tx.execute(
            "INSERT INTO order_keys (key, body_hash, answer, at, job) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![key, body.hash, text, now.text(), answer.id],
        )?;
        Ok(answer)
    })
}

/// Step 1: the order goes into the waiting job; the old revision's attempt rows go, the
/// high-water of the attempts stays (4.1).
fn merge(conn: &Connection, before: &Job, order: &Order, now: Now) -> Result<String, Error> {
    let mut job = before.clone();
    let order_no = rows::meta_int(conn, "order_no")? + 1;
    rules::merge(&mut job, order, order_no, now);
    conn.execute(
        "DELETE FROM attempts WHERE job = ?1 AND revision < ?2",
        params![job.id, job.revision],
    )?;
    rows::write_job(conn, now, Some(before), &mut job, &[], false)?;
    Ok(job.id)
}
