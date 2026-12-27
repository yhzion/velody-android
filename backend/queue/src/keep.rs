//! Pruning and the sweep (design 9.4, 10): news goes after 24 hours, a told job no other
//! `retry_of` names after 7 days, with its children and the gap in one transaction; the
//! sweep removes ended work, lower revisions, expired asides, declined payloads and due
//! strict text, following no link. A busy truncating checkpoint is retried next sweep.
//! The maintenance thread checks the daily copy on the first pass and hourly, and runs
//! the sweep one interval after start and every interval after that.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::config::DbConfig;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use tracing::{error, warn};

use crate::backup;
use crate::sched::Runner;
use crate::store::Error;
use crate::store::rules::Now;

const DAY: u64 = 86_400;
const WEEK: u64 = 7 * DAY;
const STRICT_TEXT: u64 = 12 * 3_600;

struct JobRow {
    id: String,
    state: String,
    revision: i64,
    strict: bool,
    ended_at: Option<String>,
    told_at: Option<String>,
    result_state: String,
}

struct AttemptRow {
    job: String,
    n: i64,
    revision: i64,
    outcome: Option<String>,
}

fn is_terminal(state: &str) -> bool {
    matches!(
        state,
        "succeeded"
            | "failed"
            | "cancelled"
            | "declined"
            | "unanswered"
            | "expired"
            | "replaced"
            | "unknown"
    )
}

/// Runs in its own thread beside the scheduler: the daily copy check and the sweep/prune
/// cycle. Nothing here holds the writer over a file or waits on a unit; a failure is
/// logged and tried at the next interval.
pub(crate) fn upkeep(run: Arc<Runner>) {
    let times = run.settings.times.clone();
    let mut next_backup = Instant::now();
    let mut next_sweep = Instant::now() + times.sweep_every;
    let mut checkpoint_due = false;
    while !run.stopping() {
        let now = Instant::now();
        if now >= next_backup {
            if !run.degraded()
                && let Err(e) = backup::check(run.db_path(), run.backups_dir())
            {
                error!("the daily backup failed, the next check tries again: {e}");
            }
            next_backup = Instant::now() + times.backup_check;
        }
        if now >= next_sweep {
            sweep(&run);
            if prune(&run) {
                checkpoint_due = true;
            }
            if checkpoint_due {
                match checkpoint(run.db_path()) {
                    Ok(true) => checkpoint_due = false,
                    Ok(false) => {
                        warn!("the truncating checkpoint is busy; the next sweep tries again")
                    }
                    Err(e) => warn!(
                        "the checkpoint after pruning failed; the next sweep tries again: {e}"
                    ),
                }
            }
            next_sweep = Instant::now() + times.sweep_every;
        }
        let wake = next_backup.min(next_sweep);
        let wait = wake
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(200));
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
}

/// 9.4: delete news older than a day and jobs ended over a week ago, told, that no
/// `retry_of` names; children first; advance `gap_seq` to the greatest removed sequence
/// in the same transaction. True when something was deleted (so the WAL is truncated).
fn prune(run: &Runner) -> bool {
    let now = Now::take().0;
    let news_cutoff = Now(now.saturating_sub(DAY)).text();
    let job_cutoff = Now(now.saturating_sub(WEEK)).text();
    let answer = run.with_maintenance(|conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut top: i64 = tx.query_row(
            "SELECT coalesce(max(seq), 0) FROM news WHERE at <= ?1",
            [&news_cutoff],
            |r| r.get(0),
        )?;
        let news_removed = tx.execute("DELETE FROM news WHERE at <= ?1", [&news_cutoff])?;
        let ids: Vec<String> = {
            let sql = "SELECT j.id FROM jobs j
                WHERE j.state IN ('succeeded','failed','cancelled','declined','unanswered',
                    'expired','replaced','unknown')
                AND j.ended_at IS NOT NULL AND j.ended_at <= ?1
                AND j.told_at IS NOT NULL
                AND NOT EXISTS (SELECT 1 FROM jobs r WHERE r.retry_of = j.id)";
            let mut stmt = tx.prepare(sql)?;
            let rows = stmt.query_map([&job_cutoff], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for id in &ids {
            let job_top: i64 = tx.query_row(
                "SELECT coalesce(max(seq), 0) FROM news WHERE job = ?1",
                [id],
                |r| r.get(0),
            )?;
            top = top.max(job_top);
            for sql in [
                "DELETE FROM news WHERE job = ?1",
                "DELETE FROM effects WHERE job = ?1",
                "DELETE FROM attempts WHERE job = ?1",
                "DELETE FROM slots WHERE job = ?1",
                "DELETE FROM order_keys WHERE job = ?1",
                "DELETE FROM jobs WHERE id = ?1",
            ] {
                tx.execute(sql, [id])?;
            }
        }
        if top > 0 {
            let prior: Option<String> = tx
                .query_row("SELECT value FROM meta WHERE key = 'gap_seq'", [], |r| {
                    r.get(0)
                })
                .optional()?;
            let prior = match prior {
                Some(text) => text
                    .parse::<i64>()
                    .map_err(|_| Error::Corrupt("meta.gap_seq is no number".into()))?,
                None => 0,
            };
            if top > prior {
                tx.execute(
                    "INSERT INTO meta (key, value) VALUES ('gap_seq', ?1)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    [top.to_string()],
                )?;
            }
        }
        tx.commit()?;
        Ok(news_removed > 0 || !ids.is_empty())
    });
    match answer {
        Ok(deleted) => {
            if deleted {
                run.tell();
            }
            deleted
        }
        Err(Error::Refused("stopping") | Error::Degraded(_)) => false,
        Err(e) => {
            error!("pruning failed, the next sweep tries again: {e}");
            false
        }
    }
}

/// The one truncating checkpoint after a prune. A separate connection with no wait: a
/// busy answer leaves the obligation for the next sweep and never degrades the service.
fn checkpoint(db_path: &Path) -> Result<bool, String> {
    let conn = Connection::open(db_path).map_err(|e| e.to_string())?;
    conn.busy_timeout(Duration::ZERO)
        .map_err(|e| e.to_string())?;
    let _ = conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true);
    conn.execute_batch("PRAGMA secure_delete = ON;")
        .map_err(|e| e.to_string())?;
    let (busy, _, _): (i64, i64, i64) = conn
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(|e| e.to_string())?;
    Ok(busy == 0)
}

/// Never follow a symbolic link: a link itself is removed, its target is untouched.
fn remove_tree(path: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if meta.file_type().is_dir() {
        for entry in fs::read_dir(path)? {
            remove_tree(&entry?.path())?;
        }
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

fn aside_stamp(name: &str) -> Option<u64> {
    let rest = name.strip_prefix("aside-")?;
    if rest.len() < 17 {
        return None;
    }
    let stamp = backup::parse_stamp(&rest[..15])?;
    let tail = rest[15..].strip_prefix('-')?;
    (tail.bytes().all(|b| b.is_ascii_digit()) && !tail.is_empty()).then_some(stamp)
}

/// Commit `result_state = lost` before the unread strict text is removed; false when the
/// write failed, so that text stays for the next sweep.
fn mark_lost(run: &Runner, ids: &[String]) -> bool {
    if ids.is_empty() {
        return true;
    }
    let answer = run.with_maintenance(|conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for id in ids {
            tx.execute(
                "UPDATE jobs SET result_state = 'lost'
                 WHERE id = ?1 AND result_state = 'strict'",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(())
    });
    match answer {
        Ok(()) => true,
        Err(Error::Refused("stopping") | Error::Degraded(_)) => false,
        Err(e) => {
            error!("recording the lost strict result failed: {e}");
            false
        }
    }
}

/// 9.4: the sweep repeats every due file deletion and never follows a link.
fn sweep(run: &Runner) {
    let now = Now::take().0;
    let read = run.with_maintenance(|conn| {
        let jobs: Vec<JobRow> = {
            let sql =
                "SELECT id, state, revision, strict, ended_at, told_at, result_state FROM jobs";
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map([], |r| {
                Ok(JobRow {
                    id: r.get(0)?,
                    state: r.get(1)?,
                    revision: r.get(2)?,
                    strict: r.get::<_, i64>(3)? != 0,
                    ended_at: r.get(4)?,
                    told_at: r.get(5)?,
                    result_state: r.get(6)?,
                })
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let attempts: Vec<AttemptRow> = {
            let sql = "SELECT job, n, revision, outcome FROM attempts";
            let mut stmt = conn.prepare(sql)?;
            let rows = stmt.query_map([], |r| {
                Ok(AttemptRow {
                    job: r.get(0)?,
                    n: r.get(1)?,
                    revision: r.get(2)?,
                    outcome: r.get(3)?,
                })
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        Ok((jobs, attempts))
    });
    let (jobs, attempts) = match read {
        Ok(found) => found,
        Err(Error::Refused("stopping") | Error::Degraded(_)) => return,
        Err(e) => {
            error!("the sweep cannot read the file, the next one tries again: {e}");
            return;
        }
    };
    let open_attempts: HashSet<String> = attempts
        .iter()
        .filter(|a| a.outcome.is_none())
        .map(|a| a.job.clone())
        .collect();
    let revision_of: HashMap<&str, i64> =
        jobs.iter().map(|j| (j.id.as_str(), j.revision)).collect();
    let old_attempts: HashSet<(String, i64)> = attempts
        .iter()
        .filter(|a| {
            a.outcome.is_some()
                && a.revision < revision_of.get(a.job.as_str()).copied().unwrap_or(0)
        })
        .map(|a| (a.job.clone(), a.n))
        .collect();

    // Strict payload and result on the runtime folder.
    let runtime = &run.settings.runtime;
    let runtime_ok = fs::symlink_metadata(runtime).is_ok_and(|m| m.file_type().is_dir());
    let mut job_paths: HashMap<String, PathBuf> = HashMap::new();
    if runtime_ok && let Ok(entries) = fs::read_dir(runtime) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir())
                && let Ok(name) = entry.file_name().into_string()
            {
                job_paths.insert(name, entry.path());
            }
        }
    }
    let mut lost_ids = Vec::new();
    let mut due_text: HashMap<String, bool> = HashMap::new();
    for job in &jobs {
        if !job.strict || open_attempts.contains(&job.id) {
            continue;
        }
        let ended = job.ended_at.as_deref().and_then(backup::parse_utc);
        let due = ended.is_some_and(|t| now.saturating_sub(t) >= STRICT_TEXT);
        due_text.insert(job.id.clone(), due);
        let remove_payload =
            matches!(job.state.as_str(), "declined" | "unanswered") || job.told_at.is_some() || due;
        if remove_payload && let Some(root) = job_paths.get(&job.id) {
            let path = root.join("payload");
            if let Err(e) = remove_tree(&path) {
                warn!("{}: the strict payload stays: {e}", job.id);
            }
        }
        if job.told_at.is_none() && due && job.result_state == "strict" {
            lost_ids.push(job.id.clone());
        }
    }
    let marked = mark_lost(run, &lost_ids);
    let lost: HashSet<&str> = lost_ids.iter().map(String::as_str).collect();
    for job in &jobs {
        if !job.strict || open_attempts.contains(&job.id) {
            continue;
        }
        let due = due_text.get(&job.id).copied().unwrap_or(false);
        if job.told_at.is_none() && due && lost.contains(job.id.as_str()) && !marked {
            continue;
        }
        if (job.told_at.is_some() || due)
            && let Some(root) = job_paths.get(&job.id)
        {
            let path = root.join("result");
            if let Err(e) = remove_tree(&path) {
                warn!("{}: the strict result stays: {e}", job.id);
            }
        }
    }

    // Work folders: an ended job's folder goes whole; a live job keeps its own revision.
    let work = run.settings.home.join("work");
    let ended: HashSet<&str> = jobs
        .iter()
        .filter(|j| is_terminal(&j.state) && !open_attempts.contains(&j.id))
        .map(|j| j.id.as_str())
        .collect();
    let live: HashMap<&str, i64> = jobs
        .iter()
        .filter(|j| !ended.contains(j.id.as_str()))
        .map(|j| (j.id.as_str(), j.revision))
        .collect();
    if fs::symlink_metadata(&work).is_ok_and(|m| m.file_type().is_dir())
        && let Ok(entries) = fs::read_dir(&work)
    {
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let path = entry.path();
            if ended.contains(name.as_str()) {
                if let Err(e) = remove_tree(&path) {
                    warn!("{name}: the ended work folder stays: {e}");
                }
                continue;
            }
            let Some(&revision) = live.get(name.as_str()) else {
                continue;
            };
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Ok(children) = fs::read_dir(&path) else {
                continue;
            };
            for child in children.flatten() {
                let Ok(child_name) = child.file_name().into_string() else {
                    continue;
                };
                let remove = if let Some(rest) = child_name.strip_prefix('a') {
                    rest.parse::<i64>()
                        .ok()
                        .is_some_and(|n| old_attempts.contains(&(name.clone(), n)))
                } else if let Some(rest) = child_name
                    .strip_prefix("script-")
                    .and_then(|s| s.strip_suffix(".json"))
                {
                    rest.parse::<i64>().ok().is_some_and(|r| r < revision)
                } else {
                    false
                };
                if remove && let Err(e) = remove_tree(&child.path()) {
                    warn!("{name}/{child_name}: the old revision stays: {e}");
                }
            }
        }
    }

    // Asides hold private text and go whole seven days after their restore.
    if let Ok(entries) = fs::read_dir(&run.settings.home) {
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if let Some(made) = aside_stamp(&name)
                && now.saturating_sub(made) >= WEEK
                && let Err(e) = remove_tree(&entry.path())
            {
                warn!("{name}: the expired aside stays: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_well_formed_aside_names_carry_a_stamp() {
        let stamp = backup::parse_stamp("20260101-000000").unwrap();
        assert_eq!(aside_stamp("aside-20260101-000000-0"), Some(stamp));
        for bad in [
            "aside-20260101-000000",
            "aside-20260101-000000-",
            "aside-20260101-000000-x",
            "aside-20260101-000000-0-1",
            "aside-",
            "queue-20260101-000000-0",
        ] {
            assert_eq!(aside_stamp(bad), None, "{bad}");
        }
    }

    #[test]
    fn removing_a_tree_does_not_follow_a_link() {
        let folder = crate::helpers::test_folder("keep-link");
        let target = folder.join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep"), "made up").unwrap();
        let tree = folder.join("tree");
        fs::create_dir_all(tree.join("inside")).unwrap();
        std::os::unix::fs::symlink(&target, tree.join("link")).unwrap();
        remove_tree(&tree).unwrap();
        assert!(fs::symlink_metadata(&tree).is_err());
        assert_eq!(fs::read_to_string(target.join("keep")).unwrap(), "made up");
    }
}
